//! MIR verification for compiler-provided collection operations (ADR-040).

use super::*;
use yom_types::{CollectionInfo, CollectionKind, CollectionOp};

impl Verifier {
    pub(super) fn collection_info_of_type(&self, ty: Type) -> Option<CollectionInfo> {
        let Type::Struct(symbol) = ty else {
            return None;
        };
        self.structs
            .get(&symbol)
            .and_then(|structure| structure.collection.clone())
    }

    fn check_option_shell(&mut self, dest_ty: Type, payload: Type, span: SourceSpan, op: &str) {
        let Type::Enum(symbol) = dest_ty else {
            self.error(
                span,
                format!("`{op}` destination must be `Option[T]`, found `{dest_ty}`"),
            );
            return;
        };
        let Some(enumeration) = self.enums.get(&symbol).cloned() else {
            self.error(span, format!("`{op}` destination enum {symbol} is missing"));
            return;
        };
        // A user enum that structurally resembles `None`/`Some` is not the
        // compiler-known specialization interned by `intern_option`; its
        // MIR name is unqualified or carries the `user.` namespace prefix.
        if !enumeration.name.starts_with("Option[")
            || !enumeration.name.ends_with(']')
            || enumeration.name.starts_with("user.")
        {
            self.error(
                span,
                format!(
                    "`{op}` destination enum `{}` is not a compiler-known canonical `Option[...]` shell",
                    enumeration.name
                ),
            );
            return;
        }
        let none = enumeration.variants.iter().find(|v| v.name == "None");
        let some = enumeration.variants.iter().find(|v| v.name == "Some");
        let valid = none
            .is_some_and(|variant| variant.discriminant == 0 && variant.payload.is_empty())
            && some.is_some_and(|variant| {
                variant.discriminant == 1
                    && variant.payload.len() == 1
                    && variant.payload[0].ty == payload
            });
        if !valid {
            self.error(
                span,
                format!(
                    "`{op}` destination `{dest_ty}` is not the canonical `Option[{payload}]` shell"
                ),
            );
        }
    }

