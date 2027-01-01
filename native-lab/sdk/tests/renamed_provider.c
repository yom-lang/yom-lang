#include <stddef.h>
#include <stdint.h>

/*
 * NI-02 renamed C provider: counts bytes under the second valid
 * symbol, yom_wordcount_v1_count. Same null/status behaviour as the
 * NI-01 C provider; proves the generated bindings are not hardcoded
 * to the bytecount symbol.
 */

int32_t yom_wordcount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out)
{
    if (out == NULL) {
        return 1;
    }
    if (data == NULL && len != 0) {
        return 1;
    }
    *out = len;
    return 0;
}
