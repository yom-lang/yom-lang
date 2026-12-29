/*
 * Minimal C runtime shim for native Yom programs (Phase 1).
 *
 * ABI invariants (versioned internal C ABI, see docs/RUNTIME.md and
 * docs/ADR-004.md):
 *   - All arguments are plain integer/float scalars or a NUL-terminated
 *     function-name string emitted by yom-codegen.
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
 *     NUL-terminated UTF-8 strings (Yom strings never contain an
 *     embedded NUL) and int64 caller coordinates for allocation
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

int64_t yom_write_stream(const char *text, int64_t diagnostic) {
    FILE *stream = diagnostic ? stderr : stdout;
    size_t length = strlen(text);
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

/* Phase 2 owned string helpers. Strings are NUL-terminated char payloads. */
char *yom_string_new(const char *data, uint64_t len, int64_t line,
                     int64_t column) {
    char *result = (char *)yom_alloc(len + 1, 1, line, column);
    if (len > 0 && data != NULL) {
        memcpy(result, data, (size_t)len);
    }
    result[len] = '\0';
    return result;
}

void yom_string_drop(char *string) {
    yom_free(string);
}

char *yom_string_clone(const char *string, int64_t line, int64_t column) {
    if (string == NULL) {
        return NULL;
    }
    return yom_string_new(string, (uint64_t)strlen(string), line, column);
}

char *yom_string_concat(const char *left, const char *right, int64_t line,
                        int64_t column) {
    uint64_t left_len = left == NULL ? 0 : (uint64_t)strlen(left);
    uint64_t right_len = right == NULL ? 0 : (uint64_t)strlen(right);
    if (left_len > SIZE_MAX - right_len - 1) {
        yom_trap(6, line, column);
    }
    uint64_t total = left_len + right_len;
    char *result = (char *)yom_alloc(total + 1, 1, line, column);
    if (left_len > 0) {
        memcpy(result, left, (size_t)left_len);
    }
    if (right_len > 0) {
        memcpy(result + left_len, right, (size_t)right_len);
    }
    result[total] = '\0';
    return result;
}

