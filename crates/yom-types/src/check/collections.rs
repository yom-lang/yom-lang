//! Stage 5 collection checking (ADR-040).
//!
//! `List[T]`, `Map[K, V]` and `Set[T]` are compiler-known generic handle
//! types. Concrete applications intern one synthetic nominal struct symbol
//! carrying `CollectionInfo`; operations are resolved here onto the explicit
//! `CollectionOp` table and lowered through ordinary HIR/MIR call machinery.

use super::generics::Proof;
use super::*;

/// Resolved signature of one compiler-provided collection method.
struct CollectionMethodSig {
    op: CollectionOp,
    receiver_mode: ParamMode,
    params: Vec<(ParamMode, Type, &'static str)>,
    result: Type,
    hash_method: Option<SymbolId>,
    equals_method: Option<SymbolId>,
    copy_a: bool,
    copy_b: bool,
}

impl TypeChecker<'_, '_> {
    /// Returns whether `ty` is a compiler-known collection type.
    pub(super) fn collection_info_of(&self, ty: Type) -> Option<CollectionInfo> {
        match ty {
            Type::Struct(symbol) => self.info.collection_info(symbol).cloned(),
            _ => None,
        }
    }

    /// Interns one concrete collection specialization as a synthetic handle
    /// struct with `CollectionInfo` metadata and fixed 8-byte handle layout.
    pub(super) fn intern_collection(
        &mut self,
        kind: CollectionKind,
        arguments: Vec<Type>,
        span: SourceSpan,
    ) -> Type {
        for (index, argument) in arguments.iter().copied().enumerate() {
            if argument.is_error() {
                return Type::Error;
            }
            if argument.is_void() {
                self.error(
                    DiagnosticCode::UNKNOWN_TYPE,
                    format!("`{}` type arguments cannot be `void`", kind.name()),
                    span,
                );
                return Type::Error;
            }
            if self.is_resource_ty(argument) {
                let context = match (kind, index) {
                    (CollectionKind::Map, 0) => "a Map key",
                    (CollectionKind::Map, _) => "a Map value",
                    _ => "a collection element",
                };
                self.error_resource_storage(argument, span, context);
                return Type::Error;
            }
        }
        let key = (kind, arguments.clone());
        if let Some(&symbol) = self.collection_intern.get(&key) {
            return Type::Struct(symbol);
        }
        let name = CollectionInfo {
            kind,
            arguments: arguments.clone(),
        }
        .display_name(|ty| self.display_with_nominal(ty));
        let symbol = SymbolId::from_index(self.next_synthetic);
        self.next_synthetic += 1;
        let info = CollectionInfo { kind, arguments };
        self.collection_intern.insert(key, symbol);
        self.nominal_names.insert(symbol, name.clone());
        self.info.structs.push(StructInfo {
            template: None,
            symbol,
            name,
            fields: Vec::new(),
            methods: HashMap::new(),
            has_invariants: false,
            is_resource: false,
            close_symbol: None,
            copyable: false,
            collection: Some(info.clone()),
            layout: HANDLE_LAYOUT,
        });
        if kind.requires_hashable_key() {
            self.pending_collection_bounds.push((info, span));
        }
        Type::Struct(symbol)
    }

    /// Validates `Hashable` for every interned `Map`/`Set` key that has not
    /// yet been checked. Called once trait/implementation tables are complete
    /// and again after bodies, since later local annotations may intern more.
    pub(super) fn validate_pending_collection_bounds(&mut self) {
        let pending = std::mem::take(&mut self.pending_collection_bounds);
        for (info, span) in pending {
            let key_ty = match info.arguments.first().copied() {
                Some(ty) => ty,
                None => continue,
            };
            if key_ty.is_error() {
                continue;
            }
            let proved = matches!(
                self.protocol_bound_proof(Protocol::Hashable, key_ty, &[], span),
                Proof::Proven
            );
            if !proved {
                let key_display = self.display_type(key_ty);
                let role = match info.kind {
                    CollectionKind::Map => "Map key",
                    CollectionKind::Set => "Set element",
                    CollectionKind::List => continue,
                };
                self.error(
                    DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                    format!(
                        "`{key_display}` does not satisfy protocol bound `Hashable` required for a {role}; implement `Hashable` (and its `Equatable` supertrait) or use a different type"
                    ),
                    span,
                );
            }
        }
    }

