# Interactive applications (P3.23)

Two single-file Yom programs that read real input instead of fixed
literals. Both import `std.io` and `std.convert`, prompt with
`print`, read one line with `io.read_line()`, parse it with
`convert.parse_int(...)`, and match the resulting
`Result[_, InputError]` — there is no implicit prompt, retry or
default, and ordinary input failures (EOF, an I/O failure, malformed
text, an over-long line, invalid integer syntax, overflow) are
handled values that print a literal message and exit 0. Contract
failures never report ordinary input errors: callers range-check the
parsed score before calling the contract-checked `grade_for`, and
the calculator checks `divisor == 0` and the `int`-minimum dividend
with divisor `-1` before dividing.

Run from the repository root:

```text
rbuild cargo run --locked -p yom-cli -- run examples/interactive/calculator.yom
rbuild cargo run --locked -p yom-cli -- run examples/interactive/student_grades.yom
```

`yom run` passes stdin/stdout/stderr through to the program, and the
read flushes stdout first, so `Score:` (or `Dividend:`/`Divisor:`)
is visible before the program waits for a line. The tests in
`crates/yom-driver/src/modules/interactive.rs` run every transcript
below through both the MIR interpreter (injected byte stream) and
the native pipeline (piped stdin), and
`crates/yom-cli/tests/interactive.rs` spawns the real CLI binary
over pipes to prove the prompt arrives before input is written.

## calculator.yom transcripts

`calculator.yom` divides the first line by the second:

| stdin | stdout |
|---|---|
| `12\n3\n` | `Dividend:\nDivisor:\n4\n` |
| `12\n0\n` | `Dividend:\nDivisor:\ndivision by zero\n` |
| `-9223372036854775808\n-1\n` | `Dividend:\nDivisor:\ninteger overflow\n` |
| `x\n` | `Dividend:\ninvalid integer\n` |
| `12\n` (then EOF) | `Dividend:\nDivisor:\nend of input\n` |
| (immediate EOF) | `Dividend:\nend of input\n` |
| `9999999999999999999\n` | `Dividend:\ninteger overflow\n` |

## student_grades.yom transcripts

`student_grades.yom` grades one score (A at 90+, B at 80+, C at
70+, D at 60+, otherwise F); a parsed score outside 0–100 prints
`out of range` and never reaches `grade_for`'s preconditions:

| stdin | stdout |
|---|---|
| `+90\r\n` | `Score:\nA\n` |
| `101\n` | `Score:\nout of range\n` |
| `-1\n` | `Score:\nout of range\n` |
| (empty line) | `Score:\ninvalid integer\n` |
| (immediate EOF) | `Score:\nend of input\n` |
| `80\n` | `Score:\nB\n` |
| `59\n` | `Score:\nF\n` |
| `9223372036854775808\n` | `Score:\ninteger overflow\n` |

Note the `+90\r\n` case: the CRLF terminator loses its CR,
`parse_int` accepts the leading `+`, and the empty line is an
ordinary `Ok("")` read whose parse is `InvalidInteger` — distinct
from EOF's `EndOfInput`.

## Before/after readability and length

The fixed-input originals are `examples/core/calculator.yom`
(56 lines: five operations on 20 and 6, a guarded division by zero,
an unknown operation code) and `examples/core/student_grades.yom`
(51 lines: five fixed students with totals, average, highest and
lowest, plus one guarded invalid score). The interactive versions
are narrower single-calculation programs — one division, one
grade — so line counts are compared with that scope difference in
mind, not as a like-for-like compression claim:

| Program | Fixed lines | Interactive lines | What changed |
|---|---|---|---|
| calculator | 56 | 47 | Inputs move from `let a = 20` / `let b = 6` literals to prompted reads; the operation-code dispatch and the other four operations fall away because the interactive program performs one division. The guarded zero divisor stays a visible `if` before the division, joined by the minimum-dividend guard. |
| student_grades | 51 | 53 | The fixed class table, totals loop and summary fall away; the one score is read and parsed, range-checked in `main`, then graded by the same contract-checked `grade_for` ladder. Two extra lines buy the two import lines and the shared `read_number`/`print_input_error` helpers. |

Before, the failure a reader had to trace was a contract trap:
calling `grade_for(105)` or dividing by zero aborted, so both fixed
programs pre-guarded every call and stated handled errors as
printed text beside a `bool`/guard. After, the same decisions read
in the same places, but the *reason* a value is missing is data:
`match read_number()` either hands the caller a parsed integer to
guard and use, or an `InputError` variant to print. A reader can
trace a failure from the source alone — `x` fails the syntax pass
in `parse_int` and prints `invalid integer`; EOF fails the read and
prints `end of input` — without consulting compiler internals, and
can predict that changing a grade threshold in `grade_for` still
changes exactly that ladder's output for in-range scores.

The one new rule a beginner must learn is the `InputError` match:
six unit variants, matched exhaustively exactly like any other
enum, printed as literal messages in tag order and never branched
on by message text. No simpler existing spelling carries the same
information: an empty string would confuse EOF with an empty line,
a sentinel integer would confuse overflow with a genuine value,
and printing inside `read_line`/`parse_int` would hide which layer
failed. The `?` in the shared `read_number` helper is the existing
propagation rule (ADR-018) with one shared error type, so the
helper reads as two lines because both operations already return
`Result[_, InputError]`. This assessment is the builder's
before/after comparison for the independent reviewer; it is not
itself the release readability verdict (see `docs/CORE.md`).