int64_t yom_string_len(const char *string) {
    return string == NULL ? 0 : (int64_t)strlen(string);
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
 * (plus an embedded-NUL check) is validated before any string exists.
 * On MSVC this relies on yom_runtime_init having set stdin to binary
 * mode first, so CRLF arrives as data for the rule above and byte
 * 0x1A is not translated to EOF by the CRT.
 */
static int yom_valid_utf8_payload(const unsigned char *data, uint64_t len) {
    uint64_t i = 0;
    while (i < len) {
        unsigned char b0 = data[i];
        if (b0 == 0) {
            return 0;
        }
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
 * `yom_buffer_get`. Strings are NUL-terminated and never contain an
 * embedded NUL (validated at construction), so `strlen` is the byte
 * length.
 */
uint64_t yom_string_byte_at(const char *string, int64_t index, int64_t line,
                            int64_t column) {
    if (string == NULL || index < 0 ||
        (uint64_t)index >= (uint64_t)strlen(string)) {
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
 * construction and never contains an embedded NUL (so `strlen` is
 * the byte length).
 */
char *yom_string_slice(const char *string, int64_t start, int64_t end,
                       int64_t line, int64_t column) {
    if (string == NULL) {
        yom_trap(5, line, column);
    }
    uint64_t length = (uint64_t)strlen(string);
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

YomBuffer *yom_encode_utf8(const char *text, int64_t line, int64_t column) {
    if (text == NULL) {
        yom_trap(5, line, column);
    }
    YomBuffer *buffer = yom_buffer_new(line, column);
    size_t length = strlen(text);
    if (length) {
        yom_buffer_reserve(buffer, length, line, column);
        memcpy(buffer->data, text, length);
        buffer->length = length;
    }
    return buffer;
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
 * UTF-8, no embedded NUL, NUL-terminated). `YomProcessOutput` is one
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
 * kind 6 = Arguments leaf and kind 7 = ProcessOutput leaf (ADR-029;
 * 16-byte header only, a=b=0, size/align unused: the payload is one
 * opaque handle and the runtime-private layout above owns the
 * children, so leaves carry no child records even inside a kind-5
 * active Result/enum payload).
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
 * Inputs are Yom strings, which are already validated UTF-8 without
 * an embedded NUL; the strict native revalidation below is the
 * defensive boundary for direct C callers. Because borrowed inputs
 * are NUL-terminated, an embedded NUL is indistinguishable from the
 * terminator at this ABI and can only be rejected when it appears
 * inside a counted native payload (an environment value or file
 * bytes), exactly as in the interpreter adapters. NULL, empty and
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
 * denial is PermissionDenied, and everything else is Io. Reads
 * pull at most 8 MiB plus one probe byte through a tracked scratch
 * buffer; the TooLarge verdict is reached before any decoding,
 * and only an in-limit payload is strict-UTF-8/NUL validated and
 * copied into the tracked result. Writes create/truncate, loop
 * over partial writes, and flush (FlushFileBuffers on Windows; the
 * write syscall itself hands bytes to the OS on Linux) with no
 * atomicity or durability promise: a failed write leaves its
 * prefix behind. Every handle is scoped to its call and closed on
 * success and failure alike; close errors after the payload has
 * been transferred follow the existing drop policy and are not
 * reported. Scratch and result storage all go through
 * `yom_alloc`/`yom_free`, so successful results account for one
 * live string until dropped and rejected calls leave the live
 * count unchanged.
 */
#if !defined(_MSC_VER)
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#endif

#define YOM_OS_MAX_READ_BYTES 8388608ULL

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
static int64_t yom_os_read_bytes(const char *path, unsigned char **out_data,
                                 uint64_t *out_length, int64_t line,
                                 int64_t column) {
    wchar_t *wide_path;
    int64_t tag;
    HANDLE file;
    unsigned char *buffer;
    uint64_t total = 0;
    *out_data = NULL;
    *out_length = 0;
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
    buffer = (unsigned char *)yom_alloc(YOM_OS_MAX_READ_BYTES + 1, 1, line,
                                        column);
    while (total < YOM_OS_MAX_READ_BYTES + 1) {
        DWORD wanted = (DWORD)(YOM_OS_MAX_READ_BYTES + 1 - total);
        DWORD got = 0;
        if (!ReadFile(file, buffer + total, wanted, &got, NULL)) {
            tag = yom_os_map_windows_error(GetLastError());
            yom_free(buffer);
            CloseHandle(file);
            yom_free(wide_path);
            return tag;
        }
        if (got == 0) {
            break;
        }
        total += got;
    }
    CloseHandle(file);
    yom_free(wide_path);
    *out_data = buffer;
    *out_length = total;
    return total > YOM_OS_MAX_READ_BYTES ? 4 : -1;
}
#else
static int64_t yom_os_read_bytes(const char *path, unsigned char **out_data,
                                 uint64_t *out_length, int64_t line,
                                 int64_t column) {
    int descriptor;
    unsigned char *buffer;
    uint64_t total = 0;
    *out_data = NULL;
    *out_length = 0;
    if (yom_os_directory_tag_unix(path) >= 0) {
        return 0;
    }
    descriptor = open(path, O_RDONLY);
    if (descriptor < 0) {
        return yom_os_map_errno(errno);
    }
    buffer = (unsigned char *)yom_alloc(YOM_OS_MAX_READ_BYTES + 1, 1, line,
                                        column);
    while (total < YOM_OS_MAX_READ_BYTES + 1) {
        ssize_t got = read(descriptor, buffer + total,
                           (size_t)(YOM_OS_MAX_READ_BYTES + 1 - total));
        if (got < 0) {
            int error_number = errno;
            int64_t tag;
            if (error_number == EINTR) {
                continue;
            }
            tag = yom_os_map_errno(error_number);
            yom_free(buffer);
            close(descriptor);
            return tag;
        }
        if (got == 0) {
            break;
        }
        total += (uint64_t)got;
    }
    close(descriptor);
    *out_data = buffer;
    *out_length = total;
    return total > YOM_OS_MAX_READ_BYTES ? 4 : -1;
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
    status = yom_os_read_bytes(path, &data, &length, line, column);
    if (status != -1) {
        /* TooLarge hands its probe buffer back for release here;
         * every other failure has already released its scratch. */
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
    uint64_t offset = 0;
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
    while (offset < length) {
        uint64_t remaining = length - offset;
        DWORD wanted =
            remaining > 1073741824ULL ? 1073741824UL : (DWORD)remaining;
        DWORD written = 0;
        if (!WriteFile(file, data + offset, wanted, &written, NULL)) {
            tag = yom_os_map_windows_error(GetLastError());
            CloseHandle(file);
            yom_free(wide_path);
            return tag;
        }
        if (written == 0) {
            CloseHandle(file);
            yom_free(wide_path);
            return 5;
        }
        offset += written;
    }
    if (!FlushFileBuffers(file)) {
        tag = yom_os_map_windows_error(GetLastError());
        CloseHandle(file);
        yom_free(wide_path);
        return tag;
    }
    CloseHandle(file);
    yom_free(wide_path);
    return -1;
}
#else
static int64_t yom_os_write_bytes(const char *path,
                                  const unsigned char *data, uint64_t length,
                                  int64_t line, int64_t column) {
    int descriptor;
    uint64_t offset = 0;
    (void)line;
    (void)column;
    if (yom_os_directory_tag_unix(path) >= 0) {
        return 0;
    }
    descriptor = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (descriptor < 0) {
        return yom_os_map_errno(errno);
    }
    while (offset < length) {
        ssize_t written = write(descriptor, data + offset,
                                (size_t)(length - offset));
        if (written < 0) {
            int error_number = errno;
            int64_t tag;
            if (error_number == EINTR) {
                continue;
            }
            tag = yom_os_map_errno(error_number);
            close(descriptor);
            return tag;
        }
        if (written == 0) {
            close(descriptor);
            return 5;
        }
        offset += (uint64_t)written;
    }
    close(descriptor);
    return -1;
}
#endif

int64_t yom_fs_write_text(const char *path, const char *text, int64_t line,
                          int64_t column) {
    if (path == NULL || path[0] == '\0' || !yom_os_valid_borrowed(path)) {
        return 0;
    }
    if (text == NULL || !yom_os_valid_borrowed(text)) {
        return 3;
    }
    return yom_os_write_bytes(path, (const unsigned char *)text,
                              (uint64_t)strlen(text), line, column);
}
