#include "oracle.h"

int main(void) {
    const byte data[]={0,255,0};
    byte *p=calloc(56,1);
    assert(p && !((uintptr_t)p%8));
    p[0]=p[1]=255;
    memset(p+8,255,8);
    memset(p+40,255,8);
    assert(!API(decode)(data,3,p));
    for (int i=0;i<56;i++) printf("%02x",(unsigned)p[i]);
    puts("");
    free(p);
    return 0;
}
