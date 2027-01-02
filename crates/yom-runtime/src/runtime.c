/*
 * Minimal C runtime shim for native Yom programs (Phase 1).
 *
 * ABI invariants (versioned internal C ABI, see docs/RUNTIME.md and
 * docs/ADR-004.md):
 *   - Managed strings are counted (ADR-037); static diagnostic data
 *     and raw C names are terminated strings without a length prefix.
 *   - yom_contract_trap receives a valid NUL-terminated string pointer owned
 *     by the generated object's read-only data.
 *   - yom_assert_int (ADR-027, P3.40) receives the actual/expected
 *     int64 pair, an invert flag (0 equality, nonzero inequality) and
 *     the caller line/column for bundled `std.testing` assertions:
 *     it returns normally when the check passes, otherwise prints
 *     the actual/expected detail line to stdout and traps as an
 *     assertion failure (kind 3) at that caller position.
 *   - yom_contract_trap_details (ADR-025, P3.33) receives the same function
 *     pointer plus a static NUL-terminated comma-separated labels list
 *     (empty for no inputs) and scalar values already sign/zero-extended
 *     to 64 bits by codegen; bit i of unsigned_mask marks slot i
 *     (left, right, v0..v3) as unsigned. It prints the identical fatal
 *     line, then at most one bounded detail line selected by the exact
 *     YOM_CONTRACT_DETAILS environment value, then aborts.
 *   - Printing flushes stdout so output before a fatal trap is observable.
 *   - yom_runtime_init (ADR-026) is called first by every generated
 *     Windows main/test wrapper and Windows C probe: on MSVC it sets
 *     stdin/stdout/stderr to binary mode once, before any translated
 *     I/O, so explicit LF bytes, CR/LF input and byte 0x1A reach the
 *     CRT untranslated. Invalid streams or a failed mode change
 *     terminate immediately instead of being silently ignored.
 *   - Fatal traps print one line to stderr and terminate immediately
 *     through the shared yom_fatal_terminate helper: abort() on Linux,
 *     _exit(1) on MSVC (no UCRT abort dialog or status 3). They never
 *     return, and no Yom cleanup runs on this path.
 *   - Startup argument snapshot (ADR-029, internal C ABI only; no Yom
 *     builtin calls it): the generated Linux `main(argc, argv)` or
 *     Windows `wmain(argc, wide argv)` wrapper calls
 *     `yom_startup_capture(argc, argv)` before the Yom callee (after
 *     `yom_runtime_init` on Windows), copying each native argument
 *     after argv[0] into tracked owned storage.
 *     `yom_startup_count`, `yom_startup_at` and `yom_startup_length`
 *     read that raw snapshot (pointers valid only until release or
 *     recapture; NULL/`-1` out of range, length in native units:
 *     bytes on Linux, wchar_t units on Windows) and
 *     `yom_startup_release` frees it. The wrapper calls release after
 *     a normal callee return and before `yom_check_leaks`, so startup
 *     storage never counts as a user leak; a trap/abort skips release
 *     under the existing no-cleanup-on-abort policy. No decoding or
 *     validation happens at startup: invalid Linux bytes and unpaired
 *     Windows surrogates are preserved raw for the later strict
 *     `env.args()` decode, and test entries capture `(0, NULL)` so
 *     they always observe an empty snapshot.
 *   - Sealed-owner storage (ADR-029 sealed storage checkpoint; internal
 *     C ABI only, no Yom builtin or foreign call reaches it yet):
 *     `Arguments` and `ProcessOutput` are single non-NULL pointers to the
 *     tracked containers below. Descriptor leaves 6 (Arguments) and 7
 *     (ProcessOutput) are 16-byte headers only (`a=b=0`, size/align
 *     unused, 0 like the string/buffer leaves 1/2) with no child records:
 *     the layout is runtime-private, so `yom_clone_value`/`yom_drop_value`
 *     dispatch leaves 6/7 directly, including when a leaf is an active
 *     enum/Result payload child. The direct helpers (`yom_arguments_*`,
 *     `yom_process_output_*`) are the storage boundary future reviewed
 *     private operations will use; they perform no host effects (no
 *     environment, file or process access) and hold no live OS handle.
 *     `yom_arguments_from_startup` is the one operation in that family
 *     that reads the raw startup snapshot above: it strictly validates
 *     every captured unit sequence before allocating anything, returns
 *     NULL (the caller's `Err(EnvError.InvalidText)` signal) on any
 *     invalid sequence without creating a partial list, and otherwise
 *     returns a fresh owned `Arguments` list of decoded UTF-8 strings,
 *     including for a zero-entry snapshot.
 *     Every allocation goes through `yom_alloc`/`yom_free`, so clones,
 *     growth, accessors and drops balance in the leak counters exactly
 *     like strings and buffers (see the sealed-storage section below
 *     for per-operation accounting and ownership rules).
 *   - Production OS adapters (P5.11/P5.13): `yom_env_get(name, out,
 *     line, column)`, `yom_fs_read_text(path, out, line, column)` and
 *     `yom_fs_write_text(path, text, line, column)` take borrowed
 *     C strings (managed wrappers check counted names first)
 *     and int64 caller coordinates for allocation
 *     traps. They return -1 on success, -2 only for an absent
 *     environment name, and otherwise the exact nonnegative
 *     EnvError/FileError tag; no status sentinel reaches Yom. On
 *     success the lookup/read adapters store one freshly tracked
 *     owned string in `*out`; on absence or failure they clear
 *     `*out` (when `out` itself is non-NULL) and create no string.
 *     Windows strictly converts names and paths from UTF-8 to wide
 *     units and strictly decodes wide environment values back;
 *     Linux passes UTF-8 bytes to the host. File reads accept at
 *     most 8 MiB plus one probe byte and only decode after the
 *     size verdict; writes create/truncate, write completely and
 *     flush the already-written bytes to the OS.
 *   - Private bounded binary file engine (F06-03A; static internal
 *     only, no new public symbol or ABI): static
 *     `yom_os_read_bytes(path, limit, out_data, out_length, line,
 *     column)` and `yom_os_write_bytes(path, data, length, line,
 *     column)` share private transfer loops with per-operation
 *     callbacks/context for real and scripted transfer and close (no
 *     global mutable hooks). A negative read limit returns 4 before any
 *     path work or open. Read storage starts at min(limit+1, 65536),
 *     is capped at limit+1, grows geometrically only when full and
 *     below the cap (copying only initialized bytes and releasing the
 *     old block), and every host transfer is at most 65536 bytes on
 *     both hosts. Reads detect the first extra byte, loop over short
 *     progress, treat a zero read as EOF, retry EINTR, and on success
 *     transfer one tracked block even when empty (caller frees once);
 *     every failure clears the outputs to NULL/0 and frees all scratch,
 *     including TooLarge 4. Writes transfer all bytes in at most
 *     65536-byte chunks, require the existing Windows flush before
 *     success, return 5 on zero progress, may leave a partial prefix
 *     behind, and preserve the OS error mappings and EINTR retry.
 *     Each acquired handle is closed exactly once on success and
 *     recoverable failure; an open failure never closes. Binary
 *     payloads are never UTF-8 validated; the public text wrappers
 *     keep their preflight validation, 8 MiB default limit, status
 *     mapping and ownership.
 *   - Production JSON adapters (P5.15, ADR-030, D-A4-3):
 *     `yom_json_parse(text, out, out_detail, line, column)`,
 *     `yom_json_serialize(value, line, column)`,
 *     `yom_json_field(value, key, out, out_present, line, column)`,
 *     `yom_json_at(value, index, out, out_present, line, column)`,
 *     `yom_json_as_string(value, out, line, column)`,
 *     `yom_json_as_int(value, out, line, column)`,
 *     `yom_json_as_bool(value, out, line, column)`,
 *     `yom_json_is_null(value)`, plus `yom_json_clone` and
 *     `yom_json_drop`: borrowed validated UTF-8 text/handles, -1 for
 *     success and otherwise the exact nonnegative JsonError tag for
 *     the fallible operations, and exactly three tracked allocations
 *     per owned JsonValue. See the production JSON section below for
 *     error precedence, defensive NULL handling and allocation
 *     accounting.
 *   - Production process adapter (P5.14, ADR-029, process-host.md
 *     Option B): `yom_process_run(executable, args, out)` delegates
 *     to the common core with an uncapped INT64_MAX budget, and
 *     `yom_process_run_streamed(executable, args, out)` (identical
 *     signature) shares that core but inherits the parent's
 *     stdout/stderr instead of capturing. All three return -1 on
 *     success (one
 *     fresh owned `ProcessOutput` in `*out`) and otherwise the exact
 *     nonnegative ProcessError tag (InvalidPath 0, InvalidArgument
 *     1, Launch 2, Capture 3, Wait 4) with `*out` cleared and no
 *     output exposed. `max_bytes` is the per-stream capture cap:
 *     zero allows only empty streams, a negative value is
 *     InvalidArgument after path validation, and there is no other
 *     ceiling. `yom_process_stdout` and
 *     `yom_process_stderr` return one fresh independent `YomBuffer`
 *     clone (NULL only for a NULL output, like the existing
 *     `yom_process_output_stdout`/`stderr` storage helpers they wrap),
 *     and `yom_process_status(output, detail)` returns the
 *     termination tag (Exited 0, Signaled 1, -1 for a NULL output)
 *     while storing the exit code or signal number in `*detail` when
 *     `detail` is non-NULL. See the production process section below
 *     for validation precedence, the poll/Peek reader loop, direct-
 *     child cancellation, wait retry and the test-only wait scripts.
 *   - Interactive child process adapter (ADR-031):
 *     `yom_process_spawn(executable, args, out)`,
 *     `yom_process_pump(child, input, offset, timeout_ms, out)`,
 *     `yom_process_stdout_chunk(child, line, column)`,
 *     `yom_process_stderr_chunk(child, line, column)`,
 *     `yom_process_close_stdin(child)`,
 *     `yom_process_exited(child)`, `yom_process_done(child)`,
 *     `yom_process_finish(child, kind, detail)`,
 *     `yom_process_cancel(child, kind, detail)`,
 *     `yom_process_stdin_closed(child)` and `yom_child_drop(child)`:
 *     handle-valued `YomChild` pointers, explicit output pointers
 *     zeroed on error, -1 on success or the exact nonnegative
 *     ProcessError tag otherwise. See the interactive child section
 *     below for the pump step, flag, finalization and drop rules.
 */

#if !defined(_MSC_VER) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#if defined(_MSC_VER)
#include <fcntl.h>
#include <io.h>
#include <malloc.h>
#else
#include <signal.h>
#endif

static uint64_t yom_allocation_count = 0;
static uint64_t yom_deallocation_count = 0;

static int64_t yom_alloc_alignment(uint64_t align) {
    if (align == 0 || (align & (align - 1)) != 0) {
        return -1;
    }
    if (align < sizeof(void *)) {
        align = sizeof(void *);
    }
    return (int64_t)align;
}

void yom_trap(int64_t kind, int64_t line, int64_t column);

/*
 * Shared immediate termination for every fatal path, including leak
 * failures (ADR-026): flush stdout/stderr, then abort() on Linux or
 * _exit(1) on MSVC. Callers print their diagnostic first and keep
 * their existing stdout flush before that print, preserving merged
 * stdout/stderr ordering. _exit avoids the UCRT abort dialog, extra
 * messages and status 3; a normal `return 3` from generated code
 * still exits 3, so a fatal diagnostic stays distinguishable. No Yom
 * cleanup runs after this point.
 */
static void yom_fatal_terminate(void) {
    (void)fflush(stdout);
    (void)fflush(stderr);
#if defined(_MSC_VER)
    _exit(1);
#else
    abort();
#endif
}

/*
 * Startup stream setup (ADR-026), called first in generated Windows
 * main/test wrappers and in native Windows C probes, before generated
 * code performs any I/O (including direct puts calls). On MSVC the
 * three CRT streams are set to binary mode so ADR-020 byte semantics
 * hold through the native CRT: an LF in input is exactly LF (CRLF
 * handling stays in yom_read_line), a lone CR and byte 0x1A are data,
 * and explicit LF output is never translated to CRLF. On Linux there
 * is no text/binary distinction, so only the validity check applies.
 * Invalid streams and failed mode changes are handled explicitly
 * before any translated I/O: stderr is switched first so that, once
 * it is known-valid binary output, a stdin/stdout failure can be
 * reported on it untranslated; if stderr itself is invalid its mode
 * change fails, termination is silent rather than writing translated
 * output to an untrusted stream. Re-calling re-applies the check and
 * modes to the current stream globals, so it is idempotent.
 */
#if defined(_MSC_VER)
/* UCRT stream macros are not assignable. Let probes supply missing streams. */
void yom_init_streams(FILE *input, FILE *output, FILE *errors) {
    if (errors == NULL || _fileno(errors) < 0 ||
        _setmode(_fileno(errors), _O_BINARY) == -1) {
        yom_fatal_terminate();
    }
    if (input == NULL || _fileno(input) < 0 ||
        _setmode(_fileno(input), _O_BINARY) == -1 || output == NULL ||
        _fileno(output) < 0 || _setmode(_fileno(output), _O_BINARY) == -1) {
        fprintf(errors, "fatal error: runtime initialization failed\n");
        yom_fatal_terminate();
    }
}
#endif

void yom_runtime_init(void) {
#if defined(_MSC_VER)
    yom_init_streams(stdin, stdout, stderr);
#else
    if (stdin == NULL || stdout == NULL || stderr == NULL) {
        if (stderr != NULL) {
            fprintf(stderr, "fatal error: runtime initialization failed\n");
        }
        yom_fatal_terminate();
    }
#endif
}

void yom_print_bool(int64_t value) {
    puts(value != 0 ? "true" : "false");
    fflush(stdout);
}

void yom_print_int(int64_t value) {
    printf("%" PRId64 "\n", value);
    fflush(stdout);
}

void yom_print_uint(uint64_t value) {
    printf("%" PRIu64 "\n", value);
    fflush(stdout);
}

/*
 * Canonical float print format (docs/ADR-004.md D3): printf("%g") with the
 * default precision of 6 significant digits, trailing fractional zeros
 * removed, and a signed at-least-two-digit exponent for scientific notation.
 * The MIR interpreter implements the same format.
 */
void yom_print_f32(float value) {
    printf("%g\n", (double)value);
    fflush(stdout);
}

void yom_print_f64(double value) {
    printf("%g\n", value);
    fflush(stdout);
}

int64_t yom_string_len(const char *string);

int64_t yom_write_stream(const char *text, int64_t diagnostic) {
    FILE *stream = diagnostic ? stderr : stdout;
    size_t length = (size_t)yom_string_len(text);
    if (ferror(stream)) {
        return -1;
    }
#if !defined(_MSC_VER)
    /* Single-threaded native entry points: a closed pipe is an Io
     * outcome. Restore the inherited disposition before returning. */
    struct sigaction previous, ignore = {0};
    ignore.sa_handler = SIG_IGN;
    sigemptyset(&ignore.sa_mask);
    if (sigaction(SIGPIPE, &ignore, &previous) != 0) {
        return -1;
    }
#endif
    size_t written = fwrite(text, 1, length, stream);
    int failed = fflush(stream) != 0 || ferror(stream) || written != length;
#if !defined(_MSC_VER)
    if (sigaction(SIGPIPE, &previous, NULL) != 0) {
        failed = 1;
    }
#endif
    return failed ? -1 : (int64_t)length;
}

static const char *trap_name(int64_t kind) {
    switch (kind) {
    case 1:
        return "integer overflow";
    case 2:
        return "division by zero";
    case 3:
        return "assertion failed";
    case 4:
        return "unreachable code reached";
    case 5:
        return "index out of bounds";
    case 6:
        return "allocation failed";
    case 7:
        return "invariant failed";
    case 8:
        return "system clock unavailable";
    default:
        return "unknown trap";
    }
}

void yom_trap(int64_t kind, int64_t line, int64_t column) {
    fflush(stdout);
    fprintf(stderr,
            "fatal error: %s at line %" PRId64 ", column %" PRId64 "\n",
            trap_name(kind), line, column);
    fflush(stderr);
    yom_fatal_terminate();
}

/*
 * Bundled `std.testing` integer assertions (ADR-027, P3.40). Codegen
 * emits this call at the caller's site for direct qualified calls to
 * `assert_eq_int` (invert 0) / `assert_ne_int` (invert nonzero), so
 * `line`/`column` name the call in the caller's file. A passing
 * check returns normally. A failing check prints the
 * actual/expected detail line to stdout (flushed, like every print
 * helper, so the test runner can surface it), then traps through
 * the shared `yom_trap` assertion category at the caller position.
 * The MIR interpreter prints the identical stdout line before
 * trapping; the differential tests keep the two in sync, including
 * signed extrema (plain PRId64 formatting never negates).
 */
void yom_assert_int(int64_t actual, int64_t expected, int64_t invert,
                    int64_t line, int64_t column) {
    int equal = actual == expected;
    if (invert ? !equal : equal) {
        return;
    }
    if (invert) {
        printf("testing assertion failed: actual %" PRId64
               ", expected different from %" PRId64 "\n",
               actual, expected);
    } else {
        printf("testing assertion failed: actual %" PRId64 ", expected %" PRId64
               "\n",
               actual, expected);
    }
    fflush(stdout);
    yom_trap(3, line, column);
}

/*
 * The unchanged fatal contract line, shared byte for byte by
 * yom_contract_trap and the P3.33 detail entry point below. It
 * flushes stdout first so output before the failure is observable.
 */
static void yom_print_contract_fatal(int64_t kind, const char *function,
                                     int64_t line, int64_t column) {
    const char *clause = kind == 0   ? "precondition"
                         : kind == 1 ? "postcondition"
                         : kind == 2 ? "invariant"
                                     : "contract clause";
    fflush(stdout);
    if (function != NULL && function[0] != '\0') {
        fprintf(stderr,
                "fatal error: %s failed in function `%s` at line %" PRId64
                ", column %" PRId64 "\n",
                clause, function, line, column);
    } else {
        fprintf(stderr,
                "fatal error: %s failed at line %" PRId64 ", column %" PRId64
                "\n",
                clause, line, column);
    }
}

void yom_contract_trap(int64_t kind, const char *function, int64_t line,
                       int64_t column) {
    yom_print_contract_fatal(kind, function, line, column);
    fflush(stderr);
    yom_fatal_terminate();
}

/*
 * Opt-in bounded contract failure detail (ADR-025, P3.33). The
 * detail is preformatted into a bounded stack buffer (the complete
 * encoded line, including its trailing LF, is at most 2048 bytes);
 * on any formatting failure or excess no second line is emitted and
 * the original fatal line stands alone. Selection is the exact
 * environment value: "text" or "json"; every other value is off, so
 * default output never leaks values. Values arrive sign/zero-
 * extended to 64 bits, so a signed slot prints as int64_t (signed
 * minimum formats without overflow through the bit pattern) and an
 * unsigned slot as uint64_t (lossless through 18446744073709551615).
 */
#define YOM_DETAIL_MAX_CONTENT 2047

typedef struct {
    char *buffer;
    size_t capacity;
    size_t length;
    int failed;
} YomDetailBuffer;

static void yom_detail_append_mem(YomDetailBuffer *out, const char *text,
                                  size_t length) {
    if (out->failed) {
        return;
    }
    if (out->length > out->capacity || length > out->capacity - out->length) {
        out->failed = 1;
        return;
    }
    if (length > 0) {
        memcpy(out->buffer + out->length, text, length);
        out->length += length;
    }
}

static void yom_detail_append_str(YomDetailBuffer *out, const char *text) {
    yom_detail_append_mem(out, text, strlen(text));
}

static void yom_detail_append_char(YomDetailBuffer *out, char character) {
    yom_detail_append_mem(out, &character, 1);
}

/* Formats one 64-bit slot into `tmp` (at least 32 bytes). */
static int yom_detail_format_value(char *tmp, size_t size, uint64_t bits,
                                   int is_unsigned) {
    int written;
    if (is_unsigned) {
        written = snprintf(tmp, size, "%" PRIu64, bits);
    } else {
        int64_t signed_value;
        memcpy(&signed_value, &bits, sizeof(signed_value));
        written = snprintf(tmp, size, "%" PRId64, signed_value);
    }
    return written >= 0 && (size_t)written < size;
}

static void yom_detail_append_value(YomDetailBuffer *out, uint64_t bits,
                                    int is_unsigned) {
    char tmp[32];
    if (!yom_detail_format_value(tmp, sizeof(tmp), bits, is_unsigned)) {
        out->failed = 1;
        return;
    }
    yom_detail_append_str(out, tmp);
}

static void yom_detail_append_json_slice(YomDetailBuffer *out, const char *text,
                                         size_t length) {
    size_t index;
    yom_detail_append_char(out, '"');
    for (index = 0; index < length; index += 1) {
        unsigned char character = (unsigned char)text[index];
        if (character == '"' || character == '\\') {
            char escaped[2];
            escaped[0] = '\\';
            escaped[1] = (char)character;
            yom_detail_append_mem(out, escaped, sizeof(escaped));
        } else if (character < 0x20) {
            char escaped[8];
            int written = snprintf(escaped, sizeof(escaped), "\\u%04x",
                                   (unsigned int)character);
            if (written < 0 || (size_t)written >= sizeof(escaped)) {
                out->failed = 1;
                return;
            }
            yom_detail_append_mem(out, escaped, (size_t)written);
        } else {
            yom_detail_append_char(out, (char)character);
        }
    }
    yom_detail_append_char(out, '"');
}

static void yom_detail_append_i64(YomDetailBuffer *out, int64_t value) {
    char tmp[32];
    int written = snprintf(tmp, sizeof(tmp), "%" PRId64, value);
    if (written < 0 || (size_t)written >= sizeof(tmp)) {
        out->failed = 1;
        return;
    }
    yom_detail_append_mem(out, tmp, (size_t)written);
}

static void yom_detail_append_json_value(YomDetailBuffer *out, uint64_t bits,
                                         int is_unsigned) {
    char tmp[32];
    if (!yom_detail_format_value(tmp, sizeof(tmp), bits, is_unsigned)) {
        out->failed = 1;
        return;
    }
    yom_detail_append_json_slice(out, tmp, strlen(tmp));
}

void yom_contract_trap_details(int64_t kind, const char *function,
                               int64_t line, int64_t column,
                               const char *labels, uint64_t unsigned_mask,
                               uint64_t left, uint64_t right, uint64_t v0,
                               uint64_t v1, uint64_t v2, uint64_t v3) {
    const char *mode_value;
    int mode = 0;
    char buffer[YOM_DETAIL_MAX_CONTENT + 2];
    YomDetailBuffer out;
    const char *label_starts[4] = {NULL, NULL, NULL, NULL};
    size_t label_lengths[4] = {0, 0, 0, 0};
    size_t label_count = 0;
    int labels_ok = 1;
    uint64_t values[4] = {0, 0, 0, 0};
    size_t index;

    yom_print_contract_fatal(kind, function, line, column);

    mode_value = getenv("YOM_CONTRACT_DETAILS");
    if (mode_value != NULL && strcmp(mode_value, "text") == 0) {
        mode = 1;
    } else if (mode_value != NULL && strcmp(mode_value, "json") == 0) {
        mode = 2;
    }

    values[0] = v0;
    values[1] = v1;
    values[2] = v2;
    values[3] = v3;

    if (labels != NULL && labels[0] != '\0') {
        const char *cursor = labels;
        for (;;) {
            const char *comma = strchr(cursor, ',');
            size_t length =
                comma != NULL ? (size_t)(comma - cursor) : strlen(cursor);
            size_t offset;
            if (label_count >= 4 || length == 0) {
                labels_ok = 0;
                break;
            }
            for (offset = 0; offset < length; offset += 1) {
                unsigned char character = (unsigned char)cursor[offset];
                int allowed = (character >= 'A' && character <= 'Z') ||
                              (character >= 'a' && character <= 'z') ||
                              (character >= '0' && character <= '9') ||
                              character == '_' || character == '.' ||
                              character == '(' || character == ')';
                if (!allowed) {
                    labels_ok = 0;
                    break;
                }
            }
            if (!labels_ok) {
                break;
            }
            label_starts[label_count] = cursor;
            label_lengths[label_count] = length;
            label_count += 1;
            if (comma == NULL) {
                break;
            }
            cursor = comma + 1;
            if (cursor[0] == '\0') {
                labels_ok = 0;
                break;
            }
        }
    }

    if ((kind == 0 || kind == 1) && mode != 0 && labels_ok) {
        out.buffer = buffer;
        out.capacity = YOM_DETAIL_MAX_CONTENT;
        out.length = 0;
        out.failed = 0;
        if (mode == 1) {
            yom_detail_append_str(&out, "contract details: left=");
            yom_detail_append_value(&out, left, (unsigned_mask & 1u) != 0);
            yom_detail_append_str(&out, " right=");
            yom_detail_append_value(&out, right, (unsigned_mask & 2u) != 0);
            for (index = 0; index < label_count; index += 1) {
                yom_detail_append_char(&out, ' ');
                yom_detail_append_mem(&out, label_starts[index],
                                      label_lengths[index]);
                yom_detail_append_char(&out, '=');
                yom_detail_append_value(&out, values[index],
                                        (unsigned_mask & (4u << index)) != 0);
            }
        } else {
            yom_detail_append_str(&out, "{\"v\":1,\"kind\":\"");
            yom_detail_append_str(&out, kind == 0 ? "precondition"
                                                  : "postcondition");
            yom_detail_append_str(&out, "\",\"function\":");
            if (function != NULL) {
                yom_detail_append_json_slice(&out, function, strlen(function));
            } else {
                yom_detail_append_json_slice(&out, "", 0);
            }
            yom_detail_append_str(&out, ",\"line\":");
            yom_detail_append_i64(&out, line);
            yom_detail_append_str(&out, ",\"column\":");
            yom_detail_append_i64(&out, column);
            yom_detail_append_str(&out, ",\"left\":");
            yom_detail_append_json_value(&out, left,
                                         (unsigned_mask & 1u) != 0);
            yom_detail_append_str(&out, ",\"right\":");
            yom_detail_append_json_value(&out, right,
                                         (unsigned_mask & 2u) != 0);
            yom_detail_append_str(&out, ",\"inputs\":[");
            for (index = 0; index < label_count; index += 1) {
                if (index > 0) {
                    yom_detail_append_char(&out, ',');
                }
                yom_detail_append_str(&out, "{\"label\":");
                yom_detail_append_json_slice(&out, label_starts[index],
                                             label_lengths[index]);
                yom_detail_append_str(&out, ",\"value\":");
                yom_detail_append_json_value(
                    &out, values[index], (unsigned_mask & (4u << index)) != 0);
                yom_detail_append_char(&out, '}');
            }
            yom_detail_append_str(&out, "]}");
        }
        if (!out.failed) {
            buffer[out.length] = '\n';
            buffer[out.length + 1] = '\0';
            fputs(buffer, stderr);
        }
    }
    fflush(stderr);
    yom_fatal_terminate();
}

/*
 * Phase 2 allocator interface (P2.02). Allocation sizes/alignments are checked
 * before calling the platform aligned allocator (_aligned_malloc on MSVC,
 * paired with _aligned_free; aligned_alloc elsewhere, paired with free) —
 * the rounded size satisfies both allocators' multiple-of-alignment rule.
 * Allocation failure aborts through the normal trap path with the
 * allocation-failure category and source position. Every successful
 * allocation increments the allocation counter and every non-null yom_free
 * increments the deallocation counter.
 */
void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column) {
    int64_t checked_align = yom_alloc_alignment(align);
    if (checked_align < 0) {
        yom_trap(6, line, column);
    }
    uint64_t alignment = (uint64_t)checked_align;
    if (size == 0) {
        size = 1;
    }
    if (size > SIZE_MAX - alignment) {
        yom_trap(6, line, column);
    }
    uint64_t rounded = (size + alignment - 1) & ~(alignment - 1);
    if (rounded == 0) {
        yom_trap(6, line, column);
    }
#if defined(_MSC_VER)
    void *pointer = _aligned_malloc((size_t)rounded, (size_t)alignment);
#else
    void *pointer = aligned_alloc(alignment, (size_t)rounded);
#endif
    if (pointer == NULL) {
        yom_trap(6, line, column);
    }
    memset(pointer, 0, (size_t)rounded);
    yom_allocation_count += 1;
    return pointer;
}

void yom_free(void *pointer) {
    if (pointer == NULL) {
        return;
    }
#if defined(_MSC_VER)
    _aligned_free(pointer);
#else
    free(pointer);
#endif
    yom_deallocation_count += 1;
}

int64_t yom_alloc_count(void) {
    return (int64_t)yom_allocation_count;
}

int64_t yom_free_count(void) {
    return (int64_t)yom_deallocation_count;
}

int64_t yom_live_allocations(void) {
    return (int64_t)(yom_allocation_count - yom_deallocation_count);
}

void yom_check_leaks(void) {
    int64_t live = yom_live_allocations();
    if (live != 0) {
        fflush(stdout);
        fprintf(stderr,
                "fatal error: memory leak: %" PRId64
                " allocation(s) still live\n",
                live);
        fflush(stderr);
        yom_fatal_terminate();
    }
}

/*
 * Raw owned startup argument snapshot (ADR-029). This is internal C
 * ABI between the generated native entry wrapper and this runtime;
 * it is not a Yom builtin and generated Yom code does not call the
 * accessors in this checkpoint. `YomStartupUnit` is the host's native
 * argument unit: bytes (`char`) on Linux, wide units (`wchar_t`) on
 * MSVC, so one definition serves both entry ABIs. The state is
 * process-global and single-threaded by construction: capture runs
 * once in the generated wrapper before any Yom code, and release runs
 * on its normal-return path before the leak check. OS argv slots
 * cannot contain an embedded NUL, so each copied unit sequence is
 * NUL-terminated exactly like its source. A NULL slot (never produced
 * by either OS for `0 <= i < argc`, but defended against here)
 * becomes an owned empty unit so indices stay aligned, and
 * `argc <= 1` or a NULL argv yields the empty snapshot. Copying uses
 * the tracked allocator, so a snapshot of N arguments accounts for
 * live allocations until release (one array plus one allocation per
 * argument; zero arguments allocate nothing); allocation failure
 * traps through the ordinary allocation-failure path at line 0,
 * column 0, since startup has no Yom source span.
 */
#if defined(_MSC_VER)
typedef wchar_t YomStartupUnit;
#else
typedef char YomStartupUnit;
#endif

static YomStartupUnit **yom_startup_items = NULL;
static uint64_t yom_startup_arg_count = 0;

static uint64_t yom_startup_unit_length(const YomStartupUnit *unit) {
    uint64_t length = 0;
    if (unit == NULL) {
        return 0;
    }
    while (unit[length] != 0) {
        length += 1;
    }
    return length;
}

void yom_startup_release(void) {
    uint64_t index;
    for (index = 0; index < yom_startup_arg_count; index += 1) {
        yom_free(yom_startup_items[index]);
    }
    yom_free(yom_startup_items);
    yom_startup_items = NULL;
    yom_startup_arg_count = 0;
}

void yom_startup_capture(int argc, YomStartupUnit **argv) {
    uint64_t count;
    uint64_t index;
    /* Re-capture replaces any previous snapshot without leaking it. */
    yom_startup_release();
    if (argc <= 1 || argv == NULL) {
        return;
    }
    count = (uint64_t)argc - 1;
    if (count > SIZE_MAX / sizeof(YomStartupUnit *)) {
        yom_trap(6, 0, 0);
    }
    yom_startup_items = (YomStartupUnit **)yom_alloc(
        count * (uint64_t)sizeof(YomStartupUnit *), _Alignof(YomStartupUnit *),
        0, 0);
    yom_startup_arg_count = count;
    for (index = 0; index < count; index += 1) {
        YomStartupUnit *source = argv[(size_t)index + 1];
        uint64_t length = yom_startup_unit_length(source);
        uint64_t bytes;
        YomStartupUnit *copy;
        if (length > SIZE_MAX / sizeof(YomStartupUnit) - 1) {
            yom_trap(6, 0, 0);
        }
        bytes = (length + 1) * (uint64_t)sizeof(YomStartupUnit);
        copy = (YomStartupUnit *)yom_alloc(bytes, _Alignof(YomStartupUnit), 0,
                                           0);
        if (length > 0) {
            memcpy(copy, source,
                   (size_t)(length * (uint64_t)sizeof(YomStartupUnit)));
        }
        copy[length] = 0;
        yom_startup_items[index] = copy;
    }
}

int64_t yom_startup_count(void) {
    return (int64_t)yom_startup_arg_count;
}

const YomStartupUnit *yom_startup_at(int64_t index) {
    if (index < 0 || (uint64_t)index >= yom_startup_arg_count) {
        return NULL;
    }
    return yom_startup_items[index];
}

int64_t yom_startup_length(int64_t index) {
    const YomStartupUnit *unit = yom_startup_at(index);
    if (unit == NULL) {
        return -1;
    }
    return (int64_t)yom_startup_unit_length(unit);
}

/* ADR-037. A managed string points eight bytes into its one allocation.
 * Keep the byte count private: never read a prefix from a C string or
 * interior slice. The extra trailing zero is not part of the payload. */
int64_t yom_string_len(const char *string) {
    uint64_t length = 0;
    if (string != NULL) {
        memcpy(&length, string - sizeof(length), sizeof(length));
    }
    return (int64_t)length;
}

char *yom_string_new(const char *data, uint64_t len, int64_t line,
                     int64_t column) {
    if (len > INT64_MAX || len > SIZE_MAX - sizeof(len) - 1) {
        yom_trap(6, line, column);
    }
    char *base = (char *)yom_alloc(sizeof(len) + len + 1, 1, line, column);
    memcpy(base, &len, sizeof(len));
    char *result = base + sizeof(len);
    if (len > 0 && data != NULL) {
        memcpy(result, data, (size_t)len);
    }
    result[len] = '\0';
    return result;
}

void yom_string_drop(char *string) {
    if (string != NULL) yom_free(string - sizeof(uint64_t));
}

char *yom_string_clone(const char *string, int64_t line, int64_t column) {
    if (string == NULL) {
        return NULL;
    }
    return yom_string_new(string, (uint64_t)yom_string_len(string), line, column);
}

char *yom_string_concat(const char *left, const char *right, int64_t line,
                        int64_t column) {
    uint64_t left_len = (uint64_t)yom_string_len(left);
    uint64_t right_len = (uint64_t)yom_string_len(right);
    if (left_len > SIZE_MAX - right_len - 1) {
        yom_trap(6, line, column);
    }
    uint64_t total = left_len + right_len;
    char *result = yom_string_new(NULL, total, line, column);
    if (left_len > 0) {
        memcpy(result, left, (size_t)left_len);
    }
    if (right_len > 0) {
        memcpy(result + left_len, right, (size_t)right_len);
    }
    return result;
}

int32_t yom_string_different(const char *left, const char *right) {
    size_t n = (size_t)yom_string_len(left);
    return n != (size_t)yom_string_len(right) || (n && memcmp(left, right, n) != 0);
}

/* ADR-037 counted ordering: compare the stored byte prefix as unsigned
 * bytes, then the shorter prefix first. Borrowed managed handles only;
 * no allocation, mutation, or C-string probing. */
int32_t yom_string_compare(const char *left, const char *right) {
    size_t left_len = (size_t)yom_string_len(left);
    size_t right_len = (size_t)yom_string_len(right);
    size_t common = left_len < right_len ? left_len : right_len;
    if (common > 0) {
        int order = memcmp(left, right, common);
        if (order < 0) {
            return -1;
        }
        if (order > 0) {
            return 1;
        }
    }
    if (left_len < right_len) {
        return -1;
    }
    if (left_len > right_len) {
        return 1;
    }
    return 0;
}

void yom_print_string(const char *text) {
    fwrite(text, 1, (size_t)yom_string_len(text), stdout);
    fputc('\n', stdout);
}

/* Convert only complete, NUL-free handles to native names. The existing
 * OS entry points reject NULL with their ordinary typed errors. */
static const char *yom_os_name(const char *text) {
    if (!text || memchr(text, 0, (size_t)yom_string_len(text))) return NULL;
    return text;
}

int64_t yom_hash_int(int64_t value) {
    return value;
}

int64_t yom_hash_string(const char *string) {
    const unsigned char *bytes = (const unsigned char *)string;
    int64_t length = yom_string_len(string);
    uint64_t hash = 14695981039346656037ULL;
    for (int64_t i = 0; i < length; i++) {
        hash ^= (uint64_t)bytes[i];
        hash *= 1099511628211ULL;
    }
    int64_t result = 0;
    memcpy(&result, &hash, sizeof(result));
    return result;
}

