//! Compiler-known protocol traits (ADR-032, Stage 4).
//!
//! Protocol traits reuse the ordinary trait tables and method dispatch, but
//! their declarations and primitive conformance tables are compiler-provided
//! and materialized lazily so programs that never mention a protocol do not
//! gain synthetic symbols.

use yom_ast::{
    ContractClause, Ident, Param, ParamMode, Receiver, ReceiverMode, TraitDecl, TraitMethod,
    TypeExpr,
};
use yom_source::{SourceId, SourceSpan, Span};

use super::*;

/// One compiler-known protocol trait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Protocol {
    Copy,
    Clone,
    Equatable,
    Hashable,
    Ordered,
    Iterator,
    Display,
}

impl Protocol {
    pub(super) fn from_name(name: &str) -> Option<Self> {
        match name {
            "Copy" => Some(Self::Copy),
            "Clone" => Some(Self::Clone),
            "Equatable" => Some(Self::Equatable),
            "Hashable" => Some(Self::Hashable),
            "Ordered" => Some(Self::Ordered),
            "Iterator" => Some(Self::Iterator),
            "Display" => Some(Self::Display),
            _ => None,
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Clone => "Clone",
            Self::Equatable => "Equatable",
            Self::Hashable => "Hashable",
            Self::Ordered => "Ordered",
            Self::Iterator => "Iterator",
            Self::Display => "Display",
        }
    }

    /// Supertrait names in declaration order.
    pub(super) const fn supertraits(self) -> &'static [&'static str] {
        match self {
            Self::Hashable | Self::Ordered => &["Equatable"],
            _ => &[],
        }
    }

    pub(super) const fn type_arity(self) -> usize {
        match self {
            Self::Iterator => 1,
            _ => 0,
        }
    }

    /// `Copy` and `Clone` are compiler-derived markers; manual impls are
    /// rejected with `E2029`.
    pub(super) const fn allows_manual_impl(self) -> bool {
        !matches!(self, Self::Copy | Self::Clone)
    }

    /// Primitive conformance table from ADR-032 U-3/U-4.
    pub(super) const fn primitive_conforms(self, primitive: Primitive) -> bool {
        match self {
            Self::Copy => !matches!(
                primitive,
                Primitive::String | Primitive::Buffer | Primitive::Void
            ),
            Self::Clone => !matches!(primitive, Primitive::Void),
            Self::Equatable | Self::Hashable => {
                !primitive.is_float() && !matches!(primitive, Primitive::Buffer | Primitive::Void)
            }
            Self::Ordered => primitive.is_integer() || matches!(primitive, Primitive::String),
            Self::Display => {
                primitive.is_printable()
                    && !matches!(primitive, Primitive::Buffer | Primitive::Void)
            }
            Self::Iterator => false,
        }
    }

    pub(super) fn method_name(self) -> Option<&'static str> {
        match self {
            Self::Equatable => Some("equals"),
            Self::Hashable => Some("hash"),
            Self::Ordered => Some("less_than"),
            Self::Iterator => Some("next"),
            Self::Display => Some("to_text"),
            Self::Copy | Self::Clone => None,
        }
    }

    pub(super) fn method_op(self) -> Option<ProtocolPrimitiveOp> {
        match self {
            Self::Equatable => Some(ProtocolPrimitiveOp::Equals),
            Self::Hashable => Some(ProtocolPrimitiveOp::Hash),
            Self::Ordered => Some(ProtocolPrimitiveOp::LessThan),
            Self::Display => Some(ProtocolPrimitiveOp::ToText),
            Self::Copy | Self::Clone | Self::Iterator => None,
        }
    }

    fn declaration(self) -> TraitDecl {
        let span = protocol_synthetic_span();
        let ident = |name: &str| Ident::new(name, span);
        let type_expr = |name: &str| TypeExpr::new(ident(name));
        let self_expr = || type_expr("Self");
        let receiver = |mode| Some(Receiver { mode, span });
        let param = |name: &str, ty: TypeExpr| Param {
            name: ident(name),
            mode: ParamMode::Read,
            ty,
            span,
        };
        let method =
            |name: &str, receiver_mode, params: Vec<Param>, result: Option<TypeExpr>| TraitMethod {
                name: ident(name),
                receiver: receiver(receiver_mode),
                params,
                return_type: result,
                contracts: Vec::<ContractClause>::new(),
                span,
            };
        let type_params = if self == Self::Iterator {
            vec![ident("T")]
        } else {
            Vec::new()
        };
        let supertraits = self
            .supertraits()
            .iter()
            .map(|name| type_expr(name))
            .collect();
        let methods = match self {
            Self::Equatable => vec![method(
                "equals",
                ReceiverMode::Value,
                vec![param("other", self_expr())],
                Some(type_expr("bool")),
            )],
            Self::Hashable => vec![method(
                "hash",
                ReceiverMode::Value,
                Vec::new(),
                Some(type_expr("int")),
            )],
            Self::Ordered => vec![method(
                "less_than",
                ReceiverMode::Value,
                vec![param("other", self_expr())],
                Some(type_expr("bool")),
            )],
            Self::Iterator => vec![method(
                "next",
                ReceiverMode::Mut,
                Vec::new(),
                Some(TypeExpr::application(
                    ident("Option"),
                    vec![type_expr("T")],
                    span,
                )),
            )],
            Self::Display => vec![method(
                "to_text",
                ReceiverMode::Value,
                Vec::new(),
                Some(type_expr("string")),
            )],
            Self::Copy | Self::Clone => Vec::new(),
        };
        TraitDecl {
            type_params,
            type_param_bounds: Vec::new(),
            is_pub: true,
            name: ident(self.name()),
            supertraits,
            methods,
            span,
        }
    }
}

