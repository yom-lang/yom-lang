#include "provider.h"
#include <stddef.h>

int32_t yni_p0(int32_t id, YniOut0 *out) {
    const uint8_t bytes[] = {0, 255};
    switch (id) {
    case 0: return yni_ok0(out, 404, bytes, 0);
    case 1: return yni_domain0(out, 1, NULL, 0);
    case 2: return yni_domain0(out, 987, bytes, 2);
    case 3: return 3;
    case 4: return yni_ok0(out, 99, bytes, 0);
    case 5: return yni_ok0(out, 600, bytes, 0);
    case 6: return -1;
    default: return 1;
    }
}
