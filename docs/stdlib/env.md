# std.env — arguments and environment lookup

Alpha 4 development builds include [argument access and environment lookup](../ADR-029.md#production-host-operations).
Save this as `count.yom` and run `yom run count.yom -- "a b" --flag` to print `2`.

```yom
import std.env

fn main():
    match env.args():
        case Result.Ok(args):
            print(env.count(args))
        case Result.Err(error):
            print("Invalid argument text")
```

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

`env.get(name)` returns `Result[Option[string], EnvError]`. `Option.None`
means the variable is unset; `Option.Some("")` means it is set to an empty
value. Invalid names (empty, containing `=` or NUL), invalid native text, and
host lookup failures return the typed `EnvError`. Host name case follows the
platform: case-insensitive on Windows and exact on Unix. Matching uses the
native process environment; no normalization or splitting is performed.
