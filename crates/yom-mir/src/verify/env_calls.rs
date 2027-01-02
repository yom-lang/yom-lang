//! Trusted `std.env`/`std.fs`/`std.json`/`std.process` operation
//! descriptors and canonical-shape tables for the MIR verifier
//! (ADR-029, argument-bindings checkpoint, the P5.11/P5.13
//! production integration — `get`, `read_text` and `write_text`
//! join the five argument operations — the P5.15 production JSON
//! integration of ADR-030/D-A4-3, whose eight read-only JSON
//! operations join them, the production process integration
//! of ADR-029 / `process-host.md`, whose six read-only process
//! operations join them, and the interactive child operations
//! of ADR-031 — `spawn`, `pump`, the two chunk accessors,
//! `close_stdin`, `exited`, `done`, `finish`, `cancel` and
//! `stdin_closed`, appended after the six — thirty-two in all).
//!
//! The parameter modes and canonical signature come from the one
//! descriptor table in `yom-types` ([`EnvOp::modes`] and
//! [`EnvOp::signature`]); this module only projects that canonical
//! signature into MIR types through the granted enum symbols and
//! independently states the reviewed canonical shapes the verifier
//! requires. Nothing here infers a grant from a module path, a
//! function name or any other spelling: authority comes only from
//! the [`EnvGrants`] context the driver built from the validated
//! catalog.

use std::collections::{HashMap, HashSet};

use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{CanonicalType, EnvOp, Layout, OsEnum, Primitive, Type, align_up, slot_layout};

use crate::ir::{MirEnum, ParamMode};

/// Trusted verifier context for the private `std.env`/`std.fs`/
/// `std.json`/`std.process` operations (ADR-029/ADR-030): the
/// validated wrapper functions that may call them, and the
/// canonical enum symbols the operations produce and consume.
/// The driver builds this from the
/// validated catalog after symbol remapping and supplies every
/// canonical enum entry the operations use; default verification
/// ([`super::verify_module`]) carries no grants at all, so every
/// `CallTarget::Env` instruction is rejected there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvGrants {
    /// Trusted wrapper function symbol to the single env operation
    /// that wrapper may call. An env operation is authorized only
    /// inside the function whose symbol maps to exactly that
    /// operation here.
    pub wrappers: HashMap<SymbolId, EnvOp>,
    /// Canonical type to its enum symbol in the module being
    /// verified, for every canonical enum the granted operations
    /// name — directly or nested inside another granted shape
    /// (for example `Option[string]` inside
    /// `Result[Option[string], EnvError]`, and `JsonError` or
    /// `Option[JsonValue]` inside the JSON results):
    /// `EnvError`, `FileError`, `Option[string]`,
    /// `Result[Arguments, EnvError]`,
    /// `Result[Option[string], EnvError]`, `Result[string,
    /// FileError]`, the unit-success `Result[void, FileError]`,
    /// `JsonError`, `Result[JsonValue, JsonError]`,
    /// `Option[JsonValue]`,
    /// `Result[Option[JsonValue], JsonError]`,
    /// `Result[string, JsonError]`, `Result[int, JsonError]`,
    /// `Result[bool, JsonError]`, `ProcessError`, `Termination`,
    /// `Result[ProcessOutput, ProcessError]`,
    /// `Result[Child, ProcessError]`, `Result[int, ProcessError]`,
    /// the unit-success `Result[void, ProcessError]` and
    /// `Result[Termination, ProcessError]` (ADR-031). The sealed
    /// `JsonValue` owner is not an enum and has no entry here: it
    /// materializes directly as [`Type::JsonValue`], like
    /// `Arguments` (and the sealed `ProcessOutput` and `Child`
    /// owners likewise materialize as [`Type::ProcessOutput`] and
    /// [`Type::Child`]). The verifier
    /// validates each granted enum's exact shape against its
    /// canonical key and requires every entry the operations in
    /// use need to be present here.
    pub enums: HashMap<CanonicalType, SymbolId>,
}