/*
 * Interactive line input (P3.23, ADR-020). `yom_read_line` flushes
 * stdout before it can block, then reads one line from stdin with a
 * bounded stack scratch buffer (at most 65,537 bytes are retained:
 * the 65,536-byte payload limit plus one possible CR before LF;
 * further bytes latch `excess` while draining through LF/EOF). On
 * success it returns -1 and stores an ordinary owned string through
 * `yom_string_new` (the only tracked allocation) in `*out`; otherwise
 * it returns the `InputError` tag (0 EndOfInput, 1 Io, 2 InvalidText,
 * 3 LineTooLong) with `*out` NULL and never returns partial data.
 * Length is judged before encoding, and strict Unicode-scalar UTF-8
 * including U+0000 is validated before any string exists.
 * On MSVC this relies on yom_runtime_init having set stdin to binary
 * mode first, so CRLF arrives as data for the rule above and byte
 * 0x1A is not translated to EOF by the CRT.
 */
static int yom_valid_utf8_payload(const unsigned char *data, uint64_t len) {
    uint64_t i = 0;
    while (i < len) {
        unsigned char b0 = data[i];
        if (b0 < 0x80) {
            i += 1;
            continue;
        }
        uint64_t need;
        unsigned char lo = 0x80;
        unsigned char hi = 0xBF;
        if (b0 >= 0xC2 && b0 <= 0xDF) {
            need = 1;
        } else if (b0 == 0xE0) {
            need = 2;
            lo = 0xA0;
        } else if (b0 >= 0xE1 && b0 <= 0xEC) {
            need = 2;
        } else if (b0 == 0xED) {
            need = 2;
            hi = 0x9F;
        } else if (b0 == 0xEE || b0 == 0xEF) {
            need = 2;
        } else if (b0 == 0xF0) {
            need = 3;
            lo = 0x90;
        } else if (b0 >= 0xF1 && b0 <= 0xF3) {
            need = 3;
        } else if (b0 == 0xF4) {
            need = 3;
            hi = 0x8F;
        } else {
            return 0;
        }
        if (i + need >= len) {
            return 0;
        }
        if (data[i + 1] < lo || data[i + 1] > hi) {
            return 0;
        }
        for (uint64_t k = 2; k <= need; k += 1) {
            unsigned char cont = data[i + k];
            if (cont < 0x80 || cont > 0xBF) {
                return 0;
            }
        }
        i += need + 1;
    }
    return 1;
}

int64_t yom_read_line(char **out, int64_t line, int64_t column) {
    unsigned char buffer[65537];
    uint64_t length = 0;
    int any_bytes = 0;
    int excess = 0;
    if (out == NULL) {
        return 1;
    }
    *out = NULL;
    /* A prior prompt flush may already have failed stickily (the
       print helpers ignore their flush result): an empty retry flush
       can then succeed, so the sticky error indicator itself must
       be checked before reading anything. */
    if (ferror(stdout) || fflush(stdout) != 0) {
        return 1;
    }
    for (;;) {
        /* Clear errno first so a stale EINTR from an earlier,
           unrelated failure cannot misclassify this read. */
        errno = 0;
        int c = fgetc(stdin);
        if (c == EOF) {
            if (ferror(stdin)) {
                int saved_errno = errno;
                if (saved_errno == EINTR) {
                    /* The error indicator stays set after an
                       interruption; clear it before retrying or the
                       next clean EOF is misread as another EINTR
                       and the loop spins. */
                    clearerr(stdin);
                    continue;
                }
                return 1;
            }
            if (!any_bytes) {
                return 0;
            }
            if (excess || length > 65536) {
                return 3;
            }
            if (!yom_valid_utf8_payload(buffer, length)) {
                return 2;
            }
            *out = yom_string_new((const char *)buffer, length, line, column);
            return -1;
        }
        unsigned char byte = (unsigned char)c;
        any_bytes = 1;
        if (byte == '\n') {
            if (length > 0 && buffer[length - 1] == '\r') {
                length -= 1;
            }
            if (excess || length > 65536) {
                return 3;
            }
            if (!yom_valid_utf8_payload(buffer, length)) {
                return 2;
            }
            *out = yom_string_new((const char *)buffer, length, line, column);
            return -1;
        }
        if (length < sizeof(buffer)) {
            buffer[length] = byte;
            length += 1;
        } else {
            excess = 1;
        }
    }
}

/*
 * Checked UTF-8 byte access (P3.23, ADR-020): the byte at a byte
 * index as an integer in 0..255 against the string's actual byte
 * length, or the ordinary bounds-check trap (kind 5) like
 * `yom_buffer_get`. The stored byte count is the byte
 * length.
 */
uint64_t yom_string_byte_at(const char *string, int64_t index, int64_t line,
                            int64_t column) {
    if (string == NULL || index < 0 ||
        (uint64_t)index >= (uint64_t)yom_string_len(string)) {
        yom_trap(5, line, column);
    }
    return (uint64_t)(unsigned char)string[index];
}

/*
 * Checked UTF-8 byte-range slice (P3.40, ADR-027): a freshly owned
 * copy of `string[start..end]`, or the ordinary bounds-check trap
 * (kind 5) like `yom_string_byte_at`. Both offsets must satisfy
 * `0 <= start <= end <= byte length` and lie on scalar boundaries:
 * an offset is a boundary at the end of the text or at a byte that
 * is not a UTF-8 continuation byte (0x80..0xBF), which is exact
 * because every string payload was validated as UTF-8 at
 * construction, including U+0000.
 */
char *yom_string_slice(const char *string, int64_t start, int64_t end,
                       int64_t line, int64_t column) {
    if (string == NULL) {
        yom_trap(5, line, column);
    }
    uint64_t length = (uint64_t)yom_string_len(string);
    if (start < 0 || end < start || (uint64_t)end > length) {
        yom_trap(5, line, column);
    }
    const unsigned char *bytes = (const unsigned char *)string;
    if ((uint64_t)start < length) {
        unsigned char start_byte = bytes[start];
        if (start_byte >= 0x80 && start_byte <= 0xBF) {
            yom_trap(5, line, column);
        }
    }
    if ((uint64_t)end < length) {
        unsigned char end_byte = bytes[end];
        if (end_byte >= 0x80 && end_byte <= 0xBF) {
            yom_trap(5, line, column);
        }
    }
    return yom_string_new(string + start, (uint64_t)(end - start), line,
                          column);
}

/*
 * Decimal `to_string(int)` conversion (P3.22). Formats into a stack
 * buffer with unsigned magnitude arithmetic (so INT64_MIN formats
 * correctly without overflow) and returns an ordinary owned string
 * through the existing allocation path. ASCII digits only, no
 * grouping, padding or plus sign; `0` for zero.
 */
char *yom_int_to_string(int64_t value, int64_t line, int64_t column) {
    char buffer[32];
    char digits[20];
    uint64_t magnitude =
        value < 0 ? (uint64_t)(-(value + 1)) + 1 : (uint64_t)value;
    int digit_count = 0;
    do {
        digits[digit_count++] = (char)('0' + (magnitude % 10));
        magnitude /= 10;
    } while (magnitude > 0);
    int length = digit_count + (value < 0 ? 1 : 0);
    int pos = 0;
    if (value < 0) {
        buffer[pos++] = '-';
    }
    while (digit_count > 0) {
        buffer[pos++] = digits[--digit_count];
    }
    return yom_string_new(buffer, (uint64_t)length, line, column);
}

char *yom_uint_to_string(uint64_t value, int64_t line, int64_t column) {
    char buffer[32];
    int length = snprintf(buffer, sizeof(buffer), "%" PRIu64, value);
    if (length < 0 || (size_t)length >= sizeof(buffer)) {
        yom_trap(6, line, column);
    }
    return yom_string_new(buffer, (uint64_t)length, line, column);
}

char *yom_bool_to_string(int64_t value, int64_t line, int64_t column) {
    const char *text = value != 0 ? "true" : "false";
    return yom_string_new(text, (uint64_t)strlen(text), line, column);
}

char *yom_f64_to_string(double value, int64_t line, int64_t column) {
    char buffer[64];
    int length = snprintf(buffer, sizeof(buffer), "%g", value);
    if (length < 0 || (size_t)length >= sizeof(buffer)) {
        yom_trap(6, line, column);
    }
    return yom_string_new(buffer, (uint64_t)length, line, column);
}

/* Phase 2 dynamic byte buffers. */
typedef struct {
    uint8_t *data;
    uint64_t length;
    uint64_t capacity;
} YomBuffer;

YomBuffer *yom_buffer_new(int64_t line, int64_t column) {
    return (YomBuffer *)yom_alloc(sizeof(YomBuffer), _Alignof(YomBuffer), line,
                                  column);
}

void yom_buffer_reserve(YomBuffer *buffer, uint64_t needed, int64_t line,
                        int64_t column) {
    if (needed <= buffer->capacity) {
        return;
    }
    uint64_t capacity = buffer->capacity == 0 ? 8 : buffer->capacity;
    while (capacity < needed) {
        if (capacity > UINT64_MAX / 2) {
            yom_trap(6, line, column);
        }
        capacity *= 2;
    }
    if (capacity > SIZE_MAX) {
        yom_trap(6, line, column);
    }
    uint8_t *data = (uint8_t *)yom_alloc(capacity, 1, line, column);
    if (buffer->length > 0 && buffer->data != NULL) {
        memcpy(data, buffer->data, (size_t)buffer->length);
    }
    yom_free(buffer->data);
    buffer->data = data;
    buffer->capacity = capacity;
}

/* Invalid nonempty input produces an empty private sentinel. The Yom
 * wrapper distinguishes it from valid zero-length input before returning. */
char *yom_decode_utf8(const YomBuffer *buffer, int64_t line, int64_t column) {
    if (buffer == NULL || (buffer->length > 0 && buffer->data == NULL)) {
        yom_trap(5, line, column);
    }
    if (!buffer->length || !yom_valid_utf8_payload(buffer->data, buffer->length)) {
        return yom_string_new("", 0, line, column);
    }
    return yom_string_new((const char *)buffer->data, buffer->length, line, column);
}

static YomBuffer *yom_copy_bytes(const uint8_t *data, uint64_t length,
                                 int64_t line, int64_t column) {
    YomBuffer *buffer = yom_buffer_new(line, column);
    if (length) {
        yom_buffer_reserve(buffer, length, line, column);
        memcpy(buffer->data, data, (size_t)length);
        buffer->length = length;
    }
    return buffer;
}

YomBuffer *yom_encode_utf8(const char *text, int64_t line, int64_t column) {
    if (text == NULL) {
        yom_trap(5, line, column);
    }
    return yom_copy_bytes((const uint8_t *)text, (uint64_t)yom_string_len(text),
                          line, column);
}

const uint8_t *yom_buffer_data(const YomBuffer *buffer) {
    return buffer == NULL ? NULL : buffer->data;
}

/* ADR-038: called only on status zero. Never adopt the scratch allocation. */
void *yom_foreign_copy(const uint8_t *data, uint64_t length, uint64_t capacity,
                       uint64_t text, int64_t line, int64_t column) {
    if (length > capacity || data == NULL) {
        return NULL;
    }
    if (text) {
        if (!yom_valid_utf8_payload(data, length)) {
            return NULL;
        }
        return yom_string_new((const char *)data, length, line, column);
    }
    return yom_copy_bytes(data, length, line, column);
}

static void yom_buffer_check_range(const YomBuffer *buffer, int64_t start,
                                   int64_t count, int64_t line, int64_t column) {
    if (!buffer || buffer->length > INT64_MAX || buffer->length > buffer->capacity ||
        (buffer->capacity && !buffer->data) || start < 0 || count < 0 ||
        (uint64_t)start > buffer->length ||
        (uint64_t)count > buffer->length - (uint64_t)start) {
        yom_trap(5, line, column);
    }
}

void yom_buffer_store(YomBuffer *buffer, int64_t index, uint64_t value,
                      int64_t line, int64_t column) {
    yom_buffer_check_range(buffer, index, 1, line, column);
    if (value > UINT8_MAX) yom_trap(5, line, column);
    buffer->data[index] = (uint8_t)value;
}

void yom_buffer_reserve_additional(YomBuffer *buffer, int64_t additional,
                                   int64_t line, int64_t column) {
    yom_buffer_check_range(buffer, 0, 0, line, column);
    if (additional < 0 || (uint64_t)additional > INT64_MAX - buffer->length) {
        yom_trap(6, line, column);
    }
    yom_buffer_reserve(buffer, buffer->length + (uint64_t)additional, line, column);
}

void yom_buffer_append_range(YomBuffer *buffer, const YomBuffer *source,
                             int64_t start, int64_t count, int64_t line,
                             int64_t column) {
    if (buffer == source) yom_trap(5, line, column);
    yom_buffer_check_range(source, start, count, line, column);
    yom_buffer_reserve_additional(buffer, count, line, column);
    if (!count) return;
    memcpy(buffer->data + buffer->length, source->data + start, (size_t)count);
    buffer->length += (uint64_t)count;
}

void yom_buffer_copy_within(YomBuffer *buffer, int64_t source, int64_t destination,
                            int64_t count, int64_t line, int64_t column) {
    yom_buffer_check_range(buffer, source, count, line, column);
    yom_buffer_check_range(buffer, destination, count, line, column);
    if (!count) return;
    memmove(buffer->data + destination, buffer->data + source, (size_t)count);
}

void yom_buffer_push(YomBuffer *buffer, uint64_t value, int64_t line,
                     int64_t column) {
    if (buffer == NULL) {
        yom_trap(6, line, column);
    }
    if (buffer->length == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    yom_buffer_reserve(buffer, buffer->length + 1, line, column);
    buffer->data[buffer->length] = (uint8_t)value;
    buffer->length += 1;
}

uint64_t yom_buffer_len(const YomBuffer *buffer) {
    return buffer == NULL ? 0 : buffer->length;
}

uint64_t yom_buffer_get(const YomBuffer *buffer, int64_t index, int64_t line,
                        int64_t column) {
    if (buffer == NULL || index < 0 ||
        (uint64_t)index >= buffer->length) {
        yom_trap(5, line, column);
    }
    return (uint64_t)buffer->data[index];
}

void yom_buffer_drop(YomBuffer *buffer) {
    if (buffer == NULL) {
        return;
    }
    yom_free(buffer->data);
    yom_free(buffer);
}

/* ADR-048: the caller passes a private eight-byte cleanup slot, never a
 * provider-controlled pointer. Access it by byte copy (no struct overlay).
 * Width zero is unit; width 9 denotes the checked byte boolean. */
void yom_frame_release(uint8_t *slot) {
    uint8_t *frame = NULL;
    memcpy(&frame, slot, sizeof(frame));
    if (frame != NULL) {
        yom_free(frame);
        memset(slot, 0, sizeof(frame));
    }
}

uint8_t *yom_frame_open(uint8_t *slot, uint64_t capacity, uint64_t width,
                        int64_t line, int64_t column) {
    if (capacity > 65536 || (width != 0 && width != 1 && width != 2 &&
        width != 4 && width != 8 && width != 9)) yom_trap(5, line, column);
    uint8_t *prior = NULL;
    memcpy(&prior, slot, sizeof(prior));
    if (prior != NULL) yom_trap(5, line, column);
    uint64_t offset = (16 + capacity + 7) & ~UINT64_C(7);
    uint8_t *frame = (uint8_t *)yom_alloc(offset + (width ? 8 : 0), 8, line, column);
    frame[0] = frame[1] = UINT8_MAX;
    memset(frame + 8, 0xff, 8);
    if (width == 9) frame[offset] = UINT8_MAX;
    memcpy(slot, &frame, sizeof(frame));
    return frame;
}

/* -1 success (low natural-width bytes), 0 Transport, 1 Protocol, 2 Domain.
 * The private output is not published until validation has finished. */
static int32_t yom_frame_outcome(uint8_t *slot, int32_t status, uint64_t capacity,
                                  uint64_t width, uint8_t *out, int64_t line, int64_t column) {
    uint8_t *frame = NULL;
    YomBuffer *detail = NULL;
    uint64_t length = 0;
    uint64_t offset = (16 + capacity + 7) & ~UINT64_C(7);
    memcpy(&frame, slot, sizeof(frame));
    memset(out, 0, 16);
    if (status != 0) {
        if (status < 1 || status > 3) goto protocol;
        memcpy(out, &status, 4);
        return 0;
    }
    uint8_t tag = frame[0];
    if (tag == 0) {
        if (width == 9) {
            if (frame[offset] > 1) goto protocol;
            width = 1;
        }
        if (width) memcpy(out, frame + offset, (size_t)width);
        return -1;
    }
    if (tag != 1) goto protocol;
    memcpy(out, frame + 4, 4);
    uint8_t present = frame[1];
    if (present > 1) goto protocol;
    if (present) {
        memcpy(&length, frame + 8, 8);
        if (length > capacity) goto protocol;
        detail = yom_copy_bytes(frame + 16, length, line, column);
    }
    memcpy(out + 8, &detail, sizeof(detail));
    return 2;
protocol:
    yom_buffer_drop(detail);
    memset(out, 0, sizeof(uint64_t) * 2);
    yom_frame_release(slot);
    return 1;
}

int32_t yom_frame_check(uint8_t *slot, int32_t status, uint64_t capacity,
                        uint64_t width, uint8_t *out, int64_t line, int64_t column) {
    return yom_frame_outcome(slot, status, capacity, width, out, line, column);
}

/* Compiler-private plan, never passed to the provider. See emit/structured.rs.
 * The verifier bounds every slot, its enclosing presence and its extent.
 * Only the final extent determines allocation; offsets are not user data. */
enum { TREE_BOOL = 9, TREE_OPTION = 10, TREE_BUFFER = 11, TREE_STRING = 12 };

uint8_t *yom_tree_open(uint8_t *slot, uint64_t capacity, const uint64_t *plan,
                       int64_t line, int64_t column) {
    uint8_t *frame = NULL;
    uint64_t count = plan[0], end = (16 + capacity + 7) & ~UINT64_C(7);
    memcpy(&frame, slot, sizeof(frame));
    if (frame || !count || count > 64 || capacity > 65536) yom_trap(5, line, column);
    for (uint64_t i = 0; i < count; ++i) {
        uint64_t word = plan[2*i+1], limit = word >> 16;
        uint8_t kind = (uint8_t)word, parent = (uint8_t)(word >> 8);
        if (plan[2*i+2] != end || limit > 16777216 || parent > i ||
            (kind != 1 && kind != 2 && kind != 4 && kind != 8 &&
             (kind < TREE_BOOL || kind > TREE_STRING))) yom_trap(5, line, column);
        end = (end + 8 + limit + 7) & ~UINT64_C(7);
    }
    if (end > 33554432) yom_trap(5, line, column);
    frame = (uint8_t *)yom_alloc(end, 8, line, column);
    frame[0] = frame[1] = UINT8_MAX;
    memset(frame + 8, 0xff, 8);
    for (uint64_t i = 0; i < count; ++i) {
        uint8_t kind = (uint8_t)plan[2*i+1];
        uint8_t *start = frame + plan[2*i+2];
        if (kind >= TREE_BUFFER) memset(start, 0xff, 8);
        else if (kind >= TREE_BOOL) *start = UINT8_MAX;
    }
    memcpy(slot, &frame, sizeof(frame));
    return frame;
}

int32_t yom_tree_check(uint8_t *slot, int32_t status, uint64_t capacity,
                       const uint64_t *plan, uint8_t *out, int64_t line, int64_t column) {
    uint8_t *frame = NULL;
    const uint8_t *active[64] = {0};
    uint64_t lengths[64] = {0};
    uint8_t acquired[64];
    size_t owners = 0;
    uint64_t count = plan[0];
    memcpy(&frame, slot, sizeof(frame));
    memset(out, 0, (size_t)(count < 2 ? 16 : count * 8));
    /* Status and the error arm use exactly the scalar transport policy. */
    int32_t outcome = yom_frame_outcome(slot, status, capacity, 0, out, line, column);
    if (outcome != -1) return outcome;

    for (uint64_t i = 0; i < count; ++i) {
        uint64_t word = plan[2*i+1];
        uint8_t parent = (uint8_t)(word >> 8);
        if (parent && !out[8*(parent-1)]) continue;
        active[i] = frame + plan[2*i+2];
        if ((uint8_t)word == TREE_OPTION) {
            uint8_t presence = *active[i];
            if (presence > 1) goto reject;
            out[8*i] = presence;
        }
    }
    for (uint64_t i = 0; i < count; ++i) {
        uint64_t word = plan[2*i+1];
        if (!active[i] || (uint8_t)word < TREE_BUFFER) continue;
        memcpy(&lengths[i], active[i], 8);
        if (lengths[i] > (word >> 16)) goto reject;
    }
    for (uint64_t i = 0; i < count; ++i) {
        if (!active[i] || (uint8_t)plan[2*i+1] != TREE_BOOL) continue;
        uint8_t boolean = *active[i];
        if (boolean > 1) goto reject;
        out[8*i] = boolean;
    }
    for (uint64_t i = 0; i < count; ++i) {
        if (!active[i] || (uint8_t)plan[2*i+1] != TREE_STRING) continue;
        if (!yom_valid_utf8_payload(active[i] + 8, lengths[i])) goto reject;
    }
    for (uint64_t i = 0; i < count; ++i) {
        uint8_t kind = (uint8_t)plan[2*i+1];
        if (!active[i]) continue;
        if (kind < TREE_BOOL) memcpy(out + 8*i, active[i], kind);
        if (kind < TREE_BUFFER) continue;
        void *owner = kind == TREE_STRING
            ? (void *)yom_string_new((const char *)active[i] + 8, lengths[i], line, column)
            : (void *)yom_copy_bytes(active[i] + 8, lengths[i], line, column);
        memcpy(out + 8*i, &owner, sizeof(owner));
        acquired[owners++] = (uint8_t)i;
    }
    return -1;
reject:
    while (owners) {
        uint8_t i = acquired[--owners];
        void *owner;
        memcpy(&owner, out + 8*i, sizeof(owner));
        if ((uint8_t)plan[2*i+1] == TREE_STRING) yom_string_drop((char *)owner);
        else yom_buffer_drop((YomBuffer *)owner);
    }
    memset(out, 0, sizeof(uint64_t) * 2);
    yom_frame_release(slot);
    return 1;
}

YomBuffer *yom_buffer_clone(const YomBuffer *buffer, int64_t line,
                            int64_t column) {
    if (buffer == NULL) {
        return NULL;
    }
    YomBuffer *copy = yom_buffer_new(line, column);
    if (buffer->length > 0) {
        yom_buffer_reserve(copy, buffer->length, line, column);
        memcpy(copy->data, buffer->data, (size_t)buffer->length);
        copy->length = buffer->length;
    }
    return copy;
}

/*
 * Sealed-owner storage (ADR-029 sealed storage checkpoint). Internal C
 * ABI between the generated-code descriptor machinery and the future
 * reviewed private operations; no Yom builtin calls these helpers in
 * this checkpoint, and they perform no host effects.
 *
 * `YomArguments` is one non-NULL pointer to a tracked container owning
 * an ordered, geometrically growable vector of ordinary owned Yom
 * strings (`char *` handles from `yom_string_new` and friends: validated
 * UTF-8, counted). `YomProcessOutput` is one
 * non-NULL pointer to a tracked container owning two `YomBuffer`
 * handles (stdout first, stderr second, each possibly empty but always
 * initialized in a value built by `yom_process_output_new`) plus the
 * termination tag and payload: kind 0 is `Exited(value)`, kind 1 is
 * `Signaled(value)`, matching the Termination variant order, and the
 * `int64_t` payload preserves values such as exit 2147483648 and
 * signal 9 losslessly. No integer or raw buffer can stand in for
 * either handle: the container allocations are only produced here.
 *
 * Ownership: constructors and append take ownership of the handles
 * they receive; clone and the accessors (`yom_arguments_at`,
 * `yom_process_output_stdout`/`stderr`) return fresh independent
 * owners the caller must drop; each drop releases every initialized
 * child once and then the container once. A NULL owner is treated as
 * empty by the read-only accessors (count 0, `at` absence, stream
 * clones NULL, termination kind -1) mirroring `yom_buffer_len` and the
 * startup snapshot, while a NULL owner or NULL child handed to a
 * taking operation (`append`, `yom_process_output_new`) violates the
 * internal precondition and traps as allocation failure (kind 6) like
 * `yom_buffer_push` on a NULL buffer. `yom_arguments_at` returns NULL
 * for a negative or past-end index (the absence the future `Option`
 * wrapper maps to `None`); a present element, including the empty
 * string, always returns a non-NULL clone.
 *
 * Tracked-allocation accounting (one count per `yom_alloc`/`yom_free`
 * pair): `yom_arguments_new` 1 container; append 0 unless it grows the
 * vector (1 new items array, freeing the old array when one existed;
 * capacity starts at 4 and doubles, overflow traps as kind 6);
 * `yom_arguments_clone` 1 container plus one string per element (plus
 * the same growth churn); `yom_arguments_from_startup` creates no
 * allocation at all when validation fails, and on success accounts
 * exactly like `yom_arguments_new` plus one fresh string and append
 * per snapshot element (1 container, plus the items array once the
 * first element grows it); `yom_arguments_at` 1 string on a hit, 0 on
 * absence; drops free each string/buffer, the items array when
 * allocated, and the container. `yom_process_output_new` 1 container
 * (buffers transferred); clone/accessors mirror `yom_buffer_clone`
 * per stream. Descriptor leaves 6/7 reach exactly the clone/drop
 * helpers here, so nested active payloads balance the same way.
 */
typedef struct {
    char **items;
    uint64_t length;
    uint64_t capacity;
} YomArguments;

YomArguments *yom_arguments_new(int64_t line, int64_t column) {
    return (YomArguments *)yom_alloc(sizeof(YomArguments),
                                     _Alignof(YomArguments), line, column);
}

void yom_arguments_drop(YomArguments *arguments) {
    uint64_t index;
    if (arguments == NULL) {
        return;
    }
    for (index = 0; index < arguments->length; index += 1) {
        yom_string_drop(arguments->items[index]);
    }
    yom_free(arguments->items);
    yom_free(arguments);
}

void yom_arguments_append(YomArguments *arguments, char *value, int64_t line,
                          int64_t column);

YomArguments *yom_arguments_clone(const YomArguments *arguments,
                                  int64_t line, int64_t column) {
    YomArguments *copy;
    uint64_t index;
    if (arguments == NULL) {
        return NULL;
    }
    copy = yom_arguments_new(line, column);
    for (index = 0; index < arguments->length; index += 1) {
        char *cloned = yom_string_clone(arguments->items[index], line, column);
        yom_arguments_append(copy, cloned, line, column);
    }
    return copy;
}

void yom_arguments_append(YomArguments *arguments, char *value, int64_t line,
                          int64_t column) {
    uint64_t capacity;
    if (arguments == NULL || value == NULL) {
        yom_trap(6, line, column);
    }
    if (arguments->length == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    if (arguments->length == arguments->capacity) {
        char **items;
        if (arguments->capacity == 0) {
            capacity = 4;
        } else {
            if (arguments->capacity > UINT64_MAX / 2) {
                yom_trap(6, line, column);
            }
            capacity = arguments->capacity * 2;
        }
        if (capacity > SIZE_MAX / sizeof(char *)) {
            yom_trap(6, line, column);
        }
        items = (char **)yom_alloc(capacity * (uint64_t)sizeof(char *),
                                   _Alignof(char *), line, column);
        if (arguments->length > 0) {
            memcpy(items, arguments->items,
                   (size_t)(arguments->length * (uint64_t)sizeof(char *)));
        }
        yom_free(arguments->items);
        arguments->items = items;
        arguments->capacity = capacity;
    }
    arguments->items[arguments->length] = value;
    arguments->length += 1;
}

int64_t yom_arguments_count(const YomArguments *arguments) {
    return arguments == NULL ? 0 : (int64_t)arguments->length;
}

char *yom_arguments_at(const YomArguments *arguments, int64_t index,
                       int64_t line, int64_t column) {
    if (arguments == NULL || index < 0 ||
        (uint64_t)index >= arguments->length) {
        return NULL;
    }
    return yom_string_clone(arguments->items[index], line, column);
}

#if defined(_MSC_VER)
/*
 * Strict UTF-16 validation for one captured argument. A high surrogate
 * is valid only as the first half of a pair; a low surrogate is valid
 * only as the second half. A zero unit inside the counted length is an
 * embedded NUL and is rejected (lengths come from
 * `yom_startup_unit_length`, so the CRT terminator unit at the end is
 * never counted as data). No replacement character is substituted and
 * no normalization is applied anywhere in this decode.
 */
static int yom_startup_arguments_wide_valid(const YomStartupUnit *unit,
                                            uint64_t length) {
    uint64_t index = 0;
    while (index < length) {
        uint16_t first = (uint16_t)unit[index];
        if (first == 0) {
            return 0;
        }
        if (first >= 0xD800 && first <= 0xDBFF) {
            uint16_t second;
            if (index + 1 >= length) {
                return 0;
            }
            second = (uint16_t)unit[index + 1];
            if (second < 0xDC00 || second > 0xDFFF) {
                return 0;
            }
            index += 2;
            continue;
        }
        if (first >= 0xDC00 && first <= 0xDFFF) {
            return 0;
        }
        index += 1;
    }
    return 1;
}

/*
 * Encode one already-validated wide argument as a fresh owned UTF-8
 * string. The byte length is computed over exactly the same scalar
 * walk as the validation pass above, so the conversion cannot fail
 * partway with an invalid-text outcome: the only failure here is the
 * ordinary allocation trap at the caller's line/column.
 */
static char *yom_startup_arguments_wide_string(const YomStartupUnit *unit,
                                               uint64_t length,
                                               int64_t line,
                                               int64_t column) {
    uint64_t utf8_length = 0;
    uint64_t index = 0;
    uint64_t offset = 0;
    char *result;
    if (length > (SIZE_MAX - 1) / 3) {
        yom_trap(6, line, column);
    }
    while (index < length) {
        uint16_t first = (uint16_t)unit[index];
        if (first >= 0xD800 && first <= 0xDBFF) {
            utf8_length += 4;
            index += 2;
        } else if (first < 0x80) {
            utf8_length += 1;
            index += 1;
        } else if (first < 0x800) {
            utf8_length += 2;
            index += 1;
        } else {
            utf8_length += 3;
            index += 1;
        }
    }
    result = yom_string_new(NULL, utf8_length, line, column);
    index = 0;
    while (index < length) {
        uint16_t first = (uint16_t)unit[index];
        uint32_t scalar;
        if (first >= 0xD800 && first <= 0xDBFF) {
            uint16_t second = (uint16_t)unit[index + 1];
            scalar = 0x10000u + (((uint32_t)first - 0xD800u) << 10) +
                     ((uint32_t)second - 0xDC00u);
            index += 2;
        } else {
            scalar = (uint32_t)first;
            index += 1;
        }
        if (scalar < 0x80u) {
            result[offset] = (char)scalar;
            offset += 1;
        } else if (scalar < 0x800u) {
            result[offset] = (char)(0xC0u | (scalar >> 6));
            result[offset + 1] = (char)(0x80u | (scalar & 0x3Fu));
            offset += 2;
        } else if (scalar < 0x10000u) {
            result[offset] = (char)(0xE0u | (scalar >> 12));
            result[offset + 1] = (char)(0x80u | ((scalar >> 6) & 0x3Fu));
            result[offset + 2] = (char)(0x80u | (scalar & 0x3Fu));
            offset += 3;
        } else {
            result[offset] = (char)(0xF0u | (scalar >> 18));
            result[offset + 1] = (char)(0x80u | ((scalar >> 12) & 0x3Fu));
            result[offset + 2] = (char)(0x80u | ((scalar >> 6) & 0x3Fu));
            result[offset + 3] = (char)(0x80u | (scalar & 0x3Fu));
            offset += 4;
        }
    }
    result[offset] = '\0';
    return result;
}
#endif

/*
 * Decode the raw startup snapshot into a fresh owned `Arguments` list
 * (ADR-029 argument bindings checkpoint). Internal C ABI for the
 * future reviewed `env.args()` operation: the caller maps a NULL
 * return to exactly `Err(EnvError.InvalidText)` and a non-NULL return
 * to `Ok`, including a zero-entry snapshot; no I/O occurs in either
 * case, so `EnvError.Io` and `EnvError.InvalidName` are unreachable
 * here.
 *
 * Atomicity: the entire snapshot is validated first and nothing is
 * allocated until every sequence is known valid, so an invalid first,
 * middle or last argument returns NULL with no container, items array
 * or string created and the allocation counters untouched. Linux
 * sequences must be strict UTF-8 (`yom_valid_utf8_payload`: no
 * overlong forms, no encoded surrogates, nothing above U+10FFFF, no
 * truncated or stray continuations, no NUL byte); Windows sequences
 * must be strict UTF-16 as validated above. Lengths exclude the CRT
 * terminator, which is never data. The snapshot itself is only read,
 * never freed or modified, so repeated calls observe the same raw
 * units and each successful call builds an independent container with
 * fresh strings; the generated wrapper still releases the snapshot
 * separately before its leak check. Allocation failure after
 * validation traps through `yom_alloc`/`yom_arguments_append` at
 * (line, column) like every other allocation here and never returns
 * a partial list.
 */
YomArguments *yom_arguments_from_startup(int64_t line, int64_t column) {
    YomArguments *arguments;
    uint64_t index;
    for (index = 0; index < yom_startup_arg_count; index += 1) {
        const YomStartupUnit *unit = yom_startup_items[index];
        uint64_t length;
        if (unit == NULL) {
            return NULL;
        }
        length = yom_startup_unit_length(unit);
#if defined(_MSC_VER)
        if (!yom_startup_arguments_wide_valid(unit, length)) {
            return NULL;
        }
#else
        if (!yom_valid_utf8_payload((const unsigned char *)unit, length)) {
            return NULL;
        }
#endif
    }
    arguments = yom_arguments_new(line, column);
    for (index = 0; index < yom_startup_arg_count; index += 1) {
        const YomStartupUnit *unit = yom_startup_items[index];
        uint64_t length = yom_startup_unit_length(unit);
        char *value;
#if defined(_MSC_VER)
        value = yom_startup_arguments_wide_string(unit, length, line, column);
#else
        if (length > SIZE_MAX - 1) {
            yom_trap(6, line, column);
        }
        value = yom_string_new((const char *)unit, length, line, column);
#endif
        yom_arguments_append(arguments, value, line, column);
    }
    return arguments;
}

typedef struct {
    YomBuffer *stdout_buffer;
    YomBuffer *stderr_buffer;
    int64_t termination_kind;
    int64_t termination_value;
} YomProcessOutput;

YomProcessOutput *yom_process_output_new(YomBuffer *stdout_buffer,
                                         YomBuffer *stderr_buffer,
                                         int64_t termination_kind,
                                         int64_t termination_value,
                                         int64_t line, int64_t column) {
    YomProcessOutput *output;
    if (stdout_buffer == NULL || stderr_buffer == NULL) {
        yom_trap(6, line, column);
    }
    if (stdout_buffer == stderr_buffer ||
        (termination_kind != 0 && termination_kind != 1)) {
        fputs("invalid process output representation\n", stderr);
        yom_fatal_terminate();
    }
    output = (YomProcessOutput *)yom_alloc(sizeof(YomProcessOutput),
                                           _Alignof(YomProcessOutput), line,
                                           column);
    output->stdout_buffer = stdout_buffer;
    output->stderr_buffer = stderr_buffer;
    output->termination_kind = termination_kind;
    output->termination_value = termination_value;
    return output;
}

void yom_process_output_drop(YomProcessOutput *output) {
    if (output == NULL) {
        return;
    }
    yom_buffer_drop(output->stdout_buffer);
    yom_buffer_drop(output->stderr_buffer);
    yom_free(output);
}

YomProcessOutput *yom_process_output_clone(const YomProcessOutput *output,
                                           int64_t line, int64_t column) {
    if (output == NULL) {
        return NULL;
    }
    return yom_process_output_new(
        yom_buffer_clone(output->stdout_buffer, line, column),
        yom_buffer_clone(output->stderr_buffer, line, column),
        output->termination_kind, output->termination_value, line, column);
}

YomBuffer *yom_process_output_stdout(const YomProcessOutput *output,
                                     int64_t line, int64_t column) {
    if (output == NULL) {
        return NULL;
    }
    return yom_buffer_clone(output->stdout_buffer, line, column);
}

YomBuffer *yom_process_output_stderr(const YomProcessOutput *output,
                                     int64_t line, int64_t column) {
    if (output == NULL) {
        return NULL;
    }
    return yom_buffer_clone(output->stderr_buffer, line, column);
}

int64_t yom_process_output_termination_kind(const YomProcessOutput *output) {
    return output == NULL ? -1 : output->termination_kind;
}

int64_t yom_process_output_termination_value(const YomProcessOutput *output) {
    return output == NULL ? 0 : output->termination_value;
}

/*
 * Production JSON values (P5.15, ADR-030, D-A4-3). This native C
 * engine matches the private Rust engine in
 * `crates/yom-mir/src/interpret/json.rs` byte for byte on valid
 * input, error tag and offset, canonical serialization, limits,
 * surrogate handling, duplicate detection and extraction
 * independence. A `YomJsonValue` is one non-NULL pointer to a tracked
 * container owning the compact serialized UTF-8 bytes plus a flat
 * preorder node table (each row records the node's span in those
 * bytes, the optional quoted key span of an object member, and the
 * exclusive end of its subtree). Direct children are found by
 * starting at the row after a container and jumping to each child's
 * subtree end, so lookups never reparse text and never recurse.
 * Extraction copies only the selected subtree's bytes and rows,
 * rebasing offsets and clearing the subtree root's incoming key, so
 * an extracted value stays valid after its parent is dropped.
 * Descriptor leaf kind 8 (below) is a 16-byte header only (`a=b=0`,
 * size/align unused, 0 like leaves 1/2): the payload is the single
 * opaque handle and this layout is runtime-private, so
 * `yom_clone_value`/`yom_drop_value` dispatch leaf 8 directly to
 * `yom_json_clone`/`yom_json_drop`, including inside an active
 * enum/Result payload, mirroring leaves 6/7.
 *
 * Managed inputs use byte lengths; direct C inputs end at NUL.
 * The parser
 * validates raw multi-byte sequences inside strings defensively
 * (strict forms only: no overlong encodings, no encoded surrogates,
 * nothing above U+10FFFF, no truncated or stray continuations) and
 * reports `InvalidSyntax` at the lead byte of a malformed sequence;
 * a byte-order mark is valid UTF-8 but illegal at a value start, so
 * it reports `InvalidSyntax` at its offset (0 at the start), exactly
 * as in Rust. Offsets are zero-based UTF-8 bytes in the original
 * input, with end of input equal to the input length.
 *
 * Error precedence follows D-A4-3 and the Rust engine: an input
 * longer than 8,388,608 bytes is `LimitExceeded` (tag 4) at offset
 * 8,388,608 before any other check. Otherwise parsing proceeds left
 * to right. At each value position, whitespace is skipped, then end
 * of input or an illegal value start is `InvalidSyntax` (0), then
 * the 262,144-value limit, then the 64-open-container limit (both
 * `LimitExceeded` at the value start/delimiter), all before the
 * token or container contents are validated. A duplicate key is
 * `DuplicateKey` (2) as soon as the second key has been decoded,
 * before its colon or value. Escaped NUL is valid; a raw control
 * byte in a string, a bad escape byte and a bad hex digit are
 * `InvalidSyntax` at that byte; a truncated token is
 * `InvalidSyntax` at end of input. An unpaired surrogate escape is
 * `InvalidUnicode` (3) at its backslash. `TrailingData` (1) is the
 * first non-whitespace byte after the root. Wrong-kind reads are
 * tag 6, `as_int` on a fraction/exponent token is tag 7 and on an
 * out-of-range integer is tag 8. Canonical serialization uses the
 * `json.quote_string` escapes (short forms, lowercase `\u00xx` for
 * the remaining controls, raw UTF-8 otherwise) with no whitespace
 * outside strings, preserves member order and exact numeric tokens,
 * and never exceeds the input length.
 *
 * Duplicate detection keeps one balanced search tree (a treap keyed
 * by decoded key bytes, with the priority derived from a hash of
 * the key) per open object, bounding detection by
 * O((members + decoded key bytes) * log(members + 1)) instead of
 * rescanning earlier keys byte for byte. All scratch storage (the
 * growable compact-byte and node buffers, decoded-string buffers
 * and key trees) goes through `yom_alloc`/`yom_free` and is freed on
 * every exit path, including parse failure.
 *
 * Tracked-allocation accounting: a successful parse owns exactly
 * three tracked allocations (container, compact bytes, node table;
 * the final parse buffers are transferred, not copied), as does a
 * clone and each present `field`/`at` extraction; `yom_json_drop`
 * releases those three. `yom_json_serialize` and a successful
 * `yom_json_as_string` each allocate one fresh tracked Yom string.
 * Absent and error returns from `field`/`at`/`as_*` allocate zero
 * tracked allocations in this runtime (key matching streams the
 * canonical decode instead of materializing it, and kind/index
 * checks run before any allocation). A failed parse frees every
 * scratch allocation, leaves `*out` NULL and leaves the live
 * allocation count unchanged (the alloc/free counters both advance
 * by the scratch growth churn). Allocation failure traps through
 * `yom_alloc` as everywhere else and never returns a partial value.
 *
 * Direct C defensive NULL handling (unreachable through validated
 * Yom calls, which never pass NULL handles or strings): a NULL
 * `text` or NULL `out` to `yom_json_parse` is `InvalidSyntax(0)` (detail 0
 * when `out_detail` is present) with `*out` cleared when possible and
 * no allocation; a NULL `out_detail` is simply not written, on
 * success or failure. A NULL value is `WrongKind` (6) for
 * `field`/`at`/`as_*` (with `*out`/`*out_present`/scalar `*out`
 * cleared/zeroed when the output pointer itself is non-NULL), NULL
 * from `yom_json_serialize`/`yom_json_clone`, 0 (false) from
 * `yom_json_is_null` and a no-op in `yom_json_drop`. A NULL output
 * or presence pointer is likewise `WrongKind` (6) with no allocation.
 * A NULL `key` to `yom_json_field` on an object is absence (no
 * member matches the sentinel; the empty string is a distinct valid
 * key), while the kind check still runs first, so a NULL key on a
 * non-object is `WrongKind`.
 */

#define YOM_JSON_MAX_INPUT_BYTES 8388608ULL
#define YOM_JSON_MAX_OPEN_CONTAINERS 64ULL
#define YOM_JSON_MAX_VALUES 262144ULL
#define YOM_JSON_NO_KEY UINT32_MAX

/* Node kinds, in the Rust engine's `JsonKind` order. */
#define YOM_JSON_KIND_NULL 0U
#define YOM_JSON_KIND_BOOL 1U
#define YOM_JSON_KIND_NUMBER 2U
#define YOM_JSON_KIND_TEXT 3U
#define YOM_JSON_KIND_ARRAY 4U
#define YOM_JSON_KIND_OBJECT 5U

/* JsonError tags (canonical Copy enum order). */
#define YOM_JSON_ERROR_INVALID_SYNTAX 0
#define YOM_JSON_ERROR_TRAILING_DATA 1
#define YOM_JSON_ERROR_DUPLICATE_KEY 2
#define YOM_JSON_ERROR_INVALID_UNICODE 3
#define YOM_JSON_ERROR_LIMIT_EXCEEDED 4
#define YOM_JSON_ERROR_INVALID_TEXT 5
#define YOM_JSON_ERROR_WRONG_KIND 6
#define YOM_JSON_ERROR_NOT_INTEGER 7
#define YOM_JSON_ERROR_OUT_OF_RANGE 8

typedef struct {
    uint32_t kind;
    uint32_t start;
    uint32_t end;
    uint32_t subtree_end;
    uint32_t key_start;
    uint32_t key_end;
} YomJsonNode;

typedef struct YomJsonValue {
    unsigned char *bytes;
    uint64_t byte_len;
    YomJsonNode *nodes;
    uint64_t node_count;
} YomJsonValue;

typedef struct {
    unsigned char *data;
    uint64_t length;
    uint64_t capacity;
} YomJsonBytes;

typedef struct {
    YomJsonNode *data;
    uint64_t length;
    uint64_t capacity;
} YomJsonNodes;

typedef struct YomJsonKeyNode {
    unsigned char *key;
    uint64_t key_length;
    uint32_t priority;
    struct YomJsonKeyNode *left;
    struct YomJsonKeyNode *right;
} YomJsonKeyNode;

typedef struct {
    const unsigned char *input;
    uint64_t input_length;
    uint64_t position;
    YomJsonBytes output;
    YomJsonNodes nodes;
    int64_t error_tag;
    int64_t error_offset;
    int64_t line;
    int64_t column;
} YomJsonParser;

static uint64_t json_encode_codepoint(uint32_t codepoint,
                                      unsigned char *buffer) {
    if ((codepoint >= 0xD800U && codepoint <= 0xDFFFU) ||
        codepoint > 0x10FFFFU) {
        return 0;
    }
    if (codepoint < 0x80U) {
        buffer[0] = (unsigned char)codepoint;
        return 1;
    }
    if (codepoint < 0x800U) {
        buffer[0] = (unsigned char)(0xC0U | (codepoint >> 6));
        buffer[1] = (unsigned char)(0x80U | (codepoint & 0x3FU));
        return 2;
    }
    if (codepoint < 0x10000U) {
        buffer[0] = (unsigned char)(0xE0U | (codepoint >> 12));
        buffer[1] = (unsigned char)(0x80U | ((codepoint >> 6) & 0x3FU));
        buffer[2] = (unsigned char)(0x80U | (codepoint & 0x3FU));
        return 3;
    }
    buffer[0] = (unsigned char)(0xF0U | (codepoint >> 18));
    buffer[1] = (unsigned char)(0x80U | ((codepoint >> 12) & 0x3FU));
    buffer[2] = (unsigned char)(0x80U | ((codepoint >> 6) & 0x3FU));
    buffer[3] = (unsigned char)(0x80U | (codepoint & 0x3FU));
    return 4;
}

static unsigned char json_hex_lower(uint32_t nibble) {
    if (nibble <= 9U) {
        return (unsigned char)('0' + nibble);
    }
    return (unsigned char)('a' + nibble - 10U);
}

static int json_hex_digit(unsigned char byte, uint32_t *out_digit) {
    if (byte >= '0' && byte <= '9') {
        *out_digit = (uint32_t)(byte - '0');
        return 1;
    }
    if (byte >= 'a' && byte <= 'f') {
        *out_digit = (uint32_t)(byte - 'a' + 10);
        return 1;
    }
    if (byte >= 'A' && byte <= 'F') {
        *out_digit = (uint32_t)(byte - 'A' + 10);
        return 1;
    }
    return 0;
}

static int json_parser_fail(YomJsonParser *parser, int64_t tag,
                            int64_t offset) {
    parser->error_tag = tag;
    parser->error_offset = offset;
    return 0;
}

static int json_parser_fail_expected(YomJsonParser *parser) {
    return json_parser_fail(parser, YOM_JSON_ERROR_INVALID_SYNTAX,
                            (int64_t)parser->position);
}

static void json_bytes_reserve(YomJsonBytes *buffer, uint64_t needed,
                               int64_t line, int64_t column) {
    uint64_t capacity;
    unsigned char *data;
    if (needed <= buffer->capacity) {
        return;
    }
    capacity = buffer->capacity == 0 ? 16 : buffer->capacity;
    while (capacity < needed) {
        if (capacity > UINT64_MAX / 2U) {
            yom_trap(6, line, column);
        }
        capacity *= 2U;
    }
    if (capacity > (uint64_t)SIZE_MAX) {
        yom_trap(6, line, column);
    }
    data = (unsigned char *)yom_alloc(capacity, 1, line, column);
    if (buffer->length > 0 && buffer->data != NULL) {
        memcpy(data, buffer->data, (size_t)buffer->length);
    }
    yom_free(buffer->data);
    buffer->data = data;
    buffer->capacity = capacity;
}

static void json_bytes_push(YomJsonBytes *buffer, unsigned char byte,
                            int64_t line, int64_t column) {
    if (buffer->length == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    json_bytes_reserve(buffer, buffer->length + 1U, line, column);
    buffer->data[buffer->length] = byte;
    buffer->length += 1U;
}

static void json_bytes_append(YomJsonBytes *buffer, const unsigned char *data,
                              uint64_t length, int64_t line, int64_t column) {
    uint64_t needed;
    if (length == 0) {
        return;
    }
    if (length > UINT64_MAX - buffer->length) {
        yom_trap(6, line, column);
    }
    needed = buffer->length + length;
    json_bytes_reserve(buffer, needed, line, column);
    memcpy(buffer->data + buffer->length, data, (size_t)length);
    buffer->length = needed;
}

static void json_bytes_free(YomJsonBytes *buffer) {
    yom_free(buffer->data);
    buffer->data = NULL;
    buffer->length = 0;
    buffer->capacity = 0;
}

static void json_nodes_reserve(YomJsonNodes *nodes, uint64_t needed,
                               int64_t line, int64_t column) {
    uint64_t capacity;
    YomJsonNode *data;
    if (needed <= nodes->capacity) {
        return;
    }
    capacity = nodes->capacity == 0 ? 16 : nodes->capacity;
    while (capacity < needed) {
        if (capacity > UINT64_MAX / 2U) {
            yom_trap(6, line, column);
        }
        capacity *= 2U;
    }
    if (capacity > (uint64_t)SIZE_MAX / (uint64_t)sizeof(YomJsonNode)) {
        yom_trap(6, line, column);
    }
    data = (YomJsonNode *)yom_alloc(capacity * (uint64_t)sizeof(YomJsonNode),
                                    _Alignof(YomJsonNode), line, column);
    if (nodes->length > 0 && nodes->data != NULL) {
        memcpy(data, nodes->data,
               (size_t)(nodes->length * (uint64_t)sizeof(YomJsonNode)));
    }
    yom_free(nodes->data);
    nodes->data = data;
    nodes->capacity = capacity;
}

static uint64_t json_nodes_push(YomJsonNodes *nodes, YomJsonNode node,
                                int64_t line, int64_t column) {
    uint64_t index = nodes->length;
    if (index == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    json_nodes_reserve(nodes, index + 1U, line, column);
    nodes->data[index] = node;
    nodes->length = index + 1U;
    return index;
}

static void json_nodes_free(YomJsonNodes *nodes) {
    yom_free(nodes->data);
    nodes->data = NULL;
    nodes->length = 0;
    nodes->capacity = 0;
}

static void json_push_codepoint(YomJsonBytes *decoded, uint32_t codepoint,
                                int64_t line, int64_t column) {
    unsigned char buffer[4];
    uint64_t length = json_encode_codepoint(codepoint, buffer);
    uint64_t offset;
    for (offset = 0; offset < length; offset += 1U) {
        json_bytes_push(decoded, buffer[offset], line, column);
    }
}

/*
 * Appends the canonical quoted form of `decoded` (the unescaped
 * string bytes) to `out`: short escapes for `"` `\` and the five
 * named controls, lowercase `\u00xx` for the remaining bytes below
 * 0x20, and every other byte (including DEL and raw UTF-8 bytes)
 * unchanged. Mirrors the Rust engine's `append_quoted`.
 */
static void json_append_quoted(YomJsonBytes *out, const unsigned char *decoded,
                               uint64_t length, int64_t line, int64_t column) {
    uint64_t index;
    json_bytes_push(out, '"', line, column);
    for (index = 0; index < length; index += 1U) {
        unsigned char byte = decoded[index];
        switch (byte) {
        case '"':
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, '"', line, column);
            break;
        case '\\':
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, '\\', line, column);
            break;
        case 0x08:
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, 'b', line, column);
            break;
        case 0x0C:
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, 'f', line, column);
            break;
        case '\n':
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, 'n', line, column);
            break;
        case '\r':
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, 'r', line, column);
            break;
        case '\t':
            json_bytes_push(out, '\\', line, column);
            json_bytes_push(out, 't', line, column);
            break;
        default:
            if (byte <= 0x1FU) {
                json_bytes_push(out, '\\', line, column);
                json_bytes_push(out, 'u', line, column);
                json_bytes_push(out, '0', line, column);
                json_bytes_push(out, '0', line, column);
                json_bytes_push(out, json_hex_lower((uint32_t)(byte >> 4)),
                                line, column);
                json_bytes_push(out, json_hex_lower((uint32_t)(byte & 0x0FU)),
                                line, column);
            } else {
                json_bytes_push(out, byte, line, column);
            }
            break;
        }
    }
    json_bytes_push(out, '"', line, column);
}

