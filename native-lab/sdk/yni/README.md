# Preparing a YNI provider

For a new C library or Rust crate, start with the
[YNI authoring skill](../../../.agents/skills/yom-yni/SKILL.md).
It includes a mapping worksheet, executable consumers and a review checklist.

## Schema 3: owned text and bytes

Use `fixtures/owned.json` with the generator below. Each export declares
`yni3_<package>_v1_<name>`, a read-only `profile` of 1–4 `string`, `int`
or `buffer` arguments, a `string` or `buffer` result and a fixed `capacity`
of 1–16777216 bytes. Document that limit. Yom calls the adapter once and
returns `Result[T, int]`. Oversized responses must fail, never truncate.

For example `echo(buffer)` takes `const uint8_t *, uint64_t` in C, then
`uint8_t *dst, uint64_t capacity, uint64_t *written`. Return `int32_t`.
In Rust implement `pub fn echo(src: &[u8], dst: &mut [u8]) -> Result<usize, i32>`.
Use `&str` for text input. Write only within scratch, report the exact byte
count on success (no terminator), and release all provider resources before
returning. No pointer escapes. See `fixtures/owned.c` and `owned.rs`;
`probe` intentionally violates the output protocol for negative tests.

Scratch is initialized, exclusive and separate from all inputs and the
aligned length slot. On error scratch is unspecified and `written` stays
untouched. Invalid inputs map to 1, range to 2, other errors including
invalid output text or lengths to 3. Text is strict UTF-8 including NUL.
See [ADR-038](../../../docs/ADR-038.md) for the complete contract.

## Schema 2: scalar results

Run `python3 generate.py fixtures/measurements.json generated` from this
directory with an absent destination in a trusted, single-writer parent.
The generator validates the entire description before publishing `adapter.c`,
`adapter.rs` and `exports.json` together. It never compiles or loads a provider.
Choose **one** adapter per package. Yom applications just import the package;
see `fixtures/main.yom`.

Use the example's exact schema, ABI, panic and ownership fields. Declare each
export as `yni_<package>_v1_<name>` with an ordered profile of one to four
`int` or `string` entries. Use lowercase ASCII names starting with a letter,
then letters, digits or underscores. Avoid keywords, `main`, `yni_`, `yom_`,
stdint types, platform macros, reserved names and other linked symbols.
Review upstream declarations and licensing before distribution.

## Mapping a library

Provide an ordinary function named after each export. If an upstream library
does not fit, write a small provider mapping; never cast a function pointer
to suppress a mismatch. For `["string"]`:

* C: `int32_t offset(const uint8_t *p, uint64_t n, int64_t *out);` in
  `provider.h`. Expand strings in place as above and pass integers as `int64_t`.
  Compile the generated C11 source against the header with warnings as errors
  (`-Wall -Wextra -Wstrict-prototypes -Werror` or `/W4 /w14255 /WX`).
  Reject declarations like `int32_t offset();` that leave parameter types
  unspecified. Combine both objects with `ar` or
  MSVC `lib`. A matching declaration cannot prove that an archive implements it.
* Rust: `pub fn offset(s: &str) -> Result<i64, i32>` at the `provider`
  crate root. Integers are `i64`. Example Linux preparation from this directory:

```sh
rustc --edition=2021 --crate-name provider --crate-type rlib -C panic=abort fixtures/provider.rs
rustc --edition=2021 --crate-type staticlib -C panic=abort generated/adapter.rs --extern provider=libprovider.rlib -o measurements.a
```

Merge the four `exports.json` fields with the exact host `target`, `artifact`
(`path` relative to the package and `sha256` of the final archive), and any
required `system_libraries` per ADR-035. Inspect `check.py` for both hosts.
Prepare packages explicitly, outside Yom check, build, test and editor paths.

## Safety and errors

For both x64 ABIs, the caller supplies stable initialized readable bytes in one
allocation per nonempty in-range input. Shared inputs can overlap. Non-null
output must be aligned, writable for one `int64_t`, exclusive and disjoint
from every input. The adapter cannot verify these caller obligations.
Providers must not retain, mutate or free inputs, retain output, or unwind.
C providers must initialize the private output on success.

Null output fails first (1). For each string in order: length above `INT64_MAX`
fails (2), null with positive length fails (1), empty becomes non-null empty,
invalid UTF-8 fails (1). These errors skip the provider. The ABI uses explicit
lengths: `"a\0b"` is three bytes, including the embedded NUL.
Do not use `strlen` on borrowed inputs.

Success writes a signed result and returns zero. Failure leaves caller output
untouched. Rust `Err(0)` becomes status 3. Other errors pass through; Yom maps
1 to `Err(1)`, 2 to `Err(2)` and other nonzero statuses to `Err(3)`.

On the approved remote hosts run `cargo build --locked -p yom-cli` then
`python3 native-lab/sdk/yni/check.py` from the workspace root. The check builds
independent providers, exercises the raw ABI and mismatched declarations,
then removes its build directory before checking and building the Yom app.