/// Primitive protocol operation backed by a compiler-synthesized function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProtocolPrimitiveOp {
    /// `Equatable.equals`.
    Equals,
    /// `Hashable.hash`.
    Hash,
    /// `Ordered.less_than`.
    LessThan,
    /// `Display.to_text`.
    ToText,
}

/// One synthesized method function for a primitive protocol operation.
#[derive(Clone, Debug, PartialEq)]
pub struct ProtocolPrimitiveFunction {
    /// Resolved function symbol used as the call target.
    pub symbol: SymbolId,
    /// Receiver parameter symbol.
    pub receiver: SymbolId,
    /// Receiver type.
    pub receiver_type: Type,
    /// Receiver mode (`self`).
    pub receiver_mode: ReceiverMode,
    /// Explicit parameters after the receiver: `(symbol, name, type, mode)`.
    pub params: Vec<(SymbolId, String, Type, ParamMode)>,
    /// Return type.
    pub return_type: Type,
    /// Operation lowered by HIR.
    pub operation: ProtocolPrimitiveOp,
    /// Source span carried by the lowered body instructions.
    pub span: SourceSpan,
}

fn protocol_synthetic_span() -> SourceSpan {
    SourceSpan::new(SourceId::from_index(usize::MAX), Span::empty(0))
}

impl TypeChecker<'_, '_> {
    fn next_protocol_symbol(&mut self) -> SymbolId {
        let symbol = SymbolId::from_index(self.next_synthetic);
        self.next_synthetic += 1;
        symbol
    }

    /// Ensures the synthetic trait declaration for `name` exists and returns
    /// its symbol. Supertrait symbols are materialized first.
    pub(super) fn ensure_protocol_trait(
        &mut self,
        name: &str,
        _span: SourceSpan,
    ) -> Option<SymbolId> {
        let protocol = Protocol::from_name(name)?;
        if let Some(&symbol) = self.protocol_symbols.get(&protocol) {
            return Some(symbol);
        }
        for supertrait in protocol.supertraits() {
            let _ = self.ensure_protocol_trait(supertrait, _span);
        }
        let symbol = self.next_protocol_symbol();
        let declaration = protocol.declaration();
        self.protocol_symbols.insert(protocol, symbol);
        self.protocol_traits.insert(symbol, protocol);
        self.trait_symbols
            .insert(protocol.name().to_owned(), symbol);
        self.trait_declarations.insert(symbol, declaration);
        Some(symbol)
    }

    pub(super) fn protocol_trait(&self, symbol: SymbolId) -> Option<Protocol> {
        self.protocol_traits.get(&symbol).copied()
    }