/*
 * The length of the strict UTF-8 sequence starting at `position`, or
 * 0 when the lead byte starts no valid sequence (overlong forms, an
 * encoded surrogate, a scalar above U+10FFFF, a truncated sequence
 * or a stray continuation byte). Applies the same ranges as
 * `yom_valid_utf8_payload` over the counted input.
 */
static int json_utf8_sequence_length(const unsigned char *input,
                                     uint64_t length, uint64_t position,
                                     uint64_t *sequence_length) {
    unsigned char first = input[position];
    unsigned char low = 0x80;
    unsigned char high = 0xBF;
    uint64_t extra;
    uint64_t offset;
    if (first >= 0xC2 && first <= 0xDF) {
        extra = 1;
    } else if (first == 0xE0) {
        extra = 2;
        low = 0xA0;
    } else if (first >= 0xE1 && first <= 0xEC) {
        extra = 2;
    } else if (first == 0xED) {
        extra = 2;
        high = 0x9F;
    } else if (first == 0xEE || first == 0xEF) {
        extra = 2;
    } else if (first == 0xF0) {
        extra = 3;
        low = 0x90;
    } else if (first >= 0xF1 && first <= 0xF3) {
        extra = 3;
    } else if (first == 0xF4) {
        extra = 3;
        high = 0x8F;
    } else {
        return 0;
    }
    if (position + extra >= length) {
        return 0;
    }
    if (input[position + 1U] < low || input[position + 1U] > high) {
        return 0;
    }
    for (offset = 2; offset <= extra; offset += 1U) {
        unsigned char continuation = input[position + offset];
        if (continuation < 0x80 || continuation > 0xBF) {
            return 0;
        }
    }
    *sequence_length = extra + 1U;
    return 1;
}

static int json_peek(const YomJsonParser *parser) {
    if (parser->position >= parser->input_length) {
        return -1;
    }
    return (int)parser->input[parser->position];
}

static void json_skip_whitespace(YomJsonParser *parser) {
    for (;;) {
        int byte = json_peek(parser);
        if (byte != ' ' && byte != '\t' && byte != '\n' && byte != '\r') {
            return;
        }
        parser->position += 1U;
    }
}

static int json_parse_hex4(YomJsonParser *parser, uint32_t *out_value) {
    uint32_t value = 0;
    uint32_t count;
    for (count = 0; count < 4U; count += 1U) {
        int byte = json_peek(parser);
        uint32_t digit;
        if (byte < 0) {
            return json_parser_fail_expected(parser);
        }
        if (!json_hex_digit((unsigned char)byte, &digit)) {
            return json_parser_fail(parser, YOM_JSON_ERROR_INVALID_SYNTAX,
                                    (int64_t)parser->position);
        }
        value = value * 16U + digit;
        parser->position += 1U;
    }
    *out_value = value;
    return 1;
}

/*
 * Consumes a following `\uXXXX` low-surrogate escape when one is
 * present and returns 1. Anything else leaves the input position
 * untouched and returns 0; malformed following escapes therefore
 * count as "not a low surrogate" and are reported by the caller at
 * the high surrogate's backslash, exactly as in Rust.
 */
static int json_take_low_surrogate(YomJsonParser *parser,
                                   uint32_t *out_value) {
    uint32_t value = 0;
    uint32_t offset;
    if (parser->position >= parser->input_length ||
        parser->input[parser->position] != '\\') {
        return 0;
    }
    if (parser->position + 1U >= parser->input_length ||
        parser->input[parser->position + 1U] != 'u') {
        return 0;
    }
    for (offset = 0; offset < 4U; offset += 1U) {
        uint64_t at = parser->position + 2U + offset;
        uint32_t digit;
        if (at >= parser->input_length ||
            !json_hex_digit(parser->input[at], &digit)) {
            return 0;
        }
        value = value * 16U + digit;
    }
    if (value >= 0xDC00U && value <= 0xDFFFU) {
        parser->position += 6U;
        *out_value = value;
        return 1;
    }
    return 0;
}

/*
 * Parses a string token starting at the opening quote and returns
 * its decoded bytes in `decoded` (zero-initialized by the caller):
 * escapes resolved, surrogate pairs combined, raw UTF-8 bytes passed
 * through after strict sequence validation. On failure `decoded`
 * is freed and re-zeroed.
 */
static int json_parse_string(YomJsonParser *parser, YomJsonBytes *decoded) {
    parser->position += 1U;
    for (;;) {
        int byte = json_peek(parser);
        if (byte < 0) {
            json_bytes_free(decoded);
            return json_parser_fail_expected(parser);
        }
        if (byte == '"') {
            parser->position += 1U;
            return 1;
        }
        if (byte == '\\') {
            uint64_t escape_start = parser->position;
            int escaped;
            parser->position += 1U;
            escaped = json_peek(parser);
            if (escaped < 0) {
                json_bytes_free(decoded);
                return json_parser_fail_expected(parser);
            }
            switch (escaped) {
            case '"':
            case '\\':
            case '/':
                json_bytes_push(decoded, (unsigned char)escaped, parser->line,
                                parser->column);
                parser->position += 1U;
                break;
            case 'b':
                json_bytes_push(decoded, 0x08, parser->line, parser->column);
                parser->position += 1U;
                break;
            case 'f':
                json_bytes_push(decoded, 0x0C, parser->line, parser->column);
                parser->position += 1U;
                break;
            case 'n':
                json_bytes_push(decoded, '\n', parser->line, parser->column);
                parser->position += 1U;
                break;
            case 'r':
                json_bytes_push(decoded, '\r', parser->line, parser->column);
                parser->position += 1U;
                break;
            case 't':
                json_bytes_push(decoded, '\t', parser->line, parser->column);
                parser->position += 1U;
                break;
            case 'u': {
                uint32_t unit;
                parser->position += 1U;
                if (!json_parse_hex4(parser, &unit)) {
                    json_bytes_free(decoded);
                    return 0;
                }
                if (unit >= 0xD800U && unit <= 0xDBFFU) {
                    uint32_t low;
                    uint32_t codepoint;
                    if (!json_take_low_surrogate(parser, &low)) {
                        json_bytes_free(decoded);
                        return json_parser_fail(
                            parser, YOM_JSON_ERROR_INVALID_UNICODE,
                            (int64_t)escape_start);
                    }
                    codepoint =
                        0x10000U + ((unit - 0xD800U) << 10) + (low - 0xDC00U);
                    json_push_codepoint(decoded, codepoint, parser->line,
                                        parser->column);
                } else if (unit >= 0xDC00U && unit <= 0xDFFFU) {
                    json_bytes_free(decoded);
                    return json_parser_fail(parser,
                                            YOM_JSON_ERROR_INVALID_UNICODE,
                                            (int64_t)escape_start);
                } else {
                    json_push_codepoint(decoded, unit, parser->line,
                                        parser->column);
                }
                break;
            }
            default:
                json_bytes_free(decoded);
                return json_parser_fail(parser,
                                        YOM_JSON_ERROR_INVALID_SYNTAX,
                                        (int64_t)parser->position);
            }
            continue;
        }
        if (byte <= 0x1F) {
            json_bytes_free(decoded);
            return json_parser_fail(parser, YOM_JSON_ERROR_INVALID_SYNTAX,
                                    (int64_t)parser->position);
        }
        if (byte < 0x80) {
            json_bytes_push(decoded, (unsigned char)byte, parser->line,
                            parser->column);
            parser->position += 1U;
            continue;
        }
        {
            uint64_t sequence_length = 0;
            uint64_t offset;
            if (!json_utf8_sequence_length(parser->input,
                                           parser->input_length,
                                           parser->position,
                                           &sequence_length)) {
                json_bytes_free(decoded);
                return json_parser_fail(parser,
                                        YOM_JSON_ERROR_INVALID_SYNTAX,
                                        (int64_t)parser->position);
            }
            for (offset = 0; offset < sequence_length; offset += 1U) {
                json_bytes_push(decoded, parser->input[parser->position + offset],
                                parser->line, parser->column);
            }
            parser->position += sequence_length;
        }
    }
}

static int json_parse_number(YomJsonParser *parser) {
    int byte;
    if (json_peek(parser) == '-') {
        parser->position += 1U;
    }
    byte = json_peek(parser);
    if (byte == '0') {
        parser->position += 1U;
    } else if (byte >= '1' && byte <= '9') {
        parser->position += 1U;
        while (json_peek(parser) >= '0' && json_peek(parser) <= '9') {
            parser->position += 1U;
        }
    } else {
        return json_parser_fail_expected(parser);
    }
    if (json_peek(parser) == '.') {
        parser->position += 1U;
        byte = json_peek(parser);
        if (byte < '0' || byte > '9') {
            return json_parser_fail_expected(parser);
        }
        while (json_peek(parser) >= '0' && json_peek(parser) <= '9') {
            parser->position += 1U;
        }
    }
    byte = json_peek(parser);
    if (byte == 'e' || byte == 'E') {
        parser->position += 1U;
        byte = json_peek(parser);
        if (byte == '+' || byte == '-') {
            parser->position += 1U;
        }
        byte = json_peek(parser);
        if (byte < '0' || byte > '9') {
            return json_parser_fail_expected(parser);
        }
        while (json_peek(parser) >= '0' && json_peek(parser) <= '9') {
            parser->position += 1U;
        }
    }
    return 1;
}

static int json_parse_literal(YomJsonParser *parser,
                              const unsigned char *expected, uint64_t length) {
    uint64_t index;
    for (index = 0; index < length; index += 1U) {
        if (json_peek(parser) != (int)expected[index]) {
            return json_parser_fail_expected(parser);
        }
        parser->position += 1U;
    }
    return 1;
}

/* Per-object duplicate detection: a treap keyed by decoded bytes. */

static int json_key_compare(const unsigned char *left, uint64_t left_length,
                            const unsigned char *right, uint64_t right_length) {
    uint64_t common = left_length < right_length ? left_length : right_length;
    int compared =
        common == 0 ? 0 : memcmp(left, right, (size_t)common);
    if (compared != 0) {
        return compared;
    }
    if (left_length < right_length) {
        return -1;
    }
    if (left_length > right_length) {
        return 1;
    }
    return 0;
}