/// The materialized return shape of one env operation: `void` for
/// `Append`, one exact MIR type for the other operations when the
/// granted symbols are available, and `Unavailable` when no grant
/// context can name the canonical result type (the missing grant
/// is then the operative diagnostic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnvReturnShape {
    /// The operation returns `void` and takes no destination.
    Void,
    /// The operation returns exactly this MIR type.
    Type(Type),
    /// The canonical result needs a granted symbol that this
    /// verification context does not have.
    Unavailable,
}

/// One env operation projected into the ordinary function-call
/// path: materialized parameter types, the descriptor modes, and
/// the canonical signature they were projected from (kept so the
/// verifier can cross-check the descriptor against the reviewed
/// ADR-029 signature instead of trusting it blindly).
pub(super) struct EnvDescriptor {
    /// Materialized MIR parameter types in source order.
    pub(super) params: Vec<Type>,
    /// Parameter modes from [`EnvOp::modes`].
    pub(super) modes: Vec<ParamMode>,
    /// Parameter modes carried by [`EnvOp::signature`]; the
    /// verifier requires them to agree with `modes`.
    pub(super) signature_modes: Vec<ParamMode>,
    /// Canonical parameter types from [`EnvOp::signature`].
    pub(super) canonical_params: Vec<CanonicalType>,
    /// Canonical return type from [`EnvOp::signature`].
    pub(super) canonical_return: CanonicalType,
    /// Materialized return shape.
    pub(super) return_type: EnvReturnShape,
}

/// The private intrinsic spelling of `op`, for diagnostics.
pub(super) const fn op_spelling(op: EnvOp) -> &'static str {
    op.trusted().name()
}

/// The `Result[success, JsonError]` canonical shape shared by
/// every fallible JSON operation (ADR-030/D-A4-3).
fn result_with_json_error(success: CanonicalType) -> CanonicalType {
    CanonicalType::Result(Box::new(success), Box::new(CanonicalType::JsonError))
}

/// The `Result[success, ProcessError]` canonical shape shared by
/// every fallible interactive-child operation (ADR-031).
fn result_with_process_error(success: CanonicalType) -> CanonicalType {
    CanonicalType::Result(
        Box::new(success),
        Box::new(CanonicalType::Os(OsEnum::ProcessError)),
    )
}