    /// Infers a collection constructor call `List[T]()`, `Map[K, V]()` or
    /// `Set[T]()`; the type arguments may also come from the expected type.
    pub(super) fn infer_collection_constructor(
        &mut self,
        kind: CollectionKind,
        callee: &Expr,
        type_args: Option<&[TypeExpr]>,
        args: &[Expr],
        span: SourceSpan,
        expected: Option<Type>,
    ) -> Type {
        self.info.record_expr(callee.span, Type::Error);
        let mut types = None;
        if let Some(explicit) = type_args {
            if explicit.len() != kind.arity() {
                for arg in explicit {
                    let _ = self.resolve_type(arg, false);
                }
                self.error(
                    DiagnosticCode::INVALID_GENERIC,
                    format!(
                        "`{}` expects {} type argument(s), found {}",
                        kind.name(),
                        kind.arity(),
                        explicit.len()
                    ),
                    span,
                );
            } else {
                let resolved: Vec<Type> = explicit
                    .iter()
                    .map(|arg| self.resolve_type(arg, false))
                    .collect();
                if !resolved.iter().any(|ty| ty.is_error()) {
                    let mut storage_failed = false;
                    for (index, ty) in resolved.iter().enumerate() {
                        if self.is_resource_ty(*ty) {
                            let context = match (kind, index) {
                                (CollectionKind::Map, 0) => "a Map key",
                                (CollectionKind::Map, _) => "a Map value",
                                _ => "a collection element",
                            };
                            self.error_resource_storage(*ty, explicit[index].span, context);
                            storage_failed = true;
                        }
                    }
                    if !storage_failed {
                        types = Some(resolved);
                    }
                }
            }
        }
        let expected_collection = expected.and_then(|ty| self.collection_info_of(ty));
        if let Some(expected_info) = expected_collection.as_ref()
            && expected_info.kind == kind
            && types.is_none()
        {
            types = Some(expected_info.arguments.clone());
        }
        if !args.is_empty() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{}` constructor takes no arguments, found {}",
                    kind.name(),
                    args.len()
                ),
                span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Type::Error;
        }
        let Some(types) = types else {
            if expected_collection.is_none() {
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
                    span,
                );
            }
            return Type::Error;
        };
        let result = self.intern_collection(kind, types.clone(), span);
        if result.is_error() {
            return Type::Error;
        }
        if let Some(expected) = expected
            && expected != result
        {
            let expected_display = self.display_type(expected);
            let actual_display = self.display_type(result);
            self.error(
                DiagnosticCode::TYPE_MISMATCH,
                format!("expected `{expected_display}`, found `{actual_display}`"),
                span,
            );
            return Type::Error;
        }
        self.info.collection_calls.push((
            span,
            CollectionCallInfo {
                op: CollectionOp::New,
                result,
                hash_method: None,
                equals_method: None,
                copy_a: false,
                copy_b: false,
            },
        ));
        result
    }

    /// Resolves the concrete/synthetic method symbol for a protocol trait on
    /// `ty`, without emitting diagnostics when no implementation is present.
    pub(super) fn resolve_protocol_method_symbol(
        &mut self,
        protocol: Protocol,
        ty: Type,
        method: &str,
        span: SourceSpan,
    ) -> Option<SymbolId> {
        if ty.is_error() {
            return None;
        }
        if let Type::Primitive(primitive) = ty {
            if !protocol.primitive_conforms(primitive) {
                return None;
            }
            let op = protocol.method_op()?;
            let _ = self.ensure_protocol_trait(protocol.name(), span);
            return Some(self.ensure_protocol_primitive_function(protocol, ty, op, span));
        }
        let trait_symbol = self.ensure_protocol_trait(protocol.name(), span)?;
        if let Type::Struct(id) = ty {
            let _ = self.attach_impl_method(id, method, span);
        }
        let candidates = self.trait_method_candidates.get(&(ty, method.to_owned()))?;
        let mut matching = candidates
            .iter()
            .filter(|(candidate_trait, _)| *candidate_trait == trait_symbol);
        let (_, method_info) = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        Some(method_info.symbol)
    }

    fn require_protocol_bound(
        &mut self,
        protocol: Protocol,
        ty: Type,
        method: &str,
        owner: &str,
        span: SourceSpan,
    ) -> Option<SymbolId> {
        if ty.is_error() {
            return None;
        }
        if !matches!(
            self.protocol_bound_proof(protocol, ty, &[], span),
            Proof::Proven
        ) {
            let display = self.display_type(ty);
            self.error(
                DiagnosticCode::TRAIT_BOUND_NOT_SATISFIED,
                format!(
                    "`{owner}` requires `{display}` to satisfy protocol bound `{}`; add the bound or implement `{}` for `{display}`",
                    protocol.name(),
                    protocol.name()
                ),
                span,
            );
            return None;
        }
        self.resolve_protocol_method_symbol(protocol, ty, method, span)
    }

    fn collection_signature(
        &mut self,
        info: &CollectionInfo,
        method: &str,
        span: SourceSpan,
    ) -> Option<CollectionMethodSig> {
        let key_or_element = info.arguments.first().copied();
        let value = info.value();
        let element_copy = info.element().is_some_and(|ty| self.info.is_copy_type(ty));
        let key_copy = info.key().is_some_and(|ty| self.info.is_copy_type(ty));
        let value_copy = info.value().is_some_and(|ty| self.info.is_copy_type(ty));
        let take_mode = |copy: bool| {
            if copy {
                ParamMode::Read
            } else {
                ParamMode::Take
            }
        };
        let read = |params: Vec<(Type, &'static str)>| {
            params
                .into_iter()
                .map(|(ty, name)| (ParamMode::Read, ty, name))
                .collect::<Vec<_>>()
        };
        let signature = |op: CollectionOp,
                         receiver_mode: ParamMode,
                         params: Vec<(ParamMode, Type, &'static str)>,
                         result: Type| CollectionMethodSig {
            op,
            receiver_mode,
            params,
            result,
            hash_method: None,
            equals_method: None,
            copy_a: match info.kind {
                CollectionKind::List | CollectionKind::Set => element_copy,
                CollectionKind::Map => key_copy,
            },
            copy_b: info.kind == CollectionKind::Map && value_copy,
        };
        let (op, receiver_mode, params, result) = match (info.kind, method) {
            (CollectionKind::List, "len") => {
                (CollectionOp::Len, ParamMode::Read, Vec::new(), Type::int())
            }
            (CollectionKind::List, "is_empty") => (
                CollectionOp::IsEmpty,
                ParamMode::Read,
                Vec::new(),
                Type::bool(),
            ),
            (CollectionKind::List, "clear") => (
                CollectionOp::Clear,
                ParamMode::MutReceiver,
                Vec::new(),
                Type::void(),
            ),
            (CollectionKind::List, "push") => {
                let element = key_or_element?;
                (
                    CollectionOp::ListPush,
                    ParamMode::MutReceiver,
                    vec![(take_mode(element_copy), element, "value")],
                    Type::void(),
                )
            }
            (CollectionKind::List, "pop") => {
                let element = key_or_element?;
                let result = self.intern_option(element, span);
                if result.is_error() {
                    return None;
                }
                (
                    CollectionOp::ListPop,
                    ParamMode::MutReceiver,
                    Vec::new(),
                    result,
                )
            }
            (CollectionKind::List, "remove_at") => {
                let element = key_or_element?;
                let result = self.intern_option(element, span);
                if result.is_error() {
                    return None;
                }
                (
                    CollectionOp::ListRemoveAt,
                    ParamMode::MutReceiver,
                    read(vec![(Type::int(), "index")]),
                    result,
                )
            }
            (CollectionKind::List, "insert") => {
                let element = key_or_element?;
                let mut params = read(vec![(Type::int(), "index")]);
                params.push((take_mode(element_copy), element, "value"));
                (
                    CollectionOp::ListInsert,
                    ParamMode::MutReceiver,
                    params,
                    Type::bool(),
                )
            }
            (CollectionKind::List, "get_copy") => {
                let element = key_or_element?;
                let _ = self.require_protocol_bound(
                    Protocol::Copy,
                    element,
                    "clone",
                    "List.get_copy",
                    span,
                );
                let result = self.intern_option(element, span);
                if result.is_error() {
                    return None;
                }
                (
                    CollectionOp::ListGetCopy,
                    ParamMode::Read,
                    read(vec![(Type::int(), "index")]),
                    result,
                )
            }
            (CollectionKind::List, "set_copy") => {
                let element = key_or_element?;
                let _ = self.require_protocol_bound(
                    Protocol::Copy,
                    element,
                    "clone",
                    "List.set_copy",
                    span,
                );
                (
                    CollectionOp::ListSetCopy,
                    ParamMode::MutReceiver,
                    read(vec![(Type::int(), "index"), (element, "value")]),
                    Type::bool(),
                )
            }
            (CollectionKind::List, "contains") => {
                let element = key_or_element?;
                let equals = self.require_protocol_bound(
                    Protocol::Equatable,
                    element,
                    "equals",
                    "List.contains",
                    span,
                );
                let mut sig = signature(
                    CollectionOp::ListContains,
                    ParamMode::Read,
                    read(vec![(element, "value")]),
                    Type::bool(),
                );
                sig.equals_method = equals;
                return Some(sig);
            }
            (CollectionKind::Map, "len") => {
                (CollectionOp::Len, ParamMode::Read, Vec::new(), Type::int())
            }
            (CollectionKind::Map, "is_empty") => (
                CollectionOp::IsEmpty,
                ParamMode::Read,
                Vec::new(),
                Type::bool(),
            ),
            (CollectionKind::Map, "clear") => (
                CollectionOp::Clear,
                ParamMode::MutReceiver,
                Vec::new(),
                Type::void(),
            ),
            (CollectionKind::Map, "insert") => {
                let key = info.key()?;
                let value = value?;
                let result = self.intern_option(value, span);
                if result.is_error() {
                    return None;
                }
                let params = vec![
                    (take_mode(key_copy), key, "key"),
                    (take_mode(value_copy), value, "value"),
                ];
                let mut sig = signature(
                    CollectionOp::MapInsert,
                    ParamMode::MutReceiver,
                    params,
                    result,
                );
                sig.copy_a = key_copy;
                sig.copy_b = value_copy;
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, key, "hash", span);
                sig.equals_method =
                    self.resolve_protocol_method_symbol(Protocol::Equatable, key, "equals", span);
                return Some(sig);
            }
            (CollectionKind::Map, "remove") => {
                let key = info.key()?;
                let value = value?;
                let result = self.intern_option(value, span);
                if result.is_error() {
                    return None;
                }
                let mut sig = signature(
                    CollectionOp::MapRemove,
                    ParamMode::MutReceiver,
                    vec![(take_mode(key_copy), key, "key")],
                    result,
                );
                sig.copy_a = key_copy;
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, key, "hash", span);
                sig.equals_method =
                    self.resolve_protocol_method_symbol(Protocol::Equatable, key, "equals", span);
                return Some(sig);
            }
            (CollectionKind::Map, "contains_key") => {
                let key = info.key()?;
                let mut sig = signature(
                    CollectionOp::MapContainsKey,
                    ParamMode::Read,
                    read(vec![(key, "key")]),
                    Type::bool(),
                );
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, key, "hash", span);
                sig.equals_method =
                    self.resolve_protocol_method_symbol(Protocol::Equatable, key, "equals", span);
                return Some(sig);
            }
            (CollectionKind::Map, "get_copy") => {
                let key = info.key()?;
                let value = value?;
                let _ = self.require_protocol_bound(
                    Protocol::Copy,
                    value,
                    "clone",
                    "Map.get_copy",
                    span,
                );
                let result = self.intern_option(value, span);
                if result.is_error() {
                    return None;
                }
                let mut sig = signature(
                    CollectionOp::MapGetCopy,
                    ParamMode::Read,
                    read(vec![(key, "key")]),
                    result,
                );
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, key, "hash", span);
                sig.equals_method =
                    self.resolve_protocol_method_symbol(Protocol::Equatable, key, "equals", span);
                return Some(sig);
            }
            (CollectionKind::Set, "len") => {
                (CollectionOp::Len, ParamMode::Read, Vec::new(), Type::int())
            }
            (CollectionKind::Set, "is_empty") => (
                CollectionOp::IsEmpty,
                ParamMode::Read,
                Vec::new(),
                Type::bool(),
            ),
            (CollectionKind::Set, "clear") => (
                CollectionOp::Clear,
                ParamMode::MutReceiver,
                Vec::new(),
                Type::void(),
            ),
            (CollectionKind::Set, "insert") => {
                let element = key_or_element?;
                let mut sig = signature(
                    CollectionOp::SetInsert,
                    ParamMode::MutReceiver,
                    vec![(take_mode(element_copy), element, "value")],
                    Type::bool(),
                );
                sig.copy_a = element_copy;
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, element, "hash", span);
                sig.equals_method = self.resolve_protocol_method_symbol(
                    Protocol::Equatable,
                    element,
                    "equals",
                    span,
                );
                return Some(sig);
            }
            (CollectionKind::Set, "remove") => {
                let element = key_or_element?;
                let result = self.intern_option(element, span);
                if result.is_error() {
                    return None;
                }
                let mut sig = signature(
                    CollectionOp::SetRemove,
                    ParamMode::MutReceiver,
                    vec![(take_mode(element_copy), element, "value")],
                    result,
                );
                sig.copy_a = element_copy;
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, element, "hash", span);
                sig.equals_method = self.resolve_protocol_method_symbol(
                    Protocol::Equatable,
                    element,
                    "equals",
                    span,
                );
                return Some(sig);
            }
            (CollectionKind::Set, "contains") => {
                let element = key_or_element?;
                let mut sig = signature(
                    CollectionOp::SetContains,
                    ParamMode::Read,
                    read(vec![(element, "value")]),
                    Type::bool(),
                );
                sig.hash_method =
                    self.resolve_protocol_method_symbol(Protocol::Hashable, element, "hash", span);
                sig.equals_method = self.resolve_protocol_method_symbol(
                    Protocol::Equatable,
                    element,
                    "equals",
                    span,
                );
                return Some(sig);
            }
            _ => return None,
        };
        Some(signature(op, receiver_mode, params, result))
    }

    /// Checks a method call on a collection receiver and records its resolved
    /// operation for HIR lowering.
    pub(super) fn infer_collection_method_call(
        &mut self,
        object: &Expr,
        object_ty: Type,
        field: &Ident,
        args: &[Expr],
        span: SourceSpan,
    ) -> Type {
        let Some(info) = self.collection_info_of(object_ty) else {
            return Type::Error;
        };
        let Some(sig) = self.collection_signature(&info, &field.name, span) else {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "`{}` has no method `{}`",
                    self.display_type(object_ty),
                    field.name
                ),
                field.span,
            );
            for arg in args {
                let _ = self.infer_expr(arg, None);
            }
            return Type::Error;
        };
        if sig.receiver_mode == ParamMode::MutReceiver {
            let _ = self.check_expr_root_access(object, true, span);
            let protected = self.report_protected_mutation(object);
            if !protected && !self.is_mutable_lvalue(object) {
                self.error(
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    format!(
                        "cannot call mutating method `{}` on an immutable receiver",
                        field.name
                    ),
                    span,
                );
            }
        }
        if args.len() != sig.params.len() {
            self.error(
                DiagnosticCode::INVALID_CALL,
                format!(
                    "method `{}` expects {} argument(s), found {}",
                    field.name,
                    sig.params.len(),
                    args.len()
                ),
                span,
            );
        }
        for (index, arg) in args.iter().enumerate() {
            let Some((mode, expected_ty, param_name)) = sig.params.get(index).copied() else {
                let _ = self.infer_expr(arg, None);
                continue;
            };
            self.check_call_argument(arg, mode, Some(expected_ty), param_name, &field.name);
        }
        let result = sig.result;
        if result.is_error() {
            return Type::Error;
        }
        self.info.collection_calls.push((
            span,
            CollectionCallInfo {
                op: sig.op,
                result,
                hash_method: sig.hash_method,
                equals_method: sig.equals_method,
                copy_a: sig.copy_a,
                copy_b: sig.copy_b,
            },
        ));
        result
    }

    /// Builds concrete call metadata for a collection operation after a
    /// generic template has been substituted with concrete type arguments.
    pub(super) fn concrete_collection_call_info(
        &mut self,
        collection_ty: Type,
        info: &CollectionInfo,
        op: CollectionOp,
        span: SourceSpan,
    ) -> Option<CollectionCallInfo> {
        let element = info.element();
        let key = info.key();
        let value = info.value();
        let element_copy = element.is_some_and(|ty| self.info.is_copy_type(ty));
        let key_copy = key.is_some_and(|ty| self.info.is_copy_type(ty));
        let value_copy = value.is_some_and(|ty| self.info.is_copy_type(ty));
        let (copy_a, copy_b) = if op == CollectionOp::New {
            (false, false)
        } else {
            match info.kind {
                CollectionKind::List | CollectionKind::Set => (element_copy, false),
                CollectionKind::Map => (key_copy, value_copy),
            }
        };
        let option_of = |this: &mut Self, ty: Type| {
            let ty = this.intern_option(ty, span);
            (!ty.is_error()).then_some(ty)
        };
        let result = match op {
            CollectionOp::New => collection_ty,
            CollectionOp::Len => Type::int(),
            CollectionOp::IsEmpty => Type::bool(),
            CollectionOp::Clear | CollectionOp::ListPush => Type::void(),
            CollectionOp::ListPop | CollectionOp::ListRemoveAt | CollectionOp::ListGetCopy => {
                option_of(self, element?)?
            }
            CollectionOp::ListInsert | CollectionOp::ListSetCopy => Type::bool(),
            CollectionOp::ListContains | CollectionOp::MapContainsKey => Type::bool(),
            CollectionOp::MapInsert | CollectionOp::MapRemove | CollectionOp::MapGetCopy => {
                option_of(self, value?)?
            }
            CollectionOp::SetInsert | CollectionOp::SetContains => Type::bool(),
            CollectionOp::SetRemove => option_of(self, element?)?,
        };
        let keyed = match info.kind {
            CollectionKind::Map => key,
            CollectionKind::List | CollectionKind::Set => element,
        };
        let hash_method = if op.needs_hash() {
            Some(self.resolve_protocol_method_symbol(Protocol::Hashable, keyed?, "hash", span)?)
        } else {
            None
        };
        let equals_method = if op.needs_equals() {
            Some(self.resolve_protocol_method_symbol(
                Protocol::Equatable,
                keyed?,
                "equals",
                span,
            )?)
        } else {
            None
        };
        Some(CollectionCallInfo {
            op,
            result,
            hash_method,
            equals_method,
            copy_a,
            copy_b,
        })
    }
}
