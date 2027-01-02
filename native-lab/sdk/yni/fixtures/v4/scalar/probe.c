#include "oracle.h"

static byte *frame(size_t n) {
    byte *p=calloc(n,1);
    assert(p && !((uintptr_t)p%8));
    p[0]=p[1]=255;
    memset(p+8,255,8);
    return p;
}
int main(void) {
    const byte data[]={0,255,0};
    byte *p=frame(24);
    int32_t version=1;
    assert(!API(version)(p) && !*p && !memcmp(p+16,&version,4));
    free(p);
    for (uint64_t n=0;n<=3;n+=3) {
        p=frame(24);
        assert(!API(length)(data,n,p) && !*p && !memcmp(p+16,&n,8));
        free(p);
    }
    p=frame(24);
    assert(API(length)(NULL,0,p)==1 && API(length)(data,UINT64_MAX,p)==2);
    free(p);
    for (byte b=0;b<=2;b++) {
        p=frame(24); p[16]=255;
        int s=API(enabled)(b,p);
        if (b==2) { assert(s==1); } else { assert(!s && !*p && p[16]==b); }
        free(p);
    }
    p=frame(16);
    assert(!API(flush)(p) && !*p);
    free(p);
    p=frame(24);
    double sum=-5;
    assert(!API(mix)(.5,-1,1.5,-2,2.5,-3,3.5,-4,4.5,-5,5.5,-6,6.5,-7,7.5,-8,8.5,-9,9.5,-10,p)
           && !*p && !memcmp(p+16,&sum,8));
    free(p);
    p=frame(16);
    assert(!API(limits)(INT8_MIN,INT16_MIN,INT32_MIN,INT64_MIN,UINT8_MAX,UINT16_MAX,UINT32_MAX,UINT64_MAX,
        -0.0f,-0.0,FLT_TRUE_MIN,DBL_TRUE_MIN,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,p) && !*p);
    free(p);
    return 0;
}
