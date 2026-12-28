//! P3.18 MIR tests: shared-exit contract checks on error paths
//! (ADR-024 section B, ADR-018).
//!
//! Explicit `Err` returns and `?`-propagated errors converge on the
//! one shared exit block, so each `ensures` clause and the exit
//! receiver invariant are lowered exactly once no matter how many
//! return paths reach them.

mod common;

use std::collections::HashMap;

use common::lower_source;
use yom_mir::{MirFunction, MirModule, TerminatorKind, TrapKind};

fn find_function<'a>(module: &'a MirModule, name: &str) -> &'a MirFunction {
    module
        .functions
        .iter()
        .find(|function| function.name == name)
        .unwrap_or_else(|| panic!("function `{name}` exists"))
}

fn trap_count(function: &MirFunction, kind: TrapKind) -> usize {
    function
        .blocks
        .iter()
        .filter(|block| {
            matches!(block.terminator.kind, TerminatorKind::Trap { kind: found } if found == kind)
        })
        .count()
}

/// The largest number of `Goto` terminators sharing one target: the
/// shared exit block is reached from every normal return path.
fn max_gotos_to_one_target(function: &MirFunction) -> usize {
    let mut counts: HashMap<usize, usize> = HashMap::new();
    for block in &function.blocks {
        if let TerminatorKind::Goto { target } = block.terminator.kind {
            *counts.entry(target.index()).or_insert(0) += 1;
        }
    }
    counts.values().copied().max().unwrap_or(0)
}

#[test]
fn explicit_and_propagated_err_share_one_exit_check() {
    let source = concat!(
        "fn fail() -> Result[int, string]:\n",
        "    return Result.Err(\"no\")\n",
        "\n",
        "struct Guard:\n",
        "    x: int\n",
        "    invariant self.x >= 0\n",
        "\n",
        "    fn try_set(mut self, v: int) -> Result[int, string]:\n",
        "        ensures v >= 0\n",
        "        self.x = v\n",
        "        let n = fail()?\n",
        "        return Result.Err(\"also no\")\n",
        "\n",
        "fn run() -> Result[int, string]:\n",
        "    ensures true\n",
        "    let n = fail()?\n",
        "    return Result.Ok(n)\n",
        "\n",
        "fn main():\n",
        "    print(1)\n",
    );
    let module = lower_source(source);

    let try_set = find_function(&module, "Guard.try_set");
    // One postcondition and entry+exit invariants, although two
    // distinct Err paths (explicit return and `?`) reach the exit.
    assert_eq!(trap_count(try_set, TrapKind::PostconditionFailed), 1);
    assert_eq!(trap_count(try_set, TrapKind::InvariantFailed), 2);
    assert!(
        max_gotos_to_one_target(try_set) >= 2,
        "both Err paths must converge on the shared exit block"
    );

    // A free function whose only exit is a propagated Err still gets
    // its single shared postcondition check.
    let run = find_function(&module, "run");
    assert_eq!(trap_count(run, TrapKind::PostconditionFailed), 1);
}
