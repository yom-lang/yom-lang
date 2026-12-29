//! Shared caller-side borrow-marker rules for user calls (P3.02).
//!
//! Lowering and the verifier both use these helpers so the markers
//! emitted around a `Call` and the sequences the verifier expects
//! cannot drift apart. Markers are representation only (ADR-005
//! `INV-BORROW-1`, ADR-009): they describe the callee access window
//! for one call, carry no runtime effect, and are independent of the
//! earlier source-operand holds enforced by the checker and the
//! ownership pass.
//!
//! The trusted `std.env` intrinsics (ADR-029 argument-bindings
//! checkpoint) use these same helpers with the parameter modes from
//! `yom_types::EnvOp::modes`: `env.append` emits `BorrowMut` for its
//! `mut` slot 0 and no marker for its `take` slot 1, `env.count` and
//! `env.at` emit `Borrow` for the shared `Arguments` slot 0 (and no
//! marker for `at`'s scalar slot 1), and `env.args`/`env.empty_args`
//! emit none. [`expected_borrows`] keeps its `(args, param_types,
//! param_modes)` API unchanged so the verifier can project the
//! descriptor signature through it exactly like a user signature.

use yom_hir::ParamMode;
use yom_types::{Primitive, Type};

use crate::ir::{LocalId, Operand};

/// One expected start marker: kind (`mutable` selects `BorrowMut`
/// over `Borrow`), argument position and operand local.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BorrowMarker {
    pub(crate) arg_index: usize,
    pub(crate) mutable: bool,
    pub(crate) local: LocalId,
}

/// Whether a read parameter of `ty` is passed as a local handle slot
/// whose call-duration borrow is marked: string, buffer, array and
/// struct operands (including physically handle-backed Copy
/// aggregates, whose values still occupy an 8-byte handle slot), plus
/// the sealed `Arguments`, `ProcessOutput` and `Child` owners
/// (ADR-029/ADR-031), which are also single handle slots. Ordinary
/// scalar reads are passed by value and carry no marker.
pub(crate) fn read_parameter_borrows(ty: Type) -> bool {
    matches!(
        ty,
        Type::Struct(_)
            | Type::Enum(_)
            | Type::Array { .. }
            | Type::Arguments
            | Type::ProcessOutput
            | Type::Child
            | Type::JsonValue
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

/// The marker kind for one user-call argument, if any: `Mut` and
/// `MutReceiver` are exclusive (`BorrowMut`, including scalar slots
/// and projected receivers); `Read` is a shared `Borrow` only for
/// handle-typed local operands; `Take` transfers ownership and is
/// never marked. A non-local operand can carry no local marker
/// (existing call checks reject the cases that require one). The
/// `std.env` intrinsics follow the same rule slot by slot from
/// `EnvOp::modes` (see the module docs).
pub(crate) fn borrow_marker(
    arg_index: usize,
    mode: ParamMode,
    ty: Type,
    operand: &Operand,
) -> Option<BorrowMarker> {
    let Operand::Local(local) = operand else {
        return None;
    };
    let mutable = match mode {
        ParamMode::Mut | ParamMode::MutReceiver => true,
        ParamMode::Read => {
            if !read_parameter_borrows(ty) {
                return None;
            }
            false
        }
        ParamMode::Take => return None,
    };
    Some(BorrowMarker {
        arg_index,
        mutable,
        local: *local,
    })
}

/// Expected start markers for a user call, in argument order, from
/// the resolved callee signature and the call operands as written.
/// Extra operands beyond the signature contribute no marker (the
/// arity error stands on its own). For a `std.env` intrinsic the
/// caller passes the descriptor's parameter types with
/// `EnvOp::modes` as the modes, projecting the one descriptor
/// signature through this same helper.
pub(crate) fn expected_borrows(
    args: &[Operand],
    param_types: &[Type],
    param_modes: &[ParamMode],
) -> Vec<BorrowMarker> {
    args.iter()
        .enumerate()
        .filter_map(|(index, arg)| {
            let mode = param_modes.get(index).copied()?;
            let ty = param_types.get(index).copied()?;
            borrow_marker(index, mode, ty, arg)
        })
        .collect()
}