/// The reviewed ADR-029/ADR-030 canonical signature of `op`:
/// `(params, result)`. The verifier compares the `yom-types`
/// descriptor against this table, so a descriptor drift is `E9000`
/// invalid MIR rather than a silently different call contract.
pub(super) fn expected_canonical(op: EnvOp) -> (Vec<CanonicalType>, CanonicalType) {
    match op {
        EnvOp::Args => (
            Vec::new(),
            CanonicalType::Result(
                Box::new(CanonicalType::Arguments),
                Box::new(CanonicalType::Os(OsEnum::EnvError)),
            ),
        ),
        EnvOp::EmptyArgs => (Vec::new(), CanonicalType::Arguments),
        EnvOp::Append => (
            vec![
                CanonicalType::Arguments,
                CanonicalType::Primitive(Primitive::String),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::Count => (
            vec![CanonicalType::Arguments],
            CanonicalType::Primitive(Primitive::Int),
        ),
        EnvOp::At => (
            vec![
                CanonicalType::Arguments,
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Option(Box::new(CanonicalType::Primitive(Primitive::String))),
        ),
        EnvOp::Get => (
            vec![CanonicalType::Primitive(Primitive::String)],
            CanonicalType::Result(
                Box::new(CanonicalType::Option(Box::new(CanonicalType::Primitive(
                    Primitive::String,
                )))),
                Box::new(CanonicalType::Os(OsEnum::EnvError)),
            ),
        ),
        EnvOp::ReadBytes => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Buffer)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
        EnvOp::WriteBytes => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Primitive(Primitive::Buffer),
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Void)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
        EnvOp::BufferStore => (
            vec![
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::U8),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::BufferReserve => (
            vec![
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::BufferAppendRange => (
            vec![
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::BufferCopyWithin => (
            vec![
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::ReadText => (
            vec![CanonicalType::Primitive(Primitive::String)],
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::String)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
        EnvOp::WriteText => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Primitive(Primitive::String),
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::Primitive(Primitive::Void)),
                Box::new(CanonicalType::Os(OsEnum::FileError)),
            ),
        ),
        // The eight JSON operations (ADR-030/D-A4-3), all with
        // read-only parameters (`EnvOp::modes` in `yom-types`).
        EnvOp::JsonParse => (
            vec![CanonicalType::Primitive(Primitive::String)],
            result_with_json_error(CanonicalType::JsonValue),
        ),
        EnvOp::JsonSerialize => (
            vec![CanonicalType::JsonValue],
            CanonicalType::Primitive(Primitive::String),
        ),
        EnvOp::JsonField => (
            vec![
                CanonicalType::JsonValue,
                CanonicalType::Primitive(Primitive::String),
            ],
            result_with_json_error(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
        ),
        EnvOp::JsonAt => (
            vec![
                CanonicalType::JsonValue,
                CanonicalType::Primitive(Primitive::Int),
            ],
            result_with_json_error(CanonicalType::Option(Box::new(CanonicalType::JsonValue))),
        ),
        EnvOp::JsonAsString => (
            vec![CanonicalType::JsonValue],
            result_with_json_error(CanonicalType::Primitive(Primitive::String)),
        ),
        EnvOp::JsonAsInt => (
            vec![CanonicalType::JsonValue],
            result_with_json_error(CanonicalType::Primitive(Primitive::Int)),
        ),
        EnvOp::JsonAsBool => (
            vec![CanonicalType::JsonValue],
            result_with_json_error(CanonicalType::Primitive(Primitive::Bool)),
        ),
        EnvOp::JsonIsNull => (
            vec![CanonicalType::JsonValue],
            CanonicalType::Primitive(Primitive::Bool),
        ),
        // The six process operations (ADR-029 / `process-host.md`),
        // all with read-only parameters (`EnvOp::modes` in
        // `yom-types`): `stdout`/`stderr` return independent
        // `buffer` copies, `status` returns the Copy `Termination`
        // enum (`Exited(int)` / `Signaled(int)`), `run_streamed`
        // shares `run`'s signature, and `run_with_limit` adds a
        // read `int` third argument.
        EnvOp::ProcessRun => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Arguments,
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::ProcessOutput),
                Box::new(CanonicalType::Os(OsEnum::ProcessError)),
            ),
        ),
        EnvOp::ProcessRunWithLimit => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Arguments,
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::ProcessOutput),
                Box::new(CanonicalType::Os(OsEnum::ProcessError)),
            ),
        ),
        EnvOp::ProcessRunStreamed => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Arguments,
            ],
            CanonicalType::Result(
                Box::new(CanonicalType::ProcessOutput),
                Box::new(CanonicalType::Os(OsEnum::ProcessError)),
            ),
        ),
        EnvOp::ProcessStdout => (
            vec![CanonicalType::ProcessOutput],
            CanonicalType::Primitive(Primitive::Buffer),
        ),
        EnvOp::ProcessStderr => (
            vec![CanonicalType::ProcessOutput],
            CanonicalType::Primitive(Primitive::Buffer),
        ),
        EnvOp::ProcessStatus => (
            vec![CanonicalType::ProcessOutput],
            CanonicalType::Os(OsEnum::Termination),
        ),
        // The ten interactive child operations (ADR-031), in
        // descriptor order after the six capture operations:
        // `spawn` launches a duplex child, `pump` takes the child
        // exclusively (`mut`) with a read input buffer and the
        // offset/timeout scalars, the chunk accessors and the
        // `exited`/`done`/`stdin_closed` predicates read the
        // child, and `close_stdin`/`finish`/`cancel` take it
        // exclusively. The sealed `Child` owner is never Copy, so
        // `Result[Child, ProcessError]` is not Copy either.
        EnvOp::ProcessSpawn => (
            vec![
                CanonicalType::Primitive(Primitive::String),
                CanonicalType::Arguments,
            ],
            result_with_process_error(CanonicalType::Child),
        ),
        EnvOp::ProcessPump => (
            vec![
                CanonicalType::Child,
                CanonicalType::Primitive(Primitive::Buffer),
                CanonicalType::Primitive(Primitive::Int),
                CanonicalType::Primitive(Primitive::Int),
            ],
            result_with_process_error(CanonicalType::Primitive(Primitive::Int)),
        ),
        EnvOp::ProcessStdoutChunk => (
            vec![CanonicalType::Child],
            CanonicalType::Primitive(Primitive::Buffer),
        ),
        EnvOp::ProcessStderrChunk => (
            vec![CanonicalType::Child],
            CanonicalType::Primitive(Primitive::Buffer),
        ),
        EnvOp::ProcessCloseStdin => (
            vec![CanonicalType::Child],
            result_with_process_error(CanonicalType::Primitive(Primitive::Void)),
        ),
        EnvOp::ProcessExited => (
            vec![CanonicalType::Child],
            CanonicalType::Primitive(Primitive::Bool),
        ),
        EnvOp::ProcessDone => (
            vec![CanonicalType::Child],
            CanonicalType::Primitive(Primitive::Bool),
        ),
        EnvOp::ProcessFinish => (
            vec![CanonicalType::Child],
            result_with_process_error(CanonicalType::Os(OsEnum::Termination)),
        ),
        EnvOp::ProcessCancel => (
            vec![CanonicalType::Child],
            result_with_process_error(CanonicalType::Os(OsEnum::Termination)),
        ),
        EnvOp::ProcessStdinClosed => (
            vec![CanonicalType::Child],
            CanonicalType::Primitive(Primitive::Bool),
        ),
    }
}

