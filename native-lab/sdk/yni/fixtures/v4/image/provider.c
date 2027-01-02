#include "provider.h"
#include <string.h>

int32_t yni_p0(const uint8_t *data, uint64_t n, YniOut0 *out) {
    const uint8_t rgba[]={255,0,0,255,0,255,0,255};
    if (n!=3 || memcmp(data,"\0\xff\0",3)) return 3;
    return yni_ok0(out,2,1,rgba,8);
}