    fn check_collection_callback(
        &mut self,
        symbol: SymbolId,
        arg_types: &[Type],
        return_type: Type,
        span: SourceSpan,
        op: &str,
        role: &str,
    ) {
        let Some(signature) = self.signatures.get(&symbol).cloned() else {
            self.error(
                span,
                format!("`{op}` {role} method symbol {symbol} is not a function"),
            );
            return;
        };
        if signature.params != arg_types
            || !signature
                .param_modes
                .iter()
                .all(|mode| *mode == ParamMode::Read)
            || signature.return_type != return_type
        {
            self.error(
                span,
                format!(
                    "`{op}` {role} method `{}` has an incompatible callback signature",
                    signature.name
                ),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn verify_collection_call(
        &mut self,
        function: &MirFunction,
        dest: Option<LocalId>,
        op: CollectionOp,
        hash: Option<SymbolId>,
        equals: Option<SymbolId>,
        copy_a: bool,
        copy_b: bool,
        args: &[Operand],
        span: SourceSpan,
        initialized: Option<&[LocalFlow]>,
    ) {
        let modes = op.modes_with(copy_a, copy_b);
        if op == CollectionOp::New {
            if !args.is_empty() {
                self.error(span, "collection constructor takes no arguments");
            }
            if hash.is_some() || equals.is_some() {
                self.error(span, "collection constructor must not carry callbacks");
            }
            if copy_a || copy_b {
                self.error(
                    span,
                    "collection constructor must not carry copy slot flags",
                );
            }
            let Some(dest) = dest else {
                self.error(span, "collection constructor requires a destination");
                return;
            };
            let Some(dest_ty) = self.local_type(function, dest, span) else {
                return;
            };
            if self.collection_info_of_type(dest_ty).is_none() {
                self.error(
                    span,
                    format!("collection constructor destination `{dest_ty}` is not a collection"),
                );
                return;
            }
            return;
        }
        if args.len() != modes.len() {
            self.error(
                span,
                format!(
                    "`{}` expects {} argument(s) including its receiver, found {}",
                    op.method_name().unwrap_or("<collection>"),
                    modes.len(),
                    args.len()
                ),
            );
            return;
        }
        let Some(Operand::Local(receiver_local)) = args.first() else {
            self.error(span, "collection operation requires a local receiver");
            return;
        };
        self.check_use_state(*receiver_local, initialized, span, "collection receiver");
        self.check_value_complete(
            function,
            &Operand::Local(*receiver_local),
            initialized,
            span,
            "collection receiver",
        );
        let Some(receiver_ty) = self.local_type(function, *receiver_local, span) else {
            return;
        };
        let Some(info) = self.collection_info_of_type(receiver_ty) else {
            self.error(
                span,
                format!("collection receiver `{receiver_ty}` is not a collection"),
            );
            return;
        };
        if !op.accepts_kind(info.kind) {
            self.error(
                span,
                format!(
                    "`{}` operation does not accept receiver `{receiver_ty}`",
                    op.method_name().unwrap_or("<collection>")
                ),
            );
            return;
        }
        if info.arguments.len() != info.kind.arity() {
            self.error(
                span,
                "collection metadata has the wrong type argument count",
            );
            return;
        }
        let element = info.element();
        let key = info.key();
        let value = info.value();
        let first_slot = match info.kind {
            CollectionKind::List | CollectionKind::Set => element,
            CollectionKind::Map => key,
        };
        let expect_copy_a = first_slot.is_some_and(|ty| {
            let mut visiting = HashSet::new();
            self.mir_copyable(ty, &mut visiting)
        });
        let expect_copy_b = info.kind == CollectionKind::Map
            && value.is_some_and(|ty| {
                let mut visiting = HashSet::new();
                self.mir_copyable(ty, &mut visiting)
            });
        if copy_a != expect_copy_a {
            if copy_a {
                self.error(span, "collection copy slot must have a Copy type");
            } else {
                self.error(
                    span,
                    "collection copy_a slot must be true for a Copy element or key type",
                );
            }
        }
        if info.kind != CollectionKind::Map && copy_b {
            self.error(span, "only Map operations accept a copy_b value slot flag");
        } else if copy_b != expect_copy_b {
            if copy_b {
                self.error(span, "Map copy value slot must have a Copy type");
            } else {
                self.error(
                    span,
                    "collection copy_b slot must be true for a Copy Map value type",
                );
            }
        }
        let expected_args: Vec<(Type, &'static str)> = match op {
            CollectionOp::Len | CollectionOp::IsEmpty | CollectionOp::Clear => Vec::new(),
            CollectionOp::ListPush => vec![(element.unwrap_or(Type::Error), "value")],
            CollectionOp::ListPop => Vec::new(),
            CollectionOp::ListRemoveAt => vec![(Type::int(), "index")],
            CollectionOp::ListInsert => vec![
                (Type::int(), "index"),
                (element.unwrap_or(Type::Error), "value"),
            ],
            CollectionOp::ListGetCopy => vec![(Type::int(), "index")],
            CollectionOp::ListSetCopy => vec![
                (Type::int(), "index"),
                (element.unwrap_or(Type::Error), "value"),
            ],
            CollectionOp::ListContains => vec![(element.unwrap_or(Type::Error), "value")],
            CollectionOp::MapInsert => vec![
                (key.unwrap_or(Type::Error), "key"),
                (value.unwrap_or(Type::Error), "value"),
            ],
            CollectionOp::MapRemove | CollectionOp::MapContainsKey | CollectionOp::MapGetCopy => {
                vec![(key.unwrap_or(Type::Error), "key")]
            }
            CollectionOp::SetInsert | CollectionOp::SetRemove | CollectionOp::SetContains => {
                vec![(element.unwrap_or(Type::Error), "value")]
            }
            CollectionOp::New => Vec::new(),
        };
        // Receiver mode metadata consistency mirrors ordinary user calls.
        if modes.first() == Some(&ParamMode::MutReceiver)
            && let Some(entry) = function.locals.get(receiver_local.index())
        {
            if self.read_loop_bindings.contains(receiver_local) {
                self.error(
                    span,
                    format!(
                        "cannot call mutating collection method on read-only iteration binding {receiver_local}"
                    ),
                );
            } else if entry.is_param && !entry.param_mode.is_exclusive() {
                self.error(
                    span,
                    format!(
                        "cannot call mutating collection method through read-only parameter local {receiver_local}"
                    ),
                );
            } else if !entry.is_param && !entry.is_borrowed && !entry.mutable {
                self.error(
                    span,
                    format!(
                        "cannot call mutating collection method on immutable local {receiver_local}"
                    ),
                );
            }
        }
        if let Some(dest) = dest
            && *receiver_local == dest
        {
            self.error(span, "collection call destination aliases its receiver");
        }
        for (index, ((arg, (expected_ty, _name)), mode)) in args
            .iter()
            .skip(1)
            .zip(&expected_args)
            .zip(modes.iter().skip(1))
            .enumerate()
        {
            let label = format!("collection {} argument", op.method_name().unwrap_or("<op>"));
            self.check_operand(function, arg, *expected_ty, initialized, span, &label);
            self.check_value_complete(function, arg, initialized, span, &label);
            if *mode == ParamMode::Take {
                match arg {
                    Operand::Local(local) => {
                        if let Some(entry) = function.locals.get(local.index()) {
                            if entry.is_borrowed {
                                self.error(
                                    span,
                                    format!(
                                        "collection {} argument {} moves borrowed local {local}",
                                        op.method_name().unwrap_or("<op>"),
                                        index + 1
                                    ),
                                );
                            } else if entry.is_param && entry.param_mode != ParamMode::Take {
                                self.error(
                                    span,
                                    format!(
                                        "collection {} argument {} moves read-only parameter local {local}",
                                        op.method_name().unwrap_or("<op>"),
                                        index + 1
                                    ),
                                );
                            }
                        }
                        if dest == Some(*local) {
                            self.error(
                                span,
                                "collection call destination aliases a moved argument",
                            );
                        }
                    }
                    Operand::Const(_) => {
                        self.error(span, "collection take argument must be a local binding")
                    }
                }
            }
        }
        // Duplicate operands are safe only when every appearance is shared.
        for (a, left) in args.iter().enumerate() {
            for (b, right) in args.iter().enumerate().skip(a + 1) {
                if left == right && (modes[a] != ParamMode::Read || modes[b] != ParamMode::Read) {
                    self.error(
                        span,
                        format!(
                            "collection call repeats exclusive local argument in positions {a} and {b}"
                        ),
                    );
                }
            }
        }
        match op {
            CollectionOp::ListGetCopy | CollectionOp::ListSetCopy => {
                if let Some(element) = element {
                    let mut visiting = HashSet::new();
                    if !self.mir_copyable(element, &mut visiting) {
                        self.error(
                            span,
                            "collection copy operation requires a Copy element type",
                        );
                    }
                }
            }
            CollectionOp::MapGetCopy => {
                if let Some(value) = value {
                    let mut visiting = HashSet::new();
                    if !self.mir_copyable(value, &mut visiting) {
                        self.error(span, "Map.get_copy requires a Copy value type");
                    }
                }
            }
            _ => {}
        }
        let callback_key = match info.kind {
            CollectionKind::List => element,
            CollectionKind::Map | CollectionKind::Set => key.or(element),
        };
        if op.needs_hash() {
            match hash {
                Some(symbol) => {
                    let key_ty = callback_key.unwrap_or(Type::Error);
                    self.check_collection_callback(
                        symbol,
                        &[key_ty],
                        Type::int(),
                        span,
                        op.method_name().unwrap_or("<op>"),
                        "hash",
                    );
                }
                None => self.error(
                    span,
                    format!(
                        "`{}` requires a resolved hash method",
                        op.method_name().unwrap_or("<op>")
                    ),
                ),
            }
        } else if hash.is_some() {
            self.error(span, "collection operation does not accept a hash callback");
        }
        if op.needs_equals() {
            match equals {
                Some(symbol) => {
                    let eq_ty = callback_key.unwrap_or(Type::Error);
                    self.check_collection_callback(
                        symbol,
                        &[eq_ty, eq_ty],
                        Type::bool(),
                        span,
                        op.method_name().unwrap_or("<op>"),
                        "equals",
                    );
                }
                None => self.error(
                    span,
                    format!(
                        "`{}` requires a resolved equals method",
                        op.method_name().unwrap_or("<op>")
                    ),
                ),
            }
        } else if equals.is_some() {
            self.error(
                span,
                "collection operation does not accept an equals callback",
            );
        }
        let expect_dest = |verifier: &mut Self, expected: Type, op_name: &str| match dest {
            Some(dest) => {
                if let Some(dest_ty) = verifier.local_type(function, dest, span)
                    && dest_ty != expected
                {
                    verifier.error(
                        span,
                        format!("`{op_name}` destination must be `{expected}`, found `{dest_ty}`"),
                    );
                }
            }
            None => verifier.error(span, format!("`{op_name}` requires a destination")),
        };
        match op {
            CollectionOp::Len => expect_dest(self, Type::int(), "collection.len"),
            CollectionOp::IsEmpty
            | CollectionOp::ListInsert
            | CollectionOp::ListSetCopy
            | CollectionOp::ListContains
            | CollectionOp::MapContainsKey
            | CollectionOp::SetInsert
            | CollectionOp::SetContains => expect_dest(self, Type::bool(), "collection method"),
            CollectionOp::Clear | CollectionOp::ListPush => {
                if dest.is_some() {
                    self.error(
                        span,
                        "collection operation returns void but has a destination",
                    );
                }
            }
            CollectionOp::ListPop
            | CollectionOp::ListRemoveAt
            | CollectionOp::ListGetCopy
            | CollectionOp::MapInsert
            | CollectionOp::MapRemove
            | CollectionOp::MapGetCopy
            | CollectionOp::SetRemove => {
                let payload = match op {
                    CollectionOp::MapInsert
                    | CollectionOp::MapRemove
                    | CollectionOp::MapGetCopy => value.unwrap_or(Type::Error),
                    _ => element.unwrap_or(Type::Error),
                };
                match dest {
                    Some(dest) => {
                        if let Some(dest_ty) = self.local_type(function, dest, span) {
                            self.check_option_shell(
                                dest_ty,
                                payload,
                                span,
                                op.method_name().unwrap_or("collection method"),
                            );
                        }
                    }
                    None => self.error(
                        span,
                        format!(
                            "`{}` requires an Option destination",
                            op.method_name().unwrap_or("collection method")
                        ),
                    ),
                }
            }
            CollectionOp::New => {}
        }
    }
}