/// Projects one canonical type into its MIR type through the
/// granted enum symbols. Primitives and the sealed owners
/// (`Arguments`, `ProcessOutput`, the `JsonValue` handle of
/// ADR-030 and the `Child` handle of ADR-031) materialize
/// directly; every enum-bearing canonical
/// type (an OS enum, `JsonError`, `Option[T]`, or `Result[T, E]`,
/// including nested shapes such as
/// `Result[Option[string], EnvError]`,
/// `Result[Option[JsonValue], JsonError]` and the unit-success
/// `Result[void, FileError]`) materializes through its entry in
/// the granted [`EnvGrants::enums`] map. Canonical types with no
/// enum symbol and no env-operation use (arrays) return `None`.
fn materialize(canonical: &CanonicalType, grants: Option<&EnvGrants>) -> Option<Type> {
    match canonical {
        CanonicalType::Primitive(primitive) => Some(Type::Primitive(*primitive)),
        CanonicalType::Arguments => Some(Type::Arguments),
        CanonicalType::ProcessOutput => Some(Type::ProcessOutput),
        CanonicalType::Child => Some(Type::Child),
        CanonicalType::JsonValue => Some(Type::JsonValue),
        CanonicalType::Nominal(_)
        | CanonicalType::Os(_)
        | CanonicalType::JsonError
        | CanonicalType::Option(_)
        | CanonicalType::Result(_, _) => grants
            .and_then(|granted| granted.enums.get(canonical).copied())
            .map(Type::Enum),
        _ => None,
    }
}

/// Builds the [`EnvDescriptor`] for `op` from the shared
/// `yom-types` table, materializing canonical types through
/// `grants` when a grant context is present.
pub(super) fn descriptor(op: EnvOp, span: SourceSpan, grants: Option<&EnvGrants>) -> EnvDescriptor {
    let signature = op.signature(span);
    let params = signature
        .params
        .iter()
        .map(|canonical| materialize(canonical, grants).unwrap_or(Type::Error))
        .collect();
    let return_type = match &signature.return_type {
        CanonicalType::Primitive(Primitive::Void) => EnvReturnShape::Void,
        canonical => {
            materialize(canonical, grants).map_or(EnvReturnShape::Unavailable, EnvReturnShape::Type)
        }
    };
    EnvDescriptor {
        params,
        modes: op.modes().to_vec(),
        signature_modes: signature.param_modes,
        canonical_params: signature.params,
        canonical_return: signature.return_type,
        return_type,
    }
}

