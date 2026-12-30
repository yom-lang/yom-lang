#include <stdint.h>
#include <stdio.h>

#include "binding.h"

/*
 * NI-04 consumer: the same source for every package. It exercises the
 * checked NI-02 binding_count wrapper from the staged generated header
 * against whichever verified provider artifact was linked.
 */

static const uint8_t empty_bytes[1] = {0};
static const uint8_t abc_bytes[3] = {0x61, 0x62, 0x63};
/* UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes). */
static const uint8_t cafe_bytes[5] = {0x63, 0x61, 0x66, 0xC3, 0xA9};
static const uint8_t embedded_zero_bytes[3] = {0x61, 0x00, 0x62};

static int run_case(const char *name, const uint8_t *data, uint64_t len,
                    int64_t expected)
{
    int64_t out = -777;
    int32_t status = binding_count(data, len, &out);

    printf("case=%s status=%d count=%lld\n", name, (int)status,
           (long long)out);
    return (status == 0 && out == expected) ? 0 : 1;
}

int main(void)
{
    int failures = 0;

    failures += run_case("empty", empty_bytes, 0, 0);
    failures += run_case("abc", abc_bytes, (uint64_t)sizeof(abc_bytes), 3);
    failures += run_case("cafe_utf8", cafe_bytes,
                         (uint64_t)sizeof(cafe_bytes), 5);
    failures += run_case("embedded_zero", embedded_zero_bytes,
                         (uint64_t)sizeof(embedded_zero_bytes), 3);
    return failures == 0 ? 0 : 1;
}
