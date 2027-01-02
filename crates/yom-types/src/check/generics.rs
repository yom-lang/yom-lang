//! Signature patterns never enter the concrete type/layout tables.

use super::*;
mod implementations;
pub(super) use implementations::ConcreteImplHeader;
pub(super) use implementations::ImplHeader;
pub(super) use implementations::ImplProof;
pub(super) use implementations::{MatchImpl, MethodInstance, Proof};

/// Maximum number of distinct specializations per merged program.
pub const MAX_GENERIC_INSTANCES: usize = 4096;
const MAX_EXPANSION_DEPTH: usize = 64;

/// A type that can be substituted without constructing a new layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GenericSlot {
    /// Ordered type argument.
    Parameter(usize),
    /// Index into the instance's separately interned nominal layouts.
    Layout(usize),
    /// A concrete primitive independent of the substitution.
    Fixed(Primitive),
}

impl GenericSlot {
    fn from_result(pattern: &Pattern) -> Option<Self> {
        if matches!(pattern, Pattern::Known(ty) if ty.is_void()) {
            Some(Self::Fixed(Primitive::Void))
        } else {
            Self::from_pattern(pattern)
        }
    }

    fn from_pattern(pattern: &Pattern) -> Option<Self> {
        match pattern {
            Pattern::Parameter(i) => Some(Self::Parameter(*i)),
            Pattern::Known(Type::Primitive(p)) if !Type::Primitive(*p).is_void() => {
                Some(Self::Fixed(*p))
            }
            _ => None,
        }
    }

