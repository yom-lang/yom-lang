# std.env arguments (proposed)

The [ADR-029 fixture](../ADR-029.md#argument-bindings-checkpoint-proposed-pending-independent-review)
is pending review. Production imports still fail with E2024.

`env.args()` returns `Result[Arguments, EnvError]`. Match the result before
reading the list. The executable is excluded; each call returns an independent
list. Invalid native text returns `EnvError.InvalidText`.

`env.empty_args()` creates a list. `env.append(mut args, move value)` transfers
the string into it. Use `value` before the call; afterward `env.count(args)`
still works. `env.at(args, index)` returns an independent `Option[string]`:
an empty argument is `Some("")`, an out-of-range index is `None`.

Environment lookup needs a separate review.
