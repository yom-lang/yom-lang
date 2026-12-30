#include <assert.h>
#include <stddef.h>
#include <stdint.h>

int32_t yni_measurements_v1_offset(const uint8_t *, uint64_t, int64_t *);
int32_t yni_measurements_v1_mix(int64_t, const uint8_t *, uint64_t, int64_t, const uint8_t *, uint64_t, int64_t *);
int32_t yni_measurements_v1_status(int64_t, int64_t *);
int32_t yni_measurements_v1_out(int64_t, int64_t *);

int main(void) {
    const uint8_t text[] = {'c', 'a', 'f', 0xc3, 0xa9};
    const uint8_t nul[] = {'a', 0, 'b'};
    const uint8_t invalid[][4] = {
        {0xc0, 0x80}, {0xe0, 0x80, 0x80}, {0xed, 0xa0, 0x80},
        {0xf4, 0x90, 0x80, 0x80}, {0xf0, 0x80, 0x80, 0x80}, {0x80}
    };
    int64_t value = 123, calls = -1;
    assert(yni_measurements_v1_offset(NULL, UINT64_MAX, NULL) == 1);
    assert(yni_measurements_v1_offset(NULL, UINT64_MAX, &value) == 2);
    assert(yni_measurements_v1_offset(NULL, 1, &value) == 1);
    assert(yni_measurements_v1_offset(text, 4, &value) == 1);
    for (size_t i = 0; i < sizeof invalid / sizeof invalid[0]; ++i)
        assert(yni_measurements_v1_offset(invalid[i], 4, &value) == 1);
    assert(yni_measurements_v1_mix(-4, text, 4, 6, NULL, UINT64_MAX, &value) == 1);
    assert(yni_measurements_v1_mix(-4, text, 5, 6, NULL, UINT64_MAX, &value) == 2);
    assert(yni_measurements_v1_out(0, &calls) == 0 && calls == 0);
    assert(value == 123);
    assert(yni_measurements_v1_offset(NULL, 0, &value) == 2 && value == 123);
    assert(yni_measurements_v1_out(0, &calls) == 0 && calls == 1);
    assert(yni_measurements_v1_status(0, &value) == 3 && value == 123);
    assert(yni_measurements_v1_status(-9, &value) == -9 && value == 123);
    assert(yni_measurements_v1_status(1, &value) == 1 && value == 123);
    assert(yni_measurements_v1_status(2, &value) == 2 && value == 123);
    assert(yni_measurements_v1_offset(nul, 3, &value) == 0 && value == 42);
    assert(yni_measurements_v1_mix(-4, text, 5, 6, text, 2, &value) == 0 && value == 34);
    return 0;
}
