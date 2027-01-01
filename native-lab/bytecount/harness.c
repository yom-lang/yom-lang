#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

#include "bytecount.h"

/*
 * NI-01 C harness: the same consumer linked separately against the C
 * and Rust providers. Every input is an explicit byte array (never a
 * string literal). Unwritten outputs are detected with a sentinel.
 *
 * One line per case is printed for check.py:
 *   case=<name> status=<int> count=<value|absent> sentinel_preserved=<0|1>
 *
 * Exit zero means every check below passed, including the cases whose
 * expected provider status is 1.
 */

#define NI01_SENTINEL UINT64_C(0xA5A5A5A5A5A5A5A5)

static int report_with_output(const char *name, const uint8_t *data, uint64_t len,
                              int32_t expected_status, int expect_count,
                              uint64_t expected_count)
{
    uint64_t out = NI01_SENTINEL;
    int32_t status = yom_bytecount_v1_count(data, len, &out);
    int sentinel_preserved = (out == NI01_SENTINEL);
    int ok = (status == expected_status) &&
             (expect_count ? (out == expected_count) : sentinel_preserved);

    if (sentinel_preserved) {
        printf("case=%s status=%d count=absent sentinel_preserved=1\n", name, (int)status);
    } else {
        printf("case=%s status=%d count=%" PRIu64 " sentinel_preserved=0\n",
               name, (int)status, out);
    }
    if (!ok) {
        fprintf(stderr, "harness check failed for case %s\n", name);
    }
    return ok;
}

static int report_null_output(const uint8_t *data, uint64_t len)
{
    /*
     * Sentinel control for the null-output case: this slot is not passed
     * to the provider (out is NULL), so the caller retains it and checks
     * that it still holds the sentinel afterwards.
     */
    uint64_t sentinel_control = NI01_SENTINEL;
    int32_t status = yom_bytecount_v1_count(data, len, NULL);
    int sentinel_preserved = (sentinel_control == NI01_SENTINEL);
    int ok = (status == 1) && sentinel_preserved;

    printf("case=null_output status=%d count=absent sentinel_preserved=%d\n",
           (int)status, sentinel_preserved);
    if (!ok) {
        fprintf(stderr, "harness check failed for case null_output\n");
    }
    return ok;
}

int main(void)
{
    static const uint8_t empty_bytes[1] = {0};
    static const uint8_t abc_bytes[3] = {0x61, 0x62, 0x63};
    /* UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes). */
    static const uint8_t cafe_bytes[5] = {0x63, 0x61, 0x66, 0xC3, 0xA9};
    static const uint8_t embedded_zero_bytes[3] = {0x61, 0x00, 0x62};
    int failures = 0;

    failures += !report_with_output("empty", empty_bytes, UINT64_C(0), 0, 1, UINT64_C(0));
    failures += !report_with_output("abc", abc_bytes, (uint64_t)sizeof(abc_bytes),
                                    0, 1, UINT64_C(3));
    failures += !report_with_output("cafe_utf8", cafe_bytes, (uint64_t)sizeof(cafe_bytes),
                                    0, 1, UINT64_C(5));
    failures += !report_with_output("embedded_zero", embedded_zero_bytes,
                                    (uint64_t)sizeof(embedded_zero_bytes), 0, 1, UINT64_C(3));
    failures += !report_with_output("null_empty", NULL, UINT64_C(0), 0, 1, UINT64_C(0));
    failures += !report_with_output("null_nonempty", NULL, UINT64_C(3), 1, 0, UINT64_C(0));
    failures += !report_null_output(abc_bytes, (uint64_t)sizeof(abc_bytes));

    if (failures != 0) {
        fprintf(stderr, "NI-01 harness: %d case check(s) failed\n", failures);
    }
    return failures == 0 ? 0 : 1;
}