static uint32_t json_key_priority(const unsigned char *key, uint64_t length) {
    uint64_t hash = UINT64_C(14695981039346656037);
    uint64_t index;
    uint32_t priority;
    for (index = 0; index < length; index += 1U) {
        hash ^= (uint64_t)key[index];
        hash *= UINT64_C(1099511628211);
    }
    hash ^= length + UINT64_C(0x9E3779B97F4A7C15);
    hash = (hash ^ (hash >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    hash = (hash ^ (hash >> 27)) * UINT64_C(0x94D049BB133111EB);
    hash ^= hash >> 31;
    priority = (uint32_t)(hash >> 32) ^ (uint32_t)hash;
    return priority == 0U ? 1U : priority;
}

static void json_key_tree_free(YomJsonKeyNode *root) {
    YomJsonKeyNode *left;
    YomJsonKeyNode *right;
    if (root == NULL) {
        return;
    }
    left = root->left;
    right = root->right;
    json_key_tree_free(left);
    json_key_tree_free(right);
    yom_free(root->key);
    yom_free(root);
}

static int json_key_tree_contains(const YomJsonKeyNode *root,
                                  const unsigned char *key, uint64_t length) {
    while (root != NULL) {
        int compared =
            json_key_compare(key, length, root->key, root->key_length);
        if (compared == 0) {
            return 1;
        }
        root = compared < 0 ? root->left : root->right;
    }
    return 0;
}

static void json_key_tree_split(YomJsonKeyNode *root, const unsigned char *key,
                                uint64_t length, YomJsonKeyNode **left_out,
                                YomJsonKeyNode **right_out) {
    int compared;
    if (root == NULL) {
        *left_out = NULL;
        *right_out = NULL;
        return;
    }
    compared = json_key_compare(root->key, root->key_length, key, length);
    if (compared < 0) {
        json_key_tree_split(root->right, key, length, &root->right, right_out);
        *left_out = root;
    } else {
        json_key_tree_split(root->left, key, length, left_out, &root->left);
        *right_out = root;
    }
}

static YomJsonKeyNode *json_key_tree_insert(YomJsonKeyNode *root,
                                            YomJsonKeyNode *node) {
    int compared;
    if (root == NULL) {
        return node;
    }
    if (node->priority > root->priority) {
        json_key_tree_split(root, node->key, node->key_length, &node->left,
                            &node->right);
        return node;
    }
    compared =
        json_key_compare(node->key, node->key_length, root->key, root->key_length);
    if (compared < 0) {
        root->left = json_key_tree_insert(root->left, node);
    } else {
        root->right = json_key_tree_insert(root->right, node);
    }
    return root;
}

static void json_key_tree_insert_copy(YomJsonKeyNode **root,
                                      const unsigned char *key, uint64_t length,
                                      int64_t line, int64_t column) {
    YomJsonKeyNode *node =
        (YomJsonKeyNode *)yom_alloc(sizeof(YomJsonKeyNode),
                                    _Alignof(YomJsonKeyNode), line, column);
    node->key = (unsigned char *)yom_alloc(length == 0 ? 1 : length, 1, line,
                                           column);
    if (length > 0) {
        memcpy(node->key, key, (size_t)length);
    }
    node->key_length = length;
    node->priority = json_key_priority(key, length);
    node->left = NULL;
    node->right = NULL;
    *root = json_key_tree_insert(*root, node);
}

static void json_push_scalar(YomJsonParser *parser, uint32_t kind,
                             const unsigned char *token, uint64_t length,
                             uint64_t *out_index) {
    YomJsonNode node;
    uint64_t index = parser->nodes.length;
    uint32_t start = (uint32_t)parser->output.length;
    json_bytes_append(&parser->output, token, length, parser->line,
                      parser->column);
    node.kind = kind;
    node.start = start;
    node.end = (uint32_t)parser->output.length;
    node.subtree_end = (uint32_t)(index + 1U);
    node.key_start = YOM_JSON_NO_KEY;
    node.key_end = YOM_JSON_NO_KEY;
    *out_index = json_nodes_push(&parser->nodes, node, parser->line,
                                 parser->column);
}

static void json_open_container(YomJsonParser *parser, uint32_t kind,
                                uint64_t *out_index) {
    YomJsonNode node;
    uint64_t index = parser->nodes.length;
    uint32_t start = (uint32_t)parser->output.length;
    node.kind = kind;
    node.start = start;
    node.end = start;
    node.subtree_end = (uint32_t)(index + 1U);
    node.key_start = YOM_JSON_NO_KEY;
    node.key_end = YOM_JSON_NO_KEY;
    *out_index =
        json_nodes_push(&parser->nodes, node, parser->line, parser->column);
}

static void json_finish_container(YomJsonParser *parser, uint64_t index) {
    parser->nodes.data[index].end = (uint32_t)parser->output.length;
    parser->nodes.data[index].subtree_end =
        (uint32_t)parser->nodes.length;
}

static int json_parse_value(YomJsonParser *parser, uint64_t depth,
                            uint64_t *out_index);
static int json_parse_object(YomJsonParser *parser, uint64_t depth,
                             uint64_t *out_index);
static int json_parse_array(YomJsonParser *parser, uint64_t depth,
                            uint64_t *out_index);

static int json_parse_array(YomJsonParser *parser, uint64_t depth,
                            uint64_t *out_index) {
    uint64_t index;
    json_open_container(parser, YOM_JSON_KIND_ARRAY, &index);
    json_bytes_push(&parser->output, '[', parser->line, parser->column);
    parser->position += 1U;
    json_skip_whitespace(parser);
    if (json_peek(parser) == ']') {
        parser->position += 1U;
        json_bytes_push(&parser->output, ']', parser->line, parser->column);
        json_finish_container(parser, index);
        *out_index = index;
        return 1;
    }
    for (;;) {
        uint64_t child_index;
        int byte;
        if (!json_parse_value(parser, depth + 1U, &child_index)) {
            return 0;
        }
        (void)child_index;
        json_skip_whitespace(parser);
        byte = json_peek(parser);
        if (byte == ',') {
            json_bytes_push(&parser->output, ',', parser->line, parser->column);
            parser->position += 1U;
            continue;
        }
        if (byte == ']') {
            parser->position += 1U;
            json_bytes_push(&parser->output, ']', parser->line, parser->column);
            json_finish_container(parser, index);
            *out_index = index;
            return 1;
        }
        return json_parser_fail_expected(parser);
    }
}

static int json_parse_object(YomJsonParser *parser, uint64_t depth,
                             uint64_t *out_index) {
    uint64_t index;
    YomJsonKeyNode *seen = NULL;
    int first = 1;
    json_open_container(parser, YOM_JSON_KIND_OBJECT, &index);
    json_bytes_push(&parser->output, '{', parser->line, parser->column);
    parser->position += 1U;
    json_skip_whitespace(parser);
    if (json_peek(parser) == '}') {
        parser->position += 1U;
        json_bytes_push(&parser->output, '}', parser->line, parser->column);
        json_finish_container(parser, index);
        *out_index = index;
        return 1;
    }
    for (;;) {
        uint64_t key_quote;
        YomJsonBytes decoded;
        uint32_t key_start;
        uint32_t key_end;
        uint64_t child_index;
        int byte;
        int result;
        json_skip_whitespace(parser);
        if (json_peek(parser) != '"') {
            result = json_parser_fail_expected(parser);
            json_key_tree_free(seen);
            return result;
        }
        key_quote = parser->position;
        memset(&decoded, 0, sizeof(decoded));
        if (!json_parse_string(parser, &decoded)) {
            json_key_tree_free(seen);
            return 0;
        }
        if (json_key_tree_contains(seen, decoded.data, decoded.length)) {
            json_bytes_free(&decoded);
            result = json_parser_fail(parser, YOM_JSON_ERROR_DUPLICATE_KEY,
                                      (int64_t)key_quote);
            json_key_tree_free(seen);
            return result;
        }
        json_key_tree_insert_copy(&seen, decoded.data, decoded.length,
                                  parser->line, parser->column);
        if (!first) {
            json_bytes_push(&parser->output, ',', parser->line, parser->column);
        }
        first = 0;
        key_start = (uint32_t)parser->output.length;
        json_append_quoted(&parser->output, decoded.data, decoded.length,
                           parser->line, parser->column);
        key_end = (uint32_t)parser->output.length;
        json_bytes_free(&decoded);
        json_skip_whitespace(parser);
        if (json_peek(parser) != ':') {
            result = json_parser_fail_expected(parser);
            json_key_tree_free(seen);
            return result;
        }
        parser->position += 1U;
        json_bytes_push(&parser->output, ':', parser->line, parser->column);
        if (!json_parse_value(parser, depth + 1U, &child_index)) {
            json_key_tree_free(seen);
            return 0;
        }
        parser->nodes.data[child_index].key_start = key_start;
        parser->nodes.data[child_index].key_end = key_end;
        json_skip_whitespace(parser);
        byte = json_peek(parser);
        if (byte == ',') {
            parser->position += 1U;
            continue;
        }
        if (byte == '}') {
            parser->position += 1U;
            json_bytes_push(&parser->output, '}', parser->line, parser->column);
            json_finish_container(parser, index);
            json_key_tree_free(seen);
            *out_index = index;
            return 1;
        }
        result = json_parser_fail_expected(parser);
        json_key_tree_free(seen);
        return result;
    }
}

static int json_parse_value(YomJsonParser *parser, uint64_t depth,
                            uint64_t *out_index) {
    uint64_t start;
    int byte;
    json_skip_whitespace(parser);
    start = parser->position;
    byte = json_peek(parser);
    if (byte < 0) {
        return json_parser_fail_expected(parser);
    }
    if (!(byte == '{' || byte == '[' || byte == '"' || byte == '-' ||
          (byte >= '0' && byte <= '9') || byte == 't' || byte == 'f' ||
          byte == 'n')) {
        return json_parser_fail(parser, YOM_JSON_ERROR_INVALID_SYNTAX,
                                (int64_t)start);
    }
    if (parser->nodes.length >= YOM_JSON_MAX_VALUES) {
        return json_parser_fail(parser, YOM_JSON_ERROR_LIMIT_EXCEEDED,
                                (int64_t)start);
    }
    if ((byte == '{' || byte == '[') && depth >= YOM_JSON_MAX_OPEN_CONTAINERS) {
        return json_parser_fail(parser, YOM_JSON_ERROR_LIMIT_EXCEEDED,
                                (int64_t)start);
    }
    if (byte == '{') {
        return json_parse_object(parser, depth, out_index);
    }
    if (byte == '[') {
        return json_parse_array(parser, depth, out_index);
    }
    if (byte == '"') {
        YomJsonBytes decoded;
        YomJsonBytes token;
        memset(&decoded, 0, sizeof(decoded));
        if (!json_parse_string(parser, &decoded)) {
            return 0;
        }
        memset(&token, 0, sizeof(token));
        json_append_quoted(&token, decoded.data, decoded.length, parser->line,
                           parser->column);
        json_bytes_free(&decoded);
        json_push_scalar(parser, YOM_JSON_KIND_TEXT, token.data, token.length,
                         out_index);
        json_bytes_free(&token);
        return 1;
    }
    if (byte == '-' || (byte >= '0' && byte <= '9')) {
        uint64_t token_start = parser->position;
        if (!json_parse_number(parser)) {
            return 0;
        }
        json_push_scalar(parser, YOM_JSON_KIND_NUMBER,
                         parser->input + token_start,
                         parser->position - token_start, out_index);
        return 1;
    }
    if (byte == 't') {
        if (!json_parse_literal(parser, (const unsigned char *)"true", 4U)) {
            return 0;
        }
        json_push_scalar(parser, YOM_JSON_KIND_BOOL,
                         (const unsigned char *)"true", 4U, out_index);
        return 1;
    }
    if (byte == 'f') {
        if (!json_parse_literal(parser, (const unsigned char *)"false", 5U)) {
            return 0;
        }
        json_push_scalar(parser, YOM_JSON_KIND_BOOL,
                         (const unsigned char *)"false", 5U, out_index);
        return 1;
    }
    if (!json_parse_literal(parser, (const unsigned char *)"null", 4U)) {
        return 0;
    }
    json_push_scalar(parser, YOM_JSON_KIND_NULL, (const unsigned char *)"null",
                     4U, out_index);
    return 1;
}

static int json_parse_root(YomJsonParser *parser) {
    uint64_t root_index;
    if (!json_parse_value(parser, 0, &root_index)) {
        return 0;
    }
    (void)root_index;
    json_skip_whitespace(parser);
    if (parser->position < parser->input_length) {
        return json_parser_fail(parser, YOM_JSON_ERROR_TRAILING_DATA,
                                (int64_t)parser->position);
    }
    return 1;
}

/* Canonical-token decoding for reads on already-built values. */

static void json_store_decoded_byte(unsigned char *destination,
                                    uint64_t *position, unsigned char byte) {
    if (destination != NULL) {
        destination[*position] = byte;
    }
    *position += 1U;
}

static void json_store_codepoint(unsigned char *destination, uint64_t *position,
                                 uint32_t codepoint) {
    unsigned char buffer[4];
    uint64_t length = json_encode_codepoint(codepoint, buffer);
    uint64_t offset;
    for (offset = 0; offset < length; offset += 1U) {
        json_store_decoded_byte(destination, position, buffer[offset]);
    }
}

/*
 * Decodes the inside of a canonical quoted string (as written by
 * `json_append_quoted`) back to the plain string bytes and returns
 * the decoded length. When `destination` is NULL the bytes are only
 * measured; otherwise the caller provides at least `length` bytes of
 * capacity (the decoded form is never longer than the canonical
 * inner text). Canonical tokens are always well formed; incomplete
 * trailing escapes simply stop the decode rather than overrunning.
 */
static uint64_t json_decode_canonical(const unsigned char *inner,
                                      uint64_t length,
                                      unsigned char *destination) {
    uint64_t position = 0;
    uint64_t index = 0;
    while (index < length) {
        unsigned char byte = inner[index];
        unsigned char escaped;
        index += 1U;
        if (byte != '\\') {
            json_store_decoded_byte(destination, &position, byte);
            continue;
        }
        if (index >= length) {
            break;
        }
        escaped = inner[index];
        index += 1U;
        switch (escaped) {
        case '"':
        case '\\':
        case '/':
            json_store_decoded_byte(destination, &position, escaped);
            break;
        case 'b':
            json_store_decoded_byte(destination, &position, 0x08);
            break;
        case 'f':
            json_store_decoded_byte(destination, &position, 0x0C);
            break;
        case 'n':
            json_store_decoded_byte(destination, &position, '\n');
            break;
        case 'r':
            json_store_decoded_byte(destination, &position, '\r');
            break;
        case 't':
            json_store_decoded_byte(destination, &position, '\t');
            break;
        case 'u': {
            uint32_t value = 0;
            int complete = 1;
            uint32_t count;
            for (count = 0; count < 4U; count += 1U) {
                uint32_t digit;
                if (index >= length ||
                    !json_hex_digit(inner[index], &digit)) {
                    complete = 0;
                    break;
                }
                value = value * 16U + digit;
                index += 1U;
            }
            if (complete) {
                json_store_codepoint(destination, &position, value);
            }
            break;
        }
        default:
            json_store_decoded_byte(destination, &position, escaped);
            break;
        }
    }
    return position;
}

typedef struct {
    const unsigned char *query;
    uint64_t query_length;
    uint64_t query_position;
    int failed;
} YomJsonKeyComparison;

static void json_compare_decoded_byte(YomJsonKeyComparison *comparison,
                                      unsigned char byte) {
    if (comparison->failed) {
        return;
    }
    if (comparison->query_position >= comparison->query_length ||
        comparison->query[comparison->query_position] != byte) {
        comparison->failed = 1;
    }
    comparison->query_position += 1U;
}

static void json_compare_codepoint(YomJsonKeyComparison *comparison,
                                   uint32_t codepoint) {
    unsigned char buffer[4];
    uint64_t length = json_encode_codepoint(codepoint, buffer);
    uint64_t offset;
    for (offset = 0; offset < length; offset += 1U) {
        json_compare_decoded_byte(comparison, buffer[offset]);
    }
}

/*
 * Whether the member key spanning `node->key_start..node->key_end`
 * in the compact bytes decodes to exactly `query`. Keys without
 * escapes compare as a direct byte slice comparison; escaped keys
 * are decoded and compared byte for byte (streamed, with no
 * allocation), with no Unicode normalization. Mirrors the Rust
 * engine's `key_matches`/`decode_canonical_inner`.
 */
static int json_key_matches(const YomJsonValue *value, const YomJsonNode *node,
                            const unsigned char *query, uint64_t query_length) {
    const unsigned char *token;
    const unsigned char *inner;
    uint64_t inner_length;
    const void *backslash;
    YomJsonKeyComparison comparison;
    uint64_t index = 0;
    if (node->key_start == YOM_JSON_NO_KEY || node->key_end == YOM_JSON_NO_KEY) {
        return 0;
    }
    if ((uint64_t)node->key_end < (uint64_t)node->key_start + 2U ||
        (uint64_t)node->key_end > value->byte_len) {
        return 0;
    }
    token = value->bytes + node->key_start;
    inner = token + 1;
    inner_length = (uint64_t)(node->key_end - node->key_start) - 2U;
    backslash = inner_length == 0 ? NULL : memchr(inner, '\\', (size_t)inner_length);
    if (backslash == NULL) {
        return inner_length == query_length &&
               (inner_length == 0 ||
                memcmp(inner, query, (size_t)inner_length) == 0);
    }
    comparison.query = query;
    comparison.query_length = query_length;
    comparison.query_position = 0;
    comparison.failed = 0;
    while (index < inner_length && !comparison.failed) {
        unsigned char byte = inner[index];
        unsigned char escaped;
        index += 1U;
        if (byte != '\\') {
            json_compare_decoded_byte(&comparison, byte);
            continue;
        }
        if (index >= inner_length) {
            comparison.failed = 1;
            break;
        }
        escaped = inner[index];
        index += 1U;
        switch (escaped) {
        case '"':
        case '\\':
        case '/':
            json_compare_decoded_byte(&comparison, escaped);
            break;
        case 'b':
            json_compare_decoded_byte(&comparison, 0x08);
            break;
        case 'f':
            json_compare_decoded_byte(&comparison, 0x0C);
            break;
        case 'n':
            json_compare_decoded_byte(&comparison, '\n');
            break;
        case 'r':
            json_compare_decoded_byte(&comparison, '\r');
            break;
        case 't':
            json_compare_decoded_byte(&comparison, '\t');
            break;
        case 'u': {
            uint32_t codepoint = 0;
            int complete = 1;
            uint32_t count;
            for (count = 0; count < 4U; count += 1U) {
                uint32_t digit;
                if (index >= inner_length ||
                    !json_hex_digit(inner[index], &digit)) {
                    complete = 0;
                    break;
                }
                codepoint = codepoint * 16U + digit;
                index += 1U;
            }
            if (!complete) {
                comparison.failed = 1;
            } else {
                json_compare_codepoint(&comparison, codepoint);
            }
            break;
        }
        default:
            json_compare_decoded_byte(&comparison, escaped);
            break;
        }
    }
    return !comparison.failed &&
           comparison.query_position == comparison.query_length;
}

static int json_value_is_usable(const YomJsonValue *value) {
    return value != NULL && value->nodes != NULL && value->node_count > 0 &&
           (value->byte_len == 0 || value->bytes != NULL);
}

static int json_subtree_range_valid(const YomJsonValue *value, uint64_t child,
                                    const YomJsonNode *node) {
    return node->start <= node->end &&
           (uint64_t)node->end <= value->byte_len &&
           (uint64_t)node->subtree_end > child &&
           (uint64_t)node->subtree_end <= value->node_count;
}

static YomJsonValue *json_value_from_owned(unsigned char *bytes,
                                           uint64_t byte_len,
                                           YomJsonNode *nodes,
                                           uint64_t node_count, int64_t line,
                                           int64_t column) {
    YomJsonValue *value = (YomJsonValue *)yom_alloc(
        sizeof(YomJsonValue), _Alignof(YomJsonValue), line, column);
    value->bytes = bytes;
    value->byte_len = byte_len;
    value->nodes = nodes;
    value->node_count = node_count;
    return value;
}

static YomJsonValue *json_extract_subtree(const YomJsonValue *value,
                                          uint64_t child, int64_t line,
                                          int64_t column) {
    YomJsonNode root = value->nodes[child];
    uint64_t byte_len = (uint64_t)(root.end - root.start);
    uint64_t node_count = (uint64_t)root.subtree_end - child;
    uint64_t offset;
    unsigned char *bytes;
    YomJsonNode *nodes;
    if (node_count > (uint64_t)SIZE_MAX / (uint64_t)sizeof(YomJsonNode)) {
        yom_trap(6, line, column);
    }
    bytes = (unsigned char *)yom_alloc(byte_len == 0 ? 1 : byte_len, 1, line,
                                       column);
    if (byte_len > 0) {
        memcpy(bytes, value->bytes + root.start, (size_t)byte_len);
    }
    nodes = (YomJsonNode *)yom_alloc(
        node_count * (uint64_t)sizeof(YomJsonNode), _Alignof(YomJsonNode),
        line, column);
    for (offset = 0; offset < node_count; offset += 1U) {
        YomJsonNode source = value->nodes[child + offset];
        YomJsonNode *target = &nodes[offset];
        target->kind = source.kind;
        target->start = source.start - root.start;
        target->end = source.end - root.start;
        target->subtree_end = source.subtree_end - (uint32_t)child;
        if (offset == 0 || source.key_start == YOM_JSON_NO_KEY) {
            target->key_start = YOM_JSON_NO_KEY;
        } else {
            target->key_start = source.key_start - root.start;
        }
        if (offset == 0 || source.key_end == YOM_JSON_NO_KEY) {
            target->key_end = YOM_JSON_NO_KEY;
        } else {
            target->key_end = source.key_end - root.start;
        }
    }
    return json_value_from_owned(bytes, byte_len, nodes, node_count, line,
                                 column);
}

YomJsonValue *yom_json_clone(const YomJsonValue *value, int64_t line,
                             int64_t column) {
    unsigned char *bytes;
    YomJsonNode *nodes;
    if (!json_value_is_usable(value)) {
        return NULL;
    }
    if (value->node_count >
        (uint64_t)SIZE_MAX / (uint64_t)sizeof(YomJsonNode)) {
        yom_trap(6, line, column);
    }
    bytes = (unsigned char *)yom_alloc(value->byte_len == 0 ? 1 : value->byte_len,
                                       1, line, column);
    if (value->byte_len > 0) {
        memcpy(bytes, value->bytes, (size_t)value->byte_len);
    }
    nodes = (YomJsonNode *)yom_alloc(
        value->node_count * (uint64_t)sizeof(YomJsonNode),
        _Alignof(YomJsonNode), line, column);
    memcpy(nodes, value->nodes,
           (size_t)(value->node_count * (uint64_t)sizeof(YomJsonNode)));
    return json_value_from_owned(bytes, value->byte_len, nodes,
                                 value->node_count, line, column);
}

void yom_json_drop(YomJsonValue *value) {
    if (value == NULL) {
        return;
    }
    yom_free(value->bytes);
    yom_free(value->nodes);
    yom_free(value);
}

static int64_t yom_json_parse_bytes(const char *text, uint64_t length, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column) {
    YomJsonParser parser;
    if (out != NULL) {
        *out = NULL;
    }
    if (out == NULL || text == NULL) {
        if (out_detail != NULL) {
            *out_detail = 0;
        }
        return YOM_JSON_ERROR_INVALID_SYNTAX;
    }
    if (length > YOM_JSON_MAX_INPUT_BYTES) {
        if (out_detail != NULL) {
            *out_detail = (int64_t)YOM_JSON_MAX_INPUT_BYTES;
        }
        return YOM_JSON_ERROR_LIMIT_EXCEEDED;
    }
    memset(&parser, 0, sizeof(parser));
    parser.input = (const unsigned char *)text;
    parser.input_length = length;
    parser.line = line;
    parser.column = column;
    if (!json_parse_root(&parser)) {
        int64_t tag = parser.error_tag;
        int64_t offset = parser.error_offset;
        json_bytes_free(&parser.output);
        json_nodes_free(&parser.nodes);
        if (out_detail != NULL) {
            *out_detail = offset;
        }
        return tag;
    }
    *out = json_value_from_owned(parser.output.data, parser.output.length,
                                 parser.nodes.data, parser.nodes.length, line,
                                 column);
    return -1;
}

int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *detail, int64_t line, int64_t column) {
    return yom_json_parse_bytes(text, text ? strlen(text) : 0, out, detail, line, column);
}

int64_t yom_json_parse_string(const char *text, YomJsonValue **out,
                              int64_t *detail, int64_t line, int64_t column) {
    return yom_json_parse_bytes(text, (uint64_t)yom_string_len(text), out, detail, line, column);
}

char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column) {
    if (!json_value_is_usable(value)) {
        return NULL;
    }
    return yom_string_new((const char *)value->bytes, value->byte_len, line,
                          column);
}

