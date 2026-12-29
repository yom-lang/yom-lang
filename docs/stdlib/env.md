# std.env arguments (compiler test fixture)

The [ADR-029 fixture](../ADR-029.md#argument-bindings-checkpoint)
is available in debug builds with `env-fixture`. Production imports still
fail with E2024.

The [example program](../../crates/yom-driver/tests/fixtures/os_env/show.yom)
prints the number of arguments followed by one line per argument. With
`-- "a b" 雪 --flag` after the source path, its output is:

```text
3
a b
雪
--flag
```

`env.args()` returns `Result[Arguments, EnvError]`. Match the result before
reading the list. The executable is excluded; each call returns an independent
list. Invalid native text returns `EnvError.InvalidText`.

`env.empty_args()` creates a list. `env.append(mut args, move value)` transfers
the string into it. Printing `value` after the call gives E2001 because the
list now owns the string. Print it before the transfer instead:

```yom
var args = env.empty_args()
let value = "report.txt"
print(value)
env.append(mut args, move value)
assert env.count(args) == 1
```

`env.at(args, index)` returns an independent `Option[string]`:
an empty argument is `Some("")`, an out-of-range index is `None`.

Environment lookup needs a separate review.
