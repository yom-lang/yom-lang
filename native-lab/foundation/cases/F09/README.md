# F09 structured consumers

From the repository root, `python3 -B native-lab/foundation/cases/F09/consumer.py --prepare-only`
prepares six temporary packages and verifies inventory, target, descriptor,
archive digest and canonical SDK marker without invoking Yom. Replace
`--prepare-only` with `target/debug/yom` for the joined compiler. On Windows
use `python`, `yom.exe` and the x64 MSVC developer environment. Full Windows
isolation requires a disposable GitHub-hosted runner, as for F08.

Each app uses one generated C or Rust archive, never both. The SDK work
directory is gone before F08's network denial and tool recorders run.
Check, test (3 image, 2 nested, 1 web), build, run and the built program
must succeed. Run and binary stdout are respectively `2\n1\n8\n`, `AB\n`
and `404\n`. Six separate programs construct the public PNG type directly;
only the valid one may pass. The image app exercises the raw G5 call and
tests the wrapper separately. Each wrapper invokes its provider once per
operation; instrumented call counts and rollback belong to F09-03A.

These are synthetic operations, not a codec or HTTP client. For review:
Yom owns inputs and scratch; generated glue borrows inputs read-only and
an exclusive initialized frame for the call. Web has only an i32 input.
Providers retain nothing and free nothing on behalf of the caller. C local
bytes and Rust slices are copied synchronously by the SDK. No new unsafe
Rust; review the generated adapter's frame extent, alignment, initialized
bytes and exclusive lifetime per ADR-048. Yom owns converted fields and
releases scratch on scope exit. Wrappers clone owned projections only when
publishing a value (no partial moves); rejected raw values drop locally.
