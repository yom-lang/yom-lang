# `std.csv` — single-record CSV reading and quoting (P3.40)

```yom
import std.csv

pub fn quote_field(text: string) -> string
pub fn field_at(record: string, index: int) -> Option[string]
pub fn field_count(record: string) -> Option[int]
```

Import the module once, then call through its final path segment,
exactly as with `std.math`. All parameters are ordinary reads: the
caller keeps its text and may reuse it, and every returned string
is freshly owned by the caller.

The implementation is ordinary bundled Yom
([`stdlib/std/csv.yom`](../../stdlib/std/csv.yom)) over two trusted
private operations, `__byte_at(text, index) -> int` and
`__slice(text, start, end) -> string` (`end` exclusive), bound by
resolved identity only inside bundled modules — never as
user-callable functions. The scanners call `__byte_at` only at
guarded indexes and slice only at ASCII delimiters or the ends of
the text, so malformed records produce `None`, never a trap, and
multibyte UTF-8 text is never cut inside a scalar.

## Example

```yom
import std.csv

fn show_field(label: string, take value: Option[string]):
    match value:
        case Option.Some(text):
            print(label + "=" + text)
        case Option.None:
            print(label + "=None")

fn main():
    print(csv.quote_field("a,b"))
    let record = "\"a,b\",c"
    let first = csv.field_at(record, 0)
    show_field("first", move first)
```

This prints:

```text
"a,b"
first=a,b
```

## `quote_field`

Returns `text` unchanged (as a fresh copy) when it contains none
of comma, double quote, CR or LF. Otherwise it wraps the text in
double quotes and doubles every embedded double quote; commas and
newlines inside are then ordinary data:

| Input | Output |
|---|---|
| `plain` | `plain` |
| `` (empty) | `` (empty) |
| `a,b` | `"a,b"` |
| `a"b` | `"a""b"` |
| `a`␊`b` (a newline) | `"a`␊`b"` |

For every text, `field_at(quote_field(text), 0)` is `Some(text)`:
quoting and reading are exact inverses for a single field.

## `field_at` and `field_count`

`field_at(record, index)` returns the `index`-th field (zero
based) of one CSV record, or `None` when the index is negative or
past the last field, or when the record is malformed anywhere —
the whole record is validated before a field is returned, so a
valid first field is still `None` when a later field is broken.
`field_count(record)` returns `Some(n)` with the number of fields
in a valid record, or `None` for a malformed one; use it to tell
"invalid record" apart from "index out of range".

The dialect is strict and comma-only:

- Fields are separated by single commas. The empty record is one
  empty field (`field_count("")` is `Some(1)`), and a trailing
  comma starts a final empty field.
- A field whose **first byte** is a double quote is quoted. Inside
  it, commas and CR/LF bytes are data — embedded newlines are
  preserved exactly — and `""` encodes one literal quote. The
  closing quote must be followed by a comma, the end of the
  record, or one optional trailing LF/CRLF terminator.
- An unquoted field runs to the next comma or the end of the
  record. A double quote anywhere in it, a CR/LF byte in it, or
  any other byte after a closing quote makes the record invalid.
- Spaces are ordinary data. Nothing is trimmed, and a quote after
  a leading space starts an unquoted field (and is invalid there).
- One optional trailing terminator is accepted: a final LF, or a
  final CRLF pair. A lone CR terminator, and any CR/LF outside a
  quoted field other than that terminator, is invalid. Callers
  normally pass a record without its terminator (for example a
  line from `std.io.read_line`, which already strips it).

| Record | `field_at(…, 0)` | `field_count` |
|---|---|---|
| `alpha,beta,gamma` | `Some("alpha")` | `Some(3)` |
| `"a,b",c,` | `Some("a,b")` | `Some(3)` |
| `"line1`␊`line2",done` | `Some("line1`␊`line2")` | `Some(2)` |
| ` (empty)` | `Some("")` | `Some(1)` |
| `"abc` (unterminated) | `None` | `None` |
| `a"b,c` (quote in unquoted field) | `None` | `None` |
| `"a"x,c` (junk after closing quote) | `None` | `None` |

## Limits

One record at a time: no streaming, multi-record files, header
handling, delimiter selection or type conversion, and no implicit
trimming. Reading a file of records means splitting it into
records first — while respecting quoted embedded newlines, which
is exactly what this module does not do for you.

## Conformance fixture

[`fixtures/phase-3/library/data.yom`](../../fixtures/phase-3/library/data.yom)
prints deterministic `label=value` lines for quoting, valid and
invalid records, embedded newlines, an empty record, a trailing
terminator and `field_count`, with expected output checked in as
[`data.yom.stdout`](../../fixtures/phase-3/library/data.yom.stdout).
The fixture spells the LF cases; CR and CRLF terminators go
through the same trailing-terminator branch (Yom string literals
have no `\r` escape to spell them with).