static int64_t yom_json_field_bytes(const YomJsonValue *value, const char *key,
                       uint64_t query_length,
                       YomJsonValue **out, int64_t *out_present, int64_t line,
                       int64_t column) {
    YomJsonNode root;
    uint64_t subtree_end;
    uint64_t child;
    if (out != NULL) {
        *out = NULL;
    }
    if (out_present != NULL) {
        *out_present = 0;
    }
    if (out == NULL || out_present == NULL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (!json_value_is_usable(value)) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    root = value->nodes[0];
    if (root.kind != YOM_JSON_KIND_OBJECT) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (key == NULL) {
        return -1;
    }
    subtree_end = (uint64_t)root.subtree_end;
    if (subtree_end > value->node_count) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    child = 1;
    while (child < subtree_end) {
        YomJsonNode node = value->nodes[child];
        if (json_key_matches(value, &node, (const unsigned char *)key,
                             query_length)) {
            if (!json_subtree_range_valid(value, child, &node)) {
                return YOM_JSON_ERROR_WRONG_KIND;
            }
            *out = json_extract_subtree(value, child, line, column);
            *out_present = 1;
            return -1;
        }
        if ((uint64_t)node.subtree_end <= child) {
            return YOM_JSON_ERROR_WRONG_KIND;
        }
        child = (uint64_t)node.subtree_end;
    }
    return -1;
}

int64_t yom_json_field(const YomJsonValue *value, const char *key,
                       YomJsonValue **out, int64_t *present, int64_t line, int64_t column) {
    return yom_json_field_bytes(value, key, key ? strlen(key) : 0, out, present, line, column);
}

int64_t yom_json_field_string(const YomJsonValue *value, const char *key,
                              YomJsonValue **out, int64_t *present, int64_t line, int64_t column) {
    return yom_json_field_bytes(value, key, (uint64_t)yom_string_len(key), out, present, line, column);
}

int64_t yom_json_at(const YomJsonValue *value, int64_t index,
                    YomJsonValue **out, int64_t *out_present, int64_t line,
                    int64_t column) {
    YomJsonNode root;
    uint64_t subtree_end;
    uint64_t wanted;
    uint64_t ordinal = 0;
    uint64_t child = 1;
    if (out != NULL) {
        *out = NULL;
    }
    if (out_present != NULL) {
        *out_present = 0;
    }
    if (out == NULL || out_present == NULL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (!json_value_is_usable(value)) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    root = value->nodes[0];
    if (root.kind != YOM_JSON_KIND_ARRAY) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (index < 0) {
        return -1;
    }
    subtree_end = (uint64_t)root.subtree_end;
    if (subtree_end > value->node_count) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    wanted = (uint64_t)index;
    while (child < subtree_end) {
        YomJsonNode node = value->nodes[child];
        if (ordinal == wanted) {
            if (!json_subtree_range_valid(value, child, &node)) {
                return YOM_JSON_ERROR_WRONG_KIND;
            }
            *out = json_extract_subtree(value, child, line, column);
            *out_present = 1;
            return -1;
        }
        if ((uint64_t)node.subtree_end <= child) {
            return YOM_JSON_ERROR_WRONG_KIND;
        }
        ordinal += 1U;
        child = (uint64_t)node.subtree_end;
    }
    return -1;
}

int64_t yom_json_as_string(const YomJsonValue *value, char **out, int64_t line,
                           int64_t column) {
    YomJsonNode root;
    const unsigned char *inner;
    uint64_t inner_length;
    uint64_t decoded_length;
    uint64_t written;
    char *result;
    if (out != NULL) {
        *out = NULL;
    }
    if (out == NULL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (!json_value_is_usable(value)) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    root = value->nodes[0];
    if (root.kind != YOM_JSON_KIND_TEXT) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if ((uint64_t)root.end < (uint64_t)root.start + 2U ||
        (uint64_t)root.end > value->byte_len) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    inner = value->bytes + root.start + 1U;
    inner_length = (uint64_t)(root.end - root.start) - 2U;
    decoded_length = json_decode_canonical(inner, inner_length, NULL);
    result = yom_string_new(NULL, decoded_length, line, column);
    written = json_decode_canonical(inner, inner_length,
                                    (unsigned char *)result);
    result[written] = '\0';
    *out = result;
    return -1;
}

int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out, int64_t line,
                        int64_t column) {
    YomJsonNode root;
    uint64_t position;
    uint64_t end;
    uint64_t index;
    uint64_t magnitude = 0;
    uint64_t limit;
    int negative = 0;
    (void)line;
    (void)column;
    if (out != NULL) {
        *out = 0;
    }
    if (out == NULL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (!json_value_is_usable(value)) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    root = value->nodes[0];
    if (root.kind != YOM_JSON_KIND_NUMBER) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if ((uint64_t)root.end > value->byte_len || root.start >= root.end) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    for (index = root.start; index < (uint64_t)root.end; index += 1U) {
        unsigned char byte = value->bytes[index];
        if (byte == '.' || byte == 'e' || byte == 'E') {
            return YOM_JSON_ERROR_NOT_INTEGER;
        }
    }
    position = root.start;
    end = root.end;
    if (value->bytes[position] == '-') {
        negative = 1;
        position += 1U;
    }
    if (position >= end) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    limit = negative ? UINT64_C(9223372036854775808)
                     : UINT64_C(9223372036854775807);
    for (; position < end; position += 1U) {
        unsigned char byte = value->bytes[position];
        uint64_t digit;
        if (byte < '0' || byte > '9') {
            return YOM_JSON_ERROR_WRONG_KIND;
        }
        digit = (uint64_t)(byte - '0');
        if (magnitude > (limit - digit) / 10U) {
            return YOM_JSON_ERROR_OUT_OF_RANGE;
        }
        magnitude = magnitude * 10U + digit;
    }
    if (negative) {
        *out = magnitude == UINT64_C(9223372036854775808)
                   ? INT64_MIN
                   : -(int64_t)magnitude;
    } else {
        *out = (int64_t)magnitude;
    }
    return -1;
}

int64_t yom_json_as_bool(const YomJsonValue *value, int64_t *out, int64_t line,
                         int64_t column) {
    YomJsonNode root;
    (void)line;
    (void)column;
    if (out != NULL) {
        *out = 0;
    }
    if (out == NULL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if (!json_value_is_usable(value)) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    root = value->nodes[0];
    if (root.kind != YOM_JSON_KIND_BOOL) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    if ((uint64_t)root.end > value->byte_len) {
        return YOM_JSON_ERROR_WRONG_KIND;
    }
    *out =
        (uint64_t)(root.end - root.start) == 4U &&
                memcmp(value->bytes + root.start, "true", 4) == 0
            ? 1
            : 0;
    return -1;
}

int64_t yom_json_is_null(const YomJsonValue *value) {
    if (!json_value_is_usable(value)) {
        return 0;
    }
    return value->nodes[0].kind == YOM_JSON_KIND_NULL ? 1 : 0;
}


/*
 * Stage 5 collections (ADR-040): runtime storage.
 *
 * A collection value is a single pointer-sized handle to a tracked header
 * allocated with yom_alloc. Backing storage is one tracked allocation
 * whenever the current capacity is nonzero; every growth replaces that
 * allocation and frees the retired one, so allocation counters balance
 * exactly on normal drops. Element slots use the same physical slot layout
 * as Yom locals/fields (scalars inline, owned handles as 8-byte pointers).
 * Element descriptors are supplied by generated code and by the collection
 * descriptor (kinds 10 List, 11 Map, 12 Set).
 */

static uint32_t read_u32(const uint8_t *data);

typedef struct YomList {
    uint8_t *data;
    uint64_t len;
    uint64_t cap;
} YomList;

void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);

/* Descriptor slot record parsing for collection descriptors. */
static int yom_collection_slot_info(const uint8_t *descriptor, uint32_t slot,
                                    uint64_t *size, uint64_t *align,
                                    const uint8_t **child, uint32_t *child_len) {
    if (descriptor == NULL || descriptor[6] < 10 || descriptor[6] > 12) {
        return 0;
    }
    uint32_t count = read_u32(descriptor + 8);
    if (slot >= count) {
        return 0;
    }
    const uint8_t *cursor = descriptor + 16;
    for (uint32_t index = 0; index < count; index += 1) {
        uint32_t slot_size = read_u32(cursor);
        uint32_t slot_align = read_u32(cursor + 4);
        uint32_t length = read_u32(cursor + 8);
        const uint8_t *desc = cursor + 12;
        if (index == slot) {
            if (size != NULL) *size = slot_size;
            if (align != NULL) *align = slot_align;
            if (child != NULL) *child = desc;
            if (child_len != NULL) *child_len = length;
            return 1;
        }
        cursor = desc + length;
    }
    return 0;
}

static void yom_collection_slot_drop(uint8_t *slot, const uint8_t *child,
                                     uint32_t child_len) {
    if (child_len == 0) {
        return;
    }
    void *handle = NULL;
    memcpy(&handle, slot, sizeof(handle));
    if (handle != NULL) {
        yom_drop_value(handle, child);
    }
}

static void yom_collection_slot_clone(const uint8_t *source, uint8_t *dest,
                                      const uint8_t *child, uint32_t child_len,
                                      int64_t line, int64_t column) {
    if (child_len == 0) {
        return;
    }
    void *handle = NULL;
    memcpy(&handle, source, sizeof(handle));
    if (handle != NULL) {
        void *cloned = yom_clone_value(handle, child, line, column);
        memcpy(dest, &cloned, sizeof(cloned));
    }
}

YomList *yom_list_new(int64_t line, int64_t column) {
    YomList *list = (YomList *)yom_alloc(sizeof(YomList), _Alignof(YomList),
                                         line, column);
    list->data = NULL;
    list->len = 0;
    list->cap = 0;
    return list;
}

int64_t yom_list_len(const YomList *list) {
    return list == NULL ? 0 : (int64_t)list->len;
}

static void yom_list_reserve(YomList *list, uint64_t needed,
                             uint64_t elem_size, uint64_t elem_align,
                             int64_t line, int64_t column) {
    if (needed <= list->cap) {
        return;
    }
    uint64_t capacity = list->cap == 0 ? 4 : list->cap;
    while (capacity < needed) {
        if (capacity > UINT64_MAX / 2) {
            yom_trap(6, line, column);
        }
        capacity *= 2;
    }
    if (elem_size != 0 && capacity > UINT64_MAX / elem_size) {
        yom_trap(6, line, column);
    }
    uint64_t bytes = capacity * elem_size;
    uint64_t align = elem_align == 0 ? 1 : elem_align;
    uint8_t *next = (uint8_t *)yom_alloc(bytes, align, line, column);
    if (list->len > 0 && list->data != NULL) {
        memcpy(next, list->data, (size_t)(list->len * elem_size));
    }
    if (list->data != NULL) {
        yom_free(list->data);
    }
    list->data = next;
    list->cap = capacity;
}

void yom_list_push(YomList *list, const void *value, uint64_t elem_size,
                   uint64_t elem_align, int64_t copy, const uint8_t *elem_desc,
                   uint32_t elem_desc_len, int64_t line, int64_t column) {
    if (list == NULL || value == NULL) {
        yom_trap(6, line, column);
    }
    if (list->len == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    yom_list_reserve(list, list->len + 1, elem_size, elem_align, line, column);
    uint8_t *slot = list->data + list->len * elem_size;
    if (copy && elem_desc != NULL && elem_desc_len > 0) {
        memset(slot, 0, (size_t)elem_size);
        yom_collection_slot_clone((const uint8_t *)value, slot, elem_desc,
                                  elem_desc_len, line, column);
    } else {
        memcpy(slot, value, (size_t)elem_size);
    }
    list->len += 1;
}

int64_t yom_list_pop(YomList *list, void *out, uint64_t elem_size) {
    if (list == NULL || out == NULL || list->len == 0) {
        return 0;
    }
    list->len -= 1;
    memcpy(out, list->data + list->len * elem_size, (size_t)elem_size);
    return 1;
}

int64_t yom_list_remove_at(YomList *list, int64_t index, void *out,
                           uint64_t elem_size) {
    if (list == NULL || out == NULL || index < 0 ||
        (uint64_t)index >= list->len) {
        return 0;
    }
    uint64_t at = (uint64_t)index;
    memcpy(out, list->data + at * elem_size, (size_t)elem_size);
    if (at + 1 < list->len) {
        memmove(list->data + at * elem_size,
                list->data + (at + 1) * elem_size,
                (size_t)((list->len - at - 1) * elem_size));
    }
    list->len -= 1;
    return 1;
}

int64_t yom_list_insert(YomList *list, int64_t index, const void *value,
                        uint64_t elem_size, uint64_t elem_align, int64_t copy,
                        const uint8_t *elem_desc, uint32_t elem_desc_len,
                        int64_t line, int64_t column) {
    if (list == NULL || value == NULL) {
        yom_trap(6, line, column);
    }
    if (index < 0 || (uint64_t)index > list->len) {
        if (!copy && elem_desc != NULL && elem_desc_len > 0) {
            yom_collection_slot_drop((uint8_t *)value, elem_desc, elem_desc_len);
        }
        return 0;
    }
    if (list->len == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    yom_list_reserve(list, list->len + 1, elem_size, elem_align, line, column);
    uint64_t at = (uint64_t)index;
    if (at < list->len) {
        memmove(list->data + (at + 1) * elem_size,
                list->data + at * elem_size,
                (size_t)((list->len - at) * elem_size));
    }
    uint8_t *slot = list->data + at * elem_size;
    if (copy && elem_desc != NULL && elem_desc_len > 0) {
        memset(slot, 0, (size_t)elem_size);
        yom_collection_slot_clone((const uint8_t *)value, slot, elem_desc,
                                  elem_desc_len, line, column);
    } else {
        memcpy(slot, value, (size_t)elem_size);
    }
    list->len += 1;
    return 1;
}

int64_t yom_list_get_copy(const YomList *list, int64_t index, void *out,
                          uint64_t elem_size, const uint8_t *elem_desc,
                          uint32_t elem_desc_len, int64_t line, int64_t column) {
    if (list == NULL || out == NULL || index < 0 ||
        (uint64_t)index >= list->len) {
        return 0;
    }
    const uint8_t *slot = list->data + (uint64_t)index * elem_size;
    if (elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_clone(slot, (uint8_t *)out, elem_desc, elem_desc_len,
                                  line, column);
    } else {
        memcpy(out, slot, (size_t)elem_size);
    }
    return 1;
}

int64_t yom_list_set_copy(YomList *list, int64_t index, const void *value,
                          uint64_t elem_size, const uint8_t *elem_desc,
                          uint32_t elem_desc_len, int64_t line, int64_t column) {
    if (list == NULL || value == NULL || index < 0 ||
        (uint64_t)index >= list->len) {
        return 0;
    }
    uint8_t *slot = list->data + (uint64_t)index * elem_size;
    if (elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_drop(slot, elem_desc, elem_desc_len);
        yom_collection_slot_clone((const uint8_t *)value, slot, elem_desc,
                                  elem_desc_len, line, column);
    } else {
        memcpy(slot, value, (size_t)elem_size);
    }
    return 1;
}

typedef int64_t (*YomEqualsCallback)(const void *, const void *);

int64_t yom_list_contains(const YomList *list, const void *value,
                          uint64_t elem_size, YomEqualsCallback equals) {
    if (list == NULL || value == NULL || equals == NULL) {
        return 0;
    }
    for (uint64_t index = 0; index < list->len; index += 1) {
        const void *slot = list->data + index * elem_size;
        if (equals(slot, value) != 0) {
            return 1;
        }
    }
    return 0;
}

void yom_list_clear(YomList *list, uint64_t elem_size, uint64_t elem_align,
                    const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (list == NULL) {
        return;
    }
    if (elem_desc != NULL && elem_desc_len > 0) {
        for (uint64_t index = list->len; index > 0; index -= 1) {
            yom_collection_slot_drop(list->data + (index - 1) * elem_size,
                                     elem_desc, elem_desc_len);
        }
    }
    list->len = 0;
    (void)elem_align;
}

void yom_list_drop(YomList *list, uint64_t elem_size,
                   const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (list == NULL) {
        return;
    }
    if (list->data != NULL) {
        if (elem_desc != NULL && elem_desc_len > 0) {
            for (uint64_t index = list->len; index > 0; index -= 1) {
                yom_collection_slot_drop(list->data + (index - 1) * elem_size,
                                         elem_desc, elem_desc_len);
            }
        }
        yom_free(list->data);
    }
    yom_free(list);
}

YomList *yom_list_clone(const YomList *list, uint64_t elem_size,
                        uint64_t elem_align, const uint8_t *elem_desc,
                        uint32_t elem_desc_len, int64_t line,
                        int64_t column) {
    YomList *copy = yom_list_new(line, column);
    if (list == NULL) {
        return copy;
    }
    copy->len = list->len;
    copy->cap = list->cap;
    if (list->cap > 0) {
        if (elem_size != 0 && list->cap > UINT64_MAX / elem_size) {
            yom_trap(6, line, column);
        }
        uint64_t bytes = list->cap * elem_size;
        uint64_t align = elem_align == 0 ? 1 : elem_align;
        copy->data = (uint8_t *)yom_alloc(bytes, align, line, column);
        if (list->len > 0 && list->data != NULL) {
            memcpy(copy->data, list->data, (size_t)(list->len * elem_size));
            if (elem_desc != NULL && elem_desc_len > 0) {
                for (uint64_t index = 0; index < list->len; index += 1) {
                    yom_collection_slot_clone(
                        list->data + index * elem_size,
                        copy->data + index * elem_size, elem_desc,
                        elem_desc_len, line, column);
                }
            }
        }
    }
    return copy;
}


/*
 * Map and Set storage (ADR-040): open-addressed hash table with linear
 * probing, states 0 empty / 1 occupied / 2 deleted, and capacity growth
 * when the used slots reach 75%. One tracked storage block holds state
 * bytes followed by aligned key and (for Map) value slot arrays. Hash and
 * equality callbacks receive slot pointers; codegen supplies thunks around
 * the resolved Hashable.hash and Equatable.equals methods.
 */
typedef struct YomTable {
    uint8_t *storage;
    uint64_t cap;
    uint64_t len;
    uint64_t used;
} YomTable;

typedef int64_t (*YomHashCallback)(const void *);

static uint64_t yom_collection_align_up(uint64_t value, uint64_t align,
                                        int64_t line, int64_t column) {
    if (align == 0 || (align & (align - 1)) != 0) {
        yom_trap(6, line, column);
    }
    if (value > UINT64_MAX - (align - 1)) {
        yom_trap(6, line, column);
    }
    return (value + align - 1) & ~(align - 1);
}

static void yom_table_layout(uint64_t cap, uint64_t key_size,
                             uint64_t key_align, uint64_t value_size,
                             uint64_t value_align, int64_t line, int64_t column,
                             uint64_t *key_offset, uint64_t *value_offset,
                             uint64_t *bytes, uint64_t *storage_align) {
    uint64_t align = 1;
    if (key_align > align) align = key_align;
    if (value_size > 0 && value_align > align) align = value_align;
    if (align == 0) align = 1;
    uint64_t keys = yom_collection_align_up(cap, key_align == 0 ? 1 : key_align,
                                            line, column);
    if (key_size != 0 && cap > UINT64_MAX / key_size) {
        yom_trap(6, line, column);
    }
    uint64_t key_bytes = cap * key_size;
    if (keys > UINT64_MAX - key_bytes) {
        yom_trap(6, line, column);
    }
    uint64_t after_keys = keys + key_bytes;
    uint64_t values = after_keys;
    uint64_t end = after_keys;
    if (value_size > 0) {
        values = yom_collection_align_up(after_keys,
                                         value_align == 0 ? 1 : value_align,
                                         line, column);
        if (cap > UINT64_MAX / value_size) {
            yom_trap(6, line, column);
        }
        uint64_t value_bytes = cap * value_size;
        if (values > UINT64_MAX - value_bytes) {
            yom_trap(6, line, column);
        }
        end = values + value_bytes;
    }
    if (key_offset != NULL) *key_offset = keys;
    if (value_offset != NULL) *value_offset = values;
    if (bytes != NULL) *bytes = end;
    if (storage_align != NULL) *storage_align = align;
}

static uint8_t *yom_table_key_slot(YomTable *table, uint64_t index,
                                   uint64_t key_size, uint64_t key_align,
                                   uint64_t value_size, uint64_t value_align,
                                   int64_t line, int64_t column) {
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, key_size, key_align, value_size,
                     value_align, line, column, &key_offset, &value_offset,
                     &bytes, &align);
    (void)value_offset;
    (void)bytes;
    (void)align;
    return table->storage + key_offset + index * key_size;
}

static uint8_t *yom_table_value_slot(YomTable *table, uint64_t index,
                                     uint64_t key_size, uint64_t key_align,
                                     uint64_t value_size, uint64_t value_align,
                                     int64_t line, int64_t column) {
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, key_size, key_align, value_size,
                     value_align, line, column, &key_offset, &value_offset,
                     &bytes, &align);
    (void)key_offset;
    (void)bytes;
    (void)align;
    return table->storage + value_offset + index * value_size;
}

static YomTable *yom_table_new(int64_t line, int64_t column) {
    YomTable *table =
        (YomTable *)yom_alloc(sizeof(YomTable), _Alignof(YomTable), line,
                              column);
    table->storage = NULL;
    table->cap = 0;
    table->len = 0;
    table->used = 0;
    return table;
}

static void yom_table_grow(YomTable *table, uint64_t new_cap,
                           uint64_t key_size, uint64_t key_align,
                           uint64_t value_size, uint64_t value_align,
                           YomHashCallback hash, int64_t line, int64_t column) {
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t storage_align = 1;
    yom_table_layout(new_cap, key_size, key_align, value_size, value_align,
                     line, column, &key_offset, &value_offset, &bytes,
                     &storage_align);
    uint8_t *storage =
        (uint8_t *)yom_alloc(bytes, storage_align, line, column);
    uint64_t old_cap = table->cap;
    uint8_t *old_storage = table->storage;
    uint64_t old_key_offset = 0;
    uint64_t old_value_offset = 0;
    if (old_cap > 0) {
        uint64_t old_bytes = 0;
        uint64_t old_align = 1;
        yom_table_layout(old_cap, key_size, key_align, value_size, value_align,
                         line, column, &old_key_offset, &old_value_offset,
                         &old_bytes, &old_align);
        (void)old_bytes;
        (void)old_align;
    }
    uint64_t index;
    for (index = 0; index < old_cap; index += 1) {
        if (old_storage[index] != 1) {
            continue;
        }
        uint8_t *old_key =
            old_storage + old_key_offset + index * key_size;
        int64_t hash_value = hash(old_key);
        uint64_t slot = ((uint64_t)hash_value) & (new_cap - 1);
        while (storage[slot] == 1) {
            slot = (slot + 1) & (new_cap - 1);
        }
        storage[slot] = 1;
        memcpy(storage + key_offset + slot * key_size, old_key,
               (size_t)key_size);
        if (value_size > 0) {
            memcpy(storage + value_offset + slot * value_size,
                   old_storage + old_value_offset + index * value_size,
                   (size_t)value_size);
        }
    }
    if (old_storage != NULL) {
        yom_free(old_storage);
    }
    table->storage = storage;
    table->cap = new_cap;
    table->used = table->len;
}

static void yom_table_ensure(YomTable *table, uint64_t key_size,
                             uint64_t key_align, uint64_t value_size,
                             uint64_t value_align, YomHashCallback hash,
                             int64_t line, int64_t column) {
    if (table->cap == 0) {
        yom_table_grow(table, 8, key_size, key_align, value_size, value_align,
                       hash, line, column);
        return;
    }
    if (table->used >= table->cap - table->cap / 4) {
        uint64_t next = table->cap;
        if (next > UINT64_MAX / 2) {
            yom_trap(6, line, column);
        }
        next *= 2;
        yom_table_grow(table, next, key_size, key_align, value_size,
                       value_align, hash, line, column);
    }
}

static int64_t yom_table_find(YomTable *table, const void *key,
                              uint64_t key_size, uint64_t key_align,
                              uint64_t value_size, uint64_t value_align,
                              YomHashCallback hash, YomEqualsCallback equals,
                              int64_t line, int64_t column,
                              uint64_t *found_slot, uint64_t *insert_slot) {
    if (table->cap == 0 || table->storage == NULL) {
        if (found_slot != NULL) *found_slot = UINT64_MAX;
        if (insert_slot != NULL) *insert_slot = UINT64_MAX;
        return 0;
    }
    int64_t hash_value = hash(key);
    uint64_t mask = table->cap - 1;
    uint64_t slot = ((uint64_t)hash_value) & mask;
    uint64_t first_deleted = UINT64_MAX;
    uint64_t probes = 0;
    while (probes < table->cap) {
        uint8_t state = table->storage[slot];
        if (state == 0) {
            if (found_slot != NULL) *found_slot = UINT64_MAX;
            if (insert_slot != NULL) {
                *insert_slot =
                    first_deleted != UINT64_MAX ? first_deleted : slot;
            }
            return 0;
        }
        if (state == 2) {
            if (first_deleted == UINT64_MAX) {
                first_deleted = slot;
            }
        } else if (state == 1) {
            uint8_t *stored = yom_table_key_slot(
                table, slot, key_size, key_align, value_size, value_align,
                line, column);
            if (equals(stored, key) != 0) {
                if (found_slot != NULL) *found_slot = slot;
                if (insert_slot != NULL) *insert_slot = slot;
                return 1;
            }
        }
        slot = (slot + 1) & mask;
        probes += 1;
    }
    if (found_slot != NULL) *found_slot = UINT64_MAX;
    if (insert_slot != NULL) *insert_slot = first_deleted;
    return 0;
}

YomTable *yom_map_new(int64_t line, int64_t column) {
    return yom_table_new(line, column);
}

int64_t yom_map_len(const YomTable *table) {
    return table == NULL ? 0 : (int64_t)table->len;
}

int64_t yom_map_insert(
    YomTable *table, const void *key, const void *value, uint64_t key_size,
    uint64_t key_align, uint64_t value_size, uint64_t value_align,
    int64_t copy_key, int64_t copy_value, const uint8_t *key_desc,
    uint32_t key_desc_len, const uint8_t *value_desc, uint32_t value_desc_len,
    YomHashCallback hash, YomEqualsCallback equals, void *out_old,
    int64_t line, int64_t column) {
    if (table == NULL || key == NULL || value == NULL || hash == NULL ||
        equals == NULL) {
        yom_trap(6, line, column);
    }
    yom_table_ensure(table, key_size, key_align, value_size, value_align,
                     hash, line, column);
    uint64_t found = UINT64_MAX;
    uint64_t insert = UINT64_MAX;
    int64_t exists = yom_table_find(table, key, key_size, key_align,
                                    value_size, value_align, hash, equals,
                                    line, column, &found, &insert);
    if (exists) {
        uint8_t *value_slot =
            yom_table_value_slot(table, found, key_size, key_align, value_size,
                                 value_align, line, column);
        if (out_old != NULL) {
            memcpy(out_old, value_slot, (size_t)value_size);
        } else if (value_desc != NULL && value_desc_len > 0) {
            yom_collection_slot_drop(value_slot, value_desc, value_desc_len);
        }
        memset(value_slot, 0, (size_t)value_size);
        if (copy_value && value_desc != NULL && value_desc_len > 0) {
            yom_collection_slot_clone((const uint8_t *)value, value_slot,
                                      value_desc, value_desc_len, line, column);
        } else {
            memcpy(value_slot, value, (size_t)value_size);
        }
        if (!copy_key && key_desc != NULL && key_desc_len > 0) {
            yom_collection_slot_drop((uint8_t *)key, key_desc, key_desc_len);
        }
        return 1;
    }
    uint64_t slot = insert;
    if (slot == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    if (table->storage[slot] == 0) {
        table->used += 1;
    }
    table->storage[slot] = 1;
    uint8_t *key_slot =
        yom_table_key_slot(table, slot, key_size, key_align, value_size,
                           value_align, line, column);
    memset(key_slot, 0, (size_t)key_size);
    if (copy_key && key_desc != NULL && key_desc_len > 0) {
        yom_collection_slot_clone((const uint8_t *)key, key_slot, key_desc,
                                  key_desc_len, line, column);
    } else {
        memcpy(key_slot, key, (size_t)key_size);
    }
    uint8_t *value_slot =
        yom_table_value_slot(table, slot, key_size, key_align, value_size,
                             value_align, line, column);
    memset(value_slot, 0, (size_t)value_size);
    if (copy_value && value_desc != NULL && value_desc_len > 0) {
        yom_collection_slot_clone((const uint8_t *)value, value_slot,
                                  value_desc, value_desc_len, line, column);
    } else {
        memcpy(value_slot, value, (size_t)value_size);
    }
    table->len += 1;
    return 0;
}

int64_t yom_map_remove(
    YomTable *table, const void *key, uint64_t key_size, uint64_t key_align,
    int64_t copy_key, const uint8_t *key_desc, uint32_t key_desc_len,
    uint64_t value_size, uint64_t value_align, const uint8_t *value_desc,
    uint32_t value_desc_len, YomHashCallback hash, YomEqualsCallback equals,
    void *out_value, int64_t line, int64_t column) {
    if (table == NULL || key == NULL || hash == NULL || equals == NULL) {
        yom_trap(6, line, column);
    }
    uint64_t found = UINT64_MAX;
    int64_t exists = 0;
    if (table->cap != 0) {
        exists = yom_table_find(table, key, key_size, key_align, value_size,
                                value_align, hash, equals, line, column,
                                &found, NULL);
    }
    if (!copy_key && key_desc != NULL && key_desc_len > 0) {
        yom_collection_slot_drop((uint8_t *)key, key_desc, key_desc_len);
    }
    if (!exists || found == UINT64_MAX) {
        return 0;
    }
    uint8_t *key_slot =
        yom_table_key_slot(table, found, key_size, key_align, value_size,
                           value_align, line, column);
    uint8_t *value_slot =
        yom_table_value_slot(table, found, key_size, key_align, value_size,
                             value_align, line, column);
    if (out_value != NULL && value_size > 0) {
        memcpy(out_value, value_slot, (size_t)value_size);
    } else if (value_desc != NULL && value_desc_len > 0) {
        yom_collection_slot_drop(value_slot, value_desc, value_desc_len);
    }
    if (key_desc != NULL && key_desc_len > 0) {
        yom_collection_slot_drop(key_slot, key_desc, key_desc_len);
    }
    table->storage[found] = 2;
    table->len -= 1;
    return 1;
}

int64_t yom_map_contains_key(YomTable *table, const void *key,
                             uint64_t key_size, uint64_t key_align,
                             YomHashCallback hash, YomEqualsCallback equals,
                             int64_t line, int64_t column) {
    if (table == NULL || key == NULL || hash == NULL || equals == NULL) {
        return 0;
    }
    if (table->cap == 0) {
        return 0;
    }
    return yom_table_find(table, key, key_size, key_align, 1, 1, hash, equals,
                          line, column, NULL, NULL);
}

int64_t yom_map_get_copy(YomTable *table, const void *key, uint64_t key_size,
                         uint64_t key_align, uint64_t value_size,
                         uint64_t value_align, const uint8_t *value_desc,
                         uint32_t value_desc_len, YomHashCallback hash,
                         YomEqualsCallback equals, void *out, int64_t line,
                         int64_t column) {
    if (table == NULL || key == NULL || hash == NULL || equals == NULL) {
        return 0;
    }
    if (table->cap == 0) {
        return 0;
    }
    uint64_t found = UINT64_MAX;
    if (!yom_table_find(table, key, key_size, key_align, value_size,
                        value_align, hash, equals, line, column, &found,
                        NULL)) {
        return 0;
    }
    uint8_t *value_slot =
        yom_table_value_slot(table, found, key_size, key_align, value_size,
                             value_align, line, column);
    if (value_desc != NULL && value_desc_len > 0) {
        memset(out, 0, (size_t)value_size);
        yom_collection_slot_clone(value_slot, (uint8_t *)out, value_desc,
                                  value_desc_len, line, column);
    } else {
        memcpy(out, value_slot, (size_t)value_size);
    }
    return 1;
}

void yom_map_clear(YomTable *table, uint64_t key_size, uint64_t key_align,
                   uint64_t value_size, uint64_t value_align,
                   const uint8_t *key_desc, uint32_t key_desc_len,
                   const uint8_t *value_desc, uint32_t value_desc_len) {
    if (table == NULL || table->storage == NULL) {
        return;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, key_size, key_align, value_size, value_align,
                     0, 0, &key_offset, &value_offset, &bytes, &align);
    uint64_t index;
    for (index = table->cap; index > 0; index -= 1) {
        uint64_t slot_index = index - 1;
        if (table->storage[slot_index] != 1) {
            continue;
        }
        if (value_desc != NULL && value_desc_len > 0) {
            yom_collection_slot_drop(table->storage + value_offset +
                                         slot_index * value_size,
                                     value_desc, value_desc_len);
        }
        if (key_desc != NULL && key_desc_len > 0) {
            yom_collection_slot_drop(table->storage + key_offset +
                                         slot_index * key_size,
                                     key_desc, key_desc_len);
        }
    }
    memset(table->storage, 0, (size_t)table->cap);
    table->len = 0;
    table->used = 0;
    (void)bytes;
    (void)align;
}

void yom_map_drop(YomTable *table, uint64_t key_size, uint64_t key_align,
                  const uint8_t *key_desc, uint32_t key_desc_len,
                  uint64_t value_size, uint64_t value_align,
                  const uint8_t *value_desc, uint32_t value_desc_len) {
    if (table == NULL) {
        return;
    }
    if (table->storage != NULL) {
        uint64_t key_offset = 0;
        uint64_t value_offset = 0;
        uint64_t bytes = 0;
        uint64_t align = 1;
        yom_table_layout(table->cap, key_size, key_align, value_size,
                         value_align, 0, 0, &key_offset, &value_offset, &bytes,
                         &align);
        uint64_t index;
        for (index = table->cap; index > 0; index -= 1) {
            uint64_t slot_index = index - 1;
            if (table->storage[slot_index] != 1) {
                continue;
            }
            if (value_desc != NULL && value_desc_len > 0) {
                yom_collection_slot_drop(table->storage + value_offset +
                                             slot_index * value_size,
                                         value_desc, value_desc_len);
            }
            if (key_desc != NULL && key_desc_len > 0) {
                yom_collection_slot_drop(table->storage + key_offset +
                                             slot_index * key_size,
                                         key_desc, key_desc_len);
            }
        }
        yom_free(table->storage);
    }
    yom_free(table);
}

YomTable *yom_map_clone(const YomTable *source, uint64_t key_size,
                        uint64_t key_align, const uint8_t *key_desc,
                        uint32_t key_desc_len, uint64_t value_size,
                        uint64_t value_align, const uint8_t *value_desc,
                        uint32_t value_desc_len, int64_t line,
                        int64_t column) {
    YomTable *copy = yom_table_new(line, column);
    if (source == NULL) {
        return copy;
    }
    copy->cap = source->cap;
    copy->len = source->len;
    copy->used = source->used;
    if (source->cap == 0 || source->storage == NULL) {
        return copy;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(source->cap, key_size, key_align, value_size,
                     value_align, line, column, &key_offset, &value_offset,
                     &bytes, &align);
    copy->storage = (uint8_t *)yom_alloc(bytes, align, line, column);
    memcpy(copy->storage, source->storage, (size_t)bytes);
    uint64_t index;
    for (index = 0; index < source->cap; index += 1) {
        if (source->storage[index] != 1) {
            continue;
        }
        if (key_desc != NULL && key_desc_len > 0) {
            yom_collection_slot_clone(
                source->storage + key_offset + index * key_size,
                copy->storage + key_offset + index * key_size, key_desc,
                key_desc_len, line, column);
        }
        if (value_size > 0 && value_desc != NULL && value_desc_len > 0) {
            yom_collection_slot_clone(
                source->storage + value_offset + index * value_size,
                copy->storage + value_offset + index * value_size, value_desc,
                value_desc_len, line, column);
        }
    }
    return copy;
}

YomTable *yom_set_new(int64_t line, int64_t column) {
    return yom_table_new(line, column);
}

int64_t yom_set_len(const YomTable *table) {
    return table == NULL ? 0 : (int64_t)table->len;
}

int64_t yom_set_insert(YomTable *table, const void *value,
                       uint64_t elem_size, uint64_t elem_align, int64_t copy,
                       const uint8_t *elem_desc, uint32_t elem_desc_len,
                       YomHashCallback hash, YomEqualsCallback equals,
                       int64_t line, int64_t column) {
    if (table == NULL || value == NULL || hash == NULL || equals == NULL) {
        yom_trap(6, line, column);
    }
    yom_table_ensure(table, elem_size, elem_align, 0, 1, hash, line, column);
    uint64_t found = UINT64_MAX;
    uint64_t insert = UINT64_MAX;
    if (yom_table_find(table, value, elem_size, elem_align, 0, 1, hash,
                       equals, line, column, &found, &insert)) {
        if (!copy && elem_desc != NULL && elem_desc_len > 0) {
            yom_collection_slot_drop((uint8_t *)value, elem_desc,
                                     elem_desc_len);
        }
        return 0;
    }
    uint64_t slot = insert;
    if (slot == UINT64_MAX) {
        yom_trap(6, line, column);
    }
    if (table->storage[slot] == 0) {
        table->used += 1;
    }
    table->storage[slot] = 1;
    uint8_t *key_slot = yom_table_key_slot(table, slot, elem_size, elem_align,
                                           0, 1, line, column);
    memset(key_slot, 0, (size_t)elem_size);
    if (copy && elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_clone((const uint8_t *)value, key_slot, elem_desc,
                                  elem_desc_len, line, column);
    } else {
        memcpy(key_slot, value, (size_t)elem_size);
    }
    table->len += 1;
    return 1;
}

int64_t yom_set_remove(YomTable *table, const void *value,
                       uint64_t elem_size, uint64_t elem_align, int64_t copy,
                       const uint8_t *elem_desc, uint32_t elem_desc_len,
                       YomHashCallback hash, YomEqualsCallback equals,
                       void *out_removed, int64_t line, int64_t column) {
    if (table == NULL || value == NULL || hash == NULL || equals == NULL) {
        yom_trap(6, line, column);
    }
    uint64_t found = UINT64_MAX;
    int64_t exists = 0;
    if (table->cap != 0) {
        exists = yom_table_find(table, value, elem_size, elem_align, 0, 1,
                                hash, equals, line, column, &found, NULL);
    }
    if (!copy && elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_drop((uint8_t *)value, elem_desc, elem_desc_len);
    }
    if (!exists || found == UINT64_MAX) {
        return 0;
    }
    uint8_t *key_slot = yom_table_key_slot(table, found, elem_size, elem_align,
                                           0, 1, line, column);
    if (out_removed != NULL) {
        memcpy(out_removed, key_slot, (size_t)elem_size);
    } else if (elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_drop(key_slot, elem_desc, elem_desc_len);
    }
    table->storage[found] = 2;
    table->len -= 1;
    return 1;
}

int64_t yom_set_contains(YomTable *table, const void *value,
                         uint64_t elem_size, uint64_t elem_align,
                         YomHashCallback hash, YomEqualsCallback equals,
                         int64_t line, int64_t column) {
    if (table == NULL || value == NULL || hash == NULL || equals == NULL) {
        return 0;
    }
    if (table->cap == 0) {
        return 0;
    }
    return yom_table_find(table, value, elem_size, elem_align, 0, 1, hash,
                          equals, line, column, NULL, NULL);
}

void yom_set_clear(YomTable *table, uint64_t elem_size, uint64_t elem_align,
                   const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (table == NULL || table->storage == NULL) {
        return;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, elem_size, elem_align, 0, 1, 0, 0,
                     &key_offset, &value_offset, &bytes, &align);
    uint64_t index;
    for (index = table->cap; index > 0; index -= 1) {
        uint64_t slot_index = index - 1;
        if (table->storage[slot_index] != 1) {
            continue;
        }
        if (elem_desc != NULL && elem_desc_len > 0) {
            yom_collection_slot_drop(table->storage + key_offset +
                                         slot_index * elem_size,
                                     elem_desc, elem_desc_len);
        }
    }
    memset(table->storage, 0, (size_t)table->cap);
    table->len = 0;
    table->used = 0;
    (void)value_offset;
    (void)bytes;
    (void)align;
}

void yom_set_drop(YomTable *table, uint64_t elem_size, uint64_t elem_align,
                  const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (table == NULL) {
        return;
    }
    if (table->storage != NULL) {
        uint64_t key_offset = 0;
        uint64_t value_offset = 0;
        uint64_t bytes = 0;
        uint64_t align = 1;
        yom_table_layout(table->cap, elem_size, elem_align, 0, 1, 0, 0,
                         &key_offset, &value_offset, &bytes, &align);
        uint64_t index;
        for (index = table->cap; index > 0; index -= 1) {
            uint64_t slot_index = index - 1;
            if (table->storage[slot_index] != 1) {
                continue;
            }
            if (elem_desc != NULL && elem_desc_len > 0) {
                yom_collection_slot_drop(table->storage + key_offset +
                                             slot_index * elem_size,
                                         elem_desc, elem_desc_len);
            }
        }
        yom_free(table->storage);
    }
    yom_free(table);
}

YomTable *yom_set_clone(const YomTable *source, uint64_t elem_size,
                        uint64_t elem_align, const uint8_t *elem_desc,
                        uint32_t elem_desc_len, int64_t line, int64_t column) {
    YomTable *copy = yom_table_new(line, column);
    if (source == NULL) {
        return copy;
    }
    copy->cap = source->cap;
    copy->len = source->len;
    copy->used = source->used;
    if (source->cap == 0 || source->storage == NULL) {
        return copy;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(source->cap, elem_size, elem_align, 0, 1, line, column,
                     &key_offset, &value_offset, &bytes, &align);
    copy->storage = (uint8_t *)yom_alloc(bytes, align, line, column);
    memcpy(copy->storage, source->storage, (size_t)bytes);
    uint64_t index;
    for (index = 0; index < source->cap; index += 1) {
        if (source->storage[index] != 1) {
            continue;
        }
        if (elem_desc != NULL && elem_desc_len > 0) {
            yom_collection_slot_clone(
                source->storage + key_offset + index * elem_size,
                copy->storage + key_offset + index * elem_size, elem_desc,
                elem_desc_len, line, column);
        }
    }
    return copy;
}

/* ADR-041 iteration helpers: mode 0 = Read, 1 = Mut, 2 = Take. */
int64_t yom_array_iter_next(void *array, int64_t length, int64_t *cursor,
                            int64_t mode, void *out, int64_t *slot_out,
                            uint64_t elem_size, const uint8_t *elem_desc,
                            uint32_t elem_desc_len) {
    (void)elem_desc;
    (void)elem_desc_len;
    if (cursor == NULL || *cursor < 0 || length < 0) {
        return 0;
    }
    uint64_t index = (uint64_t)*cursor;
    if (index >= (uint64_t)length || array == NULL) {
        *cursor = length;
        return 0;
    }
    uint8_t *slot = (uint8_t *)array + index * elem_size;
    if (out != NULL) {
        memcpy(out, slot, (size_t)elem_size);
    }
    if (mode == 2) {
        memset(slot, 0, (size_t)elem_size);
    }
    if (slot_out != NULL) {
        *slot_out = (int64_t)index;
    }
    *cursor = (int64_t)(index + 1);
    return 1;
}

int64_t yom_list_iter_next(YomList *list, int64_t *cursor, int64_t mode,
                           void *out, int64_t *slot_out, uint64_t elem_size,
                           const uint8_t *elem_desc, uint32_t elem_desc_len) {
    (void)elem_desc;
    (void)elem_desc_len;
    if (list == NULL || cursor == NULL || *cursor < 0) {
        return 0;
    }
    uint64_t index = (uint64_t)*cursor;
    if (index >= list->len || list->data == NULL) {
        *cursor = (int64_t)list->len;
        return 0;
    }
    uint8_t *slot = list->data + index * elem_size;
    if (out != NULL) {
        memcpy(out, slot, (size_t)elem_size);
    }
    if (mode == 2) {
        memset(slot, 0, (size_t)elem_size);
    }
    if (slot_out != NULL) {
        *slot_out = (int64_t)index;
    }
    *cursor = (int64_t)(index + 1);
    return 1;
}

int64_t yom_map_iter_next(YomTable *table, int64_t *cursor, int64_t mode,
                          void *out_key, int64_t *slot_out, uint64_t key_size,
                          uint64_t key_align, uint64_t value_size,
                          uint64_t value_align, const uint8_t *key_desc,
                          uint32_t key_desc_len, const uint8_t *value_desc,
                          uint32_t value_desc_len) {
    if (table == NULL || cursor == NULL || *cursor < 0) {
        return 0;
    }
    if (table->cap == 0 || table->storage == NULL) {
        *cursor = 0;
        return 0;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, key_size, key_align, value_size, value_align,
                     0, 0, &key_offset, &value_offset, &bytes, &align);
    uint64_t index = (uint64_t)*cursor;
    while (index < table->cap) {
        if (table->storage[index] != 1) {
            index += 1;
            continue;
        }
        uint8_t *key_slot = table->storage + key_offset + index * key_size;
        if (out_key != NULL) {
            memcpy(out_key, key_slot, (size_t)key_size);
        }
        if (mode == 2) {
            uint8_t *value_slot = table->storage + value_offset +
                                  index * value_size;
            if (value_desc != NULL && value_desc_len > 0) {
                yom_collection_slot_drop(value_slot, value_desc,
                                         value_desc_len);
            }
            memset(key_slot, 0, (size_t)key_size);
            memset(value_slot, 0, (size_t)value_size);
            table->storage[index] = 0;
            if (table->len > 0) {
                table->len -= 1;
            }
        }
        if (slot_out != NULL) {
            *slot_out = (int64_t)index;
        }
        *cursor = (int64_t)(index + 1);
        (void)bytes;
        (void)align;
        (void)key_desc;
        (void)key_desc_len;
        return 1;
    }
    *cursor = (int64_t)table->cap;
    (void)bytes;
    (void)align;
    (void)key_desc;
    (void)key_desc_len;
    return 0;
}

int64_t yom_set_iter_next(YomTable *table, int64_t *cursor, int64_t mode,
                          void *out_elem, int64_t *slot_out,
                          uint64_t elem_size, uint64_t elem_align,
                          const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (table == NULL || cursor == NULL || *cursor < 0) {
        return 0;
    }
    if (table->cap == 0 || table->storage == NULL) {
        *cursor = 0;
        return 0;
    }
    uint64_t key_offset = 0;
    uint64_t value_offset = 0;
    uint64_t bytes = 0;
    uint64_t align = 1;
    yom_table_layout(table->cap, elem_size, elem_align, 0, 1, 0, 0,
                     &key_offset, &value_offset, &bytes, &align);
    uint64_t index = (uint64_t)*cursor;
    while (index < table->cap) {
        if (table->storage[index] != 1) {
            index += 1;
            continue;
        }
        uint8_t *slot = table->storage + key_offset + index * elem_size;
        if (out_elem != NULL) {
            memcpy(out_elem, slot, (size_t)elem_size);
        }
        if (mode == 2) {
            memset(slot, 0, (size_t)elem_size);
            table->storage[index] = 0;
            if (table->len > 0) {
                table->len -= 1;
            }
        }
        if (slot_out != NULL) {
            *slot_out = (int64_t)index;
        }
        *cursor = (int64_t)(index + 1);
        (void)bytes;
        (void)align;
        (void)elem_desc;
        (void)elem_desc_len;
        return 1;
    }
    *cursor = (int64_t)table->cap;
    (void)bytes;
    (void)align;
    (void)elem_desc;
    (void)elem_desc_len;
    (void)value_offset;
    return 0;
}

static void yom_iter_write_back_bytes(uint8_t *slot, const void *value,
                                      uint64_t elem_size,
                                      const uint8_t *elem_desc,
                                      uint32_t elem_desc_len) {
    if (slot == NULL || value == NULL) {
        return;
    }
    if (memcmp(slot, value, (size_t)elem_size) == 0) {
        return;
    }
    if (elem_desc != NULL && elem_desc_len > 0) {
        yom_collection_slot_drop(slot, elem_desc, elem_desc_len);
    }
    memcpy(slot, value, (size_t)elem_size);
}

void yom_array_write_back(void *array, int64_t length, int64_t slot_index,
                          const void *value, uint64_t elem_size,
                          const uint8_t *elem_desc,
                          uint32_t elem_desc_len) {
    if (array == NULL || length < 0 || slot_index < 0 ||
        (uint64_t)slot_index >= (uint64_t)length) {
        return;
    }
    uint8_t *slot = (uint8_t *)array + (uint64_t)slot_index * elem_size;
    yom_iter_write_back_bytes(slot, value, elem_size, elem_desc,
                              elem_desc_len);
}

void yom_list_write_back(YomList *list, int64_t slot_index,
                         const void *value, uint64_t elem_size,
                         const uint8_t *elem_desc, uint32_t elem_desc_len) {
    if (list == NULL || list->data == NULL || slot_index < 0 ||
        (uint64_t)slot_index >= list->len) {
        return;
    }
    uint8_t *slot = list->data + (uint64_t)slot_index * elem_size;
    yom_iter_write_back_bytes(slot, value, elem_size, elem_desc,
                              elem_desc_len);
}

/*
 * Phase 2 self-contained type descriptors for recursive drop/clone.
 *
 * Descriptor header (16 bytes):
 *   u32 size, u16 align, u8 kind, u8 reserved, u32 a, u32 b
 * kind 1 = string, kind 2 = buffer, kind 3 = struct (a=child_count;
 * each child record is u32 offset, u32 desc_len, then desc bytes),
 * kind 4 = array (a=element_size, b=length; at offset 16 is a single child
 * record u32 desc_len + desc bytes; desc_len 0 means scalar elements),
 * kind 5 = enum (a=variant_count, b=0; payload begins with a u32
 * discriminant tag at offset 0, followed by u32 discriminant, u32
 * child_count and reverse-order child records per variant in declaration
 * order; only the active variant's children are dropped/cloned),
 * kind 6 = Arguments leaf, kind 7 = ProcessOutput leaf (ADR-029)
 * and kind 8 = JsonValue leaf (P5.15, ADR-030; 16-byte header only,
 * a=b=0, size/align unused: the payload is one opaque handle and
 * the runtime-private layout above owns the children, so leaves
 * carry no child records even inside a kind-5 active Result/enum
 * payload). Kind 9 is the drop-only Child leaf (ADR-031).
 */
static uint32_t read_u32(const uint8_t *data) {
    uint32_t value = 0;
    memcpy(&value, data, sizeof(value));
    return value;
}

static uint16_t read_u16(const uint8_t *data) {
    uint16_t value = 0;
    memcpy(&value, data, sizeof(value));
    return value;
}

void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);

typedef struct YomChild YomChild;
void yom_child_drop(YomChild *child);

void yom_drop_value(void *payload, const uint8_t *descriptor) {
    if (payload == NULL || descriptor == NULL) {
        return;
    }
    uint8_t kind = descriptor[6];
    if (kind == 1) {
        yom_string_drop((char *)payload);
        return;
    }
    if (kind == 2) {
        yom_buffer_drop((YomBuffer *)payload);
        return;
    }
    if (kind == 6) {
        yom_arguments_drop((YomArguments *)payload);
        return;
    }
    if (kind == 7) {
        yom_process_output_drop((YomProcessOutput *)payload);
        return;
    }
    if (kind == 8) {
        yom_json_drop((YomJsonValue *)payload);
        return;
    }
    if (kind == 9) {
        yom_child_drop((YomChild *)payload);
        return;
    }
    if (kind == 10) {
        uint64_t elem_size = 0;
        const uint8_t *child = NULL;
        uint32_t child_len = 0;
        yom_collection_slot_info(descriptor, 0, &elem_size, NULL, &child,
                                 &child_len);
        yom_list_drop((YomList *)payload, elem_size, child, child_len);
        return;
    }
    if (kind == 11) {
        uint64_t key_size = 0, key_align = 0, value_size = 0, value_align = 0;
        const uint8_t *key_child = NULL, *value_child = NULL;
        uint32_t key_len = 0, value_len = 0;
        yom_collection_slot_info(descriptor, 0, &key_size, &key_align,
                                 &key_child, &key_len);
        yom_collection_slot_info(descriptor, 1, &value_size, &value_align,
                                 &value_child, &value_len);
        yom_map_drop((YomTable *)payload, key_size, key_align, key_child,
                     key_len, value_size, value_align, value_child, value_len);
        return;
    }
    if (kind == 12) {
        uint64_t elem_size = 0, elem_align = 0;
        const uint8_t *child = NULL;
        uint32_t child_len = 0;
        yom_collection_slot_info(descriptor, 0, &elem_size, &elem_align, &child,
                                 &child_len);
        yom_set_drop((YomTable *)payload, elem_size, elem_align, child,
                     child_len);
        return;
    }
    if (kind == 3) {
        uint32_t count = read_u32(descriptor + 8);
        const uint8_t *cursor = descriptor + 16;
        for (uint32_t index = 0; index < count; index += 1) {
            uint32_t offset = read_u32(cursor);
            uint32_t length = read_u32(cursor + 4);
            const uint8_t *child = cursor + 8;
            void *field = NULL;
            memcpy(&field, (const uint8_t *)payload + offset, sizeof(field));
            if (field != NULL) {
                yom_drop_value(field, child);
            }
            cursor = child + length;
        }
        yom_free(payload);
        return;
    }
    if (kind == 5) {
        uint32_t tag = read_u32((const uint8_t *)payload);
        uint32_t variant_count = read_u32(descriptor + 8);
        const uint8_t *cursor = descriptor + 16;
        for (uint32_t variant = 0; variant < variant_count; variant += 1) {
            uint32_t discriminant = read_u32(cursor);
            uint32_t child_count = read_u32(cursor + 4);
            const uint8_t *records = cursor + 8;
            if (discriminant == tag) {
                const uint8_t *record = records;
                for (uint32_t index = 0; index < child_count; index += 1) {
                    uint32_t offset = read_u32(record);
                    uint32_t length = read_u32(record + 4);
                    const uint8_t *child = record + 8;
                    void *field = NULL;
                    memcpy(&field, (const uint8_t *)payload + offset, sizeof(field));
                    if (field != NULL) {
                        yom_drop_value(field, child);
                    }
                    record = child + length;
                }
                break;
            }
            cursor = records;
            for (uint32_t index = 0; index < child_count; index += 1) {
                uint32_t length = read_u32(cursor + 4);
                cursor += 8 + length;
            }
        }
        yom_free(payload);
        return;
    }
    if (kind == 4) {
        uint32_t element_size = read_u32(descriptor + 8);
        uint32_t length = read_u32(descriptor + 12);
        uint32_t child_len = read_u32(descriptor + 16);
        const uint8_t *child = descriptor + 20;
        if (child_len > 0) {
            for (uint32_t index = length; index > 0; index -= 1) {
                uint8_t *element =
                    (uint8_t *)payload + (uint64_t)(index - 1) * element_size;
                void *handle = NULL;
                memcpy(&handle, element, sizeof(handle));
                if (handle != NULL) {
                    yom_drop_value(handle, child);
                }
            }
        }
        yom_free(payload);
    }
}

void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column) {
    if (payload == NULL || descriptor == NULL) {
        return NULL;
    }
    uint32_t size = read_u32(descriptor);
    uint16_t align = read_u16(descriptor + 4);
    uint8_t kind = descriptor[6];
    if (kind == 1) {
        return yom_string_clone((const char *)payload, line, column);
    }
    if (kind == 2) {
        return yom_buffer_clone((const YomBuffer *)payload, line, column);
    }
    if (kind == 6) {
        return yom_arguments_clone((const YomArguments *)payload, line,
                                   column);
    }
    if (kind == 7) {
        return yom_process_output_clone((const YomProcessOutput *)payload,
                                        line, column);
    }
    if (kind == 8) {
        return yom_json_clone((const YomJsonValue *)payload, line, column);
    }
    if (kind == 9) {
        /* Unreachable in verified programs: ownership cannot be duplicated. */
        abort();
    }
    if (kind == 10) {
        uint64_t elem_size = 0;
        uint64_t elem_align = 0;
        const uint8_t *child = NULL;
        uint32_t child_len = 0;
        yom_collection_slot_info(descriptor, 0, &elem_size, &elem_align, &child,
                                 &child_len);
        return yom_list_clone((const YomList *)payload, elem_size, elem_align,
                              child, child_len, line, column);
    }
    if (kind == 11) {
        uint64_t key_size = 0, key_align = 0, value_size = 0, value_align = 0;
        const uint8_t *key_child = NULL, *value_child = NULL;
        uint32_t key_len = 0, value_len = 0;
        yom_collection_slot_info(descriptor, 0, &key_size, &key_align,
                                 &key_child, &key_len);
        yom_collection_slot_info(descriptor, 1, &value_size, &value_align,
                                 &value_child, &value_len);
        return yom_map_clone((const YomTable *)payload, key_size, key_align,
                             key_child, key_len, value_size, value_align,
                             value_child, value_len, line, column);
    }
    if (kind == 12) {
        uint64_t elem_size = 0, elem_align = 0;
        const uint8_t *child = NULL;
        uint32_t child_len = 0;
        yom_collection_slot_info(descriptor, 0, &elem_size, &elem_align, &child,
                                 &child_len);
        return yom_set_clone((const YomTable *)payload, elem_size, elem_align,
                             child, child_len, line, column);
    }
    if (kind == 3 || kind == 4 || kind == 5) {
        uint8_t *copy = (uint8_t *)yom_alloc(size, align, line, column);
        if (size > 0) {
            memcpy(copy, payload, size);
        }
        if (kind == 3) {
            uint32_t count = read_u32(descriptor + 8);
            const uint8_t *cursor = descriptor + 16;
            for (uint32_t index = 0; index < count; index += 1) {
                uint32_t offset = read_u32(cursor);
                uint32_t length = read_u32(cursor + 4);
                const uint8_t *child = cursor + 8;
                void *field = NULL;
                memcpy(&field, (const uint8_t *)payload + offset, sizeof(field));
                if (field != NULL) {
                    void *cloned = yom_clone_value(field, child, line, column);
                    memcpy(copy + offset, &cloned, sizeof(cloned));
                }
                cursor = child + length;
            }
        } else if (kind == 4) {
            uint32_t element_size = read_u32(descriptor + 8);
            uint32_t length = read_u32(descriptor + 12);
            uint32_t child_len = read_u32(descriptor + 16);
            const uint8_t *child = descriptor + 20;
            if (child_len > 0) {
                for (uint32_t index = 0; index < length; index += 1) {
                    uint8_t *offset_ptr =
                        copy + (uint64_t)index * element_size;
                    void *handle = NULL;
                    memcpy(&handle,
                           (const uint8_t *)payload +
                               (uint64_t)index * element_size,
                           sizeof(handle));
                    if (handle != NULL) {
                        void *cloned =
                            yom_clone_value(handle, child, line, column);
                        memcpy(offset_ptr, &cloned, sizeof(cloned));
                    }
                }
            }
        } else {
            /* kind 5: the byte copy above already carried the tag and the
             * scalar payload; deep-clone only the active variant's heap
             * children into the copy. */
            uint32_t tag = read_u32((const uint8_t *)payload);
            uint32_t variant_count = read_u32(descriptor + 8);
            const uint8_t *cursor = descriptor + 16;
            for (uint32_t variant = 0; variant < variant_count; variant += 1) {
                uint32_t discriminant = read_u32(cursor);
                uint32_t child_count = read_u32(cursor + 4);
                const uint8_t *records = cursor + 8;
                if (discriminant == tag) {
                    const uint8_t *record = records;
                    for (uint32_t index = 0; index < child_count; index += 1) {
                        uint32_t offset = read_u32(record);
                        uint32_t length = read_u32(record + 4);
                        const uint8_t *child = record + 8;
                        void *field = NULL;
                        memcpy(&field,
                               (const uint8_t *)payload + offset, sizeof(field));
                        if (field != NULL) {
                            void *cloned =
                                yom_clone_value(field, child, line, column);
                            memcpy(copy + offset, &cloned, sizeof(cloned));
                        }
                        record = child + length;
                    }
                    break;
                }
                cursor = records;
                for (uint32_t index = 0; index < child_count; index += 1) {
                    uint32_t length = read_u32(cursor + 4);
                    cursor += 8 + length;
                }
            }
        }
        return copy;
    }
    return NULL;
}

/*
 * Trusted clock reads for `std.time` (P3.40). These are the only
 * native clock operations: `yom_monotonic_ns` returns nanoseconds
 * from a portable monotonic origin (never decreasing within a
 * process, unaffected by wall-clock adjustments) and `yom_unix_ns`
 * returns nanoseconds since the Unix epoch from the wall clock
 * (negative before it). The origins are unrelated, so instants
 * from the two clocks must never be subtracted from each other.
 * A reading outside the signed 64-bit nanosecond range traps as
 * integer overflow (kind 1) rather than wrapping; an operating
 * system clock failure traps as clock unavailable (kind 8) rather than
 * fabricating a reading such as 0. On Linux both use
 * `clock_gettime`; on MSVC the monotonic read uses
 * `GetTickCount64` (milliseconds since boot, scaled by 10^6 with
 * the range check above) and the wall read uses
 * `GetSystemTimeAsFileTime` (100-nanosecond intervals since 1601,
 * rebased to 1970 and scaled by 100 with the same checks).
 */
#include <time.h>
#if defined(_MSC_VER)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0600
#endif
#include <windows.h>
#endif

int64_t yom_monotonic_ns(int64_t line, int64_t column) {
#if defined(_MSC_VER)
    uint64_t milliseconds = (uint64_t)GetTickCount64();
    if (milliseconds > (uint64_t)INT64_MAX / 1000000ULL) {
        yom_trap(1, line, column);
    }
    return (int64_t)(milliseconds * 1000000ULL);
#else
    struct timespec ts;
    ts.tv_sec = 0;
    ts.tv_nsec = 0;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        yom_trap(8, line, column);
    }
    {
        uint64_t seconds = (uint64_t)ts.tv_sec;
        uint64_t nsec = (uint64_t)ts.tv_nsec;
        if (ts.tv_sec < 0 ||
            seconds > ((uint64_t)INT64_MAX - nsec) / 1000000000ULL) {
            yom_trap(1, line, column);
        }
        return (int64_t)(seconds * 1000000000ULL + nsec);
    }
#endif
}

#if !defined(_MSC_VER)
static int64_t yom_unix_timespec_ns(struct timespec ts, int64_t line,
                                    int64_t column) {
    uint64_t nsec = (uint64_t)ts.tv_nsec;
    if (ts.tv_sec >= 0) {
        uint64_t seconds = (uint64_t)ts.tv_sec;
        if (seconds > ((uint64_t)INT64_MAX - nsec) / 1000000000ULL) {
            yom_trap(1, line, column);
        }
        return (int64_t)(seconds * 1000000000ULL + nsec);
    }
    {
        /* `ts` is before the epoch: magnitude is
         * (whole seconds) * 10^9 + frac, where a nonzero `tv_nsec`
         * part belongs to the second after `tv_sec`. */
        uint64_t magnitude_seconds = (uint64_t)(-(ts.tv_sec + 1)) + 1ULL;
        uint64_t whole_seconds =
            ts.tv_nsec == 0 ? magnitude_seconds : magnitude_seconds - 1ULL;
        uint64_t frac = ts.tv_nsec == 0 ? 0ULL : 1000000000ULL - nsec;
        uint64_t limit = (uint64_t)INT64_MAX + 1ULL;
        if (whole_seconds > limit / 1000000000ULL ||
            (whole_seconds == limit / 1000000000ULL &&
             frac > limit % 1000000000ULL)) {
            yom_trap(1, line, column);
        }
        uint64_t magnitude = whole_seconds * 1000000000ULL + frac;
        if (magnitude == limit) {
            return INT64_MIN;
        }
        return -(int64_t)magnitude;
    }
}
#endif

int64_t yom_unix_ns(int64_t line, int64_t column) {
#if defined(_MSC_VER)
    FILETIME ft;
    uint64_t ticks;
    uint64_t epoch_ticks = 116444736000000000ULL;
    GetSystemTimeAsFileTime(&ft);
    ticks = ((uint64_t)ft.dwHighDateTime << 32) | (uint64_t)ft.dwLowDateTime;
    if (ticks >= epoch_ticks) {
        uint64_t unix_ticks = ticks - epoch_ticks;
        if (unix_ticks > (uint64_t)INT64_MAX / 100ULL) {
            yom_trap(1, line, column);
        }
        return (int64_t)(unix_ticks * 100ULL);
    }
    {
        uint64_t magnitude_ticks = epoch_ticks - ticks;
        uint64_t limit = (uint64_t)INT64_MAX + 1ULL;
        if (magnitude_ticks > limit / 100ULL) {
            yom_trap(1, line, column);
        }
        uint64_t magnitude = magnitude_ticks * 100ULL;
        if (magnitude == limit) {
            return INT64_MIN;
        }
        return -(int64_t)magnitude;
    }
#else
    struct timespec ts;
    ts.tv_sec = 0;
    ts.tv_nsec = 0;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        yom_trap(8, line, column);
    }
    return yom_unix_timespec_ns(ts, line, column);
#endif
}

/*
 * Production OS adapters (P5.11/P5.13; alpha4-interfaces F-A4-OS).
 * The three public functions below are the internal C ABI named in
 * the production-integration section: borrowed UTF-8 `name`/`path`/
 * `text` arguments, `char **out` receiving one newly tracked owned
 * string on a successful lookup/read, and int64 caller coordinates
 * for the allocation traps `yom_string_new` can raise. Status is
 * -1 for success, -2 only when `yom_env_get` finds its name absent,
 * and otherwise the exact nonnegative canonical tag (EnvError:
 * InvalidName 0, InvalidText 1, Io 2; FileError: InvalidPath 0,
 * NotFound 1, PermissionDenied 2, InvalidText 3, TooLarge 4,
 * Io 5). `yom_env_get` and `yom_fs_read_text` clear `*out` before
 * doing any other work whenever `out` itself is non-NULL, so no
 * caller-supplied pointer survives an absence or an error; a NULL
 * `out` cannot be cleared and reports the operation's Io tag.
 *
 * Managed wrappers reject embedded NUL in names before passing them
 * to the raw C interface. File contents are counted. NULL, empty and
 * malformed UTF-8 names/paths are InvalidName/InvalidPath, and
 * malformed write text is InvalidText; all three are decided
 * before any host lookup or file creation, so a rejected write
 * never truncates its target. Windows converts names and paths
 * from UTF-8 to UTF-16 once, strictly and without a lossy fallback,
 * and decodes environment values with the same strict UTF-16 walk
 * as the startup snapshot; Linux hands the UTF-8 bytes themselves
 * to the host. Relative paths resolve against the working
 * directory through ordinary host opening.
 *
 * Error mapping mirrors the accepted interpreter adapters: a
 * missing file or parent (including a non-directory parent
 * component) is NotFound, a directory or invalid path syntax
 * (including an over-long component) is InvalidPath, access
 * denial is PermissionDenied, and everything else is Io. Reads are
 * served by the private bounded binary engine below with the 8 MiB
 * default limit (8388608 bytes) plus its one probe byte; the TooLarge
 * verdict is reached before any decoding, and only an in-limit
 * payload is strict-UTF-8 validated and copied into the tracked
 * result. Writes create/truncate, loop over partial writes in at most
 * 65536-byte host transfers, retry EINTR, and flush (FlushFileBuffers
 * on Windows; the write syscall itself hands bytes to the OS on
 * Linux) with no atomicity or durability promise: a failed write
 * leaves its prefix behind. Every acquired handle is scoped to its
 * call and closed exactly once on success and recoverable failure
 * alike; close errors follow the existing drop policy and are not
 * reported, and an open failure closes nothing. The binary engine's
 * successful reads transfer one tracked `yom_alloc` block (even when
 * empty) that the caller releases once with `yom_free`; all failures
 * clear the outputs to NULL/0 and free their scratch. Scratch and
 * result storage all go through `yom_alloc`/`yom_free`, so public text
 * results account for one live string until dropped and rejected calls
 * leave the live count unchanged.
 */
#if !defined(_MSC_VER)
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#endif

#define YOM_OS_MAX_READ_BYTES 8388608ULL
#define YOM_OS_BINARY_CHUNK_BYTES 65536ULL

/*
 * Private bounded binary transfer engine (F06-03A). These callbacks and
 * the two loops below are private to runtime.c and the same-translation-
 * unit probe: no global mutable hooks, no symbol replacement and no
 * bypassed production loop. Callbacks are supplied per operation by the
 * caller's context (real OS handle or a scripted probe) and return:
 *   YOM_OS_IO_OK (-1) on success with `*out_count` bytes transferred
 *     (0 from a read callback means EOF; 0 from a write callback means
 *     zero progress),
 *   YOM_OS_IO_RETRY (-2) for an interrupted call to retry unchanged,
 *   or the nonnegative mapped OS error tag on failure.
 * The flush callback returns YOM_OS_IO_OK or a nonnegative tag and is
 * optional (NULL when the host needs no flush, as on Linux). The close
 * callback is invoked exactly once by each loop after the handle was
 * acquired, on success and every recoverable failure alike; callers
 * return open errors before entering a loop and close nothing there.
 */
typedef int64_t (*YomOsReadFn)(void *context, unsigned char *data,
                               uint64_t capacity, uint64_t *out_count);
typedef int64_t (*YomOsWriteFn)(void *context, const unsigned char *data,
                                uint64_t capacity, uint64_t *out_count);
typedef int64_t (*YomOsFlushFn)(void *context);
typedef void (*YomOsCloseFn)(void *context);

#define YOM_OS_IO_OK ((int64_t)-1)
#define YOM_OS_IO_RETRY ((int64_t)-2)

typedef struct {
    void *context;
    YomOsReadFn read;
    YomOsCloseFn close;
} YomOsReadCallbacks;

typedef struct {
    void *context;
    YomOsWriteFn write;
    YomOsFlushFn flush;
    YomOsCloseFn close;
} YomOsWriteCallbacks;

/*
 * Shared bounded read loop. The caller has already acquired the handle
 * and passes it through `callbacks->context`; a negative limit is
 * defended here too (clear outputs, close once, return 4), though
 * yom_os_read_bytes rejects that limit before any path work or open.
 * On success the final block is transferred in *out_data with
 * *out_length bytes, including an empty result (initial capacity is
 * always at least one byte), and the caller frees it once with
 * yom_free. Every failure frees all scratch, clears the outputs to
 * NULL/0 and closes the handle exactly once.
 */
static int64_t yom_os_read_loop(const YomOsReadCallbacks *callbacks,
                                int64_t limit, unsigned char **out_data,
                                uint64_t *out_length, int64_t line,
                                int64_t column) {
    uint64_t max_bytes;
    uint64_t cap;
    uint64_t capacity;
    uint64_t length = 0;
    unsigned char *buffer;
    int64_t status = YOM_OS_IO_OK;
    *out_data = NULL;
    *out_length = 0;
    if (limit < 0) {
        callbacks->close(callbacks->context);
        return 4;
    }
    max_bytes = (uint64_t)limit;
    cap = max_bytes + 1;
    capacity = cap < YOM_OS_BINARY_CHUNK_BYTES ? cap
                                               : YOM_OS_BINARY_CHUNK_BYTES;
    buffer = (unsigned char *)yom_alloc(capacity, 1, line, column);
    for (;;) {
        uint64_t request;
        uint64_t got = 0;
        int64_t result;
        if (length == capacity) {
            uint64_t grown_capacity;
            unsigned char *grown;
            if (capacity > cap / 2) {
                grown_capacity = cap;
            } else {
                grown_capacity = capacity * 2;
            }
            grown = (unsigned char *)yom_alloc(grown_capacity, 1, line,
                                               column);
            if (length > 0) {
                memcpy(grown, buffer, (size_t)length);
            }
            yom_free(buffer);
            buffer = grown;
            capacity = grown_capacity;
        }
        if (length < max_bytes) {
            uint64_t remaining = max_bytes - length;
            request = capacity - length;
            if (request > remaining) {
                request = remaining;
            }
        } else {
            request = 1;
        }
        if (request > YOM_OS_BINARY_CHUNK_BYTES) {
            request = YOM_OS_BINARY_CHUNK_BYTES;
        }
        result = callbacks->read(callbacks->context,
                                 buffer + (size_t)length, request, &got);
        if (result == YOM_OS_IO_RETRY) {
            continue;
        }
        if (result != YOM_OS_IO_OK) {
            status = result >= 0 ? result : 5;
            break;
        }
        if (got > request) {
            status = 5;
            break;
        }
        if (got == 0) {
            break;
        }
        length += got;
        if (length > max_bytes) {
            status = 4;
            break;
        }
    }
    callbacks->close(callbacks->context);
    if (status == YOM_OS_IO_OK) {
        *out_data = buffer;
        *out_length = length;
        return YOM_OS_IO_OK;
    }
    yom_free(buffer);
    return status;
}

/*
 * Shared bounded write loop. Transfers every byte in at most
 * YOM_OS_BINARY_CHUNK_BYTES host requests, retrying interrupted calls
 * without advancing, treating a zero-progress write as Io (5), and
 * running the optional required flush only after all bytes have been
 * written. Success is -1 only after the flush returns success; closing
 * happens exactly once on success and every failure. The data pointer
 * is only dereferenced for nonzero length.
 */
static int64_t yom_os_write_loop(const YomOsWriteCallbacks *callbacks,
                                 const unsigned char *data, uint64_t length) {
    uint64_t offset = 0;
    int64_t status = YOM_OS_IO_OK;
    while (offset < length) {
        uint64_t remaining = length - offset;
        uint64_t request = remaining > YOM_OS_BINARY_CHUNK_BYTES
                               ? YOM_OS_BINARY_CHUNK_BYTES
                               : remaining;
        uint64_t written = 0;
        int64_t result =
            callbacks->write(callbacks->context, data + (size_t)offset,
                             request, &written);
        if (result == YOM_OS_IO_RETRY) {
            continue;
        }
        if (result != YOM_OS_IO_OK) {
            status = result >= 0 ? result : 5;
            break;
        }
        if (written > request || written == 0) {
            status = 5;
            break;
        }
        offset += written;
    }
    if (status == YOM_OS_IO_OK && callbacks->flush != NULL) {
        int64_t flushed = callbacks->flush(callbacks->context);
        if (flushed != YOM_OS_IO_OK) {
            status = flushed >= 0 ? flushed : 5;
        }
    }
    callbacks->close(callbacks->context);
    return status;
}

static int yom_os_valid_borrowed(const char *text) {
    if (text == NULL) {
        return 0;
    }
    return yom_valid_utf8_payload((const unsigned char *)text,
                                  (uint64_t)strlen(text));
}

#if !defined(_MSC_VER)
static int64_t yom_os_map_errno(int error_number) {
    switch (error_number) {
    case ENOENT:
    case ENOTDIR:
        return 1;
    case EACCES:
    case EPERM:
        return 2;
    case EISDIR:
    case EINVAL:
    case ENAMETOOLONG:
        return 0;
    default:
        return 5;
    }
}

/* 0 when `path` is an existing directory, -1 to proceed to open. */
static int64_t yom_os_directory_tag_unix(const char *path) {
    struct stat metadata;
    if (stat(path, &metadata) == 0 && S_ISDIR(metadata.st_mode)) {
        return 0;
    }
    return -1;
}
#endif

#if defined(_MSC_VER)
static int64_t yom_os_map_windows_error(DWORD error) {
    switch (error) {
    case ERROR_FILE_NOT_FOUND:
    case ERROR_PATH_NOT_FOUND:
    case ERROR_DIRECTORY:
        return 1;
    case ERROR_ACCESS_DENIED:
    case ERROR_SHARING_VIOLATION:
    case ERROR_LOCK_VIOLATION:
        return 2;
    case ERROR_INVALID_NAME:
    case ERROR_BAD_PATHNAME:
    case ERROR_FILENAME_EXCED_RANGE:
    case ERROR_INVALID_PARAMETER:
        return 0;
    default:
        return 5;
    }
}

/*
 * The operating tag for an existing directory (0), a mapped
 * metadata failure, or -1 to proceed: a NotFound metadata result
 * defers to the authoritative open/create below, mirroring the
 * interpreter adapter's is-directory probe.
 */
static int64_t yom_os_directory_tag_windows(const wchar_t *path) {
    DWORD attributes = GetFileAttributesW(path);
    int64_t tag;
    if (attributes == INVALID_FILE_ATTRIBUTES) {
        tag = yom_os_map_windows_error(GetLastError());
        return tag == 1 ? -1 : tag;
    }
    return (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0 ? 0 : -1;
}

/*
 * Checks the wide path's Win32 shape before host probing: NTFS
 * components are limited to 255 UTF-16 units and the extended path
 * limit is 32,767 units. A path violating either is InvalidPath,
 * not a missing file merely because Win32 reports a generic
 * not-found error for an over-long component.
 */
static int yom_os_wide_path_shape_valid(const wchar_t *path) {
    size_t index = 0;
    size_t component = 0;
    for (;;) {
        wchar_t unit = path[index];
        if (unit == 0) {
            return component <= 255;
        }
        if (unit == L'/' || unit == L'\\') {
            if (component > 255) {
                return 0;
            }
            component = 0;
        } else {
            if (component == 255) {
                return 0;
            }
            component += 1;
        }
        index += 1;
        if (index >= 32768) {
            return 0;
        }
    }
}

/*
 * Encode one already-validated borrowed UTF-8 string as a tracked
 * NUL-terminated wide string. At most one wide unit is produced
 * per input byte, so the scratch allocation is input length plus
 * terminator; the decode rechecks continuation bytes and scalar
 * ranges defensively and returns NULL (never a lossy substitute)
 * for anything malformed. Callers validate first, so a NULL here
 * is reported as the operation's Io tag.
 */
static wchar_t *yom_os_utf8_to_wide(const char *text, int64_t line,
                                    int64_t column) {
    uint64_t length = (uint64_t)strlen(text);
    uint64_t input = 0;
    uint64_t output = 0;
    wchar_t *wide;
    if (length > SIZE_MAX / sizeof(wchar_t) - 1) {
        yom_trap(6, line, column);
    }
    wide = (wchar_t *)yom_alloc((length + 1) * (uint64_t)sizeof(wchar_t),
                                _Alignof(wchar_t), line, column);
    while (input < length) {
        unsigned char first = (unsigned char)text[input];
        uint32_t scalar;
        uint64_t extra;
        uint64_t step;
        uint32_t minimum;
        if (first < 0x80) {
            scalar = first;
            extra = 0;
            minimum = 1;
        } else if (first >= 0xC2 && first <= 0xDF) {
            scalar = first & 0x1Fu;
            extra = 1;
            minimum = 0x80;
        } else if (first >= 0xE0 && first <= 0xEF) {
            scalar = first & 0x0Fu;
            extra = 2;
            minimum = 0x800;
        } else if (first >= 0xF0 && first <= 0xF4) {
            scalar = first & 0x07u;
            extra = 3;
            minimum = 0x10000;
        } else {
            yom_free(wide);
            return NULL;
        }
        for (step = 1; step <= extra; step += 1) {
            unsigned char continuation;
            if (input + step >= length) {
                yom_free(wide);
                return NULL;
            }
            continuation = (unsigned char)text[input + step];
            if (continuation < 0x80 || continuation > 0xBF) {
                yom_free(wide);
                return NULL;
            }
            scalar = (scalar << 6) | (continuation & 0x3Fu);
        }
        if (scalar == 0 || scalar < minimum ||
            (scalar >= 0xD800u && scalar <= 0xDFFFu) || scalar > 0x10FFFFu) {
            yom_free(wide);
            return NULL;
        }
        if (scalar < 0x10000u) {
            wide[output] = (wchar_t)scalar;
            output += 1;
        } else {
            uint32_t adjusted = scalar - 0x10000u;
            wide[output] = (wchar_t)(0xD800u + (adjusted >> 10));
            wide[output + 1] = (wchar_t)(0xDC00u + (adjusted & 0x3FFu));
            output += 2;
        }
        input += extra + 1;
    }
    wide[output] = 0;
    return wide;
}
#endif

int64_t yom_env_get(const char *name, char **out, int64_t line,
                    int64_t column) {
    if (out == NULL) {
        return 2;
    }
    *out = NULL;
    if (name == NULL || name[0] == '\0' || strchr(name, '=') != NULL ||
        !yom_os_valid_borrowed(name)) {
        return 0;
    }
#if defined(_MSC_VER)
    {
        wchar_t *wide_name = yom_os_utf8_to_wide(name, line, column);
        if (wide_name == NULL) {
            return 2;
        }
        {
            uint64_t capacity = 1024;
            for (;;) {
                DWORD written;
                DWORD error;
                wchar_t *buffer;
                if (capacity > 0xFFFFFFFFULL) {
                    yom_free(wide_name);
                    yom_trap(6, line, column);
                }
                buffer = (wchar_t *)yom_alloc(
                    capacity * (uint64_t)sizeof(wchar_t), _Alignof(wchar_t),
                    line, column);
                SetLastError(ERROR_SUCCESS);
                written =
                    GetEnvironmentVariableW(wide_name, buffer, (DWORD)capacity);
                error = GetLastError();
                if (written >= capacity) {
                    /* Too small: the return value is the required
                     * capacity. Grow past it (with room for the
                     * terminator) and retry. */
                    uint64_t required = written;
                    yom_free(buffer);
                    capacity = required + 1;
                    continue;
                }
                if (written == 0 && error == ERROR_ENVVAR_NOT_FOUND) {
                    yom_free(buffer);
                    yom_free(wide_name);
                    return -2;
                }
                if (written == 0 && error != ERROR_SUCCESS) {
                    yom_free(buffer);
                    yom_free(wide_name);
                    return 2;
                }
                /* A zero written count with ERROR_SUCCESS is a
                 * present empty value, distinct from absence. */
                if (!yom_startup_arguments_wide_valid(buffer, written)) {
                    yom_free(buffer);
                    yom_free(wide_name);
                    return 1;
                }
                *out = yom_startup_arguments_wide_string(buffer, written, line,
                                                         column);
                yom_free(buffer);
                yom_free(wide_name);
                return -1;
            }
        }
    }
#else
    {
        const char *value = getenv(name);
        if (value == NULL) {
            return -2;
        }
        if (!yom_os_valid_borrowed(value)) {
            return 1;
        }
        *out = yom_string_new(value, (uint64_t)strlen(value), line, column);
        return -1;
    }
#endif
}

#if defined(_MSC_VER)
typedef struct {
    HANDLE file;
} YomOsWindowsHandle;

static int64_t yom_os_windows_read(void *context, unsigned char *data,
                                   uint64_t capacity, uint64_t *out_count) {
    YomOsWindowsHandle *handle = (YomOsWindowsHandle *)context;
    DWORD got = 0;
    *out_count = 0;
    if (!ReadFile(handle->file, data, (DWORD)capacity, &got, NULL)) {
        return yom_os_map_windows_error(GetLastError());
    }
    *out_count = (uint64_t)got;
    return YOM_OS_IO_OK;
}

static int64_t yom_os_windows_write(void *context, const unsigned char *data,
                                    uint64_t capacity, uint64_t *out_count) {
    YomOsWindowsHandle *handle = (YomOsWindowsHandle *)context;
    DWORD written = 0;
    *out_count = 0;
    if (!WriteFile(handle->file, data, (DWORD)capacity, &written, NULL)) {
        return yom_os_map_windows_error(GetLastError());
    }
    *out_count = (uint64_t)written;
    return YOM_OS_IO_OK;
}

static int64_t yom_os_windows_flush(void *context) {
    YomOsWindowsHandle *handle = (YomOsWindowsHandle *)context;
    if (!FlushFileBuffers(handle->file)) {
        return yom_os_map_windows_error(GetLastError());
    }
    return YOM_OS_IO_OK;
}

static void yom_os_windows_close(void *context) {
    YomOsWindowsHandle *handle = (YomOsWindowsHandle *)context;
    (void)CloseHandle(handle->file);
}

static int64_t yom_os_read_bytes(const char *path, int64_t limit,
                                 unsigned char **out_data,
                                 uint64_t *out_length, int64_t line,
                                 int64_t column) {
    wchar_t *wide_path;
    int64_t tag;
    HANDLE file;
    YomOsWindowsHandle handle;
    YomOsReadCallbacks callbacks;
    *out_data = NULL;
    *out_length = 0;
    if (limit < 0) {
        return 4;
    }
    wide_path = yom_os_utf8_to_wide(path, line, column);
    if (wide_path == NULL) {
        return 5;
    }
    if (!yom_os_wide_path_shape_valid(wide_path)) {
        yom_free(wide_path);
        return 0;
    }
    tag = yom_os_directory_tag_windows(wide_path);
    if (tag >= 0) {
        yom_free(wide_path);
        return tag;
    }
    file = CreateFileW(wide_path, GENERIC_READ,
                       FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                       NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) {
        tag = yom_os_map_windows_error(GetLastError());
        yom_free(wide_path);
        return tag;
    }
    yom_free(wide_path);
    handle.file = file;
    callbacks.context = &handle;
    callbacks.read = yom_os_windows_read;
    callbacks.close = yom_os_windows_close;
    return yom_os_read_loop(&callbacks, limit, out_data, out_length, line,
                            column);
}
#else
typedef struct {
    int descriptor;
} YomOsPosixHandle;

static int64_t yom_os_posix_read(void *context, unsigned char *data,
                                 uint64_t capacity, uint64_t *out_count) {
    YomOsPosixHandle *handle = (YomOsPosixHandle *)context;
    ssize_t got;
    *out_count = 0;
    got = read(handle->descriptor, data, (size_t)capacity);
    if (got < 0) {
        int error_number = errno;
        if (error_number == EINTR) {
            return YOM_OS_IO_RETRY;
        }
        return yom_os_map_errno(error_number);
    }
    *out_count = (uint64_t)got;
    return YOM_OS_IO_OK;
}

static int64_t yom_os_posix_write(void *context, const unsigned char *data,
                                  uint64_t capacity, uint64_t *out_count) {
    YomOsPosixHandle *handle = (YomOsPosixHandle *)context;
    ssize_t written;
    *out_count = 0;
    written = write(handle->descriptor, data, (size_t)capacity);
    if (written < 0) {
        int error_number = errno;
        if (error_number == EINTR) {
            return YOM_OS_IO_RETRY;
        }
        return yom_os_map_errno(error_number);
    }
    *out_count = (uint64_t)written;
    return YOM_OS_IO_OK;
}

static void yom_os_posix_close(void *context) {
    YomOsPosixHandle *handle = (YomOsPosixHandle *)context;
    (void)close(handle->descriptor);
}

static int64_t yom_os_read_bytes(const char *path, int64_t limit,
                                 unsigned char **out_data,
                                 uint64_t *out_length, int64_t line,
                                 int64_t column) {
    int descriptor;
    YomOsPosixHandle handle;
    YomOsReadCallbacks callbacks;
    *out_data = NULL;
    *out_length = 0;
    if (limit < 0) {
        return 4;
    }
    if (yom_os_directory_tag_unix(path) >= 0) {
        return 0;
    }
    descriptor = open(path, O_RDONLY);
    if (descriptor < 0) {
        return yom_os_map_errno(errno);
    }
    handle.descriptor = descriptor;
    callbacks.context = &handle;
    callbacks.read = yom_os_posix_read;
    callbacks.close = yom_os_posix_close;
    return yom_os_read_loop(&callbacks, limit, out_data, out_length, line,
                            column);
}
#endif

int64_t yom_fs_read_text(const char *path, char **out, int64_t line,
                         int64_t column) {
    unsigned char *data = NULL;
    uint64_t length = 0;
    int64_t status;
    if (out == NULL) {
        return 5;
    }
    *out = NULL;
    if (path == NULL || path[0] == '\0' || !yom_os_valid_borrowed(path)) {
        return 0;
    }
    status = yom_os_read_bytes(path, (int64_t)YOM_OS_MAX_READ_BYTES, &data,
                               &length, line, column);
    if (status != -1) {
        /* Every failure, including TooLarge 4, has already released its
         * scratch and cleared data; yom_free(NULL) is defensive. */
        yom_free(data);
        return status;
    }
    if (!yom_valid_utf8_payload(data, length)) {
        yom_free(data);
        return 3;
    }
    *out = yom_string_new((const char *)data, length, line, column);
    yom_free(data);
    return -1;
}

#if defined(_MSC_VER)
static int64_t yom_os_write_bytes(const char *path,
                                  const unsigned char *data, uint64_t length,
                                  int64_t line, int64_t column) {
    wchar_t *wide_path = yom_os_utf8_to_wide(path, line, column);
    int64_t tag;
    HANDLE file;
    YomOsWindowsHandle handle;
    YomOsWriteCallbacks callbacks;
    if (wide_path == NULL) {
        return 5;
    }
    if (!yom_os_wide_path_shape_valid(wide_path)) {
        yom_free(wide_path);
        return 0;
    }
    tag = yom_os_directory_tag_windows(wide_path);
    if (tag >= 0) {
        yom_free(wide_path);
        return tag;
    }
    file = CreateFileW(wide_path, GENERIC_WRITE,
                       FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                       NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) {
        tag = yom_os_map_windows_error(GetLastError());
        yom_free(wide_path);
        return tag;
    }
    yom_free(wide_path);
    handle.file = file;
    callbacks.context = &handle;
    callbacks.write = yom_os_windows_write;
    callbacks.flush = yom_os_windows_flush;
    callbacks.close = yom_os_windows_close;
    return yom_os_write_loop(&callbacks, data, length);
}
#else
static int64_t yom_os_write_bytes(const char *path,
                                  const unsigned char *data, uint64_t length,
                                  int64_t line, int64_t column) {
    int descriptor;
    YomOsPosixHandle handle;
    YomOsWriteCallbacks callbacks;
    (void)line;
    (void)column;
    if (yom_os_directory_tag_unix(path) >= 0) {
        return 0;
    }
    descriptor = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (descriptor < 0) {
        return yom_os_map_errno(errno);
    }
    handle.descriptor = descriptor;
    callbacks.context = &handle;
    callbacks.write = yom_os_posix_write;
    callbacks.flush = NULL;
    callbacks.close = yom_os_posix_close;
    return yom_os_write_loop(&callbacks, data, length);
}
#endif

static int64_t yom_fs_write_bytes_checked(const char *path, const char *text,
                                          uint64_t length, int64_t line, int64_t column) {
    if (path == NULL || path[0] == '\0' || !yom_os_valid_borrowed(path)) {
        return 0;
    }
    if (text == NULL || !yom_valid_utf8_payload((const unsigned char *)text, length)) {
        return 3;
    }
    return yom_os_write_bytes(path, (const unsigned char *)text, length, line, column);
}

int64_t yom_fs_write_text(const char *path, const char *text, int64_t line,
                          int64_t column) {
    return yom_fs_write_bytes_checked(path, text, text ? strlen(text) : 0, line, column);
}

/*
 * Production process adapter (P5.14, ADR-029; process-host.md Option
 * B). Internal C ABI for the future reviewed `process.run`,
 * `process.stdout`, `process.stderr` and `process.status`
 * operations:
 *
 *   int32_t yom_process_run(const char *executable,
 *                           const YomArguments *args,
 *                           YomProcessOutput **out);
 *   int32_t yom_process_run_with_limit(const char *executable,
 *                                      const YomArguments *args,
 *                                      int64_t max_bytes,
 *                                      YomProcessOutput **out);
 *   int32_t yom_process_run_streamed(const char *executable,
 *                                    const YomArguments *args,
 *                                    YomProcessOutput **out);
 *   YomBuffer *yom_process_stdout(const YomProcessOutput *output,
 *                                 int64_t line, int64_t column);
 *   YomBuffer *yom_process_stderr(const YomProcessOutput *output,
 *                                 int64_t line, int64_t column);
 *   int32_t yom_process_status(const YomProcessOutput *output,
 *                              int64_t *detail);
 *
 * `yom_process_run` takes borrowed strings from the sealed
 * `YomArguments` container (read only; ownership stays with the
 * caller). `yom_process_run` delegates to the common core with an
 * INT64_MAX per-stream budget (uncapped in practice; only the
 * int64_t range bounds it), `yom_process_run_with_limit` takes the
 * caller's per-stream cap, and `yom_process_run_streamed` shares
 * validation and waiting with `yom_process_run` but streams the
 * child's stdout/stderr live to the parent's inherited stdout/stderr
 * (Rust `Stdio::inherit` matching), retains nothing, and returns an
 * output with empty buffers and the normal termination status; the
 * limited/streamed forms return -1 on success with one fresh owned
 * `YomProcessOutput` in `*out`, otherwise the exact nonnegative
 * ProcessError tag (InvalidPath 0, InvalidArgument 1, Launch 2,
 * Capture 3, Wait 4) with `*out` cleared whenever `out` itself is
 * non-NULL and no partial output exposed. The stdout/stderr wrappers
 * delegate to the sealed-storage accessors, so each call returns one
 * fresh independent `YomBuffer` clone (NULL only for a NULL output)
 * that the caller drops like any buffer.
 * `yom_process_status` returns the Termination tag stored in the
 * output (Exited 0, Signaled 1; -1 for a NULL output, mirroring
 * `yom_process_output_termination_kind`) and stores the exit code or
 * signal number in `*detail` when `detail` is non-NULL (0 for a NULL
 * output), replacing the separate kind/value reads with one call.
 * The existing `yom_process_output_*` helpers are unchanged.
 *
 * Validation precedence (process-host.md): a NULL, empty, malformed
 * UTF-8 or non-absolute executable is InvalidPath (Linux: leading
 * `/`; Windows: a drive root such as `C:\` or `C:/`, or a UNC root
 * beginning with two separators). On Windows a `.bat`/`.cmd` suffix
 * (case-insensitive) is then InvalidArgument, so a relative batch
 * name is InvalidPath while an absolute missing batch file is
 * InvalidArgument rather than Launch. A negative `max_bytes` is
 * InvalidArgument checked after that path validation (so an invalid
 * path still wins), before arguments and spawn; zero is allowed and
 * admits only empty streams, and no ceiling beyond the int64_t
 * range is imposed (allowance arithmetic stays in uint64_t, where
 * `max_bytes + 1` at INT64_MAX cannot overflow). Every argument is then
 * validated before spawn: a NULL item or malformed UTF-8 is
 * InvalidArgument and beats any spawn failure. Counted arguments
 * reject embedded NUL before launch. A NULL `args` pointer is read as an empty
 * list, mirroring the sealed accessors. A NULL `out` is a defensive
 * InvalidArgument (unreachable through validated calls, which always
 * pass the destination address). No shell and no PATH search are
 * used on either host: Linux `execv` on the absolute path, Windows
 * `CreateProcessW` with the exact wide application name. Stdin is
 * the null device (immediate EOF) and the environment and working
 * directory are inherited unchanged.
 *
 * Capture (Option B, one owner thread): the streamed form skips
 * capture entirely (no pipes, nothing retained, Capture unreachable)
 * and the child writes straight to the inherited parent streams.
 * Otherwise, after a successful spawn the owner multiplexes both
 * pipes itself instead of running reader
 * worker threads - `poll` with a 50 ms timeout over nonblocking read
 * ends on Linux, `PeekNamedPipe` with a 10 ms sleep when idle on
 * Windows - reading at most 64 KiB per step and appending only while
 * the running total stays within the caller's per-stream limit:
 * a chunk that would cross the cap is discarded whole and marks the
 * stream overflowed, never an exposed partial buffer. Multiplexing
 * in the owner proves the same deadlock freedom as two reader
 * threads (a child filling both pipes always drains) with no extra
 * thread to join and no pthread link requirement for generated
 * programs. On the normal path the owner waits for EOF on both
 * pipes before waiting for the child, so a descendant holding an
 * inherited pipe copy delays return until it closes - the accepted
 * no-timeout consequence; descendants are never killed or reaped on
 * any path. On the first overflow or reader I/O error the owner
 * cancels capture (no poll/read can block the decision: the owner
 * itself holds the state and stops looping), terminates only the
 * direct child (SIGKILL / TerminateProcess, ignoring an
 * already-exited child), closes both read ends - which also ends
 * the loop promptly even if a descendant still holds the write end,
 * unlike closing a duplicated fd under a blocked reader - then
 * waits. A failed wait yields Wait and beats Capture; an otherwise
 * successful wait after a capture error still yields Capture and
 * discards the buffers. Success stores the two tracked buffers and
 * the mapped termination in one container: Unix `Exited(code)` or
 * `Signaled(signal)`, Windows the full unsigned DWORD exit code as a
 * nonnegative value (0xFFFFFFFF stays 4294967295); Signaled never
 * occurs on Windows.
 *
 * Waiting goes through one wrapper so tests can script it without
 * forking a second implementation. The test-only wait API
 * (`yom_process_test_reset_wait`,
 * `yom_process_test_set_wait_script`,
 * `yom_process_test_wait_calls`, `yom_process_test_wait_reaps`) is
 * compiled only when `YOM_PROCESS_TEST_WAIT_INJECTION` is defined:
 * test probes compile this file directly with that macro, while the
 * production archive built by `build.rs` excludes both the symbols
 * and the script logic, leaving the plain wait wrapper. Script 0
 * (default) is the real wait.
 * Script 1 returns one interrupted attempt (no reap) before the
 * real wait, proving the retry loop: the run then reports 2 wait
 * calls and 1 reap on success. Script 2 performs the real wait and
 * reap, then replaces the successful status with a permanent
 * failure: the run reports Wait after exactly 1 call and 1 reap.
 * Script 3 fails one interactive exit poll with a permanent status
 * failure without observing or reaping the child, so a pump that
 * also records a reader failure must report Wait and retain the
 * child for retry or drop. `yom_process_test_set_reader_error` arms
 * one scripted reader failure for the next interactive pump step
 * on either platform. Resetting clears the script, its consumed
 * flag, both counters and the reader arm; setting a script re-arms
 * its one-shot flag without clearing the counters. Real waits
 * retry only interrupted attempts (EINTR on
 * Linux); any other wait failure is permanent. The launch-failure
 * cleanup reap on Linux is internal and does not go through this
 * wrapper.
 *
 * Allocation accounting mirrors the sealed storage: the captured
 * streams are ordinary tracked `YomBuffer`s (one container per
 * buffer plus its data array once nonempty) transferred into the
 * output container, so a success owns 3 to 5 live allocations (see
 * the sealed-storage section) and every error frees its buffers and
 * all scratch `argv`/wide command-line storage, leaving the live
 * count unchanged. This ABI carries no caller line/column (unlike
 * the env/fs adapters), so allocation failures inside the adapter
 * trap through the ordinary allocation path at (0, 0). Linux tells
 * a failed `execv` apart from a child that really exits 127 with a
 * close-on-exec error pipe: the child writes its errno there when
 * setup or exec fails, a successful exec closes it, and the parent
 * reads that verdict (and reaps the short-lived child) before
 * capturing. Windows builds one wide command line with standard
 * quoting (quotes and backslashes before quotes/end doubled),
 * converts the executable and every argument from strict UTF-8
 * at the boundary, and passes inheritable standard
 * handles only; the parent closes its write ends and the null stdin
 * handle as soon as the process exists.
 */
#if !defined(_MSC_VER)
#include <poll.h>
#include <sys/wait.h>
#endif

#define YOM_PROCESS_TAG_INVALID_PATH 0
#define YOM_PROCESS_TAG_INVALID_ARGUMENT 1
#define YOM_PROCESS_TAG_LAUNCH 2
#define YOM_PROCESS_TAG_CAPTURE 3
#define YOM_PROCESS_TAG_WAIT 4
#define YOM_PROCESS_READ_CHUNK_BYTES 65536U
#define YOM_PROCESS_POLL_TIMEOUT_MS 50
#define YOM_PROCESS_WINDOWS_IDLE_SLEEP_MS 10U
/* Launch modes for the shared internal launcher: capture both output
 * streams with null stdin, inherit the parent outputs with null
 * stdin, or the ADR-031 interactive shape (both outputs captured and
 * a pipe for stdin whose write end the parent keeps). */
#define YOM_PROCESS_LAUNCH_CAPTURE 0
#define YOM_PROCESS_LAUNCH_INHERIT 1
#define YOM_PROCESS_LAUNCH_INTERACTIVE 2

typedef struct {
#if defined(_MSC_VER)
    HANDLE process;
    HANDLE stdout_read;
    HANDLE stderr_read;
    /* Interactive launches only (ADR-031); NULL in the run modes. */
    HANDLE stdin_write;
#else
    pid_t pid;
    int stdout_read;
    int stderr_read;
    /* Interactive launches only (ADR-031); -1 in the run modes. */
    int stdin_write;
#endif
} YomProcessChild;

#if defined(YOM_PROCESS_TEST_WAIT_INJECTION)
static int32_t yom_process_test_wait_script = 0;
static int yom_process_test_wait_script_consumed = 0;
static int64_t yom_process_test_wait_calls_value = 0;
static int64_t yom_process_test_wait_reaps_value = 0;
static int32_t yom_process_test_reader_error_armed = 0;

void yom_process_test_reset_wait(void) {
    yom_process_test_wait_script = 0;
    yom_process_test_wait_script_consumed = 0;
    yom_process_test_wait_calls_value = 0;
    yom_process_test_wait_reaps_value = 0;
    yom_process_test_reader_error_armed = 0;
}

void yom_process_test_set_wait_script(int32_t script) {
    yom_process_test_wait_script =
        script == 1 || script == 2 || script == 3 ? script : 0;
    yom_process_test_wait_script_consumed = 0;
}

void yom_process_test_set_reader_error(int32_t script) {
    yom_process_test_reader_error_armed = script != 0;
}

static int32_t yom_child_test_reader_error_once(void) {
    if (!yom_process_test_reader_error_armed) {
        return 0;
    }
    yom_process_test_reader_error_armed = 0;
    return 1;
}

int64_t yom_process_test_wait_calls(void) {
    return yom_process_test_wait_calls_value;
}

int64_t yom_process_test_wait_reaps(void) {
    return yom_process_test_wait_reaps_value;
}
#else
static int32_t yom_child_test_reader_error_once(void) {
    return 0;
}
#endif

#if defined(_MSC_VER)
static int yom_process_is_separator(char character) {
    return character == '\\' || character == '/';
}
#endif

static int yom_process_executable_absolute(const char *executable) {
#if defined(_MSC_VER)
    size_t length = strlen(executable);
    if (length >= 3 &&
        ((executable[0] >= 'A' && executable[0] <= 'Z') ||
         (executable[0] >= 'a' && executable[0] <= 'z')) &&
        executable[1] == ':' && yom_process_is_separator(executable[2])) {
        return 1;
    }
    /* UNC paths need both a server and a share. */
    if (length < 5 || !yom_process_is_separator(executable[0]) ||
        !yom_process_is_separator(executable[1]) ||
        yom_process_is_separator(executable[2])) {
        return 0;
    }
    size_t end = 3;
    while (end < length && !yom_process_is_separator(executable[end])) {
        end += 1;
    }
    return end + 1 < length && !yom_process_is_separator(executable[end + 1]);
#else
    return executable[0] == '/';
#endif
}

#if defined(_MSC_VER)
static char yom_process_ascii_lower(char character) {
    if (character >= 'A' && character <= 'Z') {
        return (char)(character - 'A' + 'a');
    }
    return character;
}

static int yom_process_has_batch_suffix(const char *executable) {
    size_t length = strlen(executable);
    const char *suffix;
    while (length > 0 && (executable[length - 1] == ' ' ||
                          executable[length - 1] == '.')) {
        length -= 1;
    }
    if (length < 4) {
        return 0;
    }
    suffix = executable + length - 4;
    if (suffix[0] != '.') {
        return 0;
    }
    if (yom_process_ascii_lower(suffix[1]) == 'b' &&
        yom_process_ascii_lower(suffix[2]) == 'a' &&
        yom_process_ascii_lower(suffix[3]) == 't') {
        return 1;
    }
    return yom_process_ascii_lower(suffix[1]) == 'c' &&
           yom_process_ascii_lower(suffix[2]) == 'm' &&
           yom_process_ascii_lower(suffix[3]) == 'd';
}
#endif

/* Shared spawn validation for the run core and the ADR-031 public
 * spawn: -1 when the executable and every argument pass, otherwise
 * the exact ProcessError tag. Path validity wins first, then the
 * Windows batch suffix, then arguments, so an invalid argument
 * beats any launch failure. A NULL `args` reads as an empty list. */
static int32_t yom_process_validate_spawn(const char *executable,
                                          const YomArguments *args) {
    uint64_t count = args == NULL ? 0 : args->length;
    uint64_t index;
    if (executable == NULL || executable[0] == '\0' ||
        !yom_os_valid_borrowed(executable) ||
        !yom_process_executable_absolute(executable)) {
        return YOM_PROCESS_TAG_INVALID_PATH;
    }
#if defined(_MSC_VER)
    if (yom_process_has_batch_suffix(executable)) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
#endif
    for (index = 0; index < count; index += 1) {
        const char *item = args->items[index];
        if (!yom_os_valid_borrowed(yom_os_name(item))) {
            return YOM_PROCESS_TAG_INVALID_ARGUMENT;
        }
    }
    return -1;
}

static void yom_process_buffer_append(YomBuffer *buffer,
                                      const unsigned char *data,
                                      uint64_t length) {
    if (length == 0) {
        return;
    }
    if (buffer->length > UINT64_MAX - length) {
        yom_trap(6, 0, 0);
    }
    yom_buffer_reserve(buffer, buffer->length + length, 0, 0);
    memcpy(buffer->data + buffer->length, data, (size_t)length);
    buffer->length += length;
}

/* One real wait attempt: 0 reaped (kind/value stored), 1 interrupted
 * (retryable), 2 permanent failure. */
static int32_t yom_process_os_wait(const YomProcessChild *child,
                                   int64_t *kind, int64_t *value) {
#if defined(_MSC_VER)
    DWORD waited = WaitForSingleObject(child->process, INFINITE);
    DWORD exit_code = 0;
    if (waited != WAIT_OBJECT_0) {
        return 2;
    }
    if (!GetExitCodeProcess(child->process, &exit_code)) {
        return 2;
    }
    *kind = 0;
    *value = (int64_t)(uint64_t)exit_code;
    return 0;
#else
    int status = 0;
    pid_t waited = waitpid(child->pid, &status, 0);
    if (waited < 0) {
        return errno == EINTR ? 1 : 2;
    }
    if (waited != child->pid) {
        return 2;
    }
    if (WIFEXITED(status)) {
        *kind = 0;
        *value = (int64_t)WEXITSTATUS(status);
        return 0;
    }
    if (WIFSIGNALED(status)) {
        *kind = 1;
        *value = (int64_t)WTERMSIG(status);
        return 0;
    }
    return 2;
#endif
}

#if defined(YOM_PROCESS_TEST_WAIT_INJECTION)
static int32_t yom_process_wait_child(const YomProcessChild *child,
                                      int64_t *kind, int64_t *value) {
    int32_t result;
    yom_process_test_wait_calls_value += 1;
    if (yom_process_test_wait_script == 1 &&
        !yom_process_test_wait_script_consumed) {
        yom_process_test_wait_script_consumed = 1;
        return 1;
    }
    result = yom_process_os_wait(child, kind, value);
    if (result == 0) {
        yom_process_test_wait_reaps_value += 1;
        if (yom_process_test_wait_script == 2 &&
            !yom_process_test_wait_script_consumed) {
            yom_process_test_wait_script_consumed = 1;
            return 2;
        }
    }
    return result;
}
#else
static int32_t yom_process_wait_child(const YomProcessChild *child,
                                      int64_t *kind, int64_t *value) {
    return yom_process_os_wait(child, kind, value);
}
#endif

static int32_t yom_process_wait_loop(const YomProcessChild *child,
                                     int64_t *kind, int64_t *value) {
    for (;;) {
        int32_t result = yom_process_wait_child(child, kind, value);
        if (result != 1) {
            return result;
        }
    }
}

static void yom_process_kill_child(const YomProcessChild *child) {
#if defined(_MSC_VER)
    if (child->process != NULL) {
        (void)TerminateProcess(child->process, 1);
    }
#else
    if (child->pid > 0) {
        (void)kill(child->pid, SIGKILL);
    }
#endif
}

static void yom_process_close_reads(YomProcessChild *child) {
#if defined(_MSC_VER)
    if (child->stdout_read != NULL) {
        CloseHandle(child->stdout_read);
        child->stdout_read = NULL;
    }
    if (child->stderr_read != NULL) {
        CloseHandle(child->stderr_read);
        child->stderr_read = NULL;
    }
#else
    if (child->stdout_read >= 0) {
        close(child->stdout_read);
        child->stdout_read = -1;
    }
    if (child->stderr_read >= 0) {
        close(child->stderr_read);
        child->stderr_read = -1;
    }
#endif
}

static void yom_process_close_process(const YomProcessChild *child) {
#if defined(_MSC_VER)
    if (child->process != NULL) {
        CloseHandle(child->process);
    }
#else
    (void)child;
#endif
}

#if !defined(_MSC_VER)
static int yom_process_prepare_fd(int *descriptor) {
    /* A caller may have closed stdin/out/err. Keep all temporary
     * descriptors above those slots so dup2 never aliases a source. */
    if (*descriptor <= STDERR_FILENO) {
        int copy = fcntl(*descriptor, F_DUPFD_CLOEXEC, STDERR_FILENO + 1);
        if (copy < 0) {
            return -1;
        }
        close(*descriptor);
        *descriptor = copy;
        return 0;
    }
    int flags = fcntl(*descriptor, F_GETFD, 0);
    if (flags < 0) {
        return -1;
    }
    return fcntl(*descriptor, F_SETFD, flags | FD_CLOEXEC);
}

static int yom_process_set_nonblocking(int descriptor) {
    int flags = fcntl(descriptor, F_GETFL, 0);
    if (flags < 0) {
        return -1;
    }
    return fcntl(descriptor, F_SETFL, flags | O_NONBLOCK);
}

/* Launch-failure cleanup only; bypasses the scripted wait wrapper. */
static void yom_process_reap_raw(pid_t pid) {
    int status = 0;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) {
            break;
        }
    }
}

static int32_t yom_process_launch(const char *executable,
                                  const YomArguments *args, int mode,
                                  YomProcessChild *child) {
    char **argv = NULL;
    int stdout_pipe[2] = {-1, -1};
    int stderr_pipe[2] = {-1, -1};
    int stdin_pipe[2] = {-1, -1};
    int error_pipe[2] = {-1, -1};
    int null_descriptor = -1;
    uint64_t count = args == NULL ? 0 : args->length;
    uint64_t index;
    pid_t pid;
    child->pid = 0;
    child->stdout_read = -1;
    child->stderr_read = -1;
    child->stdin_write = -1;
    if (count > (uint64_t)(SIZE_MAX / sizeof(char *)) - 2) {
        yom_trap(6, 0, 0);
    }
    argv = (char **)yom_alloc((count + 2) * (uint64_t)sizeof(char *),
                              _Alignof(char *), 0, 0);
    argv[0] = (char *)executable;
    for (index = 0; index < count; index += 1) {
        argv[index + 1] = args->items[index];
    }
    argv[count + 1] = NULL;
    if (pipe(error_pipe) != 0) {
        goto failure;
    }
    if (mode != YOM_PROCESS_LAUNCH_INHERIT &&
        (pipe(stdout_pipe) != 0 || pipe(stderr_pipe) != 0)) {
        goto failure;
    }
    if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE && pipe(stdin_pipe) != 0) {
        goto failure;
    }
    if (yom_process_prepare_fd(&error_pipe[0]) != 0 ||
        yom_process_prepare_fd(&error_pipe[1]) != 0) {
        goto failure;
    }
    if (mode != YOM_PROCESS_LAUNCH_INHERIT &&
        (yom_process_prepare_fd(&stdout_pipe[0]) != 0 ||
         yom_process_prepare_fd(&stdout_pipe[1]) != 0 ||
         yom_process_prepare_fd(&stderr_pipe[0]) != 0 ||
         yom_process_prepare_fd(&stderr_pipe[1]) != 0)) {
        goto failure;
    }
    if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE &&
        (yom_process_prepare_fd(&stdin_pipe[0]) != 0 ||
         yom_process_prepare_fd(&stdin_pipe[1]) != 0 ||
         /* The parent write end must be nonblocking before the fork,
          * so no later pump write can ever block the owner. It is a
          * separate open file description from the child's read end. */
         yom_process_set_nonblocking(stdin_pipe[1]) != 0)) {
        goto failure;
    }
    if (mode != YOM_PROCESS_LAUNCH_INTERACTIVE) {
        null_descriptor = open("/dev/null", O_RDONLY | O_CLOEXEC);
        if (null_descriptor < 0 ||
            yom_process_prepare_fd(&null_descriptor) != 0) {
            goto failure;
        }
    }
    pid = fork();
    if (pid < 0) {
        goto failure;
    }
    if (pid == 0) {
        int saved_errno = 0;
        int stdin_source = mode == YOM_PROCESS_LAUNCH_INTERACTIVE
                               ? stdin_pipe[0]
                               : null_descriptor;
        if (dup2(stdin_source, STDIN_FILENO) < 0) {
            saved_errno = errno;
        } else if (mode != YOM_PROCESS_LAUNCH_INHERIT &&
                   dup2(stdout_pipe[1], STDOUT_FILENO) < 0) {
            saved_errno = errno;
        } else if (mode != YOM_PROCESS_LAUNCH_INHERIT &&
                   dup2(stderr_pipe[1], STDERR_FILENO) < 0) {
            saved_errno = errno;
        }
        if (saved_errno == 0) {
            if (mode != YOM_PROCESS_LAUNCH_INHERIT) {
                close(stdout_pipe[0]);
                close(stdout_pipe[1]);
                close(stderr_pipe[0]);
                close(stderr_pipe[1]);
            }
            if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE) {
                close(stdin_pipe[0]);
                close(stdin_pipe[1]);
            }
            close(error_pipe[0]);
            if (null_descriptor >= 0) {
                close(null_descriptor);
            }
            execv(executable, argv);
            saved_errno = errno;
        }
        {
            ssize_t sent;
            do {
                sent = write(error_pipe[1], &saved_errno, sizeof(saved_errno));
            } while (sent < 0 && errno == EINTR);
        }
        _exit(127);
    }
    child->pid = pid;
    if (mode != YOM_PROCESS_LAUNCH_INHERIT) {
        child->stdout_read = stdout_pipe[0];
        child->stderr_read = stderr_pipe[0];
        close(stdout_pipe[1]);
        stdout_pipe[1] = -1;
        close(stderr_pipe[1]);
        stderr_pipe[1] = -1;
    }
    if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE) {
        child->stdin_write = stdin_pipe[1];
        stdin_pipe[1] = -1;
        close(stdin_pipe[0]);
        stdin_pipe[0] = -1;
    }
    if (null_descriptor >= 0) {
        close(null_descriptor);
        null_descriptor = -1;
    }
    /* Only the child's CLOEXEC writer may keep the launch handshake open. */
    close(error_pipe[1]);
    error_pipe[1] = -1;
    {
        int launch_errno = 0;
        unsigned char *destination = (unsigned char *)&launch_errno;
        uint64_t total = 0;
        while (total < (uint64_t)sizeof(launch_errno)) {
            ssize_t got = read(error_pipe[0], destination + total,
                               sizeof(launch_errno) - total);
            if (got < 0) {
                if (errno == EINTR) {
                    continue;
                }
                kill(pid, SIGKILL);
                total = sizeof(launch_errno);
                break;
            }
            if (got == 0) {
                break;
            }
            total += (uint64_t)got;
        }
        close(error_pipe[0]);
        error_pipe[0] = -1;
        if (total != 0) {
            /* A written errno (or a torn fragment of one): the child
             * is exiting 127 without execing. Reap it here so Launch
             * leaves neither a zombie nor the pipes behind. */
            close(stdout_pipe[0]);
            stdout_pipe[0] = -1;
            close(stderr_pipe[0]);
            stderr_pipe[0] = -1;
            child->stdout_read = -1;
            child->stderr_read = -1;
            if (child->stdin_write >= 0) {
                close(child->stdin_write);
                child->stdin_write = -1;
            }
            yom_process_reap_raw(pid);
            child->pid = 0;
            goto failure;
        }
    }
    /* Capture only reads after `poll` reports data, so a failed
     * nonblocking flag (unreachable for a fresh pipe) cannot turn a
     * read into an unbounded wait for more than the available bytes;
     * the flag is still requested on every path. */
    (void)yom_process_set_nonblocking(child->stdout_read);
    (void)yom_process_set_nonblocking(child->stderr_read);
    yom_free(argv);
    return -1;
