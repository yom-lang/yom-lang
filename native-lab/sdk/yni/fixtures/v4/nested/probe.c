#include "oracle.h"
#include "reader.inc"

int32_t yni4_sample_v1_measurement(byte *);
int32_t yni4_sample_v1_nested(int32_t,const byte *,uint64_t,byte *);

static byte *frame(int nested_result) {
    byte *p=calloc(nested_result ? 88 : 56,1);
    assert(p && !((uintptr_t)p%8));
    p[0]=p[1]=p[24]=255;
    memset(p+8,255,8);
    if (nested_result) {
        p[64]=255;
        memset(p+32,255,8); memset(p+48,255,8); memset(p+72,255,8);
    } else memset(p+40,255,8);
    return p;
}
static uint64_t length(const byte *p) {
    uint64_t n;
    memcpy(&n,p,8);
    return n;
}
int main(void) {
    byte *p=frame(0);
    double v=1.5;
    assert(!yni4_sample_v1_measurement(p) && !p[0] && p[24]==1 &&
        length(p+40)==2 && !memcmp(p+32,&v,8) && !memcmp(p+48,"AB",2));
    free(p);
    const byte input[]={'a',0,'b'}, invalid[]={0xc0,0x80};
    p=frame(1);
    assert(yni4_sample_v1_nested(0,invalid,2,p)==1);
    free(p);
    for (int id=0;id<=22;id++) {
        if (id>2 && id<14) continue;
        p=frame(1);
        int s=yni4_sample_v1_nested(id,input,3,p);
        if (id>=17) {
            assert(s==(id==17 || id==22 ? 2 : id==21 ? -1 : id-17));
        } else if (id>=14) {
            int32_t code=id==14 ? 1 : 987;
            assert(!s && *p==1 && !memcmp(p+4,&code,4) && p[1]==(id!=14));
            if (id==15) assert(length(p+8)==2 && !p[16] && p[17]==255);
            if (id==16) assert(!length(p+8));
        } else {
            assert(!s && !*p && p[64]==(id!=0) && length(p+32)==1 && length(p+48)==1);
            if (id) assert(length(p+72)==(id==1 ? 0u : 3u));
            assert(p[24]==1 && p[40]=='A' && p[56]=='B');
            if (id==2) assert(!memcmp(p+80,input,3));
        }
        free(p);
    }
    // Corrupt only caller-owned bytes after return; no unsafe provider API.
    for (int id=0;id<=21;id++) {
        p=frame(1);
        int arg=(id==12 || id==13 || id==16 || id==17) ? 15 : id;
        int s=yni4_sample_v1_nested(arg,input,3,p);
        if (!s) {
            switch (id) {
            case 3: case 4: p[0]=(byte)(id==3 ? 255 : 2); break;
            case 5: case 6: p[64]=(byte)(id==5 ? 255 : 2); break;
            case 7: case 8: p[24]=(byte)(id==7 ? 255 : 2); break;
            case 9: memset(p+32,255,8); break;
            case 10: p[48]=4; break;
            case 11: p[56]=255; break;
            case 12: case 13: p[1]=(byte)(id==12 ? 255 : 2); break;
            case 16: memset(p+8,255,8); break;
            case 17: p[8]=9; break;
            }
        }
        printf("%d %d",id,s);
        const char *result=validate(p,s,0);
        printf(" %s\n",result);
        free(p);
    }
    return 0;
}
