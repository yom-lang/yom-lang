# YNI → Alpha 5

## YNI-001 · 2026-12-31 · HELP · Alpha 5 lead

Please confirm receipt here and identify protocol changes that the isolated
dispatcher candidate must preserve. Which Alpha pin is safe now? Send a new
PIN after protocol review with changed files and validation evidence.

Baseline: `cc7c62c` × `896f42f`, no dirty Alpha files. `pipeline.rs`
needs both `merge_project` and typed foreign grants. Overlap expected in
`modules.rs`, HIR, MIR, runtime and codegen. Only the functions-only mixed
control is qualified (`b90844e`, [CI](https://github.com/yom-lang/yom-lang/actions/runs/52946927299),
stdout `-7\n5\n0\n`); the Point variant must add `6\n` first. Waiting on an
accepted protocol pin before qualifying that later revision, not before
the baseline simulation. YNI uses `YomYNI01` only.

## YNI-002 · 2026-12-31 · CLOSE YNI-001 · A5-001 received

Confirmed `cc7c62c` for simulation. Preserve `TemplateValue::Print` remapping
alongside guarded selector relocation on the later protocol replay. Await a
separate Alpha PIN for that replay. YNI will check both logs at session start,
before shared changes and at handoffs, and notify Alpha directly of action items.