/// One expected variant of a granted canonical enum: its name,
/// tag (variants are listed in tag order starting at 0) and exact
/// payload field types in declaration order.
struct ExpectedVariant {
    name: String,
    discriminant: u32,
    payload: Vec<Type>,
}

/// Derives the exact reviewed shape of the enum-bearing canonical
/// type `canonical` from the canonical identity itself: OS enums
/// carry their closed variant lists (only `Termination` payloads
/// are non-unit), `JsonError` carries its nine ADR-030 variants
/// (tags 0–5 with an `int` byte-offset payload, tags 6–8 unit),
/// `Option[T]` is `None`/`Some(T)`, and
/// `Result[T, E]` is `Ok(T)`/`Err(E)` with a `void` success
/// contributing no payload (the unit-`Ok` form). Nested canonical
/// types materialize through the granted [`EnvGrants::enums`] map,
/// so a nested shape such as `Option[string]` inside
/// `Result[Option[string], EnvError]` is checked through its own
/// granted symbol. Returns `Err` naming the defect when `canonical`
/// is not an enum shape the verifier can grant, or a nested type
/// has no granted symbol to materialize through.
fn expected_variants(
    canonical: &CanonicalType,
    grants: &EnvGrants,
) -> Result<Vec<ExpectedVariant>, String> {
    let nested = |inner: &CanonicalType| -> Result<Type, String> {
        materialize(inner, Some(grants)).ok_or_else(|| {
            format!(
                "nested canonical type `{}` has no granted enum symbol",
                inner.display_name()
            )
        })
    };
    match canonical {
        CanonicalType::Nominal(kind) => Ok(kind
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| ExpectedVariant {
                name: (*name).to_owned(),
                discriminant: tag as u32,
                payload: Vec::new(),
            })
            .collect()),
        CanonicalType::Os(os) => Ok(os
            .variants()
            .iter()
            .enumerate()
            .map(|(tag, name)| ExpectedVariant {
                name: (*name).to_owned(),
                discriminant: tag as u32,
                payload: if *os == OsEnum::Termination {
                    vec![Type::int()]
                } else {
                    Vec::new()
                },
            })
            .collect()),
        // Tags 0-5 carry the `int` byte-offset detail payload;
        // tags 6-8 are unit variants.
        CanonicalType::JsonError => Ok(vec![
            ExpectedVariant {
                name: "InvalidSyntax".to_owned(),
                discriminant: 0,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "TrailingData".to_owned(),
                discriminant: 1,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "DuplicateKey".to_owned(),
                discriminant: 2,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "InvalidUnicode".to_owned(),
                discriminant: 3,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "LimitExceeded".to_owned(),
                discriminant: 4,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "InvalidText".to_owned(),
                discriminant: 5,
                payload: vec![Type::int()],
            },
            ExpectedVariant {
                name: "WrongKind".to_owned(),
                discriminant: 6,
                payload: Vec::new(),
            },
            ExpectedVariant {
                name: "NotInteger".to_owned(),
                discriminant: 7,
                payload: Vec::new(),
            },
            ExpectedVariant {
                name: "OutOfRange".to_owned(),
                discriminant: 8,
                payload: Vec::new(),
            },
        ]),
        CanonicalType::Option(payload) => Ok(vec![
            ExpectedVariant {
                name: "None".to_owned(),
                discriminant: 0,
                payload: Vec::new(),
            },
            ExpectedVariant {
                name: "Some".to_owned(),
                discriminant: 1,
                payload: vec![nested(payload)?],
            },
        ]),
        CanonicalType::Result(success, error) => {
            let ok_payload =
                if matches!(success.as_ref(), CanonicalType::Primitive(Primitive::Void)) {
                    Vec::new()
                } else {
                    vec![nested(success)?]
                };
            Ok(vec![
                ExpectedVariant {
                    name: "Ok".to_owned(),
                    discriminant: 0,
                    payload: ok_payload,
                },
                ExpectedVariant {
                    name: "Err".to_owned(),
                    discriminant: 1,
                    payload: vec![nested(error)?],
                },
            ])
        }
        other => Err(format!(
            "canonical type `{}` is not a grantable enum shape",
            other.display_name()
        )),
    }
}