failure:
    if (stdout_pipe[0] >= 0) {
        close(stdout_pipe[0]);
    }
    if (stdout_pipe[1] >= 0) {
        close(stdout_pipe[1]);
    }
    if (stderr_pipe[0] >= 0) {
        close(stderr_pipe[0]);
    }
    if (stderr_pipe[1] >= 0) {
        close(stderr_pipe[1]);
    }
    if (stdin_pipe[0] >= 0) {
        close(stdin_pipe[0]);
    }
    if (stdin_pipe[1] >= 0) {
        close(stdin_pipe[1]);
    }
    if (error_pipe[0] >= 0) {
        close(error_pipe[0]);
    }
    if (error_pipe[1] >= 0) {
        close(error_pipe[1]);
    }
    if (null_descriptor >= 0) {
        close(null_descriptor);
    }
    yom_free(argv);
    return YOM_PROCESS_TAG_LAUNCH;
}
#else
typedef struct {
    wchar_t *data;
    uint64_t length;
    uint64_t capacity;
} YomProcessWideBuffer;

static void yom_process_wide_free(YomProcessWideBuffer *buffer) {
    yom_free(buffer->data);
    buffer->data = NULL;
    buffer->length = 0;
    buffer->capacity = 0;
}

static void yom_process_wide_reserve(YomProcessWideBuffer *buffer,
                                     uint64_t needed) {
    uint64_t capacity;
    wchar_t *data;
    if (needed <= buffer->capacity) {
        return;
    }
    capacity = buffer->capacity == 0 ? 32 : buffer->capacity;
    while (capacity < needed) {
        if (capacity > UINT64_MAX / 2) {
            yom_trap(6, 0, 0);
        }
        capacity *= 2;
    }
    if (capacity > (uint64_t)SIZE_MAX / (uint64_t)sizeof(wchar_t)) {
        yom_trap(6, 0, 0);
    }
    data = (wchar_t *)yom_alloc(capacity * (uint64_t)sizeof(wchar_t),
                                _Alignof(wchar_t), 0, 0);
    if (buffer->length > 0 && buffer->data != NULL) {
        memcpy(data, buffer->data,
               (size_t)(buffer->length * (uint64_t)sizeof(wchar_t)));
    }
    yom_free(buffer->data);
    buffer->data = data;
    buffer->capacity = capacity;
}

