#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

/*
 * NI-02 controlled C provider for checked-caller tests. The mode is
 * selected at compile time with -DCONTROL_MODE=n:
 *   1: status 1, no output written
 *   2: unknown failure status 42, no output written
 *   3: status 0, writes INT64_MAX (representable maximum)
 *   4: status 0, writes INT64_MAX + 1 for small input (range error)
 * The provider ignores the input bytes; the checked caller must map
 * each outcome without reading unwritten output.
 */

#ifndef CONTROL_MODE
#define CONTROL_MODE 1
#endif

int32_t yom_bytecount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out)
{
    /* A rejected caller argument must never reach the provider. */
    if (out == NULL || (data == NULL && len != 0) || len > INT64_MAX) {
        abort();
    }
#if CONTROL_MODE == 1
    return 1;
#elif CONTROL_MODE == 2
    return 42;
#elif CONTROL_MODE == 3
    *out = (uint64_t)INT64_MAX;
    return 0;
#elif CONTROL_MODE == 4
    *out = (uint64_t)INT64_MAX + UINT64_C(1);
    return 0;
#else
#error "CONTROL_MODE must be 1, 2, 3 or 4"
#endif
}
