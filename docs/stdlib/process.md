# std.process — Alpha 4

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

For these synchronous calls, `InvalidPath` and `InvalidArgument` mean validation failed before launch.
`Launch` means the program could not start. `Capture` means a read failed or
either stream exceeded an explicit budget. Zero permits empty streams only;
a negative budget is `InvalidArgument`. Capture failure terminates the direct child and
discards both streams. `Wait` takes precedence if waiting fails. There is no
timeout or descendant management: during capture, a descendant that
inherits a stream can delay EOF.

## Talking to a running program

Use `process.spawn(path, args)` for a worker that reads requests and sends
replies. It returns `Result[Child, ProcessError]`. Move the successful value
into a `var` so you can pass `mut child`. A child has one owner: you can
move it but cannot clone it, even inside another value.

1. Call `process.pump(mut child, input, offset, timeout_ms)` repeatedly.
   Each step services both output pipes and attempts to send bytes from
   `input` at `offset`. Add the `Ok` count to your offset. Passing the buffer
   length sends nothing. Negative offsets, offsets past the end and timeouts
   below `-1` return `InvalidArgument`. Use `0` to poll or `-1` to wait.
2. After **every** successful step, even `Ok(0)`, read `stdout_chunk(child)`
   and `stderr_chunk(child)` before pumping again. These are independent
   buffer copies. Lines and UTF-8 characters can span chunks. The two pipes
   have no shared arrival order.
3. When all requests are sent, `close_stdin(mut child)` tells the worker
   there is no more input. Repeated closes succeed before finalization.
   If `stdin_closed(child)` becomes true early, stop sending and drain.
4. `exited(child)` reports observed direct exit. Keep pumping until
   `done(child)` also confirms both output pipes reached EOF. Then call
   `finish(mut child)` for `Result[Termination, ProcessError]`.
   To stop early, use `cancel(mut child)` instead. This targets only the
   direct child and discards unread output. Premature finish or any mutation
   after successful finish or cancel returns `InvalidArgument`.

Normal scope exit attempts to cancel and reap an unfinished child. Use
explicit finish or cancel to observe errors. See the
[SQLite inventory report](../../examples/sqlite_inventory/README.md) for
three queries over one connection.