    /// Returns whether a concrete type satisfies a compiler-derived or
    /// primitive protocol without an explicit user implementation.
    pub(super) fn protocol_primitive_satisfies(&self, protocol: Protocol, ty: Type) -> bool {
        match ty {
            Type::Primitive(primitive) => protocol.primitive_conforms(primitive),
            _ if matches!(protocol, Protocol::Copy | Protocol::Clone) => {
                if protocol == Protocol::Copy {
                    self.info.is_copy_type(ty)
                } else {
                    !ty.is_error()
                        && !ty.is_void()
                        && !self.is_resource_ty(ty)
                        && !self.type_contains_child(ty)
                }
            }
            _ => false,
        }
    }

    /// Allocates (or reuses) the synthesized function implementing a primitive
    /// protocol operation.
    pub(super) fn ensure_protocol_primitive_function(
        &mut self,
        protocol: Protocol,
        receiver: Type,
        op: ProtocolPrimitiveOp,
        span: SourceSpan,
    ) -> SymbolId {
        let key = (protocol, receiver, op);
        if let Some(&symbol) = self.protocol_function_symbols.get(&key) {
            return symbol;
        }
        let symbol = self.next_protocol_symbol();
        let receiver_symbol = self.next_protocol_symbol();
        let (params, return_type) = match op {
            ProtocolPrimitiveOp::Equals | ProtocolPrimitiveOp::LessThan => {
                let other = self.next_protocol_symbol();
                (
                    vec![(other, "other".to_owned(), receiver, ParamMode::Read)],
                    Type::bool(),
                )
            }
            ProtocolPrimitiveOp::Hash => (Vec::new(), Type::int()),
            ProtocolPrimitiveOp::ToText => (Vec::new(), Type::Primitive(Primitive::String)),
        };
        let function = ProtocolPrimitiveFunction {
            symbol,
            receiver: receiver_symbol,
            receiver_type: receiver,
            receiver_mode: ReceiverMode::Value,
            params,
            return_type,
            operation: op,
            span,
        };
        self.protocol_function_symbols.insert(key, symbol);
        self.info.protocol_functions.push(function);
        symbol
    }

    /// Resolves a protocol method target for a concrete primitive receiver,
    /// used during generic instantiation.
    pub(super) fn primitive_protocol_method_symbol(
        &mut self,
        trait_symbol: SymbolId,
        receiver: Type,
        method_name: &str,
        span: SourceSpan,
    ) -> Option<SymbolId> {
        let protocol = self.protocol_trait(trait_symbol)?;
        let Type::Primitive(primitive) = receiver else {
            return None;
        };
        if protocol.method_name() != Some(method_name) || !protocol.primitive_conforms(primitive) {
            return None;
        }
        let op = protocol.method_op()?;
        Some(self.ensure_protocol_primitive_function(protocol, receiver, op, span))
    }

    /// Resolves a method call on a primitive receiver to its protocol method,
    /// synthesizing the method function and returning the same `MethodInfo`
    /// surface as an ordinary trait implementation.
    pub(super) fn protocol_primitive_method(
        &mut self,
        receiver: Type,
        method_name: &str,
        span: SourceSpan,
    ) -> Option<(SymbolId, MethodInfo)> {
        let Type::Primitive(primitive) = receiver else {
            return None;
        };
        let protocol = [
            Protocol::Equatable,
            Protocol::Hashable,
            Protocol::Ordered,
            Protocol::Display,
        ]
        .into_iter()
        .find(|protocol| protocol.method_name() == Some(method_name))?;
        if !protocol.primitive_conforms(primitive) {
            return None;
        }
        let op = protocol.method_op()?;
        let trait_symbol = self.ensure_protocol_trait(protocol.name(), span)?;
        let symbol = self.ensure_protocol_primitive_function(protocol, receiver, op, span);
        let (params, param_modes, param_names) = match op {
            ProtocolPrimitiveOp::Equals | ProtocolPrimitiveOp::LessThan => (
                vec![receiver],
                vec![ParamMode::Read],
                vec!["other".to_owned()],
            ),
            ProtocolPrimitiveOp::Hash | ProtocolPrimitiveOp::ToText => {
                (Vec::new(), Vec::new(), Vec::new())
            }
        };
        let return_type = match op {
            ProtocolPrimitiveOp::Equals | ProtocolPrimitiveOp::LessThan => Type::bool(),
            ProtocolPrimitiveOp::Hash => Type::int(),
            ProtocolPrimitiveOp::ToText => Type::Primitive(Primitive::String),
        };
        Some((
            trait_symbol,
            MethodInfo {
                symbol,
                receiver: Some(ReceiverMode::Value),
                params,
                param_modes,
                param_names,
                return_type,
            },
        ))
    }

