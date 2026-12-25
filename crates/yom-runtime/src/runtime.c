/*
 * Minimal C runtime shim for native Yom programs (Phase 1).
 *
 * ABI invariants (versioned internal C ABI, see docs/RUNTIME.md and
 * docs/ADR-004.md):
 *   - All arguments are plain integer/float scalars or a NUL-terminated
 *     function-name string emitted by yom-codegen.
 *   - yom_contract_trap receives a valid NUL-terminated string pointer owned
 *     by the generated object's read-only data.
 *   - Printing flushes stdout so output before a fatal trap is observable.
 *   - Fatal traps print one line to stderr and call abort(); they never return.
 */

#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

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
    abort();
}

void yom_contract_trap(int64_t kind, const char *function, int64_t line,
                       int64_t column) {
    const char *clause = kind == 0   ? "precondition"
                         : kind == 1 ? "postcondition"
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
    fflush(stderr);
    abort();
}
