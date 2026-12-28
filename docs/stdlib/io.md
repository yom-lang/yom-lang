# `std.io` — console input and output

`io.write(text: string)` and `io.write_line(text: string)` flush stdout
and return `Result[int, InputError]`. The success count is in UTF-8 bytes
including the LF appended by `write_line`. On failure `InputError.Io`
does not imply the stream received zero bytes. Use `std.log` for stderr.

```yom
import std.io

fn echo() -> Result[int, InputError]:
    let text = io.read_line()?
    return io.write_line(text)
```

## Line input

```yom
import std.io

fn read_line() -> Result[string, InputError]
```

Reads one line from stdin and returns it as an owned string. There
is no implicit prompt, retry or default: printing a prompt first is
the program's own `print`, and output is flushed before the read
blocks. Losing the result is `E2025` like any other `Result`
(ADR-019); propagate it with `?` (the shared `InputError` composes
with `std.convert`), recover with `match`, or acknowledge it
explicitly with `discard_result(...)`.

## Line rules

- The LF terminator is removed, together with at most one
  immediately preceding CR. A lone CR, spaces and every other byte
  survive. An empty terminated line is `Ok("")`.
- Clean EOF after bytes returns that final unterminated line once;
  the next read is `Err(InputError.EndOfInput)`. EOF with no bytes
  is always `EndOfInput`, which is how EOF is distinguished from an
  empty line.
- The payload limit is 65,536 **bytes** excluding the terminator
  (not characters). A line of exactly 65,536 bytes fits with LF or
  CRLF; 65,537 payload bytes, or 65,536 bytes plus a CR at EOF, is
  `Err(InputError.LineTooLong)`. A rejected line is drained through
  its LF (or EOF) so the next read starts at the next line.
- Stream failure at any point — including after partial data or
  while draining a rejected line — is `Err(InputError.Io)` and
  never returns partial data.
- Length is judged before encoding: an over-limit line is
  `LineTooLong` even if its bytes are also malformed. Otherwise a
  line that is not strict Unicode-scalar UTF-8, or contains an
  embedded NUL, is `Err(InputError.InvalidText)`; bytes are never
  silently truncated or replaced.

| Event | Result |
|---|---|
| Bytes ended by LF (one preceding CR removed) | `Ok(line)` if within limit and valid |
| Clean EOF after bytes, no LF (no CR removal) | `Ok(final line)` once, then `EndOfInput` |
| EOF with no bytes | `Err(EndOfInput)` |
| More than 65,536 payload bytes | `Err(LineTooLong)`, drained to the next line |
| Malformed UTF-8 or embedded NUL | `Err(InvalidText)`, next line unaffected |
| Stream read failure at any point | `Err(Io)` |

## `InputError`

The shared compiler-provided unit enum (tags 0–5, `Copy`), available
in type position without any import and matched exhaustively like
any enum. The first four variants are read errors:

| Variant | Tag | Meaning |
|---|---|---|
| `EndOfInput` | 0 | Clean EOF (no bytes for this read) |
| `Io` | 1 | Stream failure (or stdout flush failure first) |
| `InvalidText` | 2 | Malformed UTF-8 or embedded NUL |
| `LineTooLong` | 3 | Payload over 65,536 bytes |
| `InvalidInteger` | 4 | Parse error from `std.convert` |
| `Overflow` | 5 | Parse range error from `std.convert` |

Branch on variants, never on message text; the examples print the
literal messages `end of input`, `input error`, `invalid text`,
`line too long`, `invalid integer`, `integer overflow` in tag order.

## Example

```yom
import std.io
import std.convert

fn read_score() -> Result[int, InputError]:
    print("Score:")
    let text = io.read_line()?
    return convert.parse_int(text)
```

With `+90\r\n` on stdin this yields `Ok(90)`; with immediate EOF it
yields `Err(EndOfInput)`. See the
[interactive student grades example](../../examples/interactive/student_grades.yom)
and its [transcripts](../../examples/interactive/README.md).

## Semantics notes

- The interpreter reads from an injectable byte stream
  (`Interpreter::run_main_with_input`); ordinary entry points and
  automated `yom test` children see deterministic EOF. Native
  programs read real stdin on Linux GNU and Windows MSVC x86-64.
  Windows uses binary streams so CRLF and byte `0x1a` reach the
  same line reader without CRT text-mode translation (ADR-026).
- The implementation is bundled Yom (`stdlib/std/io.yom`) over two
  trusted private operations (`__read_line` and `__write_stdout`) bound
  by resolved identity only inside that module; there are no
  user-callable hidden functions. A successful `read_line` allocates one
  tracked string; read errors allocate no tracked string. The returned
  Result and error enum shells still have ordinary ownership.
