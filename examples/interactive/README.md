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
yom run examples/interactive/calculator.yom
yom run examples/interactive/student_grades.yom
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

## Following a failed read

Previously the calculator nested its second `match` inside the first
successful read. Now `calculate` puts the two prompts and reads in order.
`read_number()?` returns early with the same `InputError` on failure.
Enter `x` first and the second prompt never appears. `main` handles the
error once; `print_input_error` matches all six variants.

In `report_grade`, 101 is a successful parse but not a valid score.
The range check prints `out of range` instead of breaking `grade_for`'s
contract. Compare the [fixed-input applications](../core/README.md):
they also validate before calling functions with preconditions, but
do not need to handle EOF or bad text.