    /// Checks one protocol bound for an exact concrete or substituted target.
    pub(super) fn protocol_bound_proof(
        &mut self,
        protocol: Protocol,
        target: Type,
        args: &[Type],
        span: SourceSpan,
    ) -> super::generics::Proof {
        if matches!(protocol, Protocol::Copy | Protocol::Clone) {
            return if self.protocol_primitive_satisfies(protocol, target) {
                super::generics::Proof::Proven
            } else {
                super::generics::Proof::Missing
            };
        }
        if let Type::Primitive(primitive) = target {
            return if protocol.primitive_conforms(primitive) {
                super::generics::Proof::Proven
            } else {
                super::generics::Proof::Missing
            };
        }
        let Some(symbol) = self.ensure_protocol_trait(protocol.name(), span) else {
            return super::generics::Proof::Missing;
        };
        if self.trait_implementations.iter().any(|record| {
            record.trait_symbol == symbol && record.trait_args == args && record.target == target
        }) {
            return super::generics::Proof::Proven;
        }
        match self.generic_implements(target, symbol, args, span) {
            super::generics::Proof::Proven => super::generics::Proof::Proven,
            super::generics::Proof::Limit => super::generics::Proof::Limit,
            super::generics::Proof::Missing => super::generics::Proof::Missing,
        }
    }

    /// Returns whether `ty` satisfies `Display` for `print`/`to_string`.
    pub(super) fn type_implements_display(&mut self, ty: Type, span: SourceSpan) -> bool {
        if ty.is_error() {
            return false;
        }
        if ty.as_primitive().is_some() {
            return Protocol::Display
                .primitive_conforms(ty.as_primitive().expect("checked primitive"));
        }
        let Some(symbol) = self.ensure_protocol_trait("Display", span) else {
            return false;
        };
        if self.trait_implementations.iter().any(|record| {
            record.trait_symbol == symbol && record.trait_args.is_empty() && record.target == ty
        }) {
            return true;
        }
        matches!(
            self.generic_implements(ty, symbol, &[], span),
            super::generics::Proof::Proven
        )
    }

    /// Resolves the `Display` implementation method symbol for `to_text`
    /// during `print`/`to_string` lowering, never another trait's method.
    pub(super) fn resolve_display_method(
        &mut self,
        ty: Type,
        span: SourceSpan,
    ) -> Option<SymbolId> {
        let display = self.ensure_protocol_trait("Display", span)?;
        if let Type::Struct(id) = ty {
            let _ = self.attach_impl_method(id, "to_text", span);
        }
        let candidates = self
            .trait_method_candidates
            .get(&(ty, "to_text".to_owned()))?;
        let mut display_methods = candidates
            .iter()
            .filter(|(trait_symbol, _)| *trait_symbol == display);
        let (_, method) = display_methods.next()?;
        if display_methods.next().is_some() {
            return None;
        }
        Some(method.symbol)
    }

    /// Records the user method target for `print(x)` / `to_string(x)` when
    /// `x` is a non-primitive `Display` value. Primitive values use the
    /// generalized builtin formatting path instead.
    pub(super) fn record_display_builtin(
        &mut self,
        ty: Type,
        call_span: SourceSpan,
        arg_span: SourceSpan,
    ) -> bool {
        if ty.is_error() {
            return true;
        }
        if let Some(primitive) = ty.as_primitive() {
            return Protocol::Display.primitive_conforms(primitive);
        }
        if !self.type_implements_display(ty, arg_span) {
            return false;
        }
        if let Some(symbol) = self.resolve_display_method(ty, arg_span) {
            self.info.record_display_target(call_span, symbol);
            true
        } else {
            false
        }
    }
}
