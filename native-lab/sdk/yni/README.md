# Preparing a YNI provider

For a new C library or Rust crate, start with the
[YNI authoring skill](../../../.agents/skills/yom-yni/SKILL.md).
It includes a mapping worksheet, executable consumers and a review checklist.

## Schema 4: experimental one-call transport

[ADR-048](../../../docs/ADR-048.md) defines the descriptor and frame. This
is not an ABI freeze. Structured success is for SDK probes only until F09.
Generation takes place **before** package consumption, with no toolchain
invocation, downloads or provider loading. From the repository root:

```sh
python3 -B native-lab/sdk/yni/generate.py native-lab/foundation/cases/F08/scalar.json generated
```

Use an absent destination in a trusted, single-writer directory. Copy
`provider.h` and `provider.c` (C), or `provider.rs` (Rust), from
`native-lab/sdk/yni/fixtures/v4/scalar/` into `generated`. Choose **one**
of these archive recipes inside that directory:

```sh
# GNU x86-64 Linux, C
cc -std=c11 -Wall -Wextra -Wstrict-prototypes -Werror -c adapter.c provider.c
ar rcs picture.a adapter.o provider.o
# x64 MSVC developer prompt, C
cl /nologo /std:c11 /W4 /w14255 /WX /MD /c adapter.c provider.c
lib /nologo /OUT:picture.lib adapter.obj provider.obj
# Rust on either host (use picture.lib on MSVC)
rustc --edition=2021 --crate-name picture --crate-type staticlib -D warnings -C panic=abort adapter.rs -o picture.a
```

Never edit generated files. Use `exports.json` plus target, artifact
path/SHA-256 and approved system libraries as for schema 3. The archive
contains one `YNI4-PLAN:` marker with the lowercase SHA-256 of compact,
sorted ASCII SDK JSON including policies and final LF, followed by NUL.
It detects accidental mismatch, not malicious implementations.

Export indices follow sorted keys, beginning at zero. In C include
`bindings.h` from `provider.h`, declare each `yni_pN` using the commented
prototype there and include `provider.h` in the implementation. Macros
scope the external names. Rust `provider.rs` is a sibling module, **not**
a separate rlib; implement `pub fn pN` matching the adapter's typed `call`.
Inputs are read-only for the call. Rust gets `bool`, `&str`, `&[u8]`;
C gets checked byte bool and nonnull pointer/count pairs. Validate and
return all results synchronously. Return the status from exactly one:

* `yni_okN(out, ...)` or `out.ok(...)`: pass the flattened successes in
  field order, optional presence before its payload. Supply initialized
  placeholders for absent subtrees (ignored); no payload for void.
  Slot numbering starts after the inputs. C strings and buffers are
  pointer/byte count pairs. Embedded NUL is data.
* `yni_domainN(out, code, data, len)` or `out.domain(code, detail)`:
  absent is `(NULL,0)` / `None`, present empty is a live pointer with
  zero count / `Some(&[])`. Detail is binary, not text.

Alternatively return a nonzero transport status (1 invalid input, 2
capacity, 3 provider failure). Never truncate or retry. Writers check
capacities and copy immediately. The provider owns and releases its
sources and resources; it never frees, retains or mutates borrowed input
or keeps the writer. C output sources must be readable, initialized and
disjoint from the destination. No callback or unwind.

**Unsafe invariants for review:** the caller owns and frees the initialized
8-aligned frame of the exact planned size, including unset markers. The
adapter has exclusive access through return. Each in-range input loans one
live initialized allocation, immutable and separate from the frame, even a
dummy byte for zero length. Shared inputs may overlap. Null, oversized and
invalid bool/text checks do not prove pointer provenance or extent. Rust
raw slice construction relies on these obligations; probes use disjoint
input arrays and exclusive heap frames with no retained pointers.

`python3 -B native-lab/sdk/yni/check4.py` explicitly builds both directions
in temporary directories, tests missing and mismatched provider declarations
before linking, and compares handwritten callers against the F08 goldens.
Nested trace controls mutate only caller-owned bytes after return.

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