    /// Substitute a checked slot in the instance's ordered argument list.
    pub fn resolve(self, arguments: &[Type]) -> Option<Type> {
        match self {
            Self::Parameter(i) => arguments.get(i).copied(),
            Self::Layout(_) => None,
            Self::Fixed(p) => Some(Type::Primitive(p)),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ForwardType {
    Direct(GenericSlot),
    Option(GenericSlot),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum BoundKind {
    Trait(SymbolId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BoundKey {
    kind: BoundKind,
    args: Vec<Pattern>,
}

#[derive(Clone, Copy)]
pub(super) struct BoundContext<'a> {
    pub(super) type_params: &'a [Ident],
    pub(super) type_param_bounds: &'a [Vec<TypeExpr>],
}

struct BoundMethod {
    trait_symbol: SymbolId,
    declaration_name: String,
    declaration_params: Vec<Ident>,
    trait_args: Vec<Pattern>,
    method: yom_ast::TraitMethod,
}

struct TemplateMethodSite<'a> {
    value: &'a Expr,
    object: &'a Expr,
    field: &'a Ident,
    args: &'a [Expr],
    required_protocol: Option<Protocol>,
}

#[derive(Clone, Copy)]
enum CompilerConstructor {
    Option,
    Result,
    Nominal(CompilerNominal),
}

struct CompilerConstructorCall<'a> {
    family: CompilerConstructor,
    field: &'a Ident,
    args: &'a [Expr],
}

#[derive(Clone)]
struct TemplateCall {
    template: SymbolId,
    substitution: Vec<ForwardType>,
    constructors: Vec<(SourceSpan, usize)>,
    span: SourceSpan,
}

#[derive(Clone)]
struct TemplateMethodCall {
    span: SourceSpan,
    trait_symbol: SymbolId,
    trait_args: Vec<Pattern>,
    self_pattern: Pattern,
    method: String,
}

#[derive(Clone)]
struct TemplateCollectionCall {
    span: SourceSpan,
    op: CollectionOp,
    collection: Pattern,
}

#[derive(Clone)]
struct TemplateForSourceInfo {
    span: SourceSpan,
    kind: ForSourceKind,
    item: Pattern,
}

enum TemplateCollectionParam {
    Read(Pattern, &'static str),
    Storage(Pattern, &'static str),
}

/// A symbolic formal with a fresh local identity reserved for the instance.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParameter {
    /// Fresh local identity, relocated with the target.
    pub symbol: SymbolId,
    /// Declared parameter name.
    pub name: String,
    /// Original read, mut or take mode.
    pub mode: ParamMode,
    /// Declared parameter type before substitution.
    pub slot: GenericSlot,
    /// Original parameter span.
    pub span: SourceSpan,
}

/// A checked template request awaiting substitution after module relocation.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericInstance {
    /// Method receivers retain their invariant boundaries after specialization.
    pub receiver: Option<yom_ast::ReceiverMode>,
    /// Resolved declaration identity.
    pub template: SymbolId,
    /// Reserved direct call destination.
    pub target: SymbolId,
    /// Unmangled declaration name.
    pub name: String,
    /// Concrete types in declaration order.
    pub arguments: Vec<Type>,
    /// Nominal types needed by the signature and local annotations.
    pub layouts: Vec<Type>,
    /// Field declaration index and substituted slot at each projection site.
    pub projections: HashMap<SourceSpan, (usize, GenericSlot)>,
    /// Layout slot for each checked generic struct or enum literal.
    pub literals: HashMap<SourceSpan, GenericSlot>,
    /// Formal parameters in declaration order.
    pub params: Vec<GenericParameter>,
    /// Declared result type before substitution.
    pub result: GenericSlot,
    /// Fresh result binding reserved for postconditions.
    pub result_symbol: Option<SymbolId>,
    /// Direct targets by call site, specific to this substitution.
    pub targets: HashMap<SourceSpan, SymbolId>,
    /// Concrete enum identity for each forwarded constructor.
    pub constructors: HashMap<SourceSpan, SymbolId>,
    /// Concrete collection call metadata after substitution.
    pub collection_calls: HashMap<SourceSpan, CollectionCallInfo>,
    /// Concrete `for` source metadata after substitution, keyed by statement span.
    pub for_sources: HashMap<SourceSpan, ForSourceInfo>,
    /// Declaration, fresh binding and optional substitution-dependent type.
    pub locals: Vec<(SymbolId, SymbolId, Option<GenericSlot>)>,
    /// Original declaration span.
    pub span: SourceSpan,
    /// First demanding call, for expansion diagnostics.
    pub call_span: SourceSpan,
}

impl GenericInstance {
    /// User literals use nominal layouts; compiler constructors are linked
    /// to their canonical enum when the forwarding edge is specialized.
    pub fn constructor(&self, site: SourceSpan) -> Option<SymbolId> {
        if let Some(&slot) = self.literals.get(&site) {
            let Type::Enum(id) = self.resolve(slot)? else {
                return None;
            };
            return Some(id);
        }
        self.constructors.get(&site).copied()
    }

    /// Resolve both direct slots and layouts without changing instance identity.
    pub fn resolve(&self, slot: GenericSlot) -> Option<Type> {
        match slot {
            GenericSlot::Layout(i) => self.layouts.get(i).copied(),
            _ => slot.resolve(&self.arguments),
        }
    }

    /// Concrete collection operation recorded for a call site in this
    /// specialization.
    pub fn collection_call(&self, span: SourceSpan) -> Option<&CollectionCallInfo> {
        self.collection_calls.get(&span)
    }

    /// Concrete `for` source metadata recorded for a statement in this
    /// specialization.
    pub fn for_source(&self, span: SourceSpan) -> Option<&ForSourceInfo> {
        self.for_sources.get(&span)
    }
}

#[derive(Clone)]
pub(super) struct TemplateBody {
    layouts: Vec<Pattern>,
    projections: HashMap<SourceSpan, (usize, GenericSlot)>,
    literals: HashMap<SourceSpan, GenericSlot>,
    locals: Vec<SymbolId>,
    slots: HashMap<SymbolId, GenericSlot>,
    calls: Vec<TemplateCall>,
    method_calls: Vec<TemplateMethodCall>,
    collection_calls: Vec<TemplateCollectionCall>,
    for_sources: Vec<TemplateForSourceInfo>,
    result: GenericSlot,
    inputs: Vec<GenericSlot>,
}

#[derive(Clone)]
pub(super) struct Signature<'m> {
    symbol: SymbolId,
    pub(super) checked_body: Option<TemplateBody>,
    declaration: &'m Function,
    inputs: Vec<Pattern>,
    output: Pattern,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Pattern {
    Known(Type),
    Parameter(usize),
    Nominal(SymbolId, Vec<Pattern>),
    Collection(CollectionKind, Vec<Pattern>),
    Option(Box<Pattern>),
    Result(Box<Pattern>, Box<Pattern>),
    Array(Box<Pattern>, usize),
}

fn type_expr_contains_self(ty: &TypeExpr) -> bool {
    if ty.name.name == "Self" {
        return true;
    }
    if let Some(array) = &ty.array
        && type_expr_contains_self(&array.element)
    {
        return true;
    }
    ty.type_args
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(type_expr_contains_self)
}

impl Pattern {
    fn is_concrete(&self) -> bool {
        match self {
            Self::Parameter(_) => false,
            Self::Known(ty) => !ty.is_error(),
            Self::Nominal(_, args) | Self::Collection(_, args) => {
                args.iter().all(Self::is_concrete)
            }
            Self::Option(inner) | Self::Array(inner, _) => inner.is_concrete(),
            Self::Result(ok, err) => ok.is_concrete() && err.is_concrete(),
        }
    }

    fn substitute(&self, actual: &[Pattern]) -> Option<Self> {
        Some(match self {
            Self::Parameter(index) => actual.get(*index)?.clone(),
            Self::Known(ty) => Self::Known(*ty),
            Self::Nominal(id, args) => Self::Nominal(
                *id,
                args.iter()
                    .map(|arg| arg.substitute(actual))
                    .collect::<Option<Vec<_>>>()?,
            ),
            Self::Collection(kind, args) => Self::Collection(
                *kind,
                args.iter()
                    .map(|arg| arg.substitute(actual))
                    .collect::<Option<Vec<_>>>()?,
            ),
            Self::Option(inner) => Self::Option(Box::new(inner.substitute(actual)?)),
            Self::Result(ok, err) => Self::Result(
                Box::new(ok.substitute(actual)?),
                Box::new(err.substitute(actual)?),
            ),
            Self::Array(inner, length) => Self::Array(Box::new(inner.substitute(actual)?), *length),
        })
    }

    fn from_forward(value: ForwardType, layouts: &[Pattern]) -> Option<Self> {
        match value {
            ForwardType::Direct(GenericSlot::Parameter(i)) => Some(Self::Parameter(i)),
            ForwardType::Direct(GenericSlot::Fixed(p)) => Some(Self::Known(Type::Primitive(p))),
            ForwardType::Direct(GenericSlot::Layout(i)) => layouts.get(i).cloned(),
            ForwardType::Option(inner) => Some(Self::Option(Box::new(Self::from_forward(
                ForwardType::Direct(inner),
                layouts,
            )?))),
        }
    }

    fn to_slot(value: ForwardType, layouts: &mut Vec<Pattern>) -> Option<GenericSlot> {
        match value {
            ForwardType::Direct(slot) => Some(slot),
            ForwardType::Option(inner) => {
                let pattern = Self::Option(Box::new(Self::from_forward(
                    ForwardType::Direct(inner),
                    layouts,
                )?));
                pattern.slot(layouts)
            }
        }
    }

    fn as_forward(&self, layouts: &mut Vec<Pattern>) -> Option<ForwardType> {
        match self {
            Self::Parameter(i) => Some(ForwardType::Direct(GenericSlot::Parameter(*i))),
            Self::Known(Type::Primitive(p)) if *p != Primitive::Void => {
                Some(ForwardType::Direct(GenericSlot::Fixed(*p)))
            }
            Self::Known(Type::Enum(_)) => Some(ForwardType::Direct(self.slot(layouts)?)),
            Self::Known(_) => None,
            Self::Option(inner) => Some(ForwardType::Option(inner.slot(layouts)?)),
            _ => Some(ForwardType::Direct(self.slot(layouts)?)),
        }
    }

    // Translate the callee's parameter positions into the caller's slots.
    // Layout indices are local to a body and must never cross this boundary.
    fn forwarded(
        &self,
        slots: &[Option<ForwardType>],
        layouts: &mut Vec<Pattern>,
    ) -> Option<ForwardType> {
        match self {
            Self::Parameter(i) => slots[*i],
            Self::Known(Type::Primitive(p)) => Some(ForwardType::Direct(GenericSlot::Fixed(*p))),
            Self::Known(Type::Enum(_)) => Some(ForwardType::Direct(self.slot(layouts)?)),
            Self::Known(_) => None,
            Self::Nominal(id, args) => {
                let args = args
                    .iter()
                    .map(|arg| Self::from_forward(arg.forwarded(slots, layouts)?, layouts))
                    .collect::<Option<Vec<_>>>()?;
                Some(ForwardType::Direct(Self::Nominal(*id, args).slot(layouts)?))
            }
            Self::Collection(kind, args) => {
                let args = args
                    .iter()
                    .map(|arg| Self::from_forward(arg.forwarded(slots, layouts)?, layouts))
                    .collect::<Option<Vec<_>>>()?;
                Some(ForwardType::Direct(
                    Self::Collection(*kind, args).slot(layouts)?,
                ))
            }
            Self::Option(inner) => {
                let inner = Self::from_forward(inner.forwarded(slots, layouts)?, layouts)?;
                Some(ForwardType::Direct(
                    Self::Option(Box::new(inner)).slot(layouts)?,
                ))
            }
            Self::Result(ok, err) => {
                let ok = Self::from_forward(ok.forwarded(slots, layouts)?, layouts)?;
                let err = Self::from_forward(err.forwarded(slots, layouts)?, layouts)?;
                Some(ForwardType::Direct(
                    Self::Result(Box::new(ok), Box::new(err)).slot(layouts)?,
                ))
            }
            Self::Array(inner, length) => {
                let inner = Self::from_forward(inner.forwarded(slots, layouts)?, layouts)?;
                Some(ForwardType::Direct(
                    Self::Array(Box::new(inner), *length).slot(layouts)?,
                ))
            }
        }
    }

    fn bind_forwarded(
        &self,
        actual: &Pattern,
        slots: &mut [Option<ForwardType>],
        layouts: &mut Vec<Pattern>,
    ) -> bool {
        match (self, actual) {
            (Self::Parameter(i), actual) => {
                let Some(slot) = actual.as_forward(layouts) else {
                    return false;
                };
                *slots[*i].get_or_insert(slot) == slot
            }
            (Self::Known(a), Self::Known(b)) => a == b,
            (Self::Nominal(id, args), Self::Nominal(other, values)) => {
                id == other
                    && args.len() == values.len()
                    && args
                        .iter()
                        .zip(values)
                        .all(|(arg, value)| arg.bind_forwarded(value, slots, layouts))
            }
            (Self::Collection(kind, args), Self::Collection(other, values)) => {
                kind == other
                    && args.len() == values.len()
                    && args
                        .iter()
                        .zip(values)
                        .all(|(arg, value)| arg.bind_forwarded(value, slots, layouts))
            }
            (Self::Option(a), Self::Option(b)) => a.bind_forwarded(b, slots, layouts),
            (Self::Result(a1, a2), Self::Result(b1, b2)) => {
                a1.bind_forwarded(b1, slots, layouts) && a2.bind_forwarded(b2, slots, layouts)
            }
            (Self::Array(a, n), Self::Array(b, m)) => n == m && a.bind_forwarded(b, slots, layouts),
            _ => false,
        }
    }

    fn slot(&self, layouts: &mut Vec<Pattern>) -> Option<GenericSlot> {
        match self {
            Self::Parameter(i) => Some(GenericSlot::Parameter(*i)),
            Self::Known(Type::Primitive(p)) if *p != Primitive::Void => {
                Some(GenericSlot::Fixed(*p))
            }
            Self::Known(Type::Enum(_)) => Some(self.layout_slot(layouts)),
            Self::Known(_) => None,
            Self::Nominal(..)
            | Self::Collection(..)
            | Self::Option(_)
            | Self::Result(..)
            | Self::Array(..) => Some(self.layout_slot(layouts)),
        }
    }

    fn layout_slot(&self, layouts: &mut Vec<Pattern>) -> GenericSlot {
        let index = layouts.iter().position(|p| p == self).unwrap_or_else(|| {
            layouts.push(self.clone());
            layouts.len() - 1
        });
        GenericSlot::Layout(index)
    }

    fn visit_parameters(&self, visit: &mut impl FnMut(usize)) {
        match self {
            Self::Known(_) => {}
            Self::Parameter(i) => visit(*i),
            Self::Nominal(_, args) | Self::Collection(_, args) => {
                for arg in args {
                    arg.visit_parameters(visit);
                }
            }
            Self::Option(inner) | Self::Array(inner, _) => inner.visit_parameters(visit),
            Self::Result(ok, err) => {
                ok.visit_parameters(visit);
                err.visit_parameters(visit);
            }
        }
    }
}

struct Constructor<'a> {
    pattern: &'a Pattern,
    span: SourceSpan,
    callee: SourceSpan,
    object: SourceSpan,
}

struct Bindings<'a> {
    names: &'a [Ident],
    values: Vec<Option<(Type, SourceSpan)>>,
}

fn field_pattern(ty: &TypeExpr, params: &[Ident]) -> Option<Pattern> {
    Some(match field_slot(ty, params)? {
        GenericSlot::Parameter(i) => Pattern::Parameter(i),
        GenericSlot::Layout(_) => return None,
        GenericSlot::Fixed(p) => Pattern::Known(Type::Primitive(p)),
    })
}

fn resolved_field_pattern(slot: GenericSlot, args: &[Pattern]) -> Option<Pattern> {
    match slot {
        GenericSlot::Parameter(index) => args.get(index).cloned(),
        GenericSlot::Fixed(primitive) => Some(Pattern::Known(Type::Primitive(primitive))),
        GenericSlot::Layout(_) => None,
    }
}

fn field_slot(ty: &TypeExpr, params: &[Ident]) -> Option<GenericSlot> {
    if ty.array.is_some() || ty.type_args.is_some() {
        return None;
    }
    if let Some(i) = params.iter().position(|p| p.name == ty.name.name) {
        return Some(GenericSlot::Parameter(i));
    }
    let p = Primitive::from_name(&ty.name.name)?;
    (p != Primitive::Void).then_some(GenericSlot::Fixed(p))
}

impl<'m> TypeChecker<'_, 'm> {
    pub(super) fn check_struct_template(&mut self, decl: &yom_ast::StructDecl) {
        if decl.is_resource
            || !decl.methods.is_empty()
            || decl.fields.iter().any(|field| field.default.is_some())
        {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                "use a concrete struct for resources, methods or defaults",
                decl.name.span,
            );
        }
        let mut names = HashSet::new();
        for field in &decl.fields {
            if !names.insert(&field.name.name) {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!("duplicate field `{}`", field.name.name),
                    field.name.span,
                );
            }
            if field_slot(&field.ty, &decl.type_params).is_none() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "use a type parameter or primitive for this generic struct field",
                    field.ty.span,
                );
            }
        }
    }

    // The template has no layout. Only fields whose types are independent
    // of the substitution can participate in an unbounded predicate.
    pub(super) fn predicate_field(&mut self, template: SymbolId, field: &Ident) -> Type {
        let decl = self.struct_templates[&template];
        let Some(member) = decl.fields.iter().find(|f| f.name.name == field.name) else {
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                format!("struct has no field `{}`", field.name),
                field.span,
            );
            return Type::Error;
        };
        if let Some(GenericSlot::Fixed(primitive)) = field_slot(&member.ty, &decl.type_params) {
            return Type::Primitive(primitive);
        }
        self.error(
            DiagnosticCode::INVALID_GENERIC,
            "use a field with a fixed primitive type in this generic predicate",
            field.span,
        );
        Type::Error
    }

    pub(super) fn check_enum_template(&mut self, decl: &yom_ast::EnumDecl) {
        for ty in decl.variants.iter().flat_map(|v| &v.payload) {
            if field_slot(ty, &decl.type_params).is_none() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "use a type parameter or primitive for this generic enum payload",
                    ty.span,
                );
            }
        }
    }

    pub(super) fn resolve_nominal_instance(
        &mut self,
        template: SymbolId,
        name: &Ident,
        params: &[Ident],
        ty: &TypeExpr,
        bindings: &TypeBindings<'_>,
    ) -> Type {
        let args = ty.type_args.as_deref().unwrap_or_default();
        if args.len() != params.len() {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                format!(
                    "`{}` expects {} type arguments, found {}",
                    name.name,
                    params.len(),
                    args.len()
                ),
                ty.span,
            );
            return Type::Error;
        }
        let types = args
            .iter()
            .map(|arg| (self.resolve_type_with(arg, false, bindings), arg.span))
            .collect();
        self.intern_nominal(template, types, ty.span)
    }

    pub(super) fn infer_user_variant(
        &mut self,
        template: SymbolId,
        object: &Expr,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        let Some(&(decl, _)) = self.enum_templates.get(&template) else {
            self.info.record_expr(object.span, Type::Enum(template));
            return self.infer_enum_construction(template, field, args, span, false);
        };
        if let Some(Type::Enum(id)) = expected
            && self.info.enum_by_symbol(id).and_then(|e| e.template) == Some(template)
        {
            self.info.record_expr(object.span, Type::Enum(id));
            return self.infer_enum_construction(id, field, args, span, false);
        }
        let Some(mut operands) = self.variant_operands(decl, field, args, span) else {
            return Type::Error;
        };
        let result = self.infer_nominal(template, &decl.type_params, &mut operands, span);
        self.info.record_expr(object.span, result);
        result
    }

    fn variant_operands<'a>(
        &mut self,
        decl: &yom_ast::EnumDecl,
        field: &Ident,
        args: &'a [Expr],
        span: SourceSpan,
    ) -> Option<Vec<(&'a Expr, Pattern)>> {
        let Some(variant) = decl.variants.iter().find(|v| v.name.name == field.name) else {
            self.error(
                DiagnosticCode::ENUM_ERROR,
                format!("enum `{}` has no variant `{}`", decl.name.name, field.name),
                field.span,
            );
            return None;
        };
        if args.len() != variant.payload.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{}` expects {} payload values",
                    field.name,
                    variant.payload.len()
                ),
                span,
            );
            return None;
        }
        let mut operands = Vec::with_capacity(args.len());
        for (arg, ty) in args.iter().zip(&variant.payload) {
            if argument_mode(arg) != ParamMode::Read {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    "enum payload arguments are plain values; remove `mut` or `move`",
                    arg.span,
                );
                return None;
            }
            let pattern = field_pattern(ty, &decl.type_params)?;
            operands.push((arg, pattern));
        }
        Some(operands)
    }

    pub(super) fn infer_struct_instance(
        &mut self,
        template: SymbolId,
        decl: &yom_ast::StructDecl,
        fields: &[FieldInit],
        span: SourceSpan,
    ) -> Type {
        let Some(mut operands) = self.struct_operands(decl, fields, span) else {
            return Type::Error;
        };
        self.infer_nominal(template, &decl.type_params, &mut operands, span)
    }

    fn struct_operands<'a>(
        &mut self,
        decl: &yom_ast::StructDecl,
        fields: &'a [FieldInit],
        span: SourceSpan,
    ) -> Option<Vec<(&'a Expr, Pattern)>> {
        let mut operands = Vec::with_capacity(fields.len());
        let mut seen = HashSet::new();
        for field in fields {
            if !seen.insert(&field.name.name) {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!("duplicate field `{}` in struct literal", field.name.name),
                    field.name.span,
                );
                return None;
            }
            let Some(member) = decl.fields.iter().find(|f| f.name.name == field.name.name) else {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!(
                        "struct `{}` has no field `{}`",
                        decl.name.name, field.name.name
                    ),
                    field.name.span,
                );
                return None;
            };
            let pattern = field_pattern(&member.ty, &decl.type_params)?;
            operands.push((&field.value, pattern));
        }
        if let Some(field) = decl.fields.iter().find(|f| !seen.contains(&f.name.name)) {
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                format!(
                    "missing field `{}` in construction of `{}`",
                    field.name.name, decl.name.name
                ),
                span,
            );
            return None;
        }
        Some(operands)
    }

    fn infer_nominal(
        &mut self,
        template: SymbolId,
        names: &[Ident],
        operands: &mut [(&Expr, Pattern)],
        span: SourceSpan,
    ) -> Type {
        let mut bindings = Bindings {
            names,
            values: vec![None; names.len()],
        };
        if !self.check_operands(operands, &mut bindings) {
            return Type::Error;
        }
        let Some(types) = bindings.values.into_iter().collect::<Option<Vec<_>>>() else {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                format!(
                    "annotate the binding with type arguments for `{}`",
                    self.nominal_names[&template]
                ),
                span,
            );
            return Type::Error;
        };
        self.intern_nominal(template, types, span)
    }

    fn record_nominal(&mut self, key: (SymbolId, Vec<Type>), symbol: SymbolId) {
        // The reverse lookup retains phantom arguments absent from the layout.
        self.nominal_arguments.insert(symbol, key.clone());
        self.nominal_instances.insert(key, symbol);
    }

    fn intern_nominal(
        &mut self,
        template: SymbolId,
        args: Vec<(Type, SourceSpan)>,
        span: SourceSpan,
    ) -> Type {
        let mut types = Vec::with_capacity(args.len());
        for (actual, origin) in args {
            if self.is_resource_ty(actual) {
                self.error_resource_storage(actual, origin, "a generic field or payload");
                return Type::Error;
            }
            if actual.is_error() || actual.is_void() {
                if !actual.is_error() {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        "use a value type instead of `void` for this declaration",
                        origin,
                    );
                }
                return Type::Error;
            }
            types.push(actual);
        }
        let key = (template, types);
        self.nominal_instance_spans
            .entry(key.clone())
            .or_insert(span);
        if let Some(&symbol) = self.nominal_instances.get(&key) {
            return if self.enum_templates.contains_key(&template) {
                Type::Enum(symbol)
            } else {
                Type::Struct(symbol)
            };
        }
        if self.nominal_instances.len() + self.info.instances.len() >= MAX_GENERIC_INSTANCES {
            self.error(
                DiagnosticCode::INVALID_GENERIC,
                "generic instance limit exceeded; reduce distinct type arguments",
                span,
            );
            return Type::Error;
        }
        let names: Vec<_> = key
            .1
            .iter()
            .map(|ty| self.display_with_nominal(*ty))
            .collect();
        let name = format!("{}[{}]", self.nominal_names[&template], names.join(", "));
        if let Some(&(decl, ref tags)) = self.enum_templates.get(&template) {
            let mut variants = Vec::with_capacity(decl.variants.len());
            for (variant, &tag) in decl.variants.iter().zip(tags) {
                let mut payload = Vec::with_capacity(variant.payload.len());
                for ty in &variant.payload {
                    let Some(ty) =
                        field_slot(ty, &decl.type_params).and_then(|s| s.resolve(&key.1))
                    else {
                        return Type::Error;
                    };
                    payload.push(ty);
                }
                variants.push((variant.name.name.clone(), tag, payload));
            }
            let result = self.intern_synthetic_enum(name, variants, decl.span);
            if let Type::Enum(symbol) = result {
                let info = self.info.enums.last_mut().expect("newly interned enum");
                info.template = Some(template);
                for (variant, source) in info.variants.iter_mut().zip(&decl.variants) {
                    variant.span = source.span;
                    for (field, ty) in variant.payload.iter_mut().zip(&source.payload) {
                        field.span = ty.span;
                    }
                }
                self.record_nominal(key, symbol);
            }
            return result;
        }
        let decl = self.struct_templates[&template];
        let mut types = Vec::with_capacity(decl.fields.len());
        for field in &decl.fields {
            let Some(ty) = field_slot(&field.ty, &decl.type_params).and_then(|s| s.resolve(&key.1))
            else {
                return Type::Error; // Diagnosed on the declaration.
            };
            types.push(ty);
        }
        let symbol = SymbolId::from_index(self.next_synthetic);
        if let Some(pending) = &mut self.pending_structs {
            self.next_synthetic += 1;
            pending.push((symbol, template, types));
            self.record_nominal(key, symbol);
            self.nominal_names.insert(symbol, name);
            return Type::Struct(symbol);
        }
        let layouts: Option<Vec<_>> = types.iter().map(|ty| self.info.layout_of(*ty)).collect();
        let Some((layout, offsets)) = layouts
            .and_then(|layouts| crate::layout::struct_layout(&layouts).ok())
            .filter(|(layout, _)| layout.size <= MAX_AGGREGATE_BYTES)
        else {
            self.error(
                DiagnosticCode::STRUCT_ERROR,
                "generic struct exceeds the maximum layout size",
                span,
            );
            return Type::Error;
        };
        let fields: Vec<_> = decl
            .fields
            .iter()
            .zip(types)
            .zip(offsets)
            .map(|((field, ty), offset)| StructFieldInfo {
                name: field.name.name.clone(),
                ty,
                offset,
                has_default: false,
                span: field.span,
            })
            .collect();
        self.next_synthetic += 1;
        self.record_nominal(key, symbol);
        self.nominal_names.insert(symbol, name.clone());
        self.info.structs.push(StructInfo {
            template: Some(template),
            symbol,
            name,
            copyable: fields.iter().all(|field| self.info.is_copy_type(field.ty)),
            fields,
            methods: HashMap::new(),
            has_invariants: !decl.invariants.is_empty(),
            is_resource: false,
            close_symbol: None,
            collection: None,
            layout,
        });
        Type::Struct(symbol)
    }

    pub(super) fn declare_generic(&mut self, declaration: &'m Function) {
        let Some(symbol) = self.resolution.symbol_at(declaration.name.span) else {
            return;
        };
        let names = &declaration.type_params;
        let inputs: Vec<_> = declaration
            .params
            .iter()
            .map(|p| self.pattern(&p.ty, names, false))
            .collect();
        let output = declaration
            .return_type
            .as_ref()
            .map_or(Pattern::Known(Type::void()), |ty| {
                self.pattern(ty, names, true)
            });
        self.generics.insert(
            symbol,
            Signature {
                symbol,
                checked_body: None,
                declaration,
                inputs,
                output,
            },
        );
    }

    pub(super) fn check_generic_body(&mut self, f: &Function) {
        let Some(symbol) = self.resolution.symbol_at(f.name.span) else {
            return;
        };
        let Some(sig) = self.generics.get(&symbol).cloned() else {
            return;
        };
        let context = BoundContext {
            type_params: &f.type_params,
            type_param_bounds: &f.type_param_bounds,
        };
        for param in &f.params {
            self.validate_type_expr_bounds(&param.ty, context, None, param.ty.span);
        }
        if let Some(return_type) = &f.return_type {
            self.validate_type_expr_bounds(return_type, context, None, return_type.span);
        }
        let body = self.check_template(f, &sig.inputs, &sig.output);
        if let Some(body) = &body {
            self.check_generic_contracts(f, body);
        }
        self.generics.get_mut(&symbol).unwrap().checked_body = body;
    }

    fn begin_template(&mut self, f: &Function, inputs: &[GenericSlot], result: GenericSlot) {
        let result = result.resolve(&[]);
        self.begin_context(result.unwrap_or(Type::Error), None);
        for (param, slot) in f.params.iter().zip(inputs) {
            if let Some(id) = self.resolution.symbol_at(param.name.span) {
                self.current_param_modes.insert(id, param.mode);
                if let Some(ty) = slot.resolve(&[]) {
                    self.info.record_symbol(id, ty);
                }
            }
        }
    }

    fn check_generic_contracts(&mut self, f: &Function, body: &TemplateBody) {
        if f.contracts.is_empty() {
            return;
        }
        // A declaration identity suffices for checking fixed fields. The
        // concrete receiver layout is selected separately for each instance.
        let receiver = |slot| {
            let GenericSlot::Layout(i) = slot else {
                return None;
            };
            let Pattern::Nominal(id, _) = &body.layouts[i] else {
                return None;
            };
            self.struct_templates
                .contains_key(id)
                .then_some(Type::Struct(*id))
        };
        for (param, &slot) in f.params.iter().zip(&body.inputs) {
            if let Some(ty) = receiver(slot)
                && let Some(id) = self.resolution.symbol_at(param.name.span)
            {
                self.local_types.insert(id, ty);
            }
        }
        if let Some(ty) = receiver(body.result) {
            self.current_return = ty;
        }
        let fixed_result = body.result.resolve(&[]).is_some();
        for clause in &f.contracts {
            if clause.selector.is_some() || !self.fixed_expression(&clause.expr, Some(fixed_result))
            {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "use a scalar parameter, result or fixed primitive field in this generic contract",
                    clause.span,
                );
                continue;
            }
            self.check_contract_clause(clause);
        }
    }

    /// Resolves a trait method signature type for universal contract checking.
    /// Concrete nominal instantiations keep their substituted layout, generic
    /// struct templates keep their identity so fixed primitive fields remain
    /// accessible, and any `Self`/trait-parameter dependency becomes the error
    /// type so predicates using the whole value are rejected.
    pub(super) fn trait_contract_type(
        &mut self,
        ty: &TypeExpr,
        declaration: &yom_ast::TraitDecl,
    ) -> Type {
        self.trait_contract_type_for(ty, declaration).0
    }

    /// Returns the contract type and whether it is concrete enough to intern a
    /// nominal layout; a preserved template argument is not an error but is
    /// still trait-dependent, so enclosing templates must also stay uninterned.
    fn trait_contract_type_for(
        &mut self,
        ty: &TypeExpr,
        declaration: &yom_ast::TraitDecl,
    ) -> (Type, bool) {
        if ty.array.is_some() {
            return (Type::Error, false);
        }
        if ty.name.name == "Self"
            || declaration
                .type_params
                .iter()
                .any(|param| param.name == ty.name.name)
        {
            return (Type::Error, false);
        }
        if let Some(&symbol) = self.struct_symbols.get(&ty.name.name) {
            let Some(&decl) = self.struct_templates.get(&symbol) else {
                return (Type::Struct(symbol), true);
            };
            let args = ty.type_args.as_deref().unwrap_or_default();
            if args.len() != decl.type_params.len() {
                return (Type::Error, false);
            }
            let mut types = Vec::with_capacity(args.len());
            let mut concrete = true;
            for arg in args {
                let (resolved, arg_concrete) = self.trait_contract_type_for(arg, declaration);
                concrete &= arg_concrete && !resolved.is_error();
                types.push((resolved, arg.span));
            }
            if concrete {
                let resolved = self.intern_nominal(symbol, types, ty.span);
                let concrete = !resolved.is_error();
                return (resolved, concrete);
            }
            return (Type::Struct(symbol), false);
        }
        if let Some(&symbol) = self.enum_symbols.get(&ty.name.name) {
            return if self.enum_templates.contains_key(&symbol) {
                (Type::Error, false)
            } else {
                (Type::Enum(symbol), true)
            };
        }
        if let Some(primitive) = Primitive::from_name(&ty.name.name) {
            return (Type::Primitive(primitive), true);
        }
        match sealed_type_from_name(&ty.name.name) {
            Some(ty) => (ty, true),
            None => (Type::Error, false),
        }
    }

    // Only operations independent of the substitution are available before
    // bounds. The ordinary checker still enforces purity, old and bool rules.
    pub(super) fn fixed_expression(&self, expr: &Expr, contract: Option<bool>) -> bool {
        let fixed = |expr| self.fixed_expression(expr, contract);
        match &expr.kind {
            ExprKind::BoolLit(_)
            | ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::StringLit(_) => true,
            ExprKind::Member { object, .. } if contract.is_some() => {
                let ExprKind::Name(name) = &object.kind else {
                    return false;
                };
                self.resolution.symbol_at(name.span).is_some_and(|id| {
                    let ty = match self.resolution.symbols().get(id).map(|s| s.kind) {
                        Some(SymbolKind::Parameter) => self.local_types.get(&id).copied(),
                        Some(SymbolKind::Result) => Some(self.current_return),
                        _ => None,
                    };
                    matches!(ty, Some(Type::Struct(id)) if self.struct_templates.contains_key(&id) || self.info.struct_by_symbol(id).is_some())
                })
            }
            ExprKind::Name(name) => {
                self.resolution.symbol_at(name.span).is_some_and(|id| {
                    match self.resolution.symbols().get(id).map(|s| s.kind) {
                        Some(SymbolKind::Parameter) => {
                            self.info.symbol_type(id).is_some_and(|ty| {
                                ty.as_primitive().is_some_and(|p| p != Primitive::Void)
                            })
                        }
                        Some(SymbolKind::Local) => {
                            contract.is_none() && self.info.symbol_type(id).is_some()
                        }
                        Some(SymbolKind::Result) => {
                            contract == Some(true)
                                && matches!(
                                    self.current_return,
                                    Type::Primitive(primitive) if primitive != Primitive::Void
                                )
                        }
                        _ => false,
                    }
                })
            }
            ExprKind::Unary { operand, .. } => fixed(operand),
            ExprKind::Old(operand) => contract.is_some() && fixed(operand),
            ExprKind::Binary { left, right, .. } => fixed(left) && fixed(right),
            ExprKind::Call {
                callee,
                args,
                type_args,
            } if self.conversion_family(callee).is_some() => {
                // The destination never depends on the surrounding expression.
                // Send malformed shapes and named operands through the same
                // call checker so the diagnostic points at the actual call
                // or argument, not at the template's first type parameter.
                type_args.is_some()
                    || args.len() != 1
                    || argument_mode(&args[0]) != ParamMode::Read
                    || matches!(args[0].kind, ExprKind::Name(_))
                    || fixed(&args[0])
            }
            ExprKind::Call {
                callee,
                args,
                type_args: None,
            } => {
                // ADR-045: in a contract context (generic or trait),
                // a resolved length observation is fixed exactly when
                // its single plain-read argument is fixed — the
                // operand type is established at the definition, so
                // the byte count never depends on the substitution.
                // Outside contracts this widening does not apply, and
                // checked-helper eligibility is unchanged.
                let length_observation =
                    contract.is_some() && self.length_observation_primitive(callee).is_some();
                let allowed = if contract.is_some() {
                    self.is_checked_predicate_helper_call(callee) || length_observation
                } else {
                    self.primitive_helper(callee)
                };
                allowed
                    && args.iter().all(fixed)
                    && (!length_observation
                        || (args.len() == 1 && argument_mode(&args[0]) == ParamMode::Read))
            }
            _ => false,
        }
    }

    fn primitive_helper(&self, callee: &Expr) -> bool {
        let ExprKind::Name(name) = &callee.kind else {
            return false;
        };
        let Some(id) = self.resolution.symbol_at(name.span) else {
            return false;
        };
        self.signatures.get(&id).is_some_and(|sig| {
            matches!(sig.return_type, Type::Primitive(_))
                && sig.params.iter().all(|ty| matches!(ty, Type::Primitive(_)))
        })
    }

    fn template_parameter_slot(&self, body: &TemplateBody, expr: &Expr) -> Option<usize> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        let id = self.resolution.symbol_at(name.span)?;
        match body.slots.get(&id) {
            Some(GenericSlot::Parameter(index)) => Some(*index),
            _ => None,
        }
    }

    fn template_display_receiver<'b>(
        &self,
        body: &TemplateBody,
        arg: &'b Expr,
    ) -> Option<&'b Expr> {
        if self.template_parameter_slot(body, arg).is_some() {
            return Some(arg);
        }
        let ExprKind::Call {
            callee,
            args,
            type_args: None,
        } = &arg.kind
        else {
            return None;
        };
        if matches!(&callee.kind, ExprKind::Name(name) if name.name == "to_string")
            && self.is_builtin_callee(callee)
            && args.len() == 1
            && self.template_parameter_slot(body, &args[0]).is_some()
        {
            Some(&args[0])
        } else {
            None
        }
    }

    fn binding_slot(&self, body: &TemplateBody, expr: &Expr) -> Option<GenericSlot> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        let id = self.resolution.symbol_at(name.span)?;
        body.slots.get(&id).copied().or_else(|| {
            let Type::Primitive(p) = self.info.symbol_type(id)? else {
                return None;
            };
            Some(GenericSlot::Fixed(p))
        })
    }

    fn check_template_block(
        &mut self,
        block: &Block,
        f: &Function,
        body: &mut TemplateBody,
    ) -> Option<()> {
        for statement in &block.statements {
            match &statement.kind {
                StmtKind::Let {
                    name,
                    value: Some(value),
                    ..
                } if self.fixed_expression(value, None)
                    && !matches!(&value.kind, ExprKind::Call { callee, .. }
                        if self.conversion_family(callee).is_some()) =>
                {
                    let id = self.resolution.symbol_at(name.span)?;
                    self.check_statement(statement);
                    body.locals.push(id);
                }
                StmtKind::Let {
                    name,
                    ty,
                    value: Some(value),
                    ..
                } => {
                    let id = self.resolution.symbol_at(name.span)?;
                    let expected = match ty {
                        Some(annotation) => {
                            let context = BoundContext {
                                type_params: &f.type_params,
                                type_param_bounds: &f.type_param_bounds,
                            };
                            self.validate_type_expr_bounds(
                                annotation,
                                context,
                                None,
                                annotation.span,
                            );
                            let pattern = self.pattern(annotation, &f.type_params, false);
                            Some(pattern.slot(&mut body.layouts)?)
                        }
                        None => None,
                    };
                    let _ = self.check_borrowed_loop_move(value, value.span);
                    let slot = self.template_operand(f, body, value, expected)?;
                    if let Some(ty) = self.concrete_template_type(body, slot, name.span) {
                        self.local_types.insert(id, ty);
                        self.info.record_symbol(id, ty);
                    }
                    body.slots.insert(id, slot);
                    body.locals.push(id);
                }
                StmtKind::Assign { target, op, value }
                    if let ExprKind::Name(name) = &target.kind
                        && let Some(id) = self.resolution.symbol_at(name.span) =>
                {
                    let binding = self.resolution.symbols().get(id)?;
                    if binding.kind == SymbolKind::Local
                        && self.fixed_expression(target, None)
                        && self.fixed_expression(value, None)
                    {
                        self.check_statement(statement);
                        continue;
                    }
                    let _ = self.check_expr_root_access(target, true, target.span);
                    let _ = self.check_borrowed_loop_move(value, value.span);
                    let slot = *body.slots.get(&id)?;
                    if *op != AssignOp::Assign {
                        return None;
                    }
                    if self.param_mode_of(id) == ParamMode::MutReceiver {
                        self.error(
                            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                            "cannot reassign the receiver `self`; assign to a field instead",
                            target.span,
                        );
                    } else if let Some(loop_binding) = self.loop_bindings.get(&id)
                        && !matches!(
                            loop_binding.access,
                            LoopBindingAccess::Owned | LoopBindingAccess::Mut
                        )
                    {
                        self.error(
                            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                            format!(
                                "cannot assign to read-only loop binding `{}`; use `for mut {} in ...` to mutate borrowed elements",
                                name.name, name.name
                            ),
                            target.span,
                        );
                    } else if !binding.mutable {
                        self.error(
                            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                            if binding.kind == SymbolKind::Parameter {
                                "use a `mut` parameter to replace the caller's value"
                            } else {
                                "use `var` for a binding that is reassigned"
                            },
                            target.span,
                        );
                    }
                    self.template_operand(f, body, value, Some(slot))?;
                }
                StmtKind::Expr(expr) if let ExprKind::Call { callee, args, .. } = &expr.kind => {
                    let print = self.is_builtin_callee(callee)
                        && matches!(&callee.kind, ExprKind::Name(id) if id.name == "print")
                        && args.iter().all(|arg| self.fixed_expression(arg, None));
                    if self.conversion_family(callee).is_some() {
                        self.template_operand(f, body, expr, None)?;
                    } else if print || self.fixed_expression(expr, None) {
                        self.check_statement(statement);
                    } else if let ExprKind::Member { object, field } = &callee.kind {
                        self.check_template_method_call(
                            f,
                            body,
                            TemplateMethodSite {
                                value: expr,
                                object,
                                field,
                                args,
                                required_protocol: None,
                            },
                        )?;
                    } else if self.is_builtin_callee(callee)
                        && matches!(&callee.kind, ExprKind::Name(id) if id.name == "print")
                        && args.len() == 1
                        && let Some(receiver) = self.template_display_receiver(body, &args[0])
                    {
                        let method = Ident::new("to_text", expr.span);
                        let _ = self.check_template_method_call(
                            f,
                            body,
                            TemplateMethodSite {
                                value: expr,
                                object: receiver,
                                field: &method,
                                args: &[],
                                required_protocol: Some(Protocol::Display),
                            },
                        )?;
                        self.info.mark_template_display_print(expr.span);
                    } else {
                        self.check_forwarding(f, body, expr, None)?;
                    }
                }
                StmtKind::Return { value: None } => {
                    if body.result != GenericSlot::Fixed(Primitive::Void) {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "return a value of the declared result type",
                            statement.span,
                        );
                    }
                }
                StmtKind::Return { value: Some(expr) } => {
                    if body.result == GenericSlot::Fixed(Primitive::Void) {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            "void function cannot return a value",
                            expr.span,
                        );
                        continue;
                    }
                    let _ = self.check_borrowed_loop_move(expr, expr.span);
                    if let Some(ty) = self.concrete_template_type(body, body.result, expr.span)
                        && self.fixed_expression(expr, None)
                    {
                        self.infer_expr(expr, Some(ty));
                        continue;
                    }
                    self.template_operand(f, body, expr, Some(body.result))?;
                }
                StmtKind::For {
                    name,
                    binding_mutable,
                    move_source,
                    source,
                    invariants,
                    body: loop_body,
                } => {
                    self.check_template_for(
                        f,
                        body,
                        name,
                        *binding_mutable,
                        *move_source,
                        source,
                        invariants,
                        loop_body,
                        statement.span,
                    )?;
                }
                StmtKind::While {
                    condition,
                    invariants,
                    body: loop_body,
                } => {
                    self.template_condition(f, body, condition)?;
                    if invariants
                        .iter()
                        .any(|i| !self.fixed_expression(&i.expr, None))
                    {
                        return None;
                    }
                    self.check_loop_invariants(invariants);
                    self.loop_depth += 1;
                    let checked = self.check_template_block(loop_body, f, body);
                    self.loop_depth -= 1;
                    checked?;
                }
                StmtKind::Break | StmtKind::Continue => self.check_statement(statement),
                StmtKind::Match { scrutinee, arms } => {
                    self.check_template_match(f, body, scrutinee, arms, statement.span)?;
                }
                StmtKind::Assert { condition } | StmtKind::If { condition, .. } => {
                    self.template_condition(f, body, condition)?;
                    if let StmtKind::If {
                        then_block,
                        else_block,
                        ..
                    } = &statement.kind
                    {
                        self.check_template_block(then_block, f, body)?;
                        if let Some(other) = else_block {
                            self.check_template_block(other, f, body)?;
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn check_template_match(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        scrutinee: &Expr,
        arms: &[MatchArm],
        statement_span: SourceSpan,
    ) -> Option<()> {
        let _ = self.check_borrowed_loop_move(scrutinee, scrutinee.span);
        let slot = self.template_operand(f, body, scrutinee, None)?;
        let GenericSlot::Layout(layout) = slot else {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                "`match` in a generic body requires a value of a private enum type",
                scrutinee.span,
            );
            return None;
        };
        let layout = body.layouts.get(layout)?.clone();
        // User variants are relative to the enum's own parameters; compiler
        // Option/Result payloads already use this function's parameters.
        let (name, template, variants) = match layout {
            Pattern::Nominal(template, args) => {
                let Some(&(decl, _)) = self.enum_templates.get(&template) else {
                    let display = self
                        .nominal_names
                        .get(&template)
                        .cloned()
                        .unwrap_or_else(|| Type::Struct(template).name());
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!("`match` requires an enum value, found `{display}`"),
                        scrutinee.span,
                    );
                    return None;
                };
                let mut variants = Vec::with_capacity(decl.variants.len());
                for variant in &decl.variants {
                    let mut payload = Vec::with_capacity(variant.payload.len());
                    for ty in &variant.payload {
                        let field = field_pattern(ty, &decl.type_params)?;
                        payload.push(match field {
                            Pattern::Parameter(position) => args.get(position)?.clone(),
                            other => other,
                        });
                    }
                    variants.push((variant.name.name.clone(), payload));
                }
                (decl.name.name.clone(), Some(template), variants)
            }
            Pattern::Option(inner) => (
                "Option".to_string(),
                None,
                vec![
                    ("None".to_string(), Vec::new()),
                    ("Some".to_string(), vec![*inner]),
                ],
            ),
            Pattern::Result(ok, err) => {
                let ok_payload = if matches!(&*ok, Pattern::Known(Type::Primitive(Primitive::Void)))
                {
                    Vec::new()
                } else {
                    vec![*ok]
                };
                (
                    "Result".to_string(),
                    None,
                    vec![
                        ("Ok".to_string(), ok_payload),
                        ("Err".to_string(), vec![*err]),
                    ],
                )
            }
            Pattern::Known(Type::Enum(symbol)) => {
                let Some((name, variants)) = self.info.enum_by_symbol(symbol).map(|info| {
                    let variants = info
                        .variants
                        .iter()
                        .map(|variant| {
                            (
                                variant.name.clone(),
                                variant
                                    .payload
                                    .iter()
                                    .map(|field| Pattern::Known(field.ty))
                                    .collect(),
                            )
                        })
                        .collect();
                    (info.name.clone(), variants)
                }) else {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "`match` requires an enum value, found `{}`",
                            self.display_type(Type::Enum(symbol))
                        ),
                        scrutinee.span,
                    );
                    return None;
                };
                (name, Some(symbol), variants)
            }
            _ => {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    "`match` in a generic body requires a value of a private enum type",
                    scrutinee.span,
                );
                return None;
            }
        };
        let mut seen: HashMap<usize, SourceSpan> = HashMap::new();
        for arm in arms {
            let mut qualifier = self
                .resolution
                .symbol_at(arm.enum_name.span)
                .filter(|symbol| {
                    self.resolution
                        .symbols()
                        .get(*symbol)
                        .is_some_and(|info| info.kind == SymbolKind::Enum)
                });
            if qualifier.is_none()
                && let Some(expected) = template
                && ((self.is_option_fallback_name(&arm.enum_name)
                    && self.option_payload(expected).is_some())
                    || (self.is_result_fallback_name(&arm.enum_name)
                        && self.result_pair(expected).is_some())
                    || CompilerNominal::lookup(&arm.enum_name.name).is_some_and(|kind| {
                        self.is_fallback_name(&arm.enum_name, kind.name())
                            && self.nominal_symbols.get(&kind) == Some(&expected)
                    })
                    || (self.is_json_error_fallback_name(&arm.enum_name)
                        && self.is_json_error_symbol(expected))
                    || matches!(
                        self.os_fallback_enum_name(&arm.enum_name),
                        Some(os) if self.os_enum_of_symbol(expected) == Some(os)
                    ))
            {
                qualifier = Some(expected);
            }
            match (template, qualifier) {
                (Some(expected), Some(symbol)) if symbol == expected => {}
                (Some(_), Some(symbol)) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "match on `{name}` cannot use variant `{}` of enum `{}`",
                            arm.variant.name,
                            self.enum_display_name(symbol)
                        ),
                        arm.pattern_span,
                    );
                    continue;
                }
                (Some(_), None) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "`{}` is not an enum type; `match` arms must name a variant of the matched enum",
                            arm.enum_name.name
                        ),
                        arm.enum_name.span,
                    );
                    continue;
                }
                (None, Some(symbol)) => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!(
                            "match on `{name}` cannot use variant `{}` of enum `{}`",
                            arm.variant.name,
                            self.enum_display_name(symbol)
                        ),
                        arm.pattern_span,
                    );
                    continue;
                }
                (None, None) => {
                    let valid = if name == "Option" {
                        self.is_option_fallback_name(&arm.enum_name)
                    } else {
                        self.is_result_fallback_name(&arm.enum_name)
                    };
                    if !valid {
                        self.error(
                            DiagnosticCode::ENUM_ERROR,
                            format!(
                                "`{}` is not an enum type; `match` arms must name a variant of the matched enum",
                                arm.enum_name.name
                            ),
                            arm.enum_name.span,
                        );
                        continue;
                    }
                }
            }
            let Some(variant_index) = variants
                .iter()
                .position(|(variant, _)| *variant == arm.variant.name)
            else {
                self.error(
                    DiagnosticCode::ENUM_ERROR,
                    format!("enum `{name}` has no variant `{}`", arm.variant.name),
                    arm.variant.span,
                );
                continue;
            };
            if let Some(previous) = seen.get(&variant_index).copied() {
                let diagnostic = Diagnostic::error(
                    DiagnosticCode::ENUM_ERROR,
                    format!(
                        "duplicate variant `{}` in match on enum `{name}`",
                        arm.variant.name
                    ),
                )
                .with_span(arm.variant.span)
                .with_related(RelatedDiagnostic::new(
                    format!("previous `case` for variant `{}` here", arm.variant.name),
                    Some(previous),
                ));
                self.diagnostics.push(diagnostic);
            } else {
                seen.insert(variant_index, arm.variant.span);
            }
            let payload = &variants[variant_index].1;
            if arm.bindings.len() != payload.len() {
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!(
                        "variant `{}` of enum `{name}` expects {} binding(s), found {}",
                        arm.variant.name,
                        payload.len(),
                        arm.bindings.len()
                    ),
                    arm.pattern_span,
                );
            }
            for (index, binding) in arm.bindings.iter().enumerate() {
                let Some(payload) = payload.get(index) else {
                    break;
                };
                let slot = payload.slot(&mut body.layouts)?;
                let symbol = self.resolution.symbol_at(binding.span)?;
                body.slots.insert(symbol, slot);
                body.locals.push(symbol);
                if let Some(ty) = self.concrete_template_type(body, slot, binding.span) {
                    self.local_types.insert(symbol, ty);
                    self.info.record_symbol(symbol, ty);
                }
            }
            self.check_template_block(&arm.body, f, body)?;
        }
        for (index, (variant, _)) in variants.iter().enumerate() {
            if !seen.contains_key(&index) {
                self.error(
                    DiagnosticCode::ENUM_ERROR,
                    format!("non-exhaustive match on enum `{name}`: missing variant `{variant}`"),
                    statement_span,
                );
            }
        }
        Some(())
    }

    fn describe_template_slot(
        &self,
        f: &Function,
        body: &TemplateBody,
        slot: GenericSlot,
    ) -> String {
        match slot {
            GenericSlot::Parameter(i) => f
                .type_params
                .get(i)
                .map(|param| param.name.clone())
                .unwrap_or_else(|| "<type>".to_owned()),
            GenericSlot::Layout(i) => body
                .layouts
                .get(i)
                .map(|pattern| self.describe_pattern(pattern, &f.type_params))
                .unwrap_or_else(|| "<type>".to_owned()),
            GenericSlot::Fixed(p) => self.display_type(Type::Primitive(p)),
        }
    }

    fn template_pattern_from_slot(&self, body: &TemplateBody, slot: GenericSlot) -> Pattern {
        match slot {
            GenericSlot::Parameter(i) => Pattern::Parameter(i),
            GenericSlot::Fixed(p) => Pattern::Known(Type::Primitive(p)),
            GenericSlot::Layout(i) => body
                .layouts
                .get(i)
                .cloned()
                .unwrap_or(Pattern::Known(Type::Error)),
        }
    }

    /// Resolve a pattern that contains no type parameter to its checked type.
    fn concrete_pattern_type(&mut self, pattern: &Pattern, span: SourceSpan) -> Option<Type> {
        if !pattern.is_concrete() {
            return None;
        }
        let empty = Bindings {
            names: &[],
            values: Vec::new(),
        };
        let ty = self.substitute(pattern, &empty, span)?;
        (!ty.is_error()).then_some(ty)
    }

    /// Resolve a concrete template slot; parameter-dependent slots remain symbolic.
    fn concrete_template_type(
        &mut self,
        body: &TemplateBody,
        slot: GenericSlot,
        span: SourceSpan,
    ) -> Option<Type> {
        let pattern = self.template_pattern_from_slot(body, slot);
        self.concrete_pattern_type(&pattern, span)
    }

    fn template_slot_has_parameter(&self, body: &TemplateBody, slot: GenericSlot) -> bool {
        let pattern = self.template_pattern_from_slot(body, slot);
        let mut found = false;
        pattern.visit_parameters(&mut |_| found = true);
        found
    }

    fn check_borrowed_loop_move(&mut self, expr: &Expr, span: SourceSpan) -> bool {
        let ExprKind::Name(ident) = &expr.kind else {
            return false;
        };
        let Some(symbol) = self.resolution.symbol_at(ident.span) else {
            return false;
        };
        let Some(binding) = self.loop_bindings.get(&symbol) else {
            return false;
        };
        if matches!(binding.access, LoopBindingAccess::Owned) || binding.copy {
            return false;
        }
        self.error(
            DiagnosticCode::USE_AFTER_MOVE,
            format!(
                "cannot move borrowed loop element `{}`; clone it to produce an owned value",
                ident.name
            ),
            span,
        );
        true
    }

    fn template_iterator_lookup(
        &mut self,
        f: &Function,
        pattern: &Pattern,
        span: SourceSpan,
    ) -> Result<Option<(Pattern, SymbolId)>, ()> {
        let Some(trait_symbol) = self.ensure_protocol_trait("Iterator", span) else {
            return Ok(None);
        };
        let mut items: Vec<Pattern> = Vec::new();
        match pattern {
            Pattern::Parameter(index) => {
                let context = BoundContext {
                    type_params: &f.type_params,
                    type_param_bounds: &f.type_param_bounds,
                };
                for key in self.caller_bound_keys(context, *index, pattern) {
                    if key.kind == BoundKind::Trait(trait_symbol)
                        && key.args.len() == 1
                        && !items.contains(&key.args[0])
                    {
                        items.push(key.args[0].clone());
                    }
                }
            }
            Pattern::Known(_) | Pattern::Nominal(..) => {
                if !pattern.is_concrete() {
                    return Ok(None);
                }
                let empty = Bindings {
                    names: &[],
                    values: Vec::new(),
                };
                let Some(target) = self.substitute(pattern, &empty, span) else {
                    return Ok(None);
                };
                if target.is_error() {
                    return Ok(None);
                }
                for record in &self.trait_implementations {
                    if record.trait_symbol == trait_symbol
                        && record.target == target
                        && record.trait_args.len() == 1
                    {
                        let item = Pattern::Known(record.trait_args[0]);
                        if !items.contains(&item) {
                            items.push(item);
                        }
                    }
                }
            }
            _ => {}
        }
        match items.len() {
            0 => Ok(None),
            1 => Ok(Some((items.remove(0), trait_symbol))),
            _ => {
                let display = self.describe_pattern(pattern, &f.type_params);
                self.error(
                    DiagnosticCode::AMBIGUOUS_METHOD,
                    format!(
                        "`for x in move ...` is ambiguous: `{display}` implements `Iterator` for multiple item types"
                    ),
                    span,
                );
                Err(())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_template_for(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        name: &Ident,
        binding_mutable: bool,
        move_source: bool,
        source: &yom_ast::ForSource,
        invariants: &[InvariantClause],
        loop_body: &Block,
        statement_span: SourceSpan,
    ) -> Option<()> {
        let mut borrow_root: Option<SymbolId> = None;
        let mut exclusive_root = false;
        let mut conflict = false;
        let mut iterator_call: Option<(Pattern, Pattern, SymbolId)> = None;
        let (item, kind) = match source {
            yom_ast::ForSource::Range { start, end } => {
                let fixed_bounds =
                    self.fixed_expression(start, None) && self.fixed_expression(end, None);
                let (start_slot, end_slot) = if fixed_bounds {
                    let start_literal = super::is_untyped_numeric_literal(start);
                    let end_literal = super::is_untyped_numeric_literal(end);
                    let (start_ty, end_ty) = if start_literal && !end_literal {
                        let end_ty = self.infer_expr(end, None);
                        let target = if end_ty.is_integer() {
                            Some(end_ty)
                        } else {
                            None
                        };
                        (self.infer_expr(start, target), end_ty)
                    } else {
                        let start_ty = self.infer_expr(start, None);
                        let target = if start_ty.is_integer() {
                            Some(start_ty)
                        } else {
                            None
                        };
                        (start_ty, self.infer_expr(end, target))
                    };
                    let mut slots = [GenericSlot::Fixed(Primitive::Int); 2];
                    for (index, ty) in [start_ty, end_ty].into_iter().enumerate() {
                        let pattern = Pattern::Known(ty);
                        slots[index] = match GenericSlot::from_pattern(&pattern) {
                            Some(slot) => slot,
                            None => {
                                let existing =
                                    body.layouts.iter().position(|entry| entry == &pattern);
                                let layout = match existing {
                                    Some(index) => index,
                                    None => {
                                        body.layouts.push(pattern);
                                        body.layouts.len() - 1
                                    }
                                };
                                GenericSlot::Layout(layout)
                            }
                        };
                    }
                    (slots[0], slots[1])
                } else {
                    let start_slot = self.template_operand(f, body, start, None)?;
                    let end_slot = self.template_operand(f, body, end, None)?;
                    (start_slot, end_slot)
                };
                let start_int = match start_slot {
                    GenericSlot::Fixed(primitive) if primitive.is_integer() => Some(primitive),
                    _ => None,
                };
                let end_int = match end_slot {
                    GenericSlot::Fixed(primitive) if primitive.is_integer() => Some(primitive),
                    _ => None,
                };
                if move_source || binding_mutable {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        "range iteration yields immutable Copy values; remove `mut` or `move` from the `for` header",
                        statement_span,
                    );
                }
                if start_int.is_none() {
                    let display = self.describe_template_slot(f, body, start_slot);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("range start must be an integer, found `{display}`"),
                        start.span,
                    );
                }
                if end_int.is_none() {
                    let display = self.describe_template_slot(f, body, end_slot);
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        format!("range end must be an integer, found `{display}`"),
                        end.span,
                    );
                }
                if let (Some(left), Some(right)) = (start_int, end_int)
                    && left != right
                {
                    let left_display = self.display_type(Type::Primitive(left));
                    let right_display = self.display_type(Type::Primitive(right));
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!(
                            "range bounds must have the same integer type, found `{left_display}` and `{right_display}`"
                        ),
                        statement_span,
                    );
                }
                (
                    Pattern::Known(Type::Primitive(
                        start_int.or(end_int).unwrap_or(Primitive::Int),
                    )),
                    ForSourceKind::Range,
                )
            }
            yom_ast::ForSource::Value(expr) => {
                let slot = self.template_operand(f, body, expr, None)?;
                let source_pattern = self.template_pattern_from_slot(body, slot);
                let (item, kind, hash_key, place_required) = match &source_pattern {
                    Pattern::Array(inner, _) => {
                        ((**inner).clone(), ForSourceKind::Array, false, true)
                    }
                    Pattern::Collection(CollectionKind::List, args) => (
                        args.first().cloned().unwrap_or(Pattern::Known(Type::Error)),
                        ForSourceKind::List,
                        false,
                        true,
                    ),
                    Pattern::Collection(CollectionKind::Set, args) => (
                        args.first().cloned().unwrap_or(Pattern::Known(Type::Error)),
                        ForSourceKind::Set,
                        true,
                        true,
                    ),
                    Pattern::Collection(CollectionKind::Map, args) => (
                        args.first().cloned().unwrap_or(Pattern::Known(Type::Error)),
                        ForSourceKind::MapKeys,
                        true,
                        true,
                    ),
                    _ => match self.template_iterator_lookup(f, &source_pattern, statement_span) {
                        Err(()) => return None,
                        Ok(Some((item, trait_symbol))) => {
                            if !move_source {
                                self.error(
                                        DiagnosticCode::INVALID_OPERATION,
                                        "custom `Iterator` iteration requires `move`, for example `for x in move it:`",
                                        statement_span,
                                    );
                                return None;
                            }
                            iterator_call =
                                Some((source_pattern.clone(), item.clone(), trait_symbol));
                            (item, ForSourceKind::Iterator, false, false)
                        }
                        Ok(None) => {
                            if let Pattern::Parameter(index) = &source_pattern {
                                let name = f
                                    .type_params
                                    .get(*index)
                                    .map(|param| param.name.clone())
                                    .unwrap_or_else(|| "T".to_owned());
                                self.error(
                                        DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                                        format!(
                                            "type parameter `{name}` does not satisfy `Iterator` bound required by `for`; add `{name}: Iterator[E]` to the signature or iterate a collection"
                                        ),
                                        statement_span,
                                    );
                            } else {
                                let display =
                                    self.describe_pattern(&source_pattern, &f.type_params);
                                self.error(
                                        DiagnosticCode::INVALID_OPERATION,
                                        format!(
                                            "cannot iterate over `{display}`; use a fixed array, `List`, `Map`, `Set`, integer range, or an owned `Iterator`"
                                        ),
                                        expr.span,
                                    );
                            }
                            return None;
                        }
                    },
                };
                if let Some((source_pattern, item, trait_symbol)) = iterator_call.take() {
                    body.method_calls.push(TemplateMethodCall {
                        span: statement_span,
                        trait_symbol,
                        trait_args: vec![item],
                        self_pattern: source_pattern,
                        method: "next".to_owned(),
                    });
                }
                if hash_key && binding_mutable && !move_source {
                    self.error(
                        DiagnosticCode::INVALID_OPERATION,
                        "cannot mutably iterate Map keys or Set elements; hash keys are immutable while iterated",
                        name.span,
                    );
                }
                if move_source {
                    self.check_for_move_source(expr, statement_span);
                } else if place_required {
                    match self.loop_place_root(expr) {
                        None => self.error(
                            DiagnosticCode::INVALID_OPERATION,
                            "borrowed `for` iteration requires a stable binding or projection as its source; bind the value to a variable first or use `move`",
                            expr.span,
                        ),
                        Some(root) => {
                            if binding_mutable && !self.is_mutable_lvalue(expr) {
                                self.error(
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    "cannot mutably iterate an immutable or read-only source; use a mutable binding",
                                    statement_span,
                                );
                            } else {
                                borrow_root = Some(root);
                                exclusive_root = binding_mutable && !hash_key;
                                conflict = self.loop_root_conflict(
                                    root,
                                    exclusive_root,
                                    statement_span,
                                );
                            }
                        }
                    }
                }
                (item, kind)
            }
        };
        body.for_sources.push(TemplateForSourceInfo {
            span: statement_span,
            kind,
            item: item.clone(),
        });
        let binding_symbol = self.resolution.symbol_at(name.span)?;
        let item_slot = match item.slot(&mut body.layouts) {
            Some(slot) => slot,
            None => match &item {
                Pattern::Known(ty) if !ty.is_error() && !ty.is_void() => {
                    let existing = body.layouts.iter().position(|pattern| pattern == &item);
                    let index = match existing {
                        Some(index) => index,
                        None => {
                            body.layouts.push(item.clone());
                            body.layouts.len() - 1
                        }
                    };
                    GenericSlot::Layout(index)
                }
                _ => return None,
            },
        };
        body.slots.insert(binding_symbol, item_slot);
        body.locals.push(binding_symbol);
        if let Some(ty) = self.concrete_template_type(body, item_slot, name.span) {
            self.local_types.insert(binding_symbol, ty);
            self.info.record_symbol(binding_symbol, ty);
        }
        let access = if move_source || kind == ForSourceKind::Range {
            LoopBindingAccess::Owned
        } else if binding_mutable {
            LoopBindingAccess::Mut
        } else {
            LoopBindingAccess::Read
        };
        let copy = matches!(&item, Pattern::Known(ty) if ty.is_error())
            || self.template_pattern_is_copy(f, &item, statement_span);
        self.loop_bindings
            .insert(binding_symbol, LoopBindingInfo { access, copy });
        let mut pushed_borrow = false;
        if let Some(root) = borrow_root
            && !conflict
        {
            self.active_loop_borrows.push(ActiveLoopBorrow {
                root,
                exclusive: exclusive_root,
                binding: name.name.clone(),
                span: name.span,
            });
            pushed_borrow = true;
        }
        let fixed_invariants = invariants
            .iter()
            .all(|invariant| self.fixed_expression(&invariant.expr, None));
        let checked = if fixed_invariants {
            self.check_loop_invariants(invariants);
            self.loop_depth += 1;
            let checked = self.check_template_block(loop_body, f, body);
            self.loop_depth -= 1;
            checked
        } else {
            None
        };
        self.loop_bindings.remove(&binding_symbol);
        if pushed_borrow {
            self.active_loop_borrows.pop();
        }
        checked
    }

    fn template_condition(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        condition: &Expr,
    ) -> Option<()> {
        if self.fixed_expression(condition, None) {
            self.infer_expr(condition, Some(Type::bool()));
        } else {
            self.template_operand(
                f,
                body,
                condition,
                Some(GenericSlot::Fixed(Primitive::Bool)),
            )?;
        }
        Some(())
    }

    // Compare symbolic slots before any calls are considered: a bad template
    // cannot become valid just because a caller uses equal concrete types.
    fn check_template(
        &mut self,
        f: &Function,
        inputs: &[Pattern],
        output: &Pattern,
    ) -> Option<TemplateBody> {
        if f.name.name == "main" {
            return None;
        }
        let mut layouts = Vec::new();
        let indices = inputs
            .iter()
            .map(|pattern| pattern.slot(&mut layouts))
            .collect::<Option<Vec<_>>>()?;
        let result = GenericSlot::from_result(output).or_else(|| output.slot(&mut layouts))?;
        self.begin_template(f, &indices, result);
        let mut body = TemplateBody {
            layouts,
            projections: HashMap::new(),
            literals: HashMap::new(),
            locals: Vec::new(),
            slots: f
                .params
                .iter()
                .zip(&indices)
                .filter_map(|(p, &slot)| Some((self.resolution.symbol_at(p.name.span)?, slot)))
                .collect(),
            calls: Vec::new(),
            method_calls: Vec::new(),
            collection_calls: Vec::new(),
            for_sources: Vec::new(),
            result,
            inputs: indices,
        };
        for (param, &slot) in f.params.iter().zip(&body.inputs) {
            if let Some(id) = self.resolution.symbol_at(param.name.span)
                && let Some(ty) = self.concrete_template_type(&body, slot, param.span)
            {
                self.local_types.insert(id, ty);
                self.info.record_symbol(id, ty);
            }
        }
        if let Some(ty) = self.concrete_template_type(&body, result, f.span) {
            self.current_return = ty;
        }
        self.check_template_block(&f.body, f, &mut body)?;
        for (&id, slot) in &body.slots {
            if !matches!(slot, GenericSlot::Fixed(_)) {
                self.symbolic_roots.insert(id);
            }
        }
        self.check_borrow_overlaps_block(&f.body);
        // Inference visits stronger evidence first; expansion follows source order.
        body.calls.sort_by_key(|call| call.span.start());
        if result != GenericSlot::Fixed(Primitive::Void) && !block_always_returns(&f.body) {
            self.error(
                DiagnosticCode::MISSING_RETURN,
                "not all paths return a value",
                f.name.span,
            );
        }
        Some(body)
    }

    fn template_variant<'a>(&self, value: &'a Expr) -> Option<(SymbolId, &'a Ident, &'a [Expr])> {
        let (callee, args) = match &value.kind {
            ExprKind::Call {
                callee,
                args,
                type_args: None,
            } => (callee.as_ref(), args.as_slice()),
            ExprKind::Member { .. } => (value, &[][..]),
            _ => return None,
        };
        let ExprKind::Member { object, field } = &callee.kind else {
            return None;
        };
        Some((self.enum_construction_symbol(object)?, field, args))
    }

    fn template_compiler_variant<'a>(
        &self,
        value: &'a Expr,
    ) -> Option<CompilerConstructorCall<'a>> {
        let (callee, args) = match &value.kind {
            ExprKind::Call {
                callee,
                args,
                type_args: None,
            } => (callee.as_ref(), args.as_slice()),
            ExprKind::Member { .. } => (value, &[][..]),
            _ => return None,
        };
        let ExprKind::Member { object, field } = &callee.kind else {
            return None;
        };
        let family = if self.option_fallback_ident(object).is_some() {
            CompilerConstructor::Option
        } else if self.result_fallback_ident(object).is_some() {
            CompilerConstructor::Result
        } else {
            CompilerConstructor::Nominal(self.nominal_fallback(object)?)
        };
        Some(CompilerConstructorCall {
            family,
            field,
            args,
        })
    }

    fn template_compiler_constructor(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        value: &Expr,
        call: CompilerConstructorCall<'_>,
        expected: Option<GenericSlot>,
    ) -> Option<GenericSlot> {
        let CompilerConstructorCall {
            family,
            field,
            args,
        } = call;
        let expected_pattern = match expected {
            Some(GenericSlot::Layout(i)) => body.layouts.get(i).cloned(),
            _ => None,
        };
        let finish = |pattern: Pattern, body: &mut TemplateBody| {
            let slot = pattern.slot(&mut body.layouts)?;
            body.literals.insert(value.span, slot);
            Some(slot)
        };
        match family {
            CompilerConstructor::Option => match field.name.as_str() {
                "None" => {
                    if !args.is_empty() {
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            "`Option.None` expects no payload values",
                            value.span,
                        );
                        return None;
                    }
                    let Some(Pattern::Option(_)) = expected_pattern else {
                        self.error(
                            DiagnosticCode::INVALID_GENERIC,
                            "annotate the binding with type arguments for `Option`",
                            value.span,
                        );
                        return None;
                    };
                    let slot = expected?;
                    body.literals.insert(value.span, slot);
                    Some(slot)
                }
                "Some" => {
                    if args.len() != 1 {
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            "`Option.Some` expects 1 payload value",
                            value.span,
                        );
                        return None;
                    }
                    let payload_expr = &args[0];
                    if argument_mode(payload_expr) != ParamMode::Read {
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            "enum payload arguments are plain values; remove `mut` or `move`",
                            payload_expr.span,
                        );
                        return None;
                    }
                    let inner_expected = match expected_pattern {
                        Some(Pattern::Option(inner)) => Some(inner.slot(&mut body.layouts)?),
                        _ => None,
                    };
                    let payload = self.template_operand(f, body, payload_expr, inner_expected)?;
                    let payload_pattern =
                        Pattern::from_forward(ForwardType::Direct(payload), &body.layouts)?;
                    finish(Pattern::Option(Box::new(payload_pattern)), body)
                }
                _ => {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!("enum `Option` has no variant `{}`", field.name),
                        field.span,
                    );
                    None
                }
            },
            CompilerConstructor::Result => {
                let Some(Pattern::Result(ok_pattern, err_pattern)) = expected_pattern else {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        "use an expected `Result[T, E]` type for a generic `Result` construction",
                        value.span,
                    );
                    return None;
                };
                match field.name.as_str() {
                    "Ok" => {
                        let unit = matches!(
                            *ok_pattern,
                            Pattern::Known(Type::Primitive(Primitive::Void))
                        );
                        if unit {
                            if !args.is_empty() {
                                self.error(
                                    DiagnosticCode::INVALID_CALL,
                                    "`Result.Ok` expects no payload values for `void` success",
                                    value.span,
                                );
                                return None;
                            }
                            finish(Pattern::Result(ok_pattern, err_pattern), body)
                        } else {
                            if args.len() != 1 {
                                self.error(
                                    DiagnosticCode::INVALID_CALL,
                                    "`Result.Ok` expects 1 payload value",
                                    value.span,
                                );
                                return None;
                            }
                            let payload_expr = &args[0];
                            if argument_mode(payload_expr) != ParamMode::Read {
                                self.error(
                                    DiagnosticCode::INVALID_CALL,
                                    "enum payload arguments are plain values; remove `mut` or `move`",
                                    payload_expr.span,
                                );
                                return None;
                            }
                            let inner_expected = ok_pattern.slot(&mut body.layouts)?;
                            let payload =
                                self.template_operand(f, body, payload_expr, Some(inner_expected))?;
                            let payload_pattern =
                                Pattern::from_forward(ForwardType::Direct(payload), &body.layouts)?;
                            finish(
                                Pattern::Result(Box::new(payload_pattern), err_pattern),
                                body,
                            )
                        }
                    }
                    "Err" => {
                        if args.len() != 1 {
                            self.error(
                                DiagnosticCode::INVALID_CALL,
                                "`Result.Err` expects 1 payload value",
                                value.span,
                            );
                            return None;
                        }
                        let payload_expr = &args[0];
                        if argument_mode(payload_expr) != ParamMode::Read {
                            self.error(
                                DiagnosticCode::INVALID_CALL,
                                "enum payload arguments are plain values; remove `mut` or `move`",
                                payload_expr.span,
                            );
                            return None;
                        }
                        let inner_expected = err_pattern.slot(&mut body.layouts)?;
                        let payload =
                            self.template_operand(f, body, payload_expr, Some(inner_expected))?;
                        let payload_pattern =
                            Pattern::from_forward(ForwardType::Direct(payload), &body.layouts)?;
                        finish(Pattern::Result(ok_pattern, Box::new(payload_pattern)), body)
                    }
                    _ => {
                        self.error(
                            DiagnosticCode::ENUM_ERROR,
                            format!("enum `Result` has no variant `{}`", field.name),
                            field.span,
                        );
                        None
                    }
                }
            }
            CompilerConstructor::Nominal(kind) => {
                let Type::Enum(symbol) = self.intern_compiler_nominal(kind, value.span) else {
                    return None;
                };
                let Some(variant) = self
                    .info
                    .enum_by_symbol(symbol)
                    .and_then(|info| info.variants.iter().find(|v| v.name == field.name).cloned())
                else {
                    self.error(
                        DiagnosticCode::ENUM_ERROR,
                        format!("enum `{}` has no variant `{}`", kind.name(), field.name),
                        field.span,
                    );
                    return None;
                };
                if args.len() != variant.payload.len() {
                    self.error(
                        DiagnosticCode::INVALID_CALL,
                        format!(
                            "`{}.{}` expects {} payload value(s), found {}",
                            kind.name(),
                            field.name,
                            variant.payload.len(),
                            args.len()
                        ),
                        value.span,
                    );
                    return None;
                }
                for (arg, payload_field) in args.iter().zip(&variant.payload) {
                    let payload_expr = unwrap_argument(arg);
                    if argument_mode(arg) != ParamMode::Read {
                        self.error(
                            DiagnosticCode::INVALID_CALL,
                            "enum payload arguments are plain values; remove `mut` or `move`",
                            arg.span,
                        );
                        return None;
                    }
                    let expected = Pattern::Known(payload_field.ty).slot(&mut body.layouts)?;
                    self.template_operand(f, body, payload_expr, Some(expected))?;
                }
                finish(Pattern::Known(Type::Enum(symbol)), body)
            }
        }
    }

    fn find_bound_methods(
        &mut self,
        f: &Function,
        param_index: usize,
        method_name: &str,
    ) -> Vec<BoundMethod> {
        let caller = BoundContext {
            type_params: &f.type_params,
            type_param_bounds: &f.type_param_bounds,
        };
        let mut candidates = Vec::new();
        for key in self.caller_bound_keys(caller, param_index, &Pattern::Parameter(param_index)) {
            let BoundKind::Trait(symbol) = key.kind;
            let declaration = self.trait_declarations[&symbol].clone();
            if let Some(method) = declaration
                .methods
                .iter()
                .find(|method| method.name.name == method_name)
            {
                candidates.push(BoundMethod {
                    trait_symbol: symbol,
                    declaration_name: declaration.name.name.clone(),
                    declaration_params: declaration.type_params.clone(),
                    trait_args: key.args,
                    method: method.clone(),
                });
            }
        }
        candidates
    }

    fn template_pattern_is_copy(
        &mut self,
        f: &Function,
        pattern: &Pattern,
        span: SourceSpan,
    ) -> bool {
        match pattern {
            Pattern::Known(ty) => self.info.is_copy_type(*ty),
            Pattern::Parameter(_) => {
                let context = BoundContext {
                    type_params: &f.type_params,
                    type_param_bounds: &f.type_param_bounds,
                };
                matches!(
                    self.pattern_protocol_bound_proof(context, pattern, Protocol::Copy, span),
                    Proof::Proven
                )
            }
            Pattern::Option(inner) | Pattern::Array(inner, _) => {
                self.template_pattern_is_copy(f, inner, span)
            }
            Pattern::Result(ok, err) => {
                (matches!(**ok, Pattern::Known(ty) if ty.is_void())
                    || self.template_pattern_is_copy(f, ok, span))
                    && self.template_pattern_is_copy(f, err, span)
            }
            Pattern::Nominal(template, args) => {
                if let Some(decl) = self.struct_templates.get(template).copied() {
                    let fields = decl.fields.clone();
                    let params = decl.type_params.clone();
                    for field in &fields {
                        let Some(slot) = field_slot(&field.ty, &params) else {
                            return false;
                        };
                        let Some(field_pattern) = resolved_field_pattern(slot, args) else {
                            return false;
                        };
                        if !self.template_pattern_is_copy(f, &field_pattern, span) {
                            return false;
                        }
                    }
                    return true;
                }
                let Some((variants, params)) = self
                    .enum_templates
                    .get(template)
                    .map(|(decl, _)| (decl.variants.clone(), decl.type_params.clone()))
                else {
                    return false;
                };
                for variant in &variants {
                    for payload in &variant.payload {
                        let Some(slot) = field_slot(payload, &params) else {
                            return false;
                        };
                        let Some(field_pattern) = resolved_field_pattern(slot, args) else {
                            return false;
                        };
                        if !self.template_pattern_is_copy(f, &field_pattern, span) {
                            return false;
                        }
                    }
                }
                true
            }
            Pattern::Collection(..) => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_template_collection_constructor(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        value: &Expr,
        kind: CollectionKind,
        type_args: Option<&[TypeExpr]>,
        args: &[Expr],
        expected: Option<GenericSlot>,
    ) -> Option<GenericSlot> {
        let expected_pattern = match expected {
            Some(GenericSlot::Layout(index)) => body.layouts.get(index).cloned(),
            Some(GenericSlot::Fixed(primitive)) => Some(Pattern::Known(Type::Primitive(primitive))),
            Some(GenericSlot::Parameter(index)) => Some(Pattern::Parameter(index)),
            None => None,
        };
        let mut types = None;
        if let Some(explicit) = type_args {
            if explicit.len() != kind.arity() {
                for arg in explicit {
                    let _ = self.pattern(arg, &f.type_params, false);
                }
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` expects {} type argument(s), found {}",
                        kind.name(),
                        kind.arity(),
                        explicit.len()
                    ),
                    value.span,
                );
            } else {
                let patterns = explicit
                    .iter()
                    .map(|arg| self.pattern(arg, &f.type_params, false))
                    .collect::<Vec<_>>();
                let mut invalid_type = false;
                for (index, (arg, pattern)) in explicit.iter().zip(&patterns).enumerate() {
                    if matches!(pattern, Pattern::Known(ty) if ty.is_error()) {
                        invalid_type = true;
                    } else {
                        let _ = self
                            .reject_template_collection_resource(pattern, arg.span, kind, index);
                    }
                }
                if !invalid_type {
                    types = Some(patterns);
                }
            }
        }
        if types.is_none()
            && let Some(Pattern::Collection(expected_kind, expected_types)) = &expected_pattern
            && *expected_kind == kind
        {
            types = Some(expected_types.clone());
        }
        if !args.is_empty() {
            for arg in args {
                let _ = self.template_operand(f, body, arg, None);
            }
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{}` constructor takes no arguments, found {}",
                    kind.name(),
                    args.len()
                ),
                value.span,
            );
            return None;
        }
        let Some(types) = types else {
            if expected_pattern
                .as_ref()
                .and_then(|pattern| match pattern {
                    Pattern::Collection(kind, _) => Some(*kind),
                    _ => None,
                })
                .is_none()
            {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}()` needs type arguments or an expected collection type; write `{}[{kinds}]()` or annotate the binding",
                        kind.name(),
                        kind.name(),
                        kinds = match kind {
                            CollectionKind::List | CollectionKind::Set => "T",
                            CollectionKind::Map => "K, V",
                        }
                    ),
                    value.span,
                );
            }
            return None;
        };
        let collection = Pattern::Collection(kind, types);
        if kind.requires_hashable_key()
            && let Pattern::Collection(_, arguments) = &collection
            && let Some(key) = arguments.first()
        {
            let context = BoundContext {
                type_params: &f.type_params,
                type_param_bounds: &f.type_param_bounds,
            };
            let role = match kind {
                CollectionKind::Map => "a Map key",
                CollectionKind::Set => "a Set element",
                CollectionKind::List => "a collection element",
            };
            self.check_pattern_protocol_bound(context, key, Protocol::Hashable, role, value.span);
        }
        if let Some(wanted) = expected_pattern
            && wanted != collection
        {
            let expected = self.describe_pattern(&wanted, &f.type_params);
            let actual = self.describe_pattern(&collection, &f.type_params);
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!("expected `{expected}`, found `{actual}`"),
                value.span,
            );
            return None;
        }
        let slot = collection.slot(&mut body.layouts)?;
        body.collection_calls.push(TemplateCollectionCall {
            span: value.span,
            op: CollectionOp::New,
            collection,
        });
        Some(slot)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_template_collection_method_call(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        value: &Expr,
        object: &Expr,
        field: &Ident,
        args: &[Expr],
        info_pattern: Pattern,
    ) -> Option<GenericSlot> {
        let Pattern::Collection(kind, types) = &info_pattern else {
            return None;
        };
        let kind = *kind;
        let element = types.first().cloned();
        let value_pattern = types.get(1).cloned();
        let (op, mutates, params, result) = match (kind, field.name.as_str()) {
            (CollectionKind::List, "len") => (
                CollectionOp::Len,
                false,
                Vec::new(),
                Pattern::Known(Type::int()),
            ),
            (CollectionKind::List, "is_empty") => (
                CollectionOp::IsEmpty,
                false,
                Vec::new(),
                Pattern::Known(Type::bool()),
            ),
            (CollectionKind::List, "clear") => (
                CollectionOp::Clear,
                true,
                Vec::new(),
                Pattern::Known(Type::void()),
            ),
            (CollectionKind::List, "push") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListPush,
                    true,
                    vec![TemplateCollectionParam::Storage(item, "value")],
                    Pattern::Known(Type::void()),
                )
            }
            (CollectionKind::List, "pop") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListPop,
                    true,
                    Vec::new(),
                    Pattern::Option(Box::new(item)),
                )
            }
            (CollectionKind::List, "remove_at") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListRemoveAt,
                    true,
                    vec![TemplateCollectionParam::Read(
                        Pattern::Known(Type::int()),
                        "index",
                    )],
                    Pattern::Option(Box::new(item)),
                )
            }
            (CollectionKind::List, "insert") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListInsert,
                    true,
                    vec![
                        TemplateCollectionParam::Read(Pattern::Known(Type::int()), "index"),
                        TemplateCollectionParam::Storage(item, "value"),
                    ],
                    Pattern::Known(Type::bool()),
                )
            }
            (CollectionKind::List, "get_copy") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListGetCopy,
                    false,
                    vec![TemplateCollectionParam::Read(
                        Pattern::Known(Type::int()),
                        "index",
                    )],
                    Pattern::Option(Box::new(item)),
                )
            }
            (CollectionKind::List, "set_copy") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListSetCopy,
                    true,
                    vec![
                        TemplateCollectionParam::Read(Pattern::Known(Type::int()), "index"),
                        TemplateCollectionParam::Read(item, "value"),
                    ],
                    Pattern::Known(Type::bool()),
                )
            }
            (CollectionKind::List, "contains") => {
                let item = element.clone()?;
                (
                    CollectionOp::ListContains,
                    false,
                    vec![TemplateCollectionParam::Read(item, "value")],
                    Pattern::Known(Type::bool()),
                )
            }
            (CollectionKind::Map, "len") => (
                CollectionOp::Len,
                false,
                Vec::new(),
                Pattern::Known(Type::int()),
            ),
            (CollectionKind::Map, "is_empty") => (
                CollectionOp::IsEmpty,
                false,
                Vec::new(),
                Pattern::Known(Type::bool()),
            ),
            (CollectionKind::Map, "clear") => (
                CollectionOp::Clear,
                true,
                Vec::new(),
                Pattern::Known(Type::void()),
            ),
            (CollectionKind::Map, "insert") => {
                let key = element.clone()?;
                let stored = value_pattern.clone()?;
                (
                    CollectionOp::MapInsert,
                    true,
                    vec![
                        TemplateCollectionParam::Storage(key, "key"),
                        TemplateCollectionParam::Storage(stored.clone(), "value"),
                    ],
                    Pattern::Option(Box::new(stored)),
                )
            }
            (CollectionKind::Map, "remove") => {
                let key = element.clone()?;
                let stored = value_pattern.clone()?;
                (
                    CollectionOp::MapRemove,
                    true,
                    vec![TemplateCollectionParam::Storage(key, "key")],
                    Pattern::Option(Box::new(stored)),
                )
            }
            (CollectionKind::Map, "contains_key") => {
                let key = element.clone()?;
                (
                    CollectionOp::MapContainsKey,
                    false,
                    vec![TemplateCollectionParam::Read(key, "key")],
                    Pattern::Known(Type::bool()),
                )
            }
            (CollectionKind::Map, "get_copy") => {
                let key = element.clone()?;
                let stored = value_pattern.clone()?;
                (
                    CollectionOp::MapGetCopy,
                    false,
                    vec![TemplateCollectionParam::Read(key, "key")],
                    Pattern::Option(Box::new(stored)),
                )
            }
            (CollectionKind::Set, "len") => (
                CollectionOp::Len,
                false,
                Vec::new(),
                Pattern::Known(Type::int()),
            ),
            (CollectionKind::Set, "is_empty") => (
                CollectionOp::IsEmpty,
                false,
                Vec::new(),
                Pattern::Known(Type::bool()),
            ),
            (CollectionKind::Set, "clear") => (
                CollectionOp::Clear,
                true,
                Vec::new(),
                Pattern::Known(Type::void()),
            ),
            (CollectionKind::Set, "insert") => {
                let item = element.clone()?;
                (
                    CollectionOp::SetInsert,
                    true,
                    vec![TemplateCollectionParam::Storage(item, "value")],
                    Pattern::Known(Type::bool()),
                )
            }
            (CollectionKind::Set, "remove") => {
                let item = element.clone()?;
                (
                    CollectionOp::SetRemove,
                    true,
                    vec![TemplateCollectionParam::Storage(item.clone(), "value")],
                    Pattern::Option(Box::new(item)),
                )
            }
            (CollectionKind::Set, "contains") => {
                let item = element.clone()?;
                (
                    CollectionOp::SetContains,
                    false,
                    vec![TemplateCollectionParam::Read(item, "value")],
                    Pattern::Known(Type::bool()),
                )
            }
            _ => {
                let display = self.describe_pattern(&info_pattern, &f.type_params);
                self.error(
                    DiagnosticCode::INVALID_CALL,
                    format!("`{display}` has no method `{}`", field.name),
                    field.span,
                );
                for arg in args {
                    let _ = self.template_operand(f, body, arg, None);
                }
                return None;
            }
        };
        let context = BoundContext {
            type_params: &f.type_params,
            type_param_bounds: &f.type_param_bounds,
        };
        let bound_role = format!("`{}.{}`", kind.name(), field.name);
        match op {
            CollectionOp::ListGetCopy | CollectionOp::ListSetCopy => {
                self.check_pattern_protocol_bound(
                    context,
                    &element.clone()?,
                    Protocol::Copy,
                    &bound_role,
                    value.span,
                );
            }
            CollectionOp::ListContains => {
                self.check_pattern_protocol_bound(
                    context,
                    &element.clone()?,
                    Protocol::Equatable,
                    &bound_role,
                    value.span,
                );
            }
            CollectionOp::MapInsert
            | CollectionOp::MapRemove
            | CollectionOp::MapContainsKey
            | CollectionOp::MapGetCopy => {
                self.check_pattern_protocol_bound(
                    context,
                    &element.clone()?,
                    Protocol::Hashable,
                    "a Map key",
                    value.span,
                );
                if op == CollectionOp::MapGetCopy {
                    self.check_pattern_protocol_bound(
                        context,
                        &value_pattern.clone()?,
                        Protocol::Copy,
                        &bound_role,
                        value.span,
                    );
                }
            }
            CollectionOp::SetInsert | CollectionOp::SetRemove | CollectionOp::SetContains => {
                self.check_pattern_protocol_bound(
                    context,
                    &element.clone()?,
                    Protocol::Hashable,
                    "a Set element",
                    value.span,
                );
            }
            _ => {}
        }
        if mutates {
            let _ = self.check_expr_root_access(object, true, value.span);
        }
        if mutates && !self.is_mutable_lvalue(object) {
            self.error(
                DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                format!(
                    "cannot call mutating method `{}` on an immutable receiver",
                    field.name
                ),
                value.span,
            );
        }
        if args.len() != params.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "method `{}` expects {} argument(s), found {}",
                    field.name,
                    params.len(),
                    args.len()
                ),
                value.span,
            );
            return None;
        }
        for (arg, param) in args.iter().zip(params) {
            let (pattern, name, mode) = match param {
                TemplateCollectionParam::Read(pattern, name) => (pattern, name, ParamMode::Read),
                TemplateCollectionParam::Storage(pattern, name) => {
                    let mode = if self.template_pattern_is_copy(f, &pattern, value.span) {
                        ParamMode::Read
                    } else {
                        ParamMode::Take
                    };
                    (pattern, name, mode)
                }
            };
            self.check_argument_mode(arg, mode, name, &field.name);
            let expected = pattern.slot(&mut body.layouts)?;
            self.template_operand(f, body, unwrap_argument(arg), Some(expected))?;
        }
        let result_slot = if matches!(
            &result,
            Pattern::Known(ty) if ty.is_void()
        ) {
            GenericSlot::Fixed(Primitive::Void)
        } else {
            result.slot(&mut body.layouts)?
        };
        body.collection_calls.push(TemplateCollectionCall {
            span: value.span,
            op,
            collection: info_pattern,
        });
        Some(result_slot)
    }

    fn check_template_method_call(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        site: TemplateMethodSite<'_>,
    ) -> Option<GenericSlot> {
        let TemplateMethodSite {
            value,
            object,
            field,
            args,
            required_protocol,
        } = site;
        let receiver_slot = self.template_operand(f, body, object, None)?;
        if let GenericSlot::Layout(index) = receiver_slot
            && let Some(pattern @ Pattern::Collection(_, _)) = body.layouts.get(index).cloned()
        {
            return self.check_template_collection_method_call(
                f, body, value, object, field, args, pattern,
            );
        }
        let GenericSlot::Parameter(param_index) = receiver_slot else {
            let found = match receiver_slot {
                GenericSlot::Parameter(i) => f.type_params[i].name.clone(),
                GenericSlot::Fixed(p) => self.display_type(Type::Primitive(p)),
                GenericSlot::Layout(i) => self.describe_pattern(
                    body.layouts.get(i).unwrap_or(&Pattern::Known(Type::Error)),
                    &f.type_params,
                ),
            };
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "method `{}` requires a type-parameter receiver in a generic body, found `{found}`",
                    field.name
                ),
                value.span,
            );
            return None;
        };
        let mut candidates = self.find_bound_methods(f, param_index, &field.name);
        if let Some(required) = required_protocol {
            candidates
                .retain(|candidate| self.protocol_trait(candidate.trait_symbol) == Some(required));
            if candidates.is_empty() {
                self.error(
                    DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                    format!(
                        "type parameter `{}` does not satisfy protocol bound `{}` required by `{}`; add a `{}` bound or implement `{}`",
                        f.type_params[param_index].name,
                        required.name(),
                        field.name,
                        required.name(),
                        required.name(),
                    ),
                    value.span,
                );
                return None;
            }
        }
        if candidates.is_empty() {
            self.error(
                DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                format!(
                    "type parameter `{}` has no method `{}`; add a trait bound that provides it",
                    f.type_params[param_index].name, field.name
                ),
                value.span,
            );
            return None;
        }
        if candidates.len() > 1 {
            let names = candidates
                .iter()
                .map(|candidate| candidate.declaration_name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            self.error(
                DiagnosticCode::AMBIGUOUS_METHOD,
                format!(
                    "ambiguous call to method `{}` on type parameter `{}`; candidates: {names}",
                    field.name, f.type_params[param_index].name
                ),
                value.span,
            );
            return None;
        }
        let candidate = candidates.into_iter().next().expect("one candidate");
        let method = candidate.method.clone();
        self.template_method_receivers.insert(
            (object.span, field.name.clone()),
            method
                .receiver
                .map(|receiver| receiver.mode)
                .unwrap_or(yom_ast::ReceiverMode::Value),
        );
        if method
            .receiver
            .is_some_and(|receiver| receiver.mode == yom_ast::ReceiverMode::Mut)
        {
            let _ = self.check_expr_root_access(object, true, value.span);
        }
        if method
            .receiver
            .is_some_and(|receiver| receiver.mode == yom_ast::ReceiverMode::Mut)
            && !self.is_mutable_lvalue(object)
        {
            self.error(
                DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                format!(
                    "cannot call mutating method `{}` on an immutable receiver",
                    field.name
                ),
                value.span,
            );
        }
        if args.len() != method.params.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "method `{}` expects {} argument(s), found {}",
                    field.name,
                    method.params.len(),
                    args.len()
                ),
                value.span,
            );
            return None;
        }
        let self_pattern = Pattern::Parameter(param_index);
        let mut param_patterns = Vec::with_capacity(method.params.len());
        for param in &method.params {
            param_patterns.push(self.trait_pattern(
                &param.ty,
                &candidate.declaration_params,
                &candidate.trait_args,
                &self_pattern,
                false,
            ));
        }
        for ((arg, param), pattern) in args.iter().zip(&method.params).zip(&param_patterns) {
            self.check_argument_mode(arg, param.mode, &param.name.name, &field.name);
            let expected_slot = pattern.slot(&mut body.layouts)?;
            self.template_operand(f, body, unwrap_argument(arg), Some(expected_slot))?;
        }
        let result_pattern = match &method.return_type {
            Some(ty) => self.trait_pattern(
                ty,
                &candidate.declaration_params,
                &candidate.trait_args,
                &self_pattern,
                true,
            ),
            None => Pattern::Known(Type::void()),
        };
        let result_slot = GenericSlot::from_result(&result_pattern)
            .or_else(|| result_pattern.slot(&mut body.layouts))?;
        if required_protocol == Some(Protocol::Display)
            && result_slot != GenericSlot::Fixed(Primitive::String)
        {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                "`Display.to_text` must return `string`",
                value.span,
            );
            return None;
        }
        body.method_calls.push(TemplateMethodCall {
            span: value.span,
            trait_symbol: candidate.trait_symbol,
            trait_args: candidate.trait_args,
            self_pattern,
            method: field.name.clone(),
        });
        Some(result_slot)
    }

    fn template_operand(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        value: &Expr,
        expected: Option<GenericSlot>,
    ) -> Option<GenericSlot> {
        if let ExprKind::Name(name) = &value.kind
            && let Some(symbol) = self.resolution.symbol_at(name.span)
            && matches!(
                self.resolution
                    .symbols()
                    .get(symbol)
                    .map(|entry| entry.kind),
                Some(SymbolKind::Local | SymbolKind::Parameter)
            )
        {
            self.check_loop_root_read(symbol, value.span);
        }
        let variant = self.template_variant(value);
        let compiler_variant = self.template_compiler_variant(value);
        let actual = if let ExprKind::Call {
            callee,
            args,
            type_args,
        } = &value.kind
            && let Some(family) = self.conversion_family(callee)
        {
            let arg = self.conversion_argument(family, args, value.span, type_args.is_some())?;
            let slot = self.template_operand(f, body, arg, None)?;
            let pattern = self.template_pattern_from_slot(body, slot);
            let Some(source) = self.concrete_pattern_type(&pattern, arg.span) else {
                if self.template_slot_has_parameter(body, slot) {
                    self.nonconcrete_conversion(family, arg.span);
                }
                return None;
            };
            let ty = self.select_conversion(family, source, arg.span, callee.span, value.span);
            self.info.record_expr(value.span, ty);
            match ty {
                Type::Primitive(p) => GenericSlot::Fixed(p),
                Type::Enum(symbol) => {
                    let (ok, err) = self.result_pair(symbol)?;
                    Pattern::Result(Box::new(Pattern::Known(ok)), Box::new(Pattern::Known(err)))
                        .slot(&mut body.layouts)?
                }
                _ => return None,
            }
        } else if self.fixed_expression(value, None) {
            let ty = self.infer_expr(value, expected.and_then(|s| s.resolve(&[])));
            Pattern::Known(ty).slot(&mut body.layouts)?
        } else if let Some(call) = compiler_variant {
            self.template_compiler_constructor(f, body, value, call, expected)?
        } else if matches!(value.kind, ExprKind::StructLit { .. }) || variant.is_some() {
            let (id, type_name, declaration_params, declaration_bounds, mut operands) =
                match &value.kind {
                    ExprKind::StructLit {
                        type_name, fields, ..
                    } => {
                        let id = *self.struct_symbols.get(&type_name.name)?;
                        let decl = *self.struct_templates.get(&id)?;
                        let operands = self.struct_operands(decl, fields, value.span)?;
                        (
                            id,
                            type_name,
                            decl.type_params.clone(),
                            decl.type_param_bounds.clone(),
                            operands,
                        )
                    }
                    _ => {
                        let (id, field, args) = variant?;
                        let &(decl, _) = self.enum_templates.get(&id)?;
                        let operands = self.variant_operands(decl, field, args, value.span)?;
                        (
                            id,
                            &decl.name,
                            decl.type_params.clone(),
                            decl.type_param_bounds.clone(),
                            operands,
                        )
                    }
                };
            let arity = declaration_params.len();
            let params = (0..arity).map(Pattern::Parameter).collect();
            let pattern = Pattern::Nominal(id, params);
            let mut slots = vec![None; arity];
            if let Some(expected) = expected {
                let actual = Pattern::from_forward(ForwardType::Direct(expected), &body.layouts)?;
                if !pattern.bind_forwarded(&actual, &mut slots, &mut body.layouts) {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!("unexpected constructor for `{}`", type_name.name),
                        value.span,
                    );
                    return None;
                }
            }
            operands.sort_by_cached_key(|(expr, _)| self.evidence_priority(expr));
            for (expr, field) in operands {
                let _ = self.check_borrowed_loop_move(expr, expr.span);
                let context = field
                    .forwarded(&slots, &mut body.layouts)
                    .and_then(|value| Pattern::to_slot(value, &mut body.layouts));
                let slot = self.template_operand(f, body, expr, context)?;
                if context.is_none() {
                    let actual = Pattern::from_forward(ForwardType::Direct(slot), &body.layouts)?;
                    if !field.bind_forwarded(&actual, &mut slots, &mut body.layouts) {
                        self.error(
                            DiagnosticCode::TYPE_MISMATCH,
                            format!("unexpected constructor for `{}`", type_name.name),
                            value.span,
                        );
                        return None;
                    }
                }
            }
            let actual_patterns = slots
                .iter()
                .map(|slot| {
                    slot.and_then(|slot| Pattern::from_forward(slot, &body.layouts))
                        .unwrap_or(Pattern::Known(Type::Error))
                })
                .collect::<Vec<_>>();
            self.check_bound_patterns(
                BoundContext {
                    type_params: &f.type_params,
                    type_param_bounds: &f.type_param_bounds,
                },
                &type_name.name,
                &declaration_params,
                &declaration_bounds,
                &actual_patterns,
                value.span,
            );
            let Some(ForwardType::Direct(slot)) = pattern.forwarded(&slots, &mut body.layouts)
            else {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "annotate the binding with type arguments for `{}`",
                        type_name.name
                    ),
                    value.span,
                );
                return None;
            };
            body.literals.insert(value.span, slot);
            slot
        } else if let ExprKind::Member { object, field } = &value.kind {
            let GenericSlot::Layout(i) = self.template_operand(f, body, object, None)? else {
                return None;
            };
            let Pattern::Nominal(template, args) = body.layouts[i].clone() else {
                return None;
            };
            let decl = self.struct_templates.get(&template)?;
            let Some(index) = decl.fields.iter().position(|f| f.name.name == field.name) else {
                self.error(
                    DiagnosticCode::STRUCT_ERROR,
                    format!("struct `{}` has no field `{}`", decl.name.name, field.name),
                    field.span,
                );
                return None;
            };
            let slot = match field_slot(&decl.fields[index].ty, &decl.type_params)? {
                GenericSlot::Parameter(j) => args.get(j)?.slot(&mut body.layouts)?,
                fixed => fixed,
            };
            body.projections.insert(value.span, (index, slot));
            if let Some(ty) = self.concrete_template_type(body, slot, value.span) {
                self.info.record_expr(value.span, ty);
            } else {
                self.symbolic_projections.insert(value.span);
            }
            slot
        } else if let ExprKind::Call {
            callee,
            args,
            type_args: None,
        } = &value.kind
            && let ExprKind::Member { object, field } = &callee.kind
        {
            self.check_template_method_call(
                f,
                body,
                TemplateMethodSite {
                    value,
                    object,
                    field,
                    args,
                    required_protocol: None,
                },
            )?
        } else if let ExprKind::Call {
            callee,
            args,
            type_args: None,
        } = &value.kind
            && let ExprKind::Name(name) = &callee.kind
            && name.name == "to_string"
            && self.is_builtin_callee(callee)
            && args.len() == 1
            && self.template_parameter_slot(body, &args[0]).is_some()
        {
            let method = Ident::new("to_text", value.span);
            self.check_template_method_call(
                f,
                body,
                TemplateMethodSite {
                    value,
                    object: &args[0],
                    field: &method,
                    args: &[],
                    required_protocol: Some(Protocol::Display),
                },
            )?
        } else if let ExprKind::Call {
            callee,
            args,
            type_args,
        } = &value.kind
            && let ExprKind::Name(name) = &callee.kind
            && self.resolution.symbol_at(name.span).is_none()
            && let Some(kind) = CollectionKind::from_name(&name.name)
        {
            self.check_template_collection_constructor(
                f,
                body,
                value,
                kind,
                type_args.as_deref(),
                args,
                expected,
            )?
        } else if matches!(value.kind, ExprKind::Call { .. }) {
            self.check_forwarding(f, body, value, expected)?
        } else {
            self.binding_slot(body, value)?
        };
        if actual == GenericSlot::Fixed(Primitive::Void) {
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                "call this void function as a statement instead of using its result",
                value.span,
            );
            return None;
        }
        if let Some(expected) = expected
            && expected != actual
        {
            let describe = |slot| match slot {
                GenericSlot::Parameter(i) => f.type_params[i].name.clone(),
                GenericSlot::Layout(i) => self.describe_pattern(&body.layouts[i], &f.type_params),
                GenericSlot::Fixed(p) => self.display_type(Type::Primitive(p)),
            };
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!(
                    "expected `{}`, found `{}`",
                    describe(expected),
                    describe(actual)
                ),
                value.span,
            );
        }
        Some(actual)
    }

    fn first_resource_in_pattern(&self, pattern: &Pattern) -> Option<Type> {
        match pattern {
            Pattern::Known(ty) => self.is_resource_ty(*ty).then_some(*ty),
            Pattern::Parameter(_) => None,
            Pattern::Nominal(_, args) | Pattern::Collection(_, args) => args
                .iter()
                .find_map(|arg| self.first_resource_in_pattern(arg)),
            Pattern::Option(inner) | Pattern::Array(inner, _) => {
                self.first_resource_in_pattern(inner)
            }
            Pattern::Result(ok, err) => self
                .first_resource_in_pattern(ok)
                .or_else(|| self.first_resource_in_pattern(err)),
        }
    }

    fn collection_argument_context(kind: CollectionKind, index: usize) -> &'static str {
        match (kind, index) {
            (CollectionKind::Map, 0) => "a Map key",
            (CollectionKind::Map, _) => "a Map value",
            _ => "a collection element",
        }
    }

    fn reject_template_collection_resource(
        &mut self,
        pattern: &Pattern,
        span: SourceSpan,
        kind: CollectionKind,
        index: usize,
    ) -> bool {
        if let Some(resource) = self.first_resource_in_pattern(pattern) {
            self.error_resource_storage(
                resource,
                span,
                Self::collection_argument_context(kind, index),
            );
            true
        } else {
            false
        }
    }

    fn collection_kind_for_type_expr(&self, ty: &TypeExpr) -> Option<CollectionKind> {
        if ty.qualifier.is_some()
            || self.struct_symbols.contains_key(&ty.name.name)
            || self.enum_symbols.contains_key(&ty.name.name)
        {
            return None;
        }
        CollectionKind::from_name(&ty.name.name)
    }

    fn template_bound_key(&mut self, bound: &TypeExpr, params: &[Ident]) -> Option<BoundKey> {
        let no_self = Pattern::Known(Type::Error);
        self.trait_bound_key(bound, params, &no_self)
    }

    fn trait_bound_key(
        &mut self,
        bound: &TypeExpr,
        params: &[Ident],
        self_pattern: &Pattern,
    ) -> Option<BoundKey> {
        let kind = BoundKind::Trait(if is_protocol_trait_name(&bound.name.name) {
            self.ensure_protocol_trait(&bound.name.name, bound.span)?
        } else {
            self.trait_symbols.get(&bound.name.name).copied()?
        });
        let identity = (0..params.len())
            .map(Pattern::Parameter)
            .collect::<Vec<_>>();
        let args = bound
            .type_args
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|arg| self.trait_pattern(arg, params, &identity, self_pattern, false))
            .collect();
        Some(BoundKey { kind, args })
    }

    fn trait_pattern(
        &mut self,
        ty: &TypeExpr,
        params: &[Ident],
        param_args: &[Pattern],
        self_pattern: &Pattern,
        allow_void: bool,
    ) -> Pattern {
        if let Some(array) = &ty.array {
            return Pattern::Array(
                Box::new(self.trait_pattern(
                    &array.element,
                    params,
                    param_args,
                    self_pattern,
                    false,
                )),
                array.length,
            );
        }
        if ty.name.name == "Self" {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    "`Self` does not take type arguments",
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            }
            return self_pattern.clone();
        }
        if let Some(index) = params.iter().position(|param| param.name == ty.name.name) {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            }
            return param_args
                .get(index)
                .cloned()
                .unwrap_or(Pattern::Known(Type::Error));
        }
        if let Some(args) = &ty.type_args {
            // User generic declarations shadow the compiler Option/Result
            // fallbacks exactly as in pattern() and resolve_type_with().
            if let Some(symbol) = self.struct_symbols.get(&ty.name.name).copied()
                && let Some(decl) = self.struct_templates.get(&symbol).copied()
                && args.len() == decl.type_params.len()
            {
                let args = args
                    .iter()
                    .map(|arg| self.trait_pattern(arg, params, param_args, self_pattern, false))
                    .collect();
                return Pattern::Nominal(symbol, args);
            }
            if let Some(symbol) = self.enum_symbols.get(&ty.name.name).copied()
                && let Some((decl, _)) = self.enum_templates.get(&symbol).cloned()
                && args.len() == decl.type_params.len()
            {
                let args = args
                    .iter()
                    .map(|arg| self.trait_pattern(arg, params, param_args, self_pattern, false))
                    .collect();
                return Pattern::Nominal(symbol, args);
            }
            if let Some(kind) = self.collection_kind_for_type_expr(ty)
                && args.len() == kind.arity()
            {
                let mut patterns = Vec::with_capacity(args.len());
                let mut failed = false;
                for (index, arg) in args.iter().enumerate() {
                    let pattern = self.trait_pattern(arg, params, param_args, self_pattern, false);
                    if matches!(&pattern, Pattern::Known(ty) if ty.is_error())
                        || self.reject_template_collection_resource(&pattern, arg.span, kind, index)
                    {
                        failed = true;
                    }
                    patterns.push(pattern);
                }
                if failed {
                    return Pattern::Known(Type::Error);
                }
                return Pattern::Collection(kind, patterns);
            }
            let shadowed = |name: &str, this: &Self| {
                this.struct_symbols.contains_key(name) || this.enum_symbols.contains_key(name)
            };
            if ty.name.name == "Option" && args.len() == 1 && !shadowed("Option", self) {
                return Pattern::Option(Box::new(self.trait_pattern(
                    &args[0],
                    params,
                    param_args,
                    self_pattern,
                    false,
                )));
            }
            if ty.name.name == "Result" && args.len() == 2 && !shadowed("Result", self) {
                return Pattern::Result(
                    Box::new(self.trait_pattern(&args[0], params, param_args, self_pattern, true)),
                    Box::new(self.trait_pattern(&args[1], params, param_args, self_pattern, false)),
                );
            }
        }
        self.pattern(ty, params, allow_void)
    }

    fn caller_bound_keys(
        &mut self,
        caller: BoundContext<'_>,
        param_index: usize,
        self_pattern: &Pattern,
    ) -> Vec<BoundKey> {
        const MAX_BOUND_ANCESTORS: usize = 4096;
        let mut keys = Vec::new();
        let mut seen: HashSet<BoundKey> = HashSet::new();
        let bounds = caller
            .type_param_bounds
            .get(param_index)
            .cloned()
            .unwrap_or_default();
        for bound in &bounds {
            let Some(base) = self.template_bound_key(bound, caller.type_params) else {
                continue;
            };
            if seen.insert(base.clone()) {
                keys.push(base.clone());
            }
            let BoundKind::Trait(root) = base.kind;
            let mut pending = vec![(root, base.args.clone())];
            let mut visited: HashSet<(SymbolId, Vec<Pattern>)> = HashSet::new();
            while let Some((trait_symbol, args)) = pending.pop() {
                if !visited.insert((trait_symbol, args.clone())) {
                    continue;
                }
                if visited.len() > MAX_BOUND_ANCESTORS {
                    self.error(
                        DiagnosticCode::INVALID_GENERIC,
                        format!("trait bound expansion exceeds {MAX_BOUND_ANCESTORS} states"),
                        bound.span,
                    );
                    return Vec::new();
                }
                let Some(ancestor) = self.trait_declarations.get(&trait_symbol).cloned() else {
                    continue;
                };
                for supertrait in &ancestor.supertraits {
                    let mut next_args = Vec::new();
                    for arg in supertrait.type_args.as_deref().unwrap_or_default() {
                        next_args.push(self.trait_pattern(
                            arg,
                            &ancestor.type_params,
                            &args,
                            self_pattern,
                            false,
                        ));
                    }
                    let symbol =
                        if let Some(&symbol) = self.trait_symbols.get(&supertrait.name.name) {
                            Some(symbol)
                        } else if is_protocol_trait_name(&supertrait.name.name) {
                            self.ensure_protocol_trait(&supertrait.name.name, supertrait.span)
                        } else {
                            None
                        };
                    let Some(symbol) = symbol else {
                        continue;
                    };
                    let key = BoundKey {
                        kind: BoundKind::Trait(symbol),
                        args: next_args.clone(),
                    };
                    if seen.insert(key.clone()) {
                        keys.push(key.clone());
                    }
                    pending.push((symbol, next_args));
                }
            }
        }
        keys
    }

    fn explain_bound_key(&self, key: &BoundKey, params: &[Ident]) -> String {
        let name = match &key.kind {
            BoundKind::Trait(symbol) => self
                .trait_declarations
                .get(symbol)
                .map(|decl| decl.name.name.clone())
                .unwrap_or_else(|| "<unknown>".to_owned()),
        };
        if key.args.is_empty() {
            name
        } else {
            format!(
                "{name}[{}]",
                key.args
                    .iter()
                    .map(|arg| self.describe_pattern(arg, params))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    }

    fn bound_is_proven(
        &mut self,
        caller: BoundContext<'_>,
        actual: &Pattern,
        required: &BoundKey,
        caller_bounds: &mut HashMap<usize, Vec<BoundKey>>,
        span: SourceSpan,
    ) -> Proof {
        if let Pattern::Parameter(index) = actual {
            if !caller_bounds.contains_key(index) {
                let keys = self.caller_bound_keys(caller, *index, actual);
                caller_bounds.insert(*index, keys);
            }
            return if caller_bounds
                .get(index)
                .is_some_and(|keys| keys.contains(required))
            {
                Proof::Proven
            } else {
                Proof::Missing
            };
        }
        let BoundKind::Trait(symbol) = required.kind;
        match self.match_impl(caller, actual, symbol, &required.args, span) {
            MatchImpl::Matched(..) => return Proof::Proven,
            MatchImpl::Limit => return Proof::Limit,
            MatchImpl::Missing => {}
        }
        if !actual.is_concrete() {
            return Proof::Missing;
        }
        let BoundKind::Trait(trait_symbol) = required.kind;
        if !required.args.iter().all(Pattern::is_concrete) {
            return Proof::Missing;
        }
        let empty = Bindings {
            names: &[],
            values: Vec::new(),
        };
        let Some(target) = self.substitute(actual, &empty, span) else {
            return Proof::Missing;
        };
        if target.is_error() {
            return Proof::Missing;
        }
        let mut resolved_args = Vec::with_capacity(required.args.len());
        for arg in &required.args {
            let Some(ty) = self.substitute(arg, &empty, span) else {
                return Proof::Missing;
            };
            if ty.is_error() {
                return Proof::Missing;
            }
            resolved_args.push(ty);
        }
        if let Some(protocol) = self.protocol_trait(trait_symbol) {
            return self.protocol_bound_proof(protocol, target, &resolved_args, span);
        }
        if self.trait_implementations.iter().any(|record| {
            record.trait_symbol == trait_symbol
                && record.trait_args == resolved_args
                && record.target == target
        }) {
            Proof::Proven
        } else {
            Proof::Missing
        }
    }

    fn check_bound_patterns(
        &mut self,
        caller: BoundContext<'_>,
        owner: &str,
        params: &[Ident],
        bounds: &[Vec<TypeExpr>],
        actual_patterns: &[Pattern],
        span: SourceSpan,
    ) {
        if bounds.is_empty() {
            return;
        }
        let mut caller_bounds: HashMap<usize, Vec<BoundKey>> = HashMap::new();
        for (index, bounds) in bounds.iter().enumerate() {
            let Some(actual) = actual_patterns.get(index) else {
                continue;
            };
            if matches!(actual, Pattern::Known(ty) if ty.is_error()) {
                continue;
            }
            let Some(param) = params.get(index) else {
                continue;
            };
            let mut seen: HashSet<BoundKey> = HashSet::new();
            for bound in bounds {
                let Some(base) = self.template_bound_key(bound, params) else {
                    continue;
                };
                let Some(args) = base
                    .args
                    .iter()
                    .map(|arg| arg.substitute(actual_patterns))
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                let required = BoundKey {
                    kind: base.kind,
                    args,
                };
                if !seen.insert(required.clone()) {
                    continue;
                }
                match self.bound_is_proven(caller, actual, &required, &mut caller_bounds, span) {
                    Proof::Proven => continue,
                    Proof::Limit => return,
                    Proof::Missing => {}
                }
                let actual_display = self.describe_pattern(actual, caller.type_params);
                let bound_display = self.explain_bound_key(&required, caller.type_params);
                let message = format!(
                    "`{actual_display}` does not satisfy trait bound `{bound_display}` required by type parameter `{}` of `{owner}`",
                    param.name
                );
                self.error(DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED, message, span);
            }
        }
    }

    fn pattern_protocol_bound_proof(
        &mut self,
        context: BoundContext<'_>,
        pattern: &Pattern,
        protocol: Protocol,
        span: SourceSpan,
    ) -> Proof {
        let Some(trait_symbol) = self.ensure_protocol_trait(protocol.name(), span) else {
            return Proof::Missing;
        };
        let required = BoundKey {
            kind: BoundKind::Trait(trait_symbol),
            args: Vec::new(),
        };
        self.bound_is_proven(context, pattern, &required, &mut HashMap::new(), span)
    }

    fn check_pattern_protocol_bound(
        &mut self,
        context: BoundContext<'_>,
        pattern: &Pattern,
        protocol: Protocol,
        role: &str,
        span: SourceSpan,
    ) -> bool {
        match self.pattern_protocol_bound_proof(context, pattern, protocol, span) {
            Proof::Proven => true,
            Proof::Limit => false,
            Proof::Missing => {
                let display = self.describe_pattern(pattern, context.type_params);
                self.error(
                    DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                    format!(
                        "`{display}` does not satisfy protocol bound `{}` required for {role}",
                        protocol.name()
                    ),
                    span,
                );
                false
            }
        }
    }

    pub(super) fn validate_trait_method_type_bounds(
        &mut self,
        ty: &TypeExpr,
        declaration: &yom_ast::TraitDecl,
    ) {
        let mut type_params = declaration.type_params.clone();
        let mut type_param_bounds = declaration.type_param_bounds.clone();
        let self_index = type_params.len();
        type_params.push(Ident::new("Self", declaration.name.span));
        type_param_bounds.push(declaration.supertraits.clone());
        let context = BoundContext {
            type_params: &type_params,
            type_param_bounds: &type_param_bounds,
        };
        let self_pattern = Pattern::Parameter(self_index);
        self.validate_type_expr_bounds(ty, context, Some(&self_pattern), ty.span);
    }

    pub(super) fn validate_type_expr_bounds(
        &mut self,
        ty: &TypeExpr,
        context: BoundContext<'_>,
        self_pattern: Option<&Pattern>,
        span: SourceSpan,
    ) {
        if let Some(array) = &ty.array {
            self.validate_type_expr_bounds(&array.element, context, self_pattern, span);
            return;
        }
        let Some(type_args) = ty.type_args.as_deref() else {
            return;
        };
        for arg in type_args {
            self.validate_type_expr_bounds(arg, context, self_pattern, arg.span);
        }
        let error_pattern = Pattern::Known(Type::Error);
        let self_pattern = self_pattern.unwrap_or(&error_pattern);
        let identity = (0..context.type_params.len())
            .map(Pattern::Parameter)
            .collect::<Vec<_>>();
        let template = if let Some(&symbol) = self.struct_symbols.get(&ty.name.name) {
            self.struct_templates.get(&symbol).map(|decl| {
                (
                    decl.name.name.clone(),
                    decl.type_params.clone(),
                    decl.type_param_bounds.clone(),
                )
            })
        } else if let Some(&symbol) = self.enum_symbols.get(&ty.name.name) {
            self.enum_templates.get(&symbol).map(|(decl, _)| {
                (
                    decl.name.name.clone(),
                    decl.type_params.clone(),
                    decl.type_param_bounds.clone(),
                )
            })
        } else {
            None
        };
        if let Some((name, params, bounds)) = template
            && !bounds.is_empty()
            && type_args.len() == params.len()
        {
            let patterns = type_args
                .iter()
                .map(|arg| {
                    self.trait_pattern(arg, context.type_params, &identity, self_pattern, false)
                })
                .collect::<Vec<_>>();
            self.check_bound_patterns(context, &name, &params, &bounds, &patterns, span);
        }
        if let Some(kind) = self.collection_kind_for_type_expr(ty)
            && kind.requires_hashable_key()
            && type_args.len() == kind.arity()
        {
            let key = self.trait_pattern(
                &type_args[0],
                context.type_params,
                &identity,
                self_pattern,
                false,
            );
            let role = match kind {
                CollectionKind::Map => "a Map key",
                CollectionKind::Set => "a Set element",
                CollectionKind::List => "a collection element",
            };
            self.check_pattern_protocol_bound(context, &key, Protocol::Hashable, role, ty.span);
        }
        if let Some(&trait_symbol) = self.trait_symbols.get(&ty.name.name)
            && let Some(declaration) = self.trait_declarations.get(&trait_symbol).cloned()
            && !declaration.type_param_bounds.is_empty()
            && type_args.len() == declaration.type_params.len()
        {
            let bounds = declaration
                .type_param_bounds
                .iter()
                .map(|list| {
                    list.iter()
                        .filter(|bound| !type_expr_contains_self(bound))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            if bounds.iter().any(|list| !list.is_empty()) {
                let patterns = type_args
                    .iter()
                    .map(|arg| {
                        self.trait_pattern(arg, context.type_params, &identity, self_pattern, false)
                    })
                    .collect::<Vec<_>>();
                self.check_bound_patterns(
                    context,
                    &declaration.name.name,
                    &declaration.type_params,
                    &bounds,
                    &patterns,
                    span,
                );
            }
        }
    }

    fn check_forwarded_bounds(
        &mut self,
        caller: &Function,
        callee: &Function,
        slots: &[Option<ForwardType>],
        body: &TemplateBody,
        span: SourceSpan,
    ) {
        if callee.type_param_bounds.is_empty() {
            return;
        }
        let actual_patterns = slots
            .iter()
            .map(|slot| {
                slot.and_then(|slot| Pattern::from_forward(slot, &body.layouts))
                    .unwrap_or(Pattern::Known(Type::Error))
            })
            .collect::<Vec<_>>();
        self.check_bound_patterns(
            BoundContext {
                type_params: &caller.type_params,
                type_param_bounds: &caller.type_param_bounds,
            },
            &callee.name.name,
            &callee.type_params,
            &callee.type_param_bounds,
            &actual_patterns,
            span,
        );
    }

    fn describe_pattern(&self, pattern: &Pattern, type_params: &[Ident]) -> String {
        match pattern {
            Pattern::Parameter(i) => type_params
                .get(*i)
                .map(|param| param.name.clone())
                .unwrap_or_else(|| "<unknown>".to_owned()),
            Pattern::Known(ty) => self.display_type(*ty),
            Pattern::Nominal(id, args) => {
                let names = args
                    .iter()
                    .map(|arg| self.describe_pattern(arg, type_params))
                    .collect::<Vec<_>>();
                format!("{}[{}]", self.nominal_names[id], names.join(", "))
            }
            Pattern::Collection(kind, args) => {
                let names = args
                    .iter()
                    .map(|arg| self.describe_pattern(arg, type_params))
                    .collect::<Vec<_>>();
                format!("{}[{}]", kind.name(), names.join(", "))
            }
            Pattern::Option(inner) => {
                format!("Option[{}]", self.describe_pattern(inner, type_params))
            }
            Pattern::Result(ok, err) => format!(
                "Result[{}, {}]",
                self.describe_pattern(ok, type_params),
                self.describe_pattern(err, type_params)
            ),
            Pattern::Array(inner, length) => {
                format!("[{}; {length}]", self.describe_pattern(inner, type_params))
            }
        }
    }

    fn check_forwarding(
        &mut self,
        f: &Function,
        body: &mut TemplateBody,
        value: &Expr,
        expected: Option<GenericSlot>,
    ) -> Option<GenericSlot> {
        let ExprKind::Call {
            callee,
            args,
            type_args,
        } = &value.kind
        else {
            return None;
        };
        let ExprKind::Name(name) = &callee.kind else {
            return None;
        };
        let template = self.resolution.symbol_at(name.span)?;
        let sig = self.generics.get(&template)?;
        let out = sig.output.clone();
        let params = sig.declaration.params.clone();
        let callee_decl = sig.declaration.clone();
        let inputs = sig.inputs.clone();
        if inputs.len() != args.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{}` expects {} argument(s), found {}",
                    name.name,
                    inputs.len(),
                    args.len()
                ),
                value.span,
            );
            return None;
        }
        let mut slots = vec![None; callee_decl.type_params.len()];
        for (arg, param) in args.iter().zip(&params) {
            self.check_argument_mode(arg, param.mode, &param.name.name, &name.name);
        }
        if let Some(explicit) = type_args {
            if explicit.len() != slots.len() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "expected {} type arguments for `{}`",
                        slots.len(),
                        name.name
                    ),
                    callee.span,
                );
                return None;
            }
            let context = BoundContext {
                type_params: &f.type_params,
                type_param_bounds: &f.type_param_bounds,
            };
            for (slot, ty) in slots.iter_mut().zip(explicit.iter()) {
                self.validate_type_expr_bounds(ty, context, None, ty.span);
                let pattern = self.pattern(ty, &f.type_params, false);
                *slot = Some(match &pattern {
                    Pattern::Option(inner) => ForwardType::Option(inner.slot(&mut body.layouts)?),
                    _ => ForwardType::Direct(pattern.slot(&mut body.layouts)?),
                });
            }
        }
        if let Some(slot) = expected
            && !matches!(out, Pattern::Known(_))
        {
            let actual = Pattern::from_forward(ForwardType::Direct(slot), &body.layouts)?;
            if !out.bind_forwarded(&actual, &mut slots, &mut body.layouts) {
                self.error(
                    DiagnosticCode::TYPE_MISMATCH,
                    format!("result of `{}` does not match the expected type", name.name),
                    value.span,
                );
                return None;
            }
        }
        let mut constructors = Vec::new();
        let mut operands: Vec<_> = inputs
            .into_iter()
            .zip(args.iter().map(unwrap_argument))
            .collect();
        operands.sort_by_cached_key(|(_, arg)| self.evidence_priority(arg));
        for (pattern, arg) in operands {
            let context = pattern.forwarded(&slots, &mut body.layouts);
            let input = if let ExprKind::Call {
                callee,
                args,
                type_args: None,
            } = &arg.kind
                && matches!(pattern, Pattern::Parameter(_))
                && let ExprKind::Member { object, field } = &callee.kind
                && field.name == "Some"
                && self.option_fallback_ident(object).is_some()
                && let [payload] = args.as_slice()
                && argument_mode(payload) == ParamMode::Read
                && !matches!(context, Some(ForwardType::Direct(_)))
            {
                let Pattern::Parameter(i) = pattern else {
                    return None;
                };
                let inner = match context {
                    Some(ForwardType::Option(inner)) => Some(inner),
                    None | Some(ForwardType::Direct(_)) => None,
                };
                constructors.push((arg.span, i));
                ForwardType::Option(self.template_operand(f, body, payload, inner)?)
            } else {
                let direct = context.and_then(|value| Pattern::to_slot(value, &mut body.layouts));
                ForwardType::Direct(self.template_operand(f, body, arg, direct)?)
            };
            if context.is_none() {
                let actual = Pattern::from_forward(input, &body.layouts)?;
                if !pattern.bind_forwarded(&actual, &mut slots, &mut body.layouts) {
                    self.error(
                        DiagnosticCode::TYPE_MISMATCH,
                        format!("argument does not match the signature of `{}`", name.name),
                        arg.span,
                    );
                    return None;
                }
            }
        }
        self.check_forwarded_bounds(f, &callee_decl, &slots, body, value.span);
        let actual =
            Pattern::to_slot(out.forwarded(&slots, &mut body.layouts)?, &mut body.layouts)?;
        body.calls.push(TemplateCall {
            template,
            constructors,
            substitution: slots.into_iter().collect::<Option<_>>()?,
            span: value.span,
        });
        Some(actual)
    }

    fn request_instance(&mut self, symbol: SymbolId, types: &[Type], span: SourceSpan) {
        let start_index = self.info.instances.len();
        let mut work = vec![((symbol, types.to_vec()), span, None, 0)];
        while let Some((key, call_span, parent, depth)) = work.pop() {
            if let Some(&target) = self.instance_symbols.get(&key) {
                self.link_instance(parent, call_span, target);
                continue;
            }
            if depth == MAX_EXPANSION_DEPTH
                || self.info.instances.len() + self.nominal_instances.len() >= MAX_GENERIC_INSTANCES
            {
                let message = if depth == MAX_EXPANSION_DEPTH {
                    "generic expansion depth exceeds 64; shorten the generic call chain"
                } else {
                    "generic instance limit exceeded; reduce distinct type arguments"
                };
                self.error(DiagnosticCode::INVALID_GENERIC, message, call_span);
                return;
            }
            let sig = self.generics[&key.0].clone();
            let Some(body) = sig.checked_body.as_ref() else {
                // The unchecked declaration itself receives E2032.
                return;
            };
            let bindings = Bindings {
                names: &sig.declaration.type_params,
                values: key.1.iter().map(|&ty| Some((ty, call_span))).collect(),
            };
            let mut layouts = Vec::with_capacity(body.layouts.len());
            for pattern in &body.layouts {
                let Some(ty) = self.substitute(pattern, &bindings, call_span) else {
                    return;
                };
                if ty.is_error() {
                    return;
                }
                layouts.push(ty);
            }
            if self.info.instances.len() + self.nominal_instances.len() >= MAX_GENERIC_INSTANCES {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "generic instance limit exceeded; reduce distinct type arguments",
                    call_span,
                );
                return;
            }
            let target = self.reserve_instance(&sig, body, &key.1, layouts, call_span);
            self.link_instance(parent, call_span, target);
            let index = self.info.instances.len() - 1;
            // Reserve before visiting children, in source-order DFS.
            self.instance_symbols.insert(key.clone(), target);
            for call in &body.method_calls {
                let Some(self_ty) = self.substitute(&call.self_pattern, &bindings, call.span)
                else {
                    return;
                };
                let mut trait_args = Vec::with_capacity(call.trait_args.len());
                for arg in &call.trait_args {
                    let Some(ty) = self.substitute(arg, &bindings, call.span) else {
                        return;
                    };
                    trait_args.push(ty);
                }
                let lookup = TraitMethodKey {
                    trait_symbol: call.trait_symbol,
                    trait_args,
                    target: self_ty,
                    method: call.method.clone(),
                };
                match self.impl_method_instance(&lookup, call.span) {
                    MethodInstance::Found(template, types) => {
                        work.push(((template, types), call.span, Some(index), depth + 1));
                        continue;
                    }
                    MethodInstance::Limit => return,
                    MethodInstance::Missing => {}
                }
                let existing_target = self.trait_method_symbols.get(&lookup).copied();
                let method_target = existing_target.or_else(|| {
                    self.primitive_protocol_method_symbol(
                        call.trait_symbol,
                        self_ty,
                        &call.method,
                        call.span,
                    )
                });
                match method_target {
                    Some(method_target) => {
                        self.info.instances[index]
                            .targets
                            .insert(call.span, method_target);
                    }
                    None => {
                        self.error(
                            DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                            format!(
                                "no trait implementation provides method `{}` for `{}`",
                                call.method,
                                self.display_type(self_ty)
                            ),
                            call.span,
                        );
                        return;
                    }
                }
            }
            for source in &body.for_sources {
                let Some(item) = self.substitute(&source.item, &bindings, source.span) else {
                    return;
                };
                if item.is_error() {
                    continue;
                }
                let option_type = if source.kind == ForSourceKind::Iterator {
                    let option = self.intern_option(item, source.span);
                    if option.is_error() {
                        return;
                    }
                    Some(option)
                } else {
                    None
                };
                self.info.instances[index].for_sources.insert(
                    source.span,
                    ForSourceInfo {
                        kind: source.kind,
                        item,
                        next_method: None,
                        option_type,
                    },
                );
            }
            for call in &body.collection_calls {
                let Some(collection_ty) = self.substitute(&call.collection, &bindings, call.span)
                else {
                    return;
                };
                if collection_ty.is_error() {
                    return;
                }
                let Some(info) = self.info.collection_of(collection_ty).cloned() else {
                    self.error(
                        DiagnosticCode::INTERNAL_ERROR,
                        "generic collection substitution did not yield collection metadata",
                        call.span,
                    );
                    return;
                };
                let Some(call_info) =
                    self.concrete_collection_call_info(collection_ty, &info, call.op, call.span)
                else {
                    let display = self.display_type(collection_ty);
                    let operation = call.op.method_name().unwrap_or("constructor");
                    self.error(
                        DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                        format!(
                            "cannot resolve protocol operations required by `{operation}` on `{display}`"
                        ),
                        call.span,
                    );
                    return;
                };
                self.info.instances[index]
                    .collection_calls
                    .insert(call.span, call_info);
            }
            for call in body.calls.iter().rev() {
                let mut args = Vec::with_capacity(call.substitution.len());
                for input in &call.substitution {
                    let resolve = |slot| {
                        self.info.instances[index]
                            .resolve(slot)
                            .expect("checked slot")
                    };
                    let ty = match input {
                        ForwardType::Direct(slot) => resolve(*slot),
                        ForwardType::Option(slot) => self.intern_option(resolve(*slot), call.span),
                    };
                    if ty.is_error() {
                        return;
                    }
                    args.push(ty);
                }
                if let Some(declaration) = self
                    .generics
                    .get(&call.template)
                    .map(|sig| sig.declaration.clone())
                {
                    let already_reported = self.diagnostics.iter().any(|diagnostic| {
                        diagnostic.code == DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED
                            && diagnostic.span == Some(call.span)
                    });
                    if !already_reported
                        && !self.check_type_parameter_bounds(&declaration, &args, call.span)
                    {
                        return;
                    }
                }
                for &(site, position) in &call.constructors {
                    if let Type::Enum(symbol) = args[position] {
                        self.info.instances[index].constructors.insert(site, symbol);
                    }
                }
                work.push(((call.template, args), call.span, Some(index), depth + 1));
            }
        }
        for instance in self.info.instances.iter_mut().skip(start_index) {
            let pending: Vec<SourceSpan> = instance
                .for_sources
                .iter()
                .filter(|(_, source)| {
                    source.kind == ForSourceKind::Iterator && source.next_method.is_none()
                })
                .map(|(span, _)| *span)
                .collect();
            for span in pending {
                let target = instance.targets.get(&span).copied();
                if let Some(source) = instance.for_sources.get_mut(&span) {
                    source.next_method = target;
                }
            }
        }
    }

    fn link_instance(&mut self, parent: Option<usize>, span: SourceSpan, target: SymbolId) {
        if let Some(index) = parent {
            self.info.instances[index].targets.insert(span, target);
        } else {
            self.info.generic_targets.insert(span, target);
        }
    }

    fn reserve_instance(
        &mut self,
        sig: &Signature<'_>,
        body: &TemplateBody,
        types: &[Type],
        layouts: Vec<Type>,
        span: SourceSpan,
    ) -> SymbolId {
        let target = SymbolId::from_index(self.next_synthetic);
        self.next_synthetic += 1;
        let f = sig.declaration;
        let params = f
            .params
            .iter()
            .zip(&body.inputs)
            .map(|(p, &slot)| {
                let symbol = SymbolId::from_index(self.next_synthetic);
                self.next_synthetic += 1;
                GenericParameter {
                    symbol,
                    name: p.name.name.clone(),
                    mode: p.mode,
                    slot,
                    span: p.span,
                }
            })
            .collect();
        let inherited_result = self
            .info
            .effective_contracts
            .get(&sig.symbol)
            .is_some_and(|contracts| contracts.result_symbol.is_some());
        let result_symbol = (body.result != GenericSlot::Fixed(Primitive::Void)
            && (f.contracts.iter().any(|c| c.kind == ContractKind::Ensures) || inherited_result))
            .then(|| {
                let symbol = SymbolId::from_index(self.next_synthetic);
                self.next_synthetic += 1;
                symbol
            });
        let locals = body
            .locals
            .iter()
            .map(|&id| {
                let fresh = SymbolId::from_index(self.next_synthetic);
                self.next_synthetic += 1;
                (id, fresh, body.slots.get(&id).copied())
            })
            .collect();
        self.info.instances.push(GenericInstance {
            receiver: f.receiver.map(|r| r.mode),
            locals,
            template: sig.symbol,
            target,
            name: f.name.name.clone(),
            arguments: types.to_vec(),
            layouts,
            projections: body.projections.clone(),
            literals: body.literals.clone(),
            params,
            result: body.result,
            result_symbol,
            targets: HashMap::new(),
            constructors: HashMap::new(),
            collection_calls: HashMap::new(),
            for_sources: HashMap::new(),
            span: f.span,
            call_span: span,
        });
        target
    }

    fn pattern(&mut self, ty: &TypeExpr, names: &[Ident], allow_void: bool) -> Pattern {
        if let Some(array) = &ty.array {
            return Pattern::Array(
                Box::new(self.pattern(&array.element, names, false)),
                array.length,
            );
        }
        let name = &ty.name.name;
        if let Some(index) = names.iter().position(|p| p.name == *name) {
            if ty.type_args.is_some() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    "a type parameter takes no arguments",
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            }
            return Pattern::Parameter(index);
        }
        let nominal = self
            .struct_symbols
            .get(name)
            .and_then(|id| {
                self.struct_templates
                    .get(id)
                    .map(|d| (*id, d.type_params.len()))
            })
            .or_else(|| {
                let id = self.enum_symbols.get(name)?;
                let (decl, _) = self.enum_templates.get(id)?;
                Some((*id, decl.type_params.len()))
            });
        if let Some((id, arity)) = nominal
            && let Some(args) = ty.type_args.as_deref()
            && args.len() == arity
        {
            let args = args
                .iter()
                .map(|arg| self.pattern(arg, names, false))
                .collect::<Vec<_>>();
            if args
                .iter()
                .any(|pattern| matches!(pattern, Pattern::Known(ty) if ty.is_error()))
            {
                return Pattern::Known(Type::Error);
            }
            return Pattern::Nominal(id, args);
        }
        if let Some(kind) = self.collection_kind_for_type_expr(ty) {
            let Some(args) = ty.type_args.as_deref() else {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` requires {} type argument(s); write `{}[{}]`",
                        kind.name(),
                        kind.arity(),
                        kind.name(),
                        match kind {
                            CollectionKind::List | CollectionKind::Set => "T",
                            CollectionKind::Map => "K, V",
                        }
                    ),
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            };
            if args.len() != kind.arity() {
                for arg in args {
                    let _ = self.pattern(arg, names, false);
                }
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` expects {} type argument(s), found {}",
                        kind.name(),
                        kind.arity(),
                        args.len()
                    ),
                    ty.span,
                );
                return Pattern::Known(Type::Error);
            }
            let mut patterns = Vec::with_capacity(args.len());
            let mut failed = false;
            for (index, arg) in args.iter().enumerate() {
                if arg.array.is_none() && arg.type_args.is_none() && arg.name.name == "void" {
                    self.error(
                        DiagnosticCode::UNKNOWN_TYPE,
                        format!("`{}` type arguments cannot be `void`", kind.name()),
                        arg.span,
                    );
                    failed = true;
                    continue;
                }
                let pattern = self.pattern(arg, names, false);
                if matches!(&pattern, Pattern::Known(value) if value.is_error())
                    || self.reject_template_collection_resource(&pattern, arg.span, kind, index)
                {
                    failed = true;
                }
                patterns.push(pattern);
            }
            return if failed {
                Pattern::Known(Type::Error)
            } else {
                Pattern::Collection(kind, patterns)
            };
        }
        if !self.struct_symbols.contains_key(name) && !self.enum_symbols.contains_key(name) {
            match (name.as_str(), ty.type_args.as_deref()) {
                ("Option", Some([inner])) => {
                    return Pattern::Option(Box::new(self.pattern(inner, names, false)));
                }
                ("Result", Some([ok, err])) => {
                    return Pattern::Result(
                        Box::new(self.pattern(ok, names, true)),
                        Box::new(self.pattern(err, names, false)),
                    );
                }
                _ => {}
            }
        }
        Pattern::Known(self.resolve_type(ty, allow_void))
    }

    // Inference order only. Lowering retains the original AST evaluation order.
    fn check_operands<P: std::borrow::Borrow<Pattern>>(
        &mut self,
        operands: &mut [(&Expr, P)],
        bindings: &mut Bindings<'_>,
    ) -> bool {
        operands.sort_by_cached_key(|(arg, _)| self.evidence_priority(unwrap_argument(arg)));
        for (arg, pattern) in operands.iter() {
            let pattern = pattern.borrow();
            let context = self.substitute(pattern, bindings, arg.span);
            let actual = self.infer_expr_inner(arg, context);
            self.info.record_expr(arg.span, actual);
            if !self.constrain(pattern, actual, arg.span, bindings) {
                return false;
            }
        }
        true
    }

    fn constrain(
        &mut self,
        pattern: &Pattern,
        actual: Type,
        span: SourceSpan,
        bindings: &mut Bindings<'_>,
    ) -> bool {
        if actual.is_error() {
            return false;
        }
        match pattern {
            Pattern::Parameter(i) if !actual.is_void() => {
                if let Some((prior, origin)) = bindings.values[*i] {
                    if prior == actual {
                        return true;
                    }
                    self.diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::INVALID_GENERIC,
                            format!(
                                "conflicting types for `{}`: expected `{}`, found `{}`",
                                bindings.names[*i].name,
                                self.display_type(prior),
                                self.display_type(actual)
                            ),
                        )
                        .with_span(span)
                        .with_related(RelatedDiagnostic::new("type fixed here", Some(origin))),
                    );
                    return false;
                }
                bindings.values[*i] = Some((actual, span));
                return true;
            }
            Pattern::Known(ty) if *ty == actual => return true,
            Pattern::Nominal(template, args) => {
                if let Type::Struct(id) | Type::Enum(id) = actual
                    && let Some((decl, types)) = self.nominal_arguments.get(&id)
                    && decl == template
                    && types.len() == args.len()
                {
                    let types = types.clone();
                    return args
                        .iter()
                        .zip(types)
                        .all(|(arg, ty)| self.constrain(arg, ty, span, bindings));
                }
            }
            Pattern::Collection(kind, args) => {
                if let Some(info) = self.collection_info_of(actual)
                    && info.kind == *kind
                    && info.arguments.len() == args.len()
                {
                    let types = info.arguments;
                    return args
                        .iter()
                        .zip(types)
                        .all(|(arg, ty)| self.constrain(arg, ty, span, bindings));
                }
            }
            Pattern::Option(inner) => {
                if let Some(payload) = self.option_spec_payload(actual) {
                    return self.constrain(inner, payload, span, bindings);
                }
            }
            Pattern::Result(ok, err) => {
                if let Some((a, b)) = self.result_spec_pair(actual) {
                    return self.constrain(ok, a, span, bindings)
                        && self.constrain(err, b, span, bindings);
                }
            }
            Pattern::Array(inner, n) => {
                if let Type::Array { element, length } = actual
                    && length == *n
                {
                    return self.constrain(inner, element.to_type(), span, bindings);
                }
            }
            _ => {}
        }
        self.error(
            DiagnosticCode::TYPE_MISMATCH,
            format!(
                "`{}` does not match the generic signature",
                self.display_type(actual)
            ),
            span,
        );
        false
    }

    fn substitute(
        &mut self,
        pattern: &Pattern,
        bindings: &Bindings<'_>,
        span: SourceSpan,
    ) -> Option<Type> {
        Some(match pattern {
            Pattern::Known(ty) => *ty,
            Pattern::Parameter(i) => bindings.values[*i]?.0,
            Pattern::Nominal(template, args) => {
                let types = args
                    .iter()
                    .map(|arg| Some((self.substitute(arg, bindings, span)?, span)))
                    .collect::<Option<_>>()?;
                self.intern_nominal(*template, types, span)
            }
            Pattern::Collection(kind, args) => {
                let types = args
                    .iter()
                    .map(|arg| self.substitute(arg, bindings, span))
                    .collect::<Option<Vec<_>>>()?;
                self.intern_collection(*kind, types, span)
            }
            Pattern::Option(inner) => {
                let payload = self.substitute(inner, bindings, span)?;
                self.intern_option(payload, span)
            }
            Pattern::Result(ok, err) => {
                let a = self.substitute(ok, bindings, span)?;
                let b = self.substitute(err, bindings, span)?;
                self.intern_result(a, b, span)
            }
            Pattern::Array(inner, length) => {
                let ty = self.substitute(inner, bindings, span)?;
                self.array_type(ty, *length, span, span)
            }
        })
    }

    pub(super) fn infer_generic(
        &mut self,
        sig: &Signature<'_>,
        explicit: Option<&[TypeExpr]>,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        let function = sig.declaration;
        let name = &function.name.name;
        let names = &function.type_params;
        let mut bindings = Bindings {
            names,
            values: vec![None; names.len()],
        };
        if args.len() != sig.inputs.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{name}` expects {} argument(s), found {}",
                    sig.inputs.len(),
                    args.len()
                ),
                span,
            );
            return Type::Error;
        }
        if let Some(types) = explicit {
            if types.len() != names.len() {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{name}` expects {} type argument(s), found {}",
                        names.len(),
                        types.len()
                    ),
                    span,
                );
                return Type::Error;
            }
            for (slot, ty) in bindings.values.iter_mut().zip(types) {
                let resolved = self.resolve_type(ty, false);
                if resolved.is_error() {
                    return Type::Error;
                }
                *slot = Some((resolved, ty.span));
            }
        }
        if let Some(ty) = expected
            && !self.constrain(&sig.output, ty, span, &mut bindings)
        {
            return Type::Error;
        }
        let before = self.diagnostics.len();
        for (arg, param) in args.iter().zip(&function.params) {
            self.check_argument_mode(arg, param.mode, &param.name.name, name);
        }
        // Type evidence only: no argument is evaluated or checked twice.
        // Typed operands precede contextual constructions and numeric defaults.
        let mut constructors = Vec::new();
        let mut operands: Vec<_> = args
            .iter()
            .zip(&sig.inputs)
            .map(|(arg, pattern)| self.payload_constraint(arg, pattern, |c| constructors.push(c)))
            .collect();
        if !self.check_operands(&mut operands, &mut bindings) {
            return Type::Error;
        }
        let mut types = Vec::with_capacity(names.len());
        for (param, value) in names.iter().zip(&bindings.values) {
            let Some((ty, _)) = value else {
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "cannot infer `{}`; supply type arguments to `{name}`",
                        param.name
                    ),
                    span,
                );
                return Type::Error;
            };
            types.push(*ty);
        }
        let _ = self.check_type_parameter_bounds(function, &types, span);
        // Rebuild inside out only when both slots are known. Interning
        // applies the same payload/storage checks as annotated constructors.
        for constructor in constructors.into_iter().rev() {
            let ty = self
                .substitute(constructor.pattern, &bindings, constructor.span)
                .unwrap_or(Type::Error);
            self.info.record_expr(constructor.callee, Type::Error);
            self.info.record_expr(constructor.object, ty);
            self.info.record_expr(constructor.span, ty);
            if ty.is_error() {
                return Type::Error;
            }
        }
        let output = self
            .substitute(&sig.output, &bindings, span)
            .unwrap_or(Type::Error);
        if !output.is_error()
            && !self.diagnostics[before..]
                .iter()
                .any(|d| d.severity == Severity::Error)
        {
            if sig.checked_body.is_some() {
                self.request_instance(sig.symbol, &types, span);
            }
            self.info.generic_calls.insert(span, types);
        }
        output
    }

    // A constructor contributes evidence for its active payload only.
    // Preserve the other slot as a pattern until sibling arguments bind it.
    // Invalid arity, modes and shadowed names use ordinary call diagnostics.
    fn payload_constraint<'b>(
        &self,
        mut arg: &'b Expr,
        mut pattern: &'b Pattern,
        mut record: impl FnMut(Constructor<'b>),
    ) -> (&'b Expr, &'b Pattern) {
        while let ExprKind::Call { callee, args, .. } = &arg.kind
            && let ExprKind::Member { object, field } = &callee.kind
            && let [payload] = args.as_slice()
            && argument_mode(payload) == ParamMode::Read
        {
            let inner = match (pattern, field.name.as_str()) {
                (Pattern::Option(inner), "Some")
                    if self.option_fallback_ident(object).is_some() =>
                {
                    inner
                }
                (Pattern::Result(ok, _), "Ok")
                    if self.result_fallback_ident(object).is_some()
                        && !matches!(**ok, Pattern::Known(ty) if ty.is_void()) =>
                {
                    ok
                }
                (Pattern::Result(_, err), "Err")
                    if self.result_fallback_ident(object).is_some() =>
                {
                    err
                }
                _ => break,
            };
            record(Constructor {
                pattern,
                span: arg.span,
                callee: callee.span,
                object: object.span,
            });
            pattern = inner;
            arg = payload;
        }
        (arg, pattern)
    }

    // A constructor is only as informative as its least constrained parameter.
    // Fixed fields cannot determine a missing or phantom argument.
    fn nominal_priority<'a>(
        &self,
        params: &[Ident],
        operands: impl Iterator<Item = (&'a TypeExpr, &'a Expr)>,
    ) -> u8 {
        let mut priorities = vec![3; params.len()];
        for (ty, value) in operands {
            if let Some(GenericSlot::Parameter(i)) = field_slot(ty, params) {
                priorities[i] = priorities[i].min(self.evidence_priority(value));
            }
        }
        priorities.into_iter().max().unwrap_or(0)
    }

    fn evidence_priority(&self, expr: &Expr) -> u8 {
        match &expr.kind {
            ExprKind::IntLit(_) | ExprKind::FloatLit(_) => 2,
            ExprKind::Unary { operand, .. } => self.evidence_priority(operand),
            ExprKind::StructLit {
                type_name, fields, ..
            } => {
                let Some(decl) = self
                    .struct_symbols
                    .get(&type_name.name)
                    .and_then(|id| self.struct_templates.get(id))
                else {
                    return 0;
                };
                let operands = fields.iter().filter_map(|field| {
                    let member = decl
                        .fields
                        .iter()
                        .find(|f| f.name.name == field.name.name)?;
                    Some((&member.ty, &field.value))
                });
                self.nominal_priority(&decl.type_params, operands)
            }
            ExprKind::Call {
                callee,
                type_args,
                args,
            } => {
                if let ExprKind::Member { object, field } = &callee.kind
                    && let Some(id) = self.enum_construction_symbol(object)
                    && let Some((decl, _)) = self.enum_templates.get(&id)
                    && let Some(variant) = decl.variants.iter().find(|v| v.name.name == field.name)
                {
                    let operands = variant.payload.iter().zip(args);
                    return self.nominal_priority(&decl.type_params, operands);
                }
                if let ExprKind::Member { object, .. } = &callee.kind
                    && (self.option_fallback_ident(object).is_some()
                        || self.result_fallback_ident(object).is_some())
                {
                    return args.first().map_or(3, |arg| self.evidence_priority(arg));
                }
                let ExprKind::Name(id) = &callee.kind else {
                    return 1;
                };
                let Some(sig) = self
                    .resolution
                    .symbol_at(id.span)
                    .and_then(|symbol| self.generics.get(&symbol))
                else {
                    return 0;
                };
                if type_args.is_some() || matches!(sig.output, Pattern::Known(_)) {
                    return 0;
                }
                let mut priorities = vec![3; sig.declaration.type_params.len()];
                for (input, arg) in sig.inputs.iter().zip(args) {
                    let (value, active) = self.payload_constraint(arg, input, |_| {});
                    let priority = self.evidence_priority(unwrap_argument(value));
                    active.visit_parameters(&mut |i| priorities[i] = priorities[i].min(priority));
                }
                let mut result = 0;
                sig.output
                    .visit_parameters(&mut |i| result = result.max(priorities[i]));
                result
            }
            ExprKind::ArrayLit(elements) => elements
                .iter()
                .map(|e| self.evidence_priority(e))
                .min()
                .unwrap_or(3),
            ExprKind::ArrayRepeat { value, .. } => self.evidence_priority(value),
            ExprKind::Binary { .. } => 1,
            ExprKind::Member { object, .. }
                if self.option_fallback_ident(object).is_some()
                    || self
                        .enum_construction_symbol(object)
                        .is_some_and(|id| self.enum_templates.contains_key(&id)) =>
            {
                3
            }
            _ => 0,
        }
    }
}