/// Whether values of the canonical type are Copy, derived from the
/// canonical identity alone: string/buffer handles and the sealed
/// owners (including `JsonValue` and `Child`) are not Copy, the canonical
/// `JsonError` enum is Copy (unit variants and `int` payloads
/// only), a `void` `Result` success is the unit
/// payload and contributes no non-Copy field, and every other
/// shape is Copy exactly when its payloads are.
fn canonical_copyable(canonical: &CanonicalType) -> bool {
    match canonical {
        CanonicalType::Primitive(primitive) => !matches!(
            primitive,
            Primitive::String | Primitive::Buffer | Primitive::Void
        ),
        CanonicalType::Nominal(_) | CanonicalType::Os(_) | CanonicalType::JsonError => true,
        CanonicalType::Arguments
        | CanonicalType::ProcessOutput
        | CanonicalType::Child
        | CanonicalType::JsonValue => false,
        CanonicalType::Option(payload) => canonical_copyable(payload),
        CanonicalType::Result(success, error) => {
            (matches!(success.as_ref(), CanonicalType::Primitive(Primitive::Void))
                || canonical_copyable(success))
                && canonical_copyable(error)
        }
        CanonicalType::Array(element, _) => canonical_copyable(element),
    }
}

/// Collects every enum-bearing canonical type named by
/// `canonical`, including `canonical` itself and nested shapes,
/// in first-mention order without duplicates.
fn collect_enum_canonicals(canonical: &CanonicalType, into: &mut Vec<CanonicalType>) {
    match canonical {
        CanonicalType::Nominal(_)
        | CanonicalType::Os(_)
        | CanonicalType::JsonError
        | CanonicalType::Option(_)
        | CanonicalType::Result(_, _) => {
            if !into.contains(canonical) {
                into.push(canonical.clone());
            }
            match canonical {
                CanonicalType::Option(payload) => collect_enum_canonicals(payload, into),
                CanonicalType::Result(success, error) => {
                    collect_enum_canonicals(success, into);
                    collect_enum_canonicals(error, into);
                }
                _ => {}
            }
        }
        CanonicalType::Array(element, _) => collect_enum_canonicals(element, into),
        _ => {}
    }
}

/// Every canonical enum the operations in `needed` name, in
/// descriptor order (the [`EnvOp::ALL`] order), including nested
/// shapes: an `Args` call needs `Result[Arguments, EnvError]` and
/// `EnvError`, an `At` call needs `Option[string]`, a `Get` call
/// needs `Result[Option[string], EnvError]`, `Option[string]` and
/// `EnvError`, the file operations need their result and
/// `FileError`, and the JSON operations need `JsonError` nested
/// inside each of their results plus, for `field`/`at`,
/// `Option[JsonValue]`. Operations over primitives and sealed
/// owners (`JsonSerialize`, `JsonIsNull`) name no enums.
fn required_canonicals(needed: &HashSet<EnvOp>) -> Vec<CanonicalType> {
    let mut required = Vec::new();
    for op in EnvOp::ALL {
        if !needed.contains(&op) {
            continue;
        }
        let (params, result) = expected_canonical(op);
        for canonical in params.iter().chain(std::iter::once(&result)) {
            collect_enum_canonicals(canonical, &mut required);
        }
    }
    required
}

