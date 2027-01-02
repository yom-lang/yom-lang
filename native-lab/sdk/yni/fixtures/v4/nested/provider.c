#include "provider.h"
#include <string.h>

int32_t yni_p0(YniOut0 *o) {
    return yni_ok0(o,1,1.5,(const uint8_t *)"AB",2);
}
int32_t yni_p1(int32_t id, const uint8_t *text, uint64_t n, YniOut1 *o) {
    const uint8_t detail[9]={0,255}, a='A', b='B';
    if (n!=3 || memcmp(text,"a\0b",3)) return 3;
    switch (id) {
    case 14: return yni_domain1(o,1,NULL,0);
    case 15: return yni_domain1(o,987,detail,2);
    case 16: return yni_domain1(o,987,detail,0);
    case 17: return yni_domain1(o,987,detail,9);
    case 18: case 19: case 20: return id-17;
    case 21: return -1;
    case 22: return yni_ok1(o,1,&a,1,&b,1,1,detail,4);
    case 23: return yni_ok1(o,1,&a,1,&b,1,1,detail,2);
    default: return yni_ok1(o,1,&a,1,&b,1,(uint8_t)(id!=0),text,id==1 ? 0 : n);
    }
}
