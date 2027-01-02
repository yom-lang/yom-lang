# F08-03B handwritten ABI oracles (not an activated provider)

From the repository root on x64 Linux, or an x64 MSVC developer prompt
(use `python` instead of `python3` on Windows):

```
python3 -B native-lab/foundation/cases/F08/check.py
cargo fmt --all -- --check
cargo test --locked -p yom-driver --test f08_oracles
cargo test --locked --release -p yom-driver --test f08_oracles
```

The driver test launches the same Python 3 script. In separate temporary
working directories it compiles oracle.c with cc -std=c11 or cl /std:c11 /MD
and links the object with rustc --edition=2021 -Cpanic=abort. PROVIDER
selects C exports and a Rust caller; cfg(provider) selects Rust exports
and the C caller. Neither declaration set is generated from the other.
Missing tools and failed controls are failures. No SDK, compiler activation,
provider preparation, production fault injection or wrapper semantics here.

`scalar.json` fixes the six picture exports. Length receives a live byte even
at zero length. Enabled receives 0, 1 and deliberately malformed byte 2
(status 1, never a language bool). Limits fills 31 scalar arguments plus
frame, including both negative zero and smallest positive subnormal widths.
32 scalar inputs plus frame must be rejected by the future reader; no such
call is made. Nine scalar calls precede the single image call. The exact
56-byte snapshot (including inactive bytes) is compared to expected.json
outside semantic decoding; no other output depends on padding. Measurement
uses offsets 24/32/40 with label capacity two and inline data at 48.

The synthetic nested result is `{flag:bool, pair:{first:text, second:text},
maybe:optional text}` with detail cap 8 and string caps 3. Declaration order
flattens to 24,32,48,64,72 (88 bytes). `structured.json` lines are case ID,
status, ordered offset:width reads, then outcome. Cases 0–2 distinguish
absence, empty and embedded NUL. Cases 3–8 leave tag, optional or bool unset
or write 2. Cases 9–11 corrupt lengths or second UTF-8. Cases 12–17 cover
detail unset/2, Timeout without detail, Unknown(987) with 00ff, unset and
excess detail lengths. Cases 18–21 return nonzero without permitting reads.
Both decoders instrument nested reads, not provider initialization. Four
separate runs must differ from the golden exactly as predicted: read an
absent length, clear an unset tag, substitute the second length offset for
the first (equal values), or make one extra flush. No image retry.

## Unsafe invariants for independent review

Both sides are single-threaded, synchronous, abort-only. The caller owns
and frees each initialized 8-aligned heap frame (calloc/free or Vec<u64>
drop); its full byte extent matches the selected signature. Only the provider
has mutable access during the call. Input arrays are separate, nonnull,
read-only and live through return. No pointer retention, callback, foreign
free, typed struct overlay or unwind is permitted. Rust raw slice construction
relies on those exact lengths, alignment, initialization and exclusive loans;
byte views of u64 storage have no padding or invalid bit patterns. The C run
entry takes only an integer and owns its allocations. Output slices are
inspected in place before drop, not published as owned language values.