static void yom_process_wide_push(YomProcessWideBuffer *buffer,
                                  wchar_t unit) {
    if (buffer->length == UINT64_MAX) {
        yom_trap(6, 0, 0);
    }
    yom_process_wide_reserve(buffer, buffer->length + 1);
    buffer->data[buffer->length] = unit;
    buffer->length += 1;
}

static void yom_process_wide_push_repeated(YomProcessWideBuffer *buffer,
                                           wchar_t unit, uint64_t count) {
    uint64_t index;
    for (index = 0; index < count; index += 1) {
        yom_process_wide_push(buffer, unit);
    }
}

/* Standard command-line quoting, the inverse of the CRT's argv
 * split: quote when empty or containing whitespace or a quote, and
 * double any backslashes that precede a quote or the closing quote. */
static void yom_process_wide_push_quoted(YomProcessWideBuffer *buffer,
                                         const wchar_t *text) {
    uint64_t index;
    uint64_t backslashes = 0;
    int needs_quote = text[0] == 0;
    for (index = 0; text[index] != 0; index += 1) {
        wchar_t unit = text[index];
        if (unit == L' ' || unit == L'\t' || unit == L'\n' ||
            unit == L'\v' || unit == L'\f' || unit == L'"') {
            needs_quote = 1;
            break;
        }
    }
    if (!needs_quote) {
        for (index = 0; text[index] != 0; index += 1) {
            yom_process_wide_push(buffer, text[index]);
        }
        return;
    }
    yom_process_wide_push(buffer, L'"');
    for (index = 0; text[index] != 0; index += 1) {
        wchar_t unit = text[index];
        if (unit == L'\\') {
            backslashes += 1;
            continue;
        }
        if (unit == L'"') {
            yom_process_wide_push_repeated(buffer, L'\\',
                                           backslashes * 2 + 1);
            backslashes = 0;
            yom_process_wide_push(buffer, L'"');
            continue;
        }
        yom_process_wide_push_repeated(buffer, L'\\', backslashes);
        backslashes = 0;
        yom_process_wide_push(buffer, unit);
    }
    yom_process_wide_push_repeated(buffer, L'\\', backslashes * 2);
    yom_process_wide_push(buffer, L'"');
}

static int yom_process_append_token(YomProcessWideBuffer *line,
                                    const char *text) {
    wchar_t *wide = yom_os_utf8_to_wide(text, 0, 0);
    if (wide == NULL) {
        return -1;
    }
    yom_process_wide_push_quoted(line, wide);
    yom_free(wide);
    return 0;
}

/* A valid inheritable duplicate of one parent standard handle, for
 * streamed inheritance: the caller's own handle may be
 * non-inheritable, which CreateProcess would silently drop. */
static int yom_process_duplicate_std_handle(DWORD standard_handle,
                                            HANDLE *out_handle) {
    HANDLE source = GetStdHandle(standard_handle);
    HANDLE duplicate = NULL;
    if (source == NULL || source == INVALID_HANDLE_VALUE) {
        return -1;
    }
    if (!DuplicateHandle(GetCurrentProcess(), source, GetCurrentProcess(),
                         &duplicate, 0, FALSE, DUPLICATE_SAME_ACCESS)) {
        return -1;
    }
    if (!SetHandleInformation(duplicate, HANDLE_FLAG_INHERIT,
                               HANDLE_FLAG_INHERIT)) {
        CloseHandle(duplicate);
        return -1;
    }
    *out_handle = duplicate;
    return 0;
}

static int32_t yom_process_launch(const char *executable,
                                  const YomArguments *args, int mode,
                                  YomProcessChild *child) {
    wchar_t *wide_executable = NULL;
    YomProcessWideBuffer line;
    HANDLE stdout_read = NULL;
    HANDLE stdout_write = NULL;
    HANDLE stderr_read = NULL;
    HANDLE stderr_write = NULL;
    HANDLE stdin_pipe_read = NULL;
    HANDLE stdin_pipe_write = NULL;
    HANDLE stdin_handle = NULL;
    STARTUPINFOEXW startup;
    SIZE_T list_bytes = 0;
    HANDLE inherited[3];
    PROCESS_INFORMATION process_info;
    SECURITY_ATTRIBUTES attributes;
    int32_t failure = YOM_PROCESS_TAG_LAUNCH;
    uint64_t count = args == NULL ? 0 : args->length;
    uint64_t index;
    memset(&line, 0, sizeof(line));
    memset(&startup, 0, sizeof(startup));
    memset(&process_info, 0, sizeof(process_info));
    memset(&attributes, 0, sizeof(attributes));
    attributes.nLength = (DWORD)sizeof(attributes);
    attributes.bInheritHandle = TRUE;
    child->process = NULL;
    child->stdout_read = NULL;
    child->stderr_read = NULL;
    child->stdin_write = NULL;
    wide_executable = yom_os_utf8_to_wide(executable, 0, 0);
    if (wide_executable == NULL) {
        return YOM_PROCESS_TAG_INVALID_PATH;
    }
    if (mode == YOM_PROCESS_LAUNCH_INHERIT) {
        if (yom_process_duplicate_std_handle(STD_OUTPUT_HANDLE,
                                             &stdout_write) != 0 ||
            yom_process_duplicate_std_handle(STD_ERROR_HANDLE,
                                             &stderr_write) != 0) {
            goto failure;
        }
    } else {
        if (!CreatePipe(&stdout_read, &stdout_write, &attributes, 0) ||
            !CreatePipe(&stderr_read, &stderr_write, &attributes, 0)) {
            goto failure;
        }
        if (!SetHandleInformation(stdout_read, HANDLE_FLAG_INHERIT, 0) ||
            !SetHandleInformation(stderr_read, HANDLE_FLAG_INHERIT, 0)) {
            goto failure;
        }
    }
    if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE) {
        /* The parent keeps stdin_pipe_write (non-inheritable, and
         * not in the explicit handle list below); make it
         * nonblocking (PIPE_NOWAIT) here so no later pump WriteFile
         * can block the owner on a full pipe. The read end stays
         * inheritable for the handle list that grants it to the
         * child as its stdin, exactly like the null stdin handle. */
        DWORD pipe_mode = PIPE_NOWAIT;
        if (!CreatePipe(&stdin_pipe_read, &stdin_pipe_write, &attributes,
                        0) ||
            !SetHandleInformation(stdin_pipe_write, HANDLE_FLAG_INHERIT, 0) ||
            !SetNamedPipeHandleState(stdin_pipe_write, &pipe_mode, NULL,
                                     NULL)) {
            goto failure;
        }
        stdin_handle = stdin_pipe_read;
        stdin_pipe_read = NULL;
    } else {
        stdin_handle = CreateFileW(L"NUL", GENERIC_READ,
                                   FILE_SHARE_READ | FILE_SHARE_WRITE,
                                   &attributes, OPEN_EXISTING,
                                   FILE_ATTRIBUTE_NORMAL, NULL);
        if (stdin_handle == INVALID_HANDLE_VALUE) {
            stdin_handle = NULL;
            goto failure;
        }
    }
    if (yom_process_append_token(&line, executable) != 0) {
        failure = YOM_PROCESS_TAG_INVALID_PATH;
        goto failure;
    }
    for (index = 0; index < count; index += 1) {
        yom_process_wide_push(&line, L' ');
        if (yom_process_append_token(&line, args->items[index]) != 0) {
            failure = YOM_PROCESS_TAG_INVALID_ARGUMENT;
            goto failure;
        }
    }
    yom_process_wide_push(&line, 0);
    startup.StartupInfo.cb = (DWORD)sizeof(startup);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0] = stdin_handle;
    startup.StartupInfo.hStdOutput = inherited[1] = stdout_write;
    startup.StartupInfo.hStdError = inherited[2] = stderr_write;
    /* Do not transfer unrelated inheritable handles from the host. */
    InitializeProcThreadAttributeList(NULL, 1, 0, &list_bytes);
    if (list_bytes == 0) {
        goto failure;
    }
    startup.lpAttributeList = (LPPROC_THREAD_ATTRIBUTE_LIST)yom_alloc(
        list_bytes, _Alignof(void *), 0, 0);
    if (!InitializeProcThreadAttributeList(startup.lpAttributeList, 1, 0,
                                           &list_bytes)) {
        yom_free(startup.lpAttributeList);
        startup.lpAttributeList = NULL;
        goto failure;
    }
    if (!UpdateProcThreadAttribute(startup.lpAttributeList, 0,
                                   PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                                   inherited, sizeof(inherited), NULL, NULL) ||
        !CreateProcessW(wide_executable, line.data, NULL, NULL, TRUE,
                        EXTENDED_STARTUPINFO_PRESENT, NULL, NULL,
                        &startup.StartupInfo, &process_info)) {
        goto failure;
    }
    DeleteProcThreadAttributeList(startup.lpAttributeList);
    yom_free(startup.lpAttributeList);
    CloseHandle(process_info.hThread);
    CloseHandle(stdout_write);
    stdout_write = NULL;
    CloseHandle(stderr_write);
    stderr_write = NULL;
    CloseHandle(stdin_handle);
    stdin_handle = NULL;
    if (mode == YOM_PROCESS_LAUNCH_INTERACTIVE) {
        child->stdin_write = stdin_pipe_write;
        stdin_pipe_write = NULL;
    }
    child->process = process_info.hProcess;
    child->stdout_read = stdout_read;
    child->stderr_read = stderr_read;
    yom_free(wide_executable);
    yom_process_wide_free(&line);
    return -1;
failure:
    if (startup.lpAttributeList != NULL) {
        DeleteProcThreadAttributeList(startup.lpAttributeList);
        yom_free(startup.lpAttributeList);
    }
    if (stdout_read != NULL) {
        CloseHandle(stdout_read);
    }
    if (stdout_write != NULL) {
        CloseHandle(stdout_write);
    }
    if (stderr_read != NULL) {
        CloseHandle(stderr_read);
    }
    if (stderr_write != NULL) {
        CloseHandle(stderr_write);
    }
    if (stdin_handle != NULL) {
        CloseHandle(stdin_handle);
    }
    if (stdin_pipe_read != NULL) {
        CloseHandle(stdin_pipe_read);
    }
    if (stdin_pipe_write != NULL) {
        CloseHandle(stdin_pipe_write);
    }
    yom_free(wide_executable);
    yom_process_wide_free(&line);
    return failure;
}
#endif

/* 0 when both streams reached EOF within the cap, otherwise the
 * Capture tag (overflow or reader I/O error). Buffers are only ever
 * appended to within the cap; a crossing chunk is discarded. */
#if !defined(_MSC_VER)
static int32_t yom_process_capture(YomProcessChild *child,
                                   YomBuffer *stdout_buffer,
                                   YomBuffer *stderr_buffer,
                                   uint64_t max_bytes) {
    int done[2] = {0, 0};
    unsigned char chunk[YOM_PROCESS_READ_CHUNK_BYTES];
    while (!done[0] || !done[1]) {
        struct pollfd descriptors[2];
        int ready;
        int stream;
        descriptors[0].fd = done[0] ? -1 : child->stdout_read;
        descriptors[0].events = POLLIN;
        descriptors[0].revents = 0;
        descriptors[1].fd = done[1] ? -1 : child->stderr_read;
        descriptors[1].events = POLLIN;
        descriptors[1].revents = 0;
        do {
            ready = poll(descriptors, 2, YOM_PROCESS_POLL_TIMEOUT_MS);
        } while (ready < 0 && errno == EINTR);
        if (ready < 0) {
            return YOM_PROCESS_TAG_CAPTURE;
        }
        if (ready == 0) {
            continue;
        }
        for (stream = 0; stream < 2; stream += 1) {
            YomBuffer *buffer =
                stream == 0 ? stdout_buffer : stderr_buffer;
            int descriptor =
                stream == 0 ? child->stdout_read : child->stderr_read;
            short events = descriptors[stream].revents;
            uint64_t allowance;
            size_t wanted;
            ssize_t got;
            if (done[stream] || descriptor < 0) {
                continue;
            }
            if ((events & POLLNVAL) != 0) {
                return YOM_PROCESS_TAG_CAPTURE;
            }
            if ((events & (POLLIN | POLLHUP)) == 0) {
                if ((events & POLLERR) != 0) {
                    return YOM_PROCESS_TAG_CAPTURE;
                }
                continue;
            }
            allowance = buffer->length >= max_bytes
                            ? 1
                            : max_bytes - buffer->length + 1;
            wanted = (uint64_t)YOM_PROCESS_READ_CHUNK_BYTES > allowance
                         ? (size_t)allowance
                         : (size_t)YOM_PROCESS_READ_CHUNK_BYTES;
            got = read(descriptor, chunk, wanted);
            if (got < 0) {
                if (errno == EINTR || errno == EAGAIN) {
                    continue;
                }
                return YOM_PROCESS_TAG_CAPTURE;
            }
            if (got == 0) {
                done[stream] = 1;
                continue;
            }
            if (buffer->length + (uint64_t)got > max_bytes) {
                return YOM_PROCESS_TAG_CAPTURE;
            }
            yom_process_buffer_append(buffer, chunk, (uint64_t)got);
        }
    }
    return 0;
}
#else
static int32_t yom_process_capture(YomProcessChild *child,
                                   YomBuffer *stdout_buffer,
                                   YomBuffer *stderr_buffer,
                                   uint64_t max_bytes) {
    int done[2] = {0, 0};
    HANDLE reads[2];
    YomBuffer *buffers[2];
    unsigned char chunk[YOM_PROCESS_READ_CHUNK_BYTES];
    reads[0] = child->stdout_read;
    reads[1] = child->stderr_read;
    buffers[0] = stdout_buffer;
    buffers[1] = stderr_buffer;
    while (!done[0] || !done[1]) {
        int progressed = 0;
        int stream;
        for (stream = 0; stream < 2; stream += 1) {
            DWORD available = 0;
            DWORD got = 0;
            DWORD error;
            DWORD wanted;
            uint64_t allowance;
            BOOL read_ok;
            if (done[stream]) {
                continue;
            }
            if (!PeekNamedPipe(reads[stream], NULL, 0, NULL, &available,
                               NULL)) {
                error = GetLastError();
                if (error != ERROR_BROKEN_PIPE) {
                    return YOM_PROCESS_TAG_CAPTURE;
                }
                /* No writers remain. Let ReadFile drain any final bytes
                 * and confirm EOF rather than treating peek as a read. */
                available = (DWORD)YOM_PROCESS_READ_CHUNK_BYTES;
            }
            if (available == 0) {
                continue;
            }
            allowance = buffers[stream]->length >= max_bytes
                            ? 1
                            : max_bytes - buffers[stream]->length + 1;
            wanted = available > (DWORD)YOM_PROCESS_READ_CHUNK_BYTES
                         ? (DWORD)YOM_PROCESS_READ_CHUNK_BYTES
                         : available;
            if ((uint64_t)wanted > allowance) {
                wanted = (DWORD)allowance;
            }
            read_ok = ReadFile(reads[stream], chunk, wanted, &got, NULL);
            error = read_ok ? ERROR_SUCCESS : GetLastError();
            if (got > 0) {
                progressed = 1;
                if (buffers[stream]->length + (uint64_t)got > max_bytes) {
                    return YOM_PROCESS_TAG_CAPTURE;
                }
                yom_process_buffer_append(buffers[stream], chunk,
                                          (uint64_t)got);
            }
            if (!read_ok) {
                if (got > 0) {
                    continue;
                }
                if (error == ERROR_BROKEN_PIPE) {
                    done[stream] = 1;
                    continue;
                }
                return YOM_PROCESS_TAG_CAPTURE;
            }
            if (got == 0) {
                done[stream] = 1;
            }
        }
        if (!progressed && !(done[0] && done[1])) {
            Sleep(YOM_PROCESS_WINDOWS_IDLE_SLEEP_MS);
        }
    }
    return 0;
}
#endif

