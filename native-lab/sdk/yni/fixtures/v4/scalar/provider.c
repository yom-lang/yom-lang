#include "provider.h"
#include <float.h>
#include <string.h>

int32_t yni_p0(uint8_t x, YniOut0 *o) { return yni_ok0(o, x); }
int32_t yni_p1(YniOut1 *o) { return yni_ok1(o); }
int32_t yni_p2(const uint8_t *p, uint64_t n, YniOut2 *o) {
    return p ? yni_ok2(o, n) : 3;
}
int32_t yni_p3(int8_t a,int16_t b,int32_t c,int64_t d,uint8_t e,uint16_t f,uint32_t g,uint64_t h,
    float i,double j,float k,double l,int32_t m,int32_t n,int32_t p,int32_t q,int32_t r,int32_t s,
    int32_t t,int32_t u,int32_t v,int32_t w,int32_t x,int32_t y,int32_t z,int32_t aa,int32_t ab,
    int32_t ac,int32_t ad,int32_t ae,int32_t af,YniOut3 *o) {
    uint32_t sign32 = UINT32_C(1)<<31;
    uint64_t sign64 = UINT64_C(1)<<63;
    if (a!=INT8_MIN || b!=INT16_MIN || c!=INT32_MIN || d!=INT64_MIN ||
        e!=UINT8_MAX || f!=UINT16_MAX || g!=UINT32_MAX || h!=UINT64_MAX ||
        memcmp(&i,&sign32,4) || memcmp(&j,&sign64,8) ||
        k!=FLT_TRUE_MIN || l!=DBL_TRUE_MIN) return 3;
    int32_t tail[]={m,n,p,q,r,s,t,u,v,w,x,y,z,aa,ab,ac,ad,ae,af};
    for (int idx=0;idx<19;idx++) if (tail[idx]!=idx+1) return 3;
    return yni_ok3(o);
}
int32_t yni_p4(double a,int32_t b,double c,int32_t d,double e,int32_t f,double g,int32_t h,
    double i,int32_t j,double k,int32_t l,double m,int32_t n,double p,int32_t q,double r,
    int32_t s,double t,int32_t u,YniOut4 *o) {
    double ds[]={a,c,e,g,i,k,m,p,r,t}, sum=0;
    int32_t ns[]={b,d,f,h,j,l,n,q,s,u};
    for (int idx=0;idx<10;idx++) sum+=ds[idx]+ns[idx];
    return yni_ok4(o,sum);
}
int32_t yni_p5(YniOut5 *o) { return yni_ok5(o, 1); }
