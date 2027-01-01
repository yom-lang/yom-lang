#include <assert.h>
#include <stdint.h>
#include <string.h>

int32_t yni3_owned_v1_text(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
int32_t yni3_owned_v1_echo(const uint8_t *, uint64_t, uint8_t *, uint64_t, uint64_t *);
int32_t yni3_owned_v1_probe(int64_t, const uint8_t *, uint64_t, const uint8_t *, uint64_t,
                          int64_t, uint8_t *, uint64_t, uint64_t *);

int main(void) {
    const uint8_t data[] = {255, 0, 128, 1, 2};
    const uint8_t utf[] = {'a', 0, 195, 169};
    uint8_t dst[4] = {0};
    uint64_t n = 99;
    assert(yni3_owned_v1_echo(NULL, 0, dst, 4, &n) == 0 && n == 0);
    assert(yni3_owned_v1_echo(data, 4, dst, 4, &n) == 0 && n == 4 && !memcmp(data, dst, 4));
    assert(yni3_owned_v1_text(utf, 4, dst, 4, &n) == 0 && n == 4 && !memcmp(utf, dst, 4));
    n = 99;
    assert(yni3_owned_v1_echo(data, 5, dst, 4, &n) == 2);
    assert(yni3_owned_v1_echo(NULL, 1, dst, 4, &n) == 1);
    assert(yni3_owned_v1_echo(NULL, UINT64_MAX, dst, 4, &n) == 2);
    assert(yni3_owned_v1_text(data, 4, dst, 4, &n) == 1);
    assert(yni3_owned_v1_text(utf, 4, NULL, 3, &n) == 1);
    assert(yni3_owned_v1_text(utf, 4, dst, 4, NULL) == 1);
    assert(yni3_owned_v1_text(utf, 4, dst, 3, &n) == 2);
    assert(yni3_owned_v1_probe(0, data, 4, data, 4, -7, dst, 4, &n) == 1);
    assert(n == 99);
    const int32_t expected[] = {3, 3, 3, 1, 3};
    for (int i = 0; i < 5; ++i) {
        assert(yni3_owned_v1_probe(i+1, utf, 4, data, 4, -7, dst, 4, &n) == expected[i]);
        assert(n == 99);
    }
    assert(yni3_owned_v1_probe(6, NULL, 0, NULL, 0, -7, dst, 4, &n) == 0);
    assert(n == 1 && dst[0] == 6);
    return 0;
}
