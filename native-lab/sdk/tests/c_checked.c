#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

#include "binding.h"

/*
 * NI-02 checked C consumer. Prints observations only; sdk/check.py
 * compares them with the expected table for the linked provider.
 * Line format matches the NI-01 harness:
 *   case=<name> status=<int> count=<value|absent> sentinel_preserved=<0|1>
 */

#define NI02_SENTINEL INT64_C(-987654321)

static void report(const char *name, int32_t status, int64_t out)
{
    if (out == NI02_SENTINEL) {
        printf("case=%s status=%d count=absent sentinel_preserved=1\n",
               name, (int)status);
    } else {
        printf("case=%s status=%d count=%" PRId64 " sentinel_preserved=0\n",
               name, (int)status, out);
    }
}

static void report_case(const char *name, const uint8_t *data, uint64_t len)
{
    int64_t out = NI02_SENTINEL;
    int32_t status = binding_count(data, len, &out);
    report(name, status, out);
}

int main(void)
{
    static const uint8_t empty_bytes[1] = {0};
    static const uint8_t abc_bytes[3] = {0x61, 0x62, 0x63};
    /* UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes). */
    static const uint8_t cafe_bytes[5] = {0x63, 0x61, 0x66, 0xC3, 0xA9};
    static const uint8_t embedded_zero_bytes[3] = {0x61, 0x00, 0x62};
    int64_t control = NI02_SENTINEL;
    int32_t status;

    report_case("empty", empty_bytes, UINT64_C(0));
    report_case("abc", abc_bytes, (uint64_t)sizeof(abc_bytes));
    report_case("cafe_utf8", cafe_bytes, (uint64_t)sizeof(cafe_bytes));
    report_case("embedded_zero", embedded_zero_bytes,
                (uint64_t)sizeof(embedded_zero_bytes));
    report_case("null_empty", NULL, UINT64_C(0));
    report_case("null_nonempty", NULL, UINT64_C(3));
    /* Null checks take priority over range checks, even in combination. */
    if (binding_count(NULL, UINT64_MAX, &control) != 1 ||
        binding_count(abc_bytes, UINT64_MAX, NULL) != 1 ||
        control != NI02_SENTINEL) {
        return 1;
    }

    /* Null destination: the control slot is not passed to the wrapper. */
    status = binding_count(abc_bytes, (uint64_t)sizeof(abc_bytes), NULL);
    report("null_dest", status, control);

    /* Oversized length: rejected before dispatch, no large input needed. */
    report_case("oversized_len", abc_bytes, (uint64_t)INT64_MAX + UINT64_C(1));

    return 0;
}