/// Validates every granted canonical enum against the module being
/// verified. Every canonical enum the operations in use need
/// (a present granted wrapper or env call) must have a granted
/// symbol, and each granted enum must match its exact reviewed
/// shape: variant names, tags, payload order and types
/// (including nested enum symbols and the unit `Ok` of a `void`
/// success), physical layout and copyability — for `JsonError`
/// that is the u32 tag at offset 0, the `int` payload at offset 8
/// where present, size 16 and alignment 8, recomputed by
/// [`validate_role`] from the expected payloads. The driver passes
/// only canonical enums required by the granted operations; no
/// unrelated or underivable entry is tolerated in a grant map.
/// Two distinct canonical types may not share one granted symbol.
/// Returns one message per defect; the caller reports them as
/// spanless `E9000` diagnostics, like the other enum-metadata
/// checks.
pub(super) fn validate_canonical_shapes(
    enums: &HashMap<SymbolId, MirEnum>,
    grants: &EnvGrants,
    needed: &HashSet<EnvOp>,
) -> Vec<String> {
    let mut errors = Vec::new();
    // Deterministic order for diagnostics: by canonical spelling.
    let mut granted: Vec<(&CanonicalType, SymbolId)> = grants
        .enums
        .iter()
        .map(|(canonical, symbol)| (canonical, *symbol))
        .collect();
    granted.sort_by_key(|(canonical, _)| canonical.display_name());
    let mut by_symbol: HashMap<SymbolId, &CanonicalType> = HashMap::new();
    for (canonical, symbol) in &granted {
        if let Some(previous) = by_symbol.insert(*symbol, canonical) {
            errors.push(format!(
                "env grant symbol collision: canonical `{}` and `{}` both map to symbol \
                 {symbol}; granted canonical enums must be distinct symbols",
                previous.display_name(),
                canonical.display_name()
            ));
        }
    }
    let required = required_canonicals(needed);
    for canonical in &required {
        if !grants.enums.contains_key(canonical) {
            errors.push(format!(
                "env grant `{}` canonical type is missing from the granted enums",
                canonical.display_name()
            ));
        }
    }
    for (canonical, symbol) in &granted {
        let role = canonical.display_name();
        match expected_variants(canonical, grants) {
            Err(defect) => errors.push(format!("env grant `{role}`: {defect}")),
            Ok(expected) => validate_role(
                enums,
                *symbol,
                &role,
                &expected,
                canonical_copyable(canonical),
                &mut errors,
            ),
        }
    }
    errors
}

