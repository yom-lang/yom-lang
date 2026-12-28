#!/bin/sh
# Reproducible Linux aggregate smoke with ASan+UBSan instrumentation of the
# current C runtime (crates/yom-runtime/src/runtime.c), linked through YOM_CC
# instead of the embedded runtime archive. Coverage is limited to the C runtime
# helpers and descriptor recursion; Cranelift-generated instructions are not
# instrumented. Run from the repository root or via:
#   rbuild bash crates/yom-driver/tests/aggregate_sanitizers.sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/../../.." && pwd)
yom="$repo_root/target/debug/yom"
runtime_c="$repo_root/crates/yom-runtime/src/runtime.c"

if [ ! -x "$yom" ]; then
    echo "missing built compiler binary: $yom" >&2
    exit 1
fi
if [ ! -f "$runtime_c" ]; then
    echo "missing runtime source: $runtime_c" >&2
    exit 1
fi

workdir=$(mktemp -d "${TMPDIR:-/tmp}/yom-aggregate-asan.XXXXXX")
trap 'rm -rf "$workdir"' EXIT HUP INT TERM

wrapper="$workdir/yom-cc"
cat > "$wrapper" <<'WRAPPER'
#!/bin/sh
set -eu

output=""
object=""
previous=""
for argument in "$@"; do
    if [ "$previous" = "-o" ]; then
        output="$argument"
    fi
    case "$argument" in
        *.o) object="$argument" ;;
    esac
    previous="$argument"
done

if [ -z "$output" ] || [ -z "$object" ]; then
    echo "unexpected YOM_CC link invocation: $*" >&2
    exit 2
fi
: "${YOM_RUNTIME_C:?YOM_RUNTIME_C must point at crates/yom-runtime/src/runtime.c}"

# -no-pie is load-bearing, not cosmetic: PIE sanitized programs
# intermittently (~1 in 4 runs) SIGSEGV inside ld.so's GNU-hash lazy
# symbol resolution (fault at ld.so offset 0x8e17, called from libasan
# interceptor code on first PLT resolution), after which ASan's
# altstack deadly-signal handler loops printing DEADLYSIGNAL. The
# same program linked -no-pie passed 42/42 bounded runs. Sanitizer
# instrumentation and options are unchanged.
exec "${REAL_CC:-cc}" \
    -fsanitize=address,undefined \
    -fno-sanitize-recover=all \
    -fno-omit-frame-pointer \
    -g -O1 \
    -no-pie \
    -o "$output" "$object" "$YOM_RUNTIME_C"
WRAPPER
chmod +x "$wrapper"

source="$workdir/program.yom"
cat > "$source" <<'YOM'
struct Tiny:
    x: u8
resource Record:
    item: Option[Tiny]
    id: int
    fn close(mut self):
        print(self.id)
fn checked_id(n: int) -> Result[int, int]:
    if n < 0:
        return Result.Err(n)
    return Result.Ok(n)
fn open_record(n: int) -> Result[int, int]:
    with record = Record { item: Option.Some(Tiny { x: 9 }), id: checked_id(n)? }:
        return Result.Ok(record.id + 1)
struct Mixed:
    a: u8
    child: Tiny
    tail: u8
struct EmptyField:
    xs: [u8; 0]
struct Wide:
    a: int
    b: int
    c: int
fn bump_count(mut n: int):
    n += 1
fn replace_label(mut s: string):
    s = "sanitized"
fn main():
    let base = live_allocations()
    # Only a fully constructed resource closes. On Err the pending
    # Option and its aggregate payload still need to be dropped.
    match open_record(6):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            print(error)
    match open_record(-3):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            print(error)
    if true:
        let t = Tiny { x: 7 }
        let m = Mixed { a: 1, child: t, tail: 9 }
        var m2 = clone(m)
        m2.tail = 10
        m2.child = Tiny { x: 42 }
        print(m.child.x)
        print(m2.child.x)
        print(m2.tail)
        let ts: [Tiny; 3] = [Tiny { x: 1 }, Tiny { x: 2 }, Tiny { x: 3 }]
        let ts_copy = ts
        print(ts_copy[1].x)
        let e = EmptyField { xs: [] }
        let e2 = clone(e)
        var ws: [Wide; 2] = [Wide { a: 1, b: 2, c: 3 }, Wide { a: 4, b: 5, c: 6 }]
        let ws_copy = ws
        print(ws_copy[1].b)
        var counter = 41
        bump_count(mut counter)
        print(counter)
        var label = "old"
        replace_label(mut label)
        print(label)
        print(to_string(0))
        print(to_string(-42))
        print(to_string(-9223372036854775807 - 1))
        print(to_string(9223372036854775807))
        print("n=" + to_string(7))
        print(len(ws))
    print(live_allocations() - base)
YOM

binary="$workdir/program"
REAL_CC="${REAL_CC:-cc}" \
YOM_RUNTIME_C="$runtime_c" \
YOM_CC="$wrapper" \
"$yom" build "$source" -o "$binary"

cat > "$workdir/expected" <<'EXPECTED'
6
7
-3
7
42
10
2
5
42
sanitized
0
-42
-9223372036854775808
9223372036854775807
n=7
2
0
EXPECTED

# Bounded and fail-closed: a program that hangs (as observed once at
# 98% CPU) is killed after 30s (SIGKILL 5s after SIGTERM) and this
# script exits nonzero instead of spinning indefinitely.
if ! ASAN_OPTIONS="detect_leaks=1:abort_on_error=1" \
    UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1" \
    timeout -k 5s 30s "$binary" > "$workdir/stdout" 2> "$workdir/stderr"; then
    echo "sanitized program failed" >&2
    cat "$workdir/stderr" >&2
    exit 1
fi

if [ -s "$workdir/stderr" ]; then
    echo "sanitized program wrote unexpected stderr:" >&2
    cat "$workdir/stderr" >&2
    exit 1
fi

diff -u "$workdir/expected" "$workdir/stdout"
for name in buffers paths text data outcomes numeric numeric_edges clock; do
    source="$repo_root/fixtures/phase-3/library/$name.yom"
    YOM_RUNTIME_C="$runtime_c" YOM_CC="$wrapper" "$yom" build "$source" -o "$binary"
    ASAN_OPTIONS="detect_leaks=1:abort_on_error=1" \
        UBSAN_OPTIONS="halt_on_error=1:print_stacktrace=1" \
        timeout -k 5s 30s "$binary" > "$workdir/stdout"
    diff -u "$source.stdout" "$workdir/stdout"
done
echo "aggregate sanitizer smoke passed (C runtime instrumentation only; Cranelift code is uninstrumented)"