static int32_t yom_process_run_common(const char *executable,
                                      const YomArguments *args,
                                      int64_t max_bytes,
                                      int inherit_stdio,
                                      YomProcessOutput **out) {
    YomProcessChild child;
    YomBuffer *stdout_buffer;
    YomBuffer *stderr_buffer;
    int64_t termination_kind = 0;
    int64_t termination_value = 0;
    int32_t capture_status;
    int32_t wait_status;
    if (out != NULL) {
        *out = NULL;
    }
    if (out == NULL) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    capture_status = yom_process_validate_spawn(executable, args);
    if (capture_status != -1) {
        return capture_status;
    }
    if (max_bytes < 0) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    capture_status = yom_process_launch(
        executable, args,
        inherit_stdio ? YOM_PROCESS_LAUNCH_INHERIT
                      : YOM_PROCESS_LAUNCH_CAPTURE,
        &child);
    if (capture_status != -1) {
        return capture_status;
    }
    stdout_buffer = yom_buffer_new(0, 0);
    stderr_buffer = yom_buffer_new(0, 0);
    capture_status = inherit_stdio
                         ? 0
                         : yom_process_capture(&child, stdout_buffer,
                                               stderr_buffer,
                                               (uint64_t)max_bytes);
    if (capture_status == 0) {
        yom_process_close_reads(&child);
        wait_status =
            yom_process_wait_loop(&child, &termination_kind,
                                  &termination_value);
        yom_process_close_process(&child);
        if (wait_status != 0) {
            yom_buffer_drop(stdout_buffer);
            yom_buffer_drop(stderr_buffer);
            return YOM_PROCESS_TAG_WAIT;
        }
        *out = yom_process_output_new(stdout_buffer, stderr_buffer,
                                      termination_kind, termination_value,
                                      0, 0);
        return -1;
    }
    yom_process_kill_child(&child);
    yom_process_close_reads(&child);
    wait_status =
        yom_process_wait_loop(&child, &termination_kind, &termination_value);
    yom_process_close_process(&child);
    yom_buffer_drop(stdout_buffer);
    yom_buffer_drop(stderr_buffer);
    return wait_status != 0 ? YOM_PROCESS_TAG_WAIT
                            : YOM_PROCESS_TAG_CAPTURE;
}

int32_t yom_process_run(const char *executable, const YomArguments *args,
                        YomProcessOutput **out) {
    return yom_process_run_common(executable, args, INT64_MAX, 0, out);
}

int32_t yom_process_run_with_limit(const char *executable,
                                   const YomArguments *args,
                                   int64_t max_bytes,
                                   YomProcessOutput **out) {
    return yom_process_run_common(executable, args, max_bytes, 0, out);
}

int32_t yom_process_run_streamed(const char *executable,
                                 const YomArguments *args,
                                 YomProcessOutput **out) {
    return yom_process_run_common(executable, args, INT64_MAX, 1, out);
}

YomBuffer *yom_process_stdout(const YomProcessOutput *output, int64_t line,
                              int64_t column) {
    return yom_process_output_stdout(output, line, column);
}

YomBuffer *yom_process_stderr(const YomProcessOutput *output, int64_t line,
                              int64_t column) {
    return yom_process_output_stderr(output, line, column);
}

int32_t yom_process_status(const YomProcessOutput *output,
                           int64_t *detail) {
    if (detail != NULL) {
        *detail = output == NULL ? 0 : output->termination_value;
    }
    return output == NULL ? -1 : (int32_t)output->termination_kind;
}

/*
 * Interactive child process adapter (ADR-031). One `YomChild` owns
 * the direct child launched in interactive mode, both captured
 * output pipes, the parent stdin write end, and the two latest
 * output chunks. It is a handle value like `YomProcessOutput`: no
 * integer or raw buffer can stand in for it, there is no clone
 * operation, and `yom_child_drop` is the only release.
 *
 * The public operations follow the ADR-031 descriptor order.
 * Result operations return -1 on success or the exact nonnegative
 * ProcessError tag (InvalidPath 0, InvalidArgument 1, Launch 2,
 * Capture 3, Wait 4); every explicit output pointer (the spawn
 * child, the pump accepted count, the finish/cancel kind and
 * detail) is zeroed on entry when present, so an error never
 * exposes a stale value. Boolean queries return 0/1 and never
 * touch the OS: `exited` reports exit state already observed by a
 * pump or a final wait, `done` additionally requires both output
 * EOFs to have been observed, and `stdin_closed` reports an
 * explicit close, a broken pipe discovered by a write, or a
 * successful finalization. A NULL child reads as false for every
 * query and as empty chunks (NULL) for the accessors, mirroring
 * the `YomProcessOutput` helpers.
 *
 * `yom_process_pump` is one duplex step on the single owner
 * thread. Offset and timeout validation (offset inside
 * 0..length, timeout at least -1) and the finalized check run
 * before any I/O or chunk replacement, so a rejected pump leaves
 * the latest chunks untouched. A live pump first replaces both
 * chunks with fresh empty buffers (allocation coordinates 0, 0),
 * then, per step, attempts each output read at most once (at most
 * 64 KiB per stream), polls the direct child for an exit
 * transition, and attempts at most one stdin write of at most
 * 64 KiB from `offset`. It returns on any progress (bytes read,
 * bytes accepted, an EOF transition, an exit transition, or a
 * stdin close transition), on timeout expiry (0 is a single
 * poll), or immediately with 0 accepted when the child is
 * already drained. Timeout -1 waits in slices until progress or
 * a transition; a positive timeout waits until its deadline.
 * At the end of the input or on a closed stdin the write attempt
 * is skipped (0 accepted) and the step only drains. A broken
 * stdin pipe (EPIPE / ERROR_BROKEN_PIPE) marks stdin closed and
 * is not a Capture error, so final output is never lost to it.
 * A reader failure is recorded sticky and the step still polls
 * exit status before returning: a status failure there is Wait
 * and beats Capture, and no stdin write is attempted on an error
 * step. No step retains bytes beyond the two replacement chunks: there
 * is no hidden queue and no cumulative ceiling, and the caller
 * consumes independent chunk copies before pumping again.
 *
 * Writes never block the owner. Linux runs the write end
 * O_NONBLOCK from launch and masks SIGPIPE around each write
 * (restoring the caller's mask afterwards), so a dead reader is
 * reported as EPIPE instead of killing the host process.
 * Windows puts the stdin write handle in PIPE_NOWAIT mode at
 * launch with SetNamedPipeHandleState, so WriteFile returns at
 * once; a busy pipe retries within the same attempt at halved
 * sizes down to one byte and then reports 0 accepted. Reads use
 * the established poll (Linux) and PeekNamedPipe (Windows)
 * shapes, so neither output can block while the other fills.
 *
 * Exit observation differs only in where the reap happens: a
 * Linux WNOHANG poll reaps and caches the termination, while a
 * Windows zero-timeout wait observes the exit and the blocking
 * wait wrapper in finish/cancel/drop performs the final wait.
 * `finish` requires `done` (a premature finish is
 * InvalidArgument and changes nothing); `cancel` closes stdin
 * and the read ends, terminates only the direct child, and
 * waits. Both return the cached termination once on success,
 * after which every flag reads true, the chunks keep the most
 * recent pump's bytes, and every mutating call is
 * InvalidArgument. A wait failure beats a capture failure: when
 * a finalization fails with Wait the outputs stay zeroed and
 * the child is not finalized, so the caller retains cleanup
 * responsibility and may retry finish/cancel or drop; a capture
 * failure recorded by an earlier pump likewise keeps the child
 * unfinalized after a Capture return. `yom_child_drop` is the
 * infallible release: before finalization it closes the owned
 * pipes, kills a still-live direct child best effort, waits out
 * an unreaped child once, and ignores cleanup errors; after
 * finalization it only frees the chunk buffers and the container.
 * Allocation accounting mirrors the sealed storage: the child
 * container is one tracked allocation and each chunk buffer is
 * one container plus its data array once nonempty, so a live
 * child holds 3 to 5 allocations and every drop balances them.
 */
struct YomChild {
    YomProcessChild core;
    YomBuffer *stdout_chunk;
    YomBuffer *stderr_chunk;
    int32_t stdin_closed;
    int32_t stdout_eof;
    int32_t stderr_eof;
    int32_t exited;
    int32_t reaped;
    int32_t finalized;
    int32_t capture_failed;
    int32_t termination_kind;
    int64_t termination_value;
};

static int yom_child_is_done(const YomChild *child) {
    return child->exited && child->stdout_eof && child->stderr_eof;
}

static void yom_child_replace_chunks(YomChild *child) {
    YomBuffer *stdout_chunk = yom_buffer_new(0, 0);
    YomBuffer *stderr_chunk = yom_buffer_new(0, 0);
    yom_buffer_drop(child->stdout_chunk);
    yom_buffer_drop(child->stderr_chunk);
    child->stdout_chunk = stdout_chunk;
    child->stderr_chunk = stderr_chunk;
}

/* Forget the parent stdin write end. The handle slot is always
 * cleared and the closed flag always set; the result only reports
 * whether the close call itself failed. */
static int32_t yom_child_close_stdin_pipe(YomChild *child) {
    int32_t result = 0;
#if defined(_MSC_VER)
    if (child->core.stdin_write != NULL) {
        if (!CloseHandle(child->core.stdin_write)) {
            result = -1;
        }
        child->core.stdin_write = NULL;
    }
#else
    if (child->core.stdin_write >= 0) {
        if (close(child->core.stdin_write) != 0) {
            result = -1;
        }
        child->core.stdin_write = -1;
    }
#endif
    child->stdin_closed = 1;
    return result;
}

/* 0 with *transition set only on the newly observed exit, or the
 * Wait tag on a permanent status failure. */
static int32_t yom_child_poll_exit(YomChild *child, int *transition) {
    *transition = 0;
    if (child->exited) {
        return 0;
    }
#if defined(YOM_PROCESS_TEST_WAIT_INJECTION)
    if (yom_process_test_wait_script == 3 &&
        !yom_process_test_wait_script_consumed) {
        yom_process_test_wait_script_consumed = 1;
        return YOM_PROCESS_TAG_WAIT;
    }
#endif
#if defined(_MSC_VER)
    {
        DWORD waited;
        DWORD exit_code = 0;
        if (child->core.process == NULL) {
            return 0;
        }
        waited = WaitForSingleObject(child->core.process, 0);
        if (waited == WAIT_TIMEOUT) {
            return 0;
        }
        if (waited != WAIT_OBJECT_0 ||
            !GetExitCodeProcess(child->core.process, &exit_code)) {
            return YOM_PROCESS_TAG_WAIT;
        }
        child->termination_kind = 0;
        child->termination_value = (int64_t)(uint64_t)exit_code;
    }
#else
    {
        int status = 0;
        pid_t waited;
        if (child->core.pid <= 0) {
            return 0;
        }
        waited = waitpid(child->core.pid, &status, WNOHANG);
        if (waited == 0) {
            return 0;
        }
        if (waited < 0) {
            return errno == EINTR ? 0 : YOM_PROCESS_TAG_WAIT;
        }
        if (waited != child->core.pid) {
            return YOM_PROCESS_TAG_WAIT;
        }
        if (WIFEXITED(status)) {
            child->termination_kind = 0;
            child->termination_value = (int64_t)WEXITSTATUS(status);
        } else if (WIFSIGNALED(status)) {
            child->termination_kind = 1;
            child->termination_value = (int64_t)WTERMSIG(status);
        } else {
            return YOM_PROCESS_TAG_WAIT;
        }
        /* The WNOHANG poll itself is the Linux reap. */
        child->reaped = 1;
    }
#endif
    child->exited = 1;
    *transition = 1;
    return 0;
}

static int32_t yom_child_wait_reaped(YomChild *child) {
    int64_t kind = 0;
    int64_t value = 0;
    if (child->reaped) {
        return 0;
    }
    if (yom_process_wait_loop(&child->core, &kind, &value) != 0) {
        return YOM_PROCESS_TAG_WAIT;
    }
    child->reaped = 1;
    child->exited = 1;
    child->termination_kind = (int32_t)kind;
    child->termination_value = value;
    return 0;
}

#if !defined(_MSC_VER)
/* One nonblocking stdin write attempt: 0 accepted count stored
 * (0 when the pipe is full), 1 when the pipe is broken (stdin is
 * now marked closed), or the Capture tag on any other failure. */
static int32_t yom_child_write_stdin(YomChild *child,
                                     const unsigned char *data,
                                     uint64_t length, uint64_t *accepted) {
    uint64_t wanted =
        length > (uint64_t)YOM_PROCESS_READ_CHUNK_BYTES
            ? (uint64_t)YOM_PROCESS_READ_CHUNK_BYTES
            : length;
    sigset_t mask;
    sigset_t previous;
    sigset_t pending;
    ssize_t written;
    int saved_errno = 0;
    *accepted = 0;
    if (length == 0) {
        return 0;
    }
    (void)sigemptyset(&previous);
    if (sigemptyset(&mask) != 0 || sigaddset(&mask, SIGPIPE) != 0 ||
        sigprocmask(SIG_BLOCK, &mask, &previous) != 0) {
        child->capture_failed = 1;
        return YOM_PROCESS_TAG_CAPTURE;
    }
    if (sigpending(&pending) != 0) {
        (void)sigprocmask(SIG_SETMASK, &previous, NULL);
        child->capture_failed = 1;
        return YOM_PROCESS_TAG_CAPTURE;
    }
    do {
        written = write(child->core.stdin_write, data, (size_t)wanted);
    } while (written < 0 && errno == EINTR);
    if (written < 0) {
        saved_errno = errno;
    }
    /* Restoring an unblocked mask delivers a pending SIGPIPE immediately.
     * Consume only a new signal, never one pending on entry. A short
     * write may also generate SIGPIPE if the reader closes mid-write. */
    if (written < (ssize_t)wanted && sigismember(&pending, SIGPIPE) == 0) {
        const struct timespec zero = {0, 0};
        while (sigtimedwait(&mask, NULL, &zero) < 0 && errno == EINTR) {
        }
    }
    (void)sigprocmask(SIG_SETMASK, &previous, NULL);
    if (written >= 0) {
        *accepted = (uint64_t)written;
        return 0;
    }
    if (saved_errno == EAGAIN || saved_errno == EWOULDBLOCK) {
        return 0;
    }
    if (saved_errno == EPIPE) {
        (void)yom_child_close_stdin_pipe(child);
        return 1;
    }
    child->capture_failed = 1;
    return YOM_PROCESS_TAG_CAPTURE;
}
#else
/* Windows twin of the helper above. The write handle has been in
 * PIPE_NOWAIT mode since launch, so WriteFile returns at once; a
 * busy pipe halves the request within this same attempt (down to
 * one byte) before reporting 0 accepted. */
static int32_t yom_child_write_stdin(YomChild *child,
                                     const unsigned char *data,
                                     uint64_t length, uint64_t *accepted) {
    uint64_t wanted =
        length > (uint64_t)YOM_PROCESS_READ_CHUNK_BYTES
            ? (uint64_t)YOM_PROCESS_READ_CHUNK_BYTES
            : length;
    *accepted = 0;
    while (wanted > 0) {
        DWORD written = 0;
        DWORD error = ERROR_SUCCESS;
        BOOL ok = WriteFile(child->core.stdin_write, data, (DWORD)wanted,
                            &written, NULL);
        if (!ok) {
            error = GetLastError();
        }
        if (written > 0) {
            *accepted = (uint64_t)written;
            if (!ok && (error == ERROR_BROKEN_PIPE ||
                        error == ERROR_NO_DATA ||
                        error == ERROR_PIPE_NOT_CONNECTED)) {
                (void)yom_child_close_stdin_pipe(child);
                return 1;
            }
            return 0;
        }
        if (ok) {
            return 0;
        }
        if (error == ERROR_BROKEN_PIPE || error == ERROR_NO_DATA ||
            error == ERROR_PIPE_NOT_CONNECTED) {
            (void)yom_child_close_stdin_pipe(child);
            return 1;
        }
        if (error == ERROR_PIPE_BUSY || error == ERROR_NOT_READY) {
            if (wanted <= 1) {
                return 0;
            }
            wanted /= 2;
            continue;
        }
        child->capture_failed = 1;
        return YOM_PROCESS_TAG_CAPTURE;
    }
    return 0;
}
#endif

#if !defined(_MSC_VER)
static int32_t yom_child_pump_step(YomChild *child, const YomBuffer *input,
                                   int64_t offset, int64_t timeout_ms,
                                   int64_t *out) {
    /* Positive timeouts are budgeted in elapsed milliseconds, never
     * as an absolute nanosecond deadline: timeout_ms may be as
     * large as INT64_MAX, where deadline = start + timeout * 1e6
     * would overflow and any INT64_MAX sentinel would be ambiguous
     * with a real deadline. Elapsed time is recomputed from the
     * monotonic start at every slice, including after EINTR. */
    int64_t start_ns = 0;
    uint64_t budget_ms = 0;
    unsigned char chunk[YOM_PROCESS_READ_CHUNK_BYTES];
    if (timeout_ms > 0) {
        budget_ms = (uint64_t)timeout_ms;
        start_ns = yom_monotonic_ns(0, 0);
    }
    for (;;) {
        struct pollfd descriptors[3];
        uint64_t remaining = input->length - (uint64_t)offset;
        int32_t slice_ms;
        int ready;
        int stream;
        int progressed = 0;
        int read_error = 0;
        int transition = 0;
        int32_t exit_status;
        descriptors[0].fd =
            child->stdout_eof || child->core.stdout_read < 0
                ? -1
                : child->core.stdout_read;
        descriptors[0].events = POLLIN;
        descriptors[0].revents = 0;
        descriptors[1].fd =
            child->stderr_eof || child->core.stderr_read < 0
                ? -1
                : child->core.stderr_read;
        descriptors[1].events = POLLIN;
        descriptors[1].revents = 0;
        descriptors[2].fd = !child->stdin_closed &&
                                    child->core.stdin_write >= 0 &&
                                    remaining > 0
                                ? child->core.stdin_write
                                : -1;
        descriptors[2].events = POLLOUT;
        descriptors[2].revents = 0;
        if (timeout_ms == 0) {
            slice_ms = 0;
        } else if (timeout_ms < 0) {
            slice_ms = YOM_PROCESS_POLL_TIMEOUT_MS;
        } else {
            int64_t now_ns = yom_monotonic_ns(0, 0);
            uint64_t elapsed_ms =
                now_ns > start_ns
                    ? (uint64_t)((now_ns - start_ns) / 1000000LL)
                    : 0;
            uint64_t remaining_ms =
                elapsed_ms >= budget_ms ? 0 : budget_ms - elapsed_ms;
            slice_ms =
                remaining_ms > (uint64_t)YOM_PROCESS_POLL_TIMEOUT_MS
                    ? YOM_PROCESS_POLL_TIMEOUT_MS
                    : (int32_t)remaining_ms;
        }
        ready = poll(descriptors, 3, (int)slice_ms);
        if (ready < 0 && errno == EINTR) {
            /* Revents are unspecified after EINTR: treat this pass
             * as no readiness (the exit poll below still runs) and
             * let the loop top recompute the slice from elapsed
             * time instead of restarting a full slice. */
            ready = 0;
        } else if (ready < 0) {
            child->capture_failed = 1;
            *out = 0;
            return YOM_PROCESS_TAG_CAPTURE;
        }
        if (yom_child_test_reader_error_once() != 0) {
            read_error = 1;
        }
        if (ready > 0) {
            for (stream = 0; stream < 2; stream += 1) {
                YomBuffer *buffer =
                    stream == 0 ? child->stdout_chunk : child->stderr_chunk;
                int descriptor = stream == 0 ? child->core.stdout_read
                                             : child->core.stderr_read;
                short events = descriptors[stream].revents;
                ssize_t got;
                if (descriptor < 0) {
                    continue;
                }
                if ((events & POLLNVAL) != 0) {
                    read_error = 1;
                    continue;
                }
                if ((events & (POLLIN | POLLHUP | POLLERR)) == 0) {
                    continue;
                }
                got = read(descriptor, chunk, sizeof(chunk));
                if (got > 0) {
                    yom_process_buffer_append(buffer, chunk, (uint64_t)got);
                    progressed = 1;
                    continue;
                }
                if (got == 0) {
                    if (stream == 0) {
                        child->stdout_eof = 1;
                    } else {
                        child->stderr_eof = 1;
                    }
                    progressed = 1;
                    continue;
                }
                if (errno != EINTR && errno != EAGAIN &&
                    errno != EWOULDBLOCK) {
                    read_error = 1;
                }
            }
        }
        /* Poll status even after a reader failure: a status
         * failure is Wait and beats Capture, with the reader
         * failure recorded sticky for finalization. No stdin
         * write is attempted on either error path below. */
        exit_status = yom_child_poll_exit(child, &transition);
        if (exit_status != 0) {
            if (read_error) {
                child->capture_failed = 1;
            }
            *out = 0;
            return exit_status;
        }
        if (read_error) {
            child->capture_failed = 1;
            *out = 0;
            return YOM_PROCESS_TAG_CAPTURE;
        }
        if (transition) {
            progressed = 1;
        }
        if (descriptors[2].fd >= 0 && ready > 0 &&
            (descriptors[2].revents & POLLNVAL) != 0) {
            child->capture_failed = 1;
            *out = 0;
            return YOM_PROCESS_TAG_CAPTURE;
        }
        if (descriptors[2].fd >= 0 && ready > 0 &&
            (descriptors[2].revents & (POLLOUT | POLLERR | POLLHUP)) != 0) {
            uint64_t accepted = 0;
            int32_t write_status = yom_child_write_stdin(
                child, input->data + (uint64_t)offset, remaining, &accepted);
            if (write_status == YOM_PROCESS_TAG_CAPTURE) {
                *out = 0;
                return YOM_PROCESS_TAG_CAPTURE;
            }
            if (accepted > 0) {
                *out = (int64_t)accepted;
                progressed = 1;
            }
            if (write_status == 1) {
                progressed = 1;
            }
        }
        if (progressed) {
            return -1;
        }
        if (timeout_ms == 0) {
            return -1;
        }
        if (timeout_ms > 0) {
            int64_t now_ns = yom_monotonic_ns(0, 0);
            uint64_t elapsed_ms =
                now_ns > start_ns
                    ? (uint64_t)((now_ns - start_ns) / 1000000LL)
                    : 0;
            if (elapsed_ms >= budget_ms) {
                return -1;
            }
        }
    }
}
#else
static int32_t yom_child_pump_step(YomChild *child, const YomBuffer *input,
                                   int64_t offset, int64_t timeout_ms,
                                   int64_t *out) {
    uint64_t start_tick = timeout_ms > 0 ? (uint64_t)GetTickCount64() : 0;
    unsigned char chunk[YOM_PROCESS_READ_CHUNK_BYTES];
    for (;;) {
        uint64_t remaining = input->length - (uint64_t)offset;
        int progressed = 0;
        int read_error = 0;
        int stream;
        int transition = 0;
        int32_t exit_status;
        HANDLE reads[2];
        YomBuffer *buffers[2];
        reads[0] = child->core.stdout_read;
        reads[1] = child->core.stderr_read;
        buffers[0] = child->stdout_chunk;
        buffers[1] = child->stderr_chunk;
        if (yom_child_test_reader_error_once() != 0) {
            read_error = 1;
        }
        for (stream = 0; stream < 2; stream += 1) {
            DWORD available = 0;
            DWORD got = 0;
            DWORD error;
            DWORD wanted;
            BOOL read_ok;
            if ((stream == 0 ? child->stdout_eof : child->stderr_eof) ||
                reads[stream] == NULL) {
                continue;
            }
            if (!PeekNamedPipe(reads[stream], NULL, 0, NULL, &available,
                               NULL)) {
                error = GetLastError();
                if (error != ERROR_BROKEN_PIPE) {
                    read_error = 1;
                    continue;
                }
                /* No writers remain: drain any final bytes and let
                 * the read confirm EOF, as in the capture loop. */
                available = (DWORD)YOM_PROCESS_READ_CHUNK_BYTES;
            }
            if (available == 0) {
                continue;
            }
            wanted = available > (DWORD)YOM_PROCESS_READ_CHUNK_BYTES
                         ? (DWORD)YOM_PROCESS_READ_CHUNK_BYTES
                         : available;
            read_ok = ReadFile(reads[stream], chunk, wanted, &got, NULL);
            error = read_ok ? ERROR_SUCCESS : GetLastError();
            if (got > 0) {
                yom_process_buffer_append(buffers[stream], chunk,
                                          (uint64_t)got);
                progressed = 1;
            }
            if (!read_ok) {
                if (got > 0) {
                    continue;
                }
                if (error == ERROR_BROKEN_PIPE) {
                    if (stream == 0) {
                        child->stdout_eof = 1;
                    } else {
                        child->stderr_eof = 1;
                    }
                    progressed = 1;
                } else {
                    read_error = 1;
                }
                continue;
            }
            if (got == 0) {
                if (stream == 0) {
                    child->stdout_eof = 1;
                } else {
                    child->stderr_eof = 1;
                }
                progressed = 1;
            }
        }
        /* Poll status even after a reader failure: a status
         * failure is Wait and beats Capture, with the reader
         * failure recorded sticky for finalization. No stdin
         * write is attempted on either error path below. */
        exit_status = yom_child_poll_exit(child, &transition);
        if (exit_status != 0) {
            if (read_error) {
                child->capture_failed = 1;
            }
            *out = 0;
            return exit_status;
        }
        if (read_error) {
            child->capture_failed = 1;
            *out = 0;
            return YOM_PROCESS_TAG_CAPTURE;
        }
        if (transition) {
            progressed = 1;
        }
        if (!child->stdin_closed && child->core.stdin_write != NULL &&
            remaining > 0) {
            uint64_t accepted = 0;
            int32_t write_status = yom_child_write_stdin(
                child, input->data + (uint64_t)offset, remaining, &accepted);
            if (write_status == YOM_PROCESS_TAG_CAPTURE) {
                *out = 0;
                return YOM_PROCESS_TAG_CAPTURE;
            }
            if (accepted > 0) {
                *out = (int64_t)accepted;
                progressed = 1;
            }
            if (write_status == 1) {
                progressed = 1;
            }
        }
        if (progressed) {
            return -1;
        }
        if (timeout_ms == 0) {
            return -1;
        }
        if (timeout_ms > 0) {
            uint64_t elapsed = (uint64_t)GetTickCount64() - start_tick;
            uint64_t limit = (uint64_t)timeout_ms;
            if (elapsed >= limit) {
                return -1;
            }
            Sleep(limit - elapsed >
                          (uint64_t)YOM_PROCESS_WINDOWS_IDLE_SLEEP_MS
                      ? (DWORD)YOM_PROCESS_WINDOWS_IDLE_SLEEP_MS
                      : (DWORD)(limit - elapsed));
        } else {
            Sleep(YOM_PROCESS_WINDOWS_IDLE_SLEEP_MS);
        }
    }
}
#endif

/* Shared finish/cancel tail: close stdin, (cancel only) terminate
 * the direct child and close the read ends, then wait. A wait
 * failure returns Wait before any capture failure is reported;
 * neither failure finalizes the child. On success the pipes and
 * the process handle are released and only local storage remains
 * for the drop. */
static int32_t yom_child_finalize(YomChild *child, int cancel,
                                  int32_t *kind_out, int64_t *detail_out) {
    int32_t io_failed = child->capture_failed;
    if (yom_child_close_stdin_pipe(child) != 0) {
        io_failed = 1;
    }
    if (cancel) {
        if (!child->exited) {
            yom_process_kill_child(&child->core);
        }
        yom_process_close_reads(&child->core);
        child->stdout_eof = 1;
        child->stderr_eof = 1;
    } else {
        yom_process_close_reads(&child->core);
    }
    if (yom_child_wait_reaped(child) != 0) {
        return YOM_PROCESS_TAG_WAIT;
    }
    if (io_failed) {
        child->capture_failed = 1;
        return YOM_PROCESS_TAG_CAPTURE;
    }
    child->finalized = 1;
    child->stdin_closed = 1;
    child->exited = 1;
    child->stdout_eof = 1;
    child->stderr_eof = 1;
#if defined(_MSC_VER)
    if (child->core.process != NULL) {
        CloseHandle(child->core.process);
        child->core.process = NULL;
    }
#endif
    *kind_out = child->termination_kind;
    *detail_out = child->termination_value;
    return -1;
}

int32_t yom_process_spawn(const char *executable, const YomArguments *args,
                          YomChild **out) {
    YomProcessChild core;
    YomChild *child;
    int32_t status;
    if (out != NULL) {
        *out = NULL;
    }
    if (out == NULL) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    status = yom_process_validate_spawn(executable, args);
    if (status != -1) {
        return status;
    }
    status = yom_process_launch(executable, args,
                                YOM_PROCESS_LAUNCH_INTERACTIVE, &core);
    if (status != -1) {
        return status;
    }
    child = (YomChild *)yom_alloc(sizeof(YomChild), _Alignof(YomChild), 0,
                                  0);
    child->core = core;
    child->stdout_chunk = yom_buffer_new(0, 0);
    child->stderr_chunk = yom_buffer_new(0, 0);
    *out = child;
    return -1;
}

/* Compiler entry points take managed handles. Direct C clients of the raw
 * OS functions above pass ordinary terminated names, without a prefix. */
int64_t yom_env_get_string(const char *name, char **out, int64_t line, int64_t column) {
    return yom_env_get(yom_os_name(name), out, line, column);
}

int64_t yom_fs_read_bytes_string(const char *path, int64_t limit, YomBuffer **out,
                                 int64_t line, int64_t column) {
    unsigned char *data = NULL;
    uint64_t length = 0;
    int64_t status;
    YomBuffer *buffer;
    if (!out) return 5;
    *out = NULL;
    if (limit < 0) return 4;
    path = yom_os_name(path);
    if (!path || !*path || !yom_os_valid_borrowed(path)) return 0;
    status = yom_os_read_bytes(path, limit, &data, &length, line, column);
    if (status != -1) return status;
    /* The engine transfers one allocation even on empty success. Expose
     * only initialized bytes, never the probe slot or allocation slack. */
    buffer = yom_buffer_new(line, column);
    buffer->data = data;
    buffer->length = buffer->capacity = length;
    *out = buffer;
    return -1;
}

int64_t yom_fs_write_bytes_string(const char *path, const YomBuffer *data,
                                  int64_t line, int64_t column) {
    path = yom_os_name(path);
    if (!path || !*path || !yom_os_valid_borrowed(path)) return 0;
    yom_buffer_check_range(data, 0, 0, line, column);
    return yom_os_write_bytes(path, data->data, data->length, line, column);
}

int64_t yom_fs_read_text_string(const char *path, char **out, int64_t line, int64_t column) {
    return yom_fs_read_text(yom_os_name(path), out, line, column);
}

int64_t yom_fs_write_text_string(const char *path, const char *text, int64_t line, int64_t column) {
    return yom_fs_write_bytes_checked(yom_os_name(path), text,
                                      (uint64_t)yom_string_len(text), line, column);
}

int32_t yom_process_run_string(const char *exe, const YomArguments *args, YomProcessOutput **out) {
    return yom_process_run(yom_os_name(exe), args, out);
}

int32_t yom_process_run_with_limit_string(const char *exe, const YomArguments *args,
                                         int64_t limit, YomProcessOutput **out) {
    return yom_process_run_with_limit(yom_os_name(exe), args, limit, out);
}

int32_t yom_process_run_streamed_string(const char *exe, const YomArguments *args,
                                       YomProcessOutput **out) {
    return yom_process_run_streamed(yom_os_name(exe), args, out);
}

int32_t yom_process_spawn_string(const char *exe, const YomArguments *args, YomChild **out) {
    return yom_process_spawn(yom_os_name(exe), args, out);
}

int32_t yom_process_pump(YomChild *child, const YomBuffer *input,
                         int64_t offset, int64_t timeout_ms, int64_t *out) {
    if (out != NULL) {
        *out = 0;
    }
    if (child == NULL || input == NULL || out == NULL || child->finalized ||
        timeout_ms < -1 || offset < 0 ||
        (uint64_t)offset > input->length) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    yom_child_replace_chunks(child);
    if (yom_child_is_done(child)) {
        return -1;
    }
    return yom_child_pump_step(child, input, offset, timeout_ms, out);
}

YomBuffer *yom_process_stdout_chunk(const YomChild *child, int64_t line,
                                    int64_t column) {
    YomBuffer *copy;
    if (child == NULL) {
        return NULL;
    }
    copy = yom_buffer_clone(child->stdout_chunk, line, column);
    return copy != NULL ? copy : yom_buffer_new(line, column);
}

YomBuffer *yom_process_stderr_chunk(const YomChild *child, int64_t line,
                                    int64_t column) {
    YomBuffer *copy;
    if (child == NULL) {
        return NULL;
    }
    copy = yom_buffer_clone(child->stderr_chunk, line, column);
    return copy != NULL ? copy : yom_buffer_new(line, column);
}

int32_t yom_process_close_stdin(YomChild *child) {
    if (child == NULL || child->finalized) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    if (yom_child_close_stdin_pipe(child) != 0) {
        child->capture_failed = 1;
        return YOM_PROCESS_TAG_CAPTURE;
    }
    return -1;
}

int32_t yom_process_exited(const YomChild *child) {
    return child != NULL && child->exited ? 1 : 0;
}

int32_t yom_process_done(const YomChild *child) {
    return child != NULL && yom_child_is_done(child) ? 1 : 0;
}

int32_t yom_process_finish(YomChild *child, int32_t *kind_out,
                           int64_t *detail_out) {
    if (kind_out != NULL) {
        *kind_out = 0;
    }
    if (detail_out != NULL) {
        *detail_out = 0;
    }
    if (child == NULL || kind_out == NULL || detail_out == NULL ||
        child->finalized || !yom_child_is_done(child)) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    return yom_child_finalize(child, 0, kind_out, detail_out);
}

int32_t yom_process_cancel(YomChild *child, int32_t *kind_out,
                           int64_t *detail_out) {
    if (kind_out != NULL) {
        *kind_out = 0;
    }
    if (detail_out != NULL) {
        *detail_out = 0;
    }
    if (child == NULL || kind_out == NULL || detail_out == NULL ||
        child->finalized) {
        return YOM_PROCESS_TAG_INVALID_ARGUMENT;
    }
    return yom_child_finalize(child, 1, kind_out, detail_out);
}

int32_t yom_process_stdin_closed(const YomChild *child) {
    return child != NULL && child->stdin_closed ? 1 : 0;
}

void yom_child_drop(YomChild *child) {
    if (child == NULL) {
        return;
    }
    if (!child->finalized) {
        (void)yom_child_close_stdin_pipe(child);
        if (!child->exited) {
            yom_process_kill_child(&child->core);
        }
        yom_process_close_reads(&child->core);
        (void)yom_child_wait_reaped(child);
#if defined(_MSC_VER)
        if (child->core.process != NULL) {
            CloseHandle(child->core.process);
            child->core.process = NULL;
        }
#endif
    }
    yom_buffer_drop(child->stdout_chunk);
    yom_buffer_drop(child->stderr_chunk);
    yom_free(child);
}