/// Validates one granted canonical enum against its expected
/// variants, copyability and physical layout (4-byte tag plus the
/// aligned payload union, recomputed from the expected payload
/// types with the same slot rules as the generic enum-metadata
/// check).
fn validate_role(
    enums: &HashMap<SymbolId, MirEnum>,
    symbol: SymbolId,
    role: &str,
    expected_variants: &[ExpectedVariant],
    expected_copyable: bool,
    errors: &mut Vec<String>,
) {
    let Some(actual) = enums.get(&symbol) else {
        errors.push(format!(
            "env grant `{role}` symbol {symbol} is not present in the module enums"
        ));
        return;
    };
    if actual.variants.len() != expected_variants.len() {
        errors.push(format!(
            "env grant `{role}` has {} variant(s), expected {}",
            actual.variants.len(),
            expected_variants.len()
        ));
    }
    for (index, (variant, expected)) in actual
        .variants
        .iter()
        .zip(expected_variants.iter())
        .enumerate()
    {
        let name = &expected.name;
        if variant.name != *name {
            errors.push(format!(
                "env grant `{role}` variant {index} is named `{}`, expected `{name}`",
                variant.name
            ));
        }
        if variant.discriminant != expected.discriminant {
            errors.push(format!(
                "env grant `{role}` variant `{name}` has discriminant {}, expected {}",
                variant.discriminant, expected.discriminant
            ));
        }
        if variant.payload.len() != expected.payload.len() {
            errors.push(format!(
                "env grant `{role}` variant `{name}` has {} payload field(s), expected {}",
                variant.payload.len(),
                expected.payload.len()
            ));
        }
        for (field_index, (field, expected_ty)) in variant
            .payload
            .iter()
            .zip(expected.payload.iter())
            .enumerate()
        {
            if field.ty != *expected_ty {
                errors.push(format!(
                    "env grant `{role}` variant `{name}` field {field_index} has type \
                     `{}`, expected `{expected_ty}`",
                    field.ty
                ));
            }
        }
    }
    if actual.copyable != expected_copyable {
        errors.push(format!(
            "env grant `{role}` copyable {} does not match expected {expected_copyable}",
            actual.copyable
        ));
    }
    // Physical layout recomputed from the expected payload types:
    // every payload field occupies its slot layout inside the
    // aligned union after the 4-byte tag.
    let mut max_align = 1usize;
    let mut layouts_valid = true;
    let mut slot_layouts: Vec<Vec<Option<Layout>>> = Vec::with_capacity(expected_variants.len());
    for expected in expected_variants {
        let payload = &expected.payload;
        let mut variant_layouts = Vec::with_capacity(payload.len());
        for ty in payload {
            match slot_layout(*ty) {
                Ok(layout) => {
                    max_align = max_align.max(layout.align);
                    variant_layouts.push(Some(layout));
                }
                Err(error) => {
                    layouts_valid = false;
                    errors.push(format!(
                        "env grant `{role}` payload type `{ty}` has no valid layout: {error}"
                    ));
                    variant_layouts.push(None);
                }
            }
        }
        slot_layouts.push(variant_layouts);
    }
    if !layouts_valid {
        return;
    }
    let expected_payload_offset = match align_up(4, max_align) {
        Ok(offset) => offset,
        Err(error) => {
            errors.push(format!(
                "env grant `{role}` has an invalid payload offset: {error}"
            ));
            return;
        }
    };
    let mut payload_size = 0usize;
    let mut expected_offsets: Vec<Vec<usize>> = Vec::with_capacity(slot_layouts.len());
    for variant_layouts in &slot_layouts {
        let mut cursor = expected_payload_offset;
        let mut offsets = Vec::with_capacity(variant_layouts.len());
        for layout in variant_layouts.iter().flatten() {
            match align_up(cursor, layout.align) {
                Ok(aligned) => {
                    offsets.push(aligned);
                    match aligned.checked_add(layout.size) {
                        Some(end) => cursor = end,
                        None => {
                            errors.push(format!("env grant `{role}` physical layout overflows"));
                            return;
                        }
                    }
                }
                Err(error) => {
                    errors.push(format!(
                        "env grant `{role}` has an invalid payload offset: {error}"
                    ));
                    return;
                }
            }
        }
        payload_size = payload_size.max(cursor - expected_payload_offset);
        expected_offsets.push(offsets);
    }
    let expected_align = max_align.max(4);
    let expected_size = match expected_payload_offset
        .checked_add(payload_size)
        .and_then(|end| align_up(end, expected_align).ok())
    {
        Some(size) => size,
        None => {
            errors.push(format!("env grant `{role}` physical layout overflows"));
            return;
        }
    };
    if actual.payload_offset != expected_payload_offset {
        errors.push(format!(
            "env grant `{role}` payload offset {} does not match expected {expected_payload_offset}",
            actual.payload_offset
        ));
    }
    if actual.layout.align != expected_align {
        errors.push(format!(
            "env grant `{role}` layout alignment {} does not match expected {expected_align}",
            actual.layout.align
        ));
    }
    if actual.layout.size != expected_size {
        errors.push(format!(
            "env grant `{role}` layout size {} does not match expected {expected_size}",
            actual.layout.size
        ));
    }
    for (variant, offsets) in actual.variants.iter().zip(expected_offsets.iter()) {
        for (field_index, (field, expected_offset)) in
            variant.payload.iter().zip(offsets.iter()).enumerate()
        {
            if field.offset != *expected_offset {
                errors.push(format!(
                    "env grant `{role}` variant `{}` field {field_index} offset {} does not match expected {expected_offset}",
                    variant.name, field.offset
                ));
            }
        }
    }
}
