# std.process — Alpha 4 development builds

Choose how to handle output:

| Call | When to use it | Where stdout and stderr go |
|---|---|---|
| `process.run_streamed(path, args)` | Build logs and long-running tools | Directly to the parent's streams as the child writes; no retained log |
| `process.run(path, args)` | Inspect the complete output after exit | Two in-memory buffers, with no fixed byte cutoff |
| `process.run_with_limit(path, args, max_bytes)` | Enforce an application budget | Two in-memory buffers, each up to `max_bytes` inclusive |

All three wait for the direct child and return `Result[ProcessOutput, ProcessError]`.
Streaming preserves redirection and the child's own buffering. It returns empty
buffers and a usable exit status. It does not provide a Yom callback or chunk
reader. Use capture only when the complete output fits in memory.

Run one executable by absolute path. Pass each argument separately, including
arguments containing spaces. `run` never searches `PATH` or invokes a shell.
On Windows use a native executable; `.cmd` and `.bat` are rejected.

```yom
import std.env
import std.process

fn version(executable: string):
    var args = env.empty_args()
    let flag = "--version"
    env.append(mut args, move flag)
    match process.run_streamed(executable, args):
        case Result.Ok(output):
            match process.status(output):
                case Termination.Exited(code):
                    print(code)
                case Termination.Signaled(signal):
                    print(signal)
        case Result.Err(error):
            print("Could not run or capture the program")
```

`run(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]`
borrows both arguments. The child inherits the working directory and environment
and reads EOF on stdin. A nonzero exit is still `Ok`. Windows exit codes are
unsigned values up to 4294967295; `Signaled` applies only on Unix.

`stdout(output)` and `stderr(output)` each return a fresh `buffer`. The streams
are binary and independent. Use `std.bytes.decode_utf8` when you expect text.
`status(output)` returns `Termination`. All three borrow `ProcessOutput`.

`InvalidPath` and `InvalidArgument` mean validation failed before launch.
`Launch` means the program could not start. `Capture` means a read failed or
either stream exceeded an explicit budget. Zero permits empty streams only;
a negative budget is `InvalidArgument`. Capture failure terminates the direct child and
discards both streams. `Wait` takes precedence if waiting fails. There is no
timeout or descendant management: during capture, a descendant that
inherits a stream can delay EOF.
