#include "oracle.h"
// Detail capacity 8; two required strings and an optional string, cap 3 each.
enum { WIDTH=16+8, HEIGHT=WIDTH+8, PIXELS=HEIGHT+8, IMAGE=PIXELS+16,
       FLAG=24, FIRST=FLAG+8, SECOND=FIRST+16, OPT=SECOND+16, MAYBE=OPT+8, END=MAYBE+16 };
_Static_assert(WIDTH==24 && HEIGHT==32 && PIXELS==40 && IMAGE==56 &&
               FIRST==32 && SECOND==48 && OPT==64 && MAYBE==72 && END==88,"layout");
static void put(byte *p,uint64_t v) { memcpy(p,&v,8); }
static const byte data[]={0,255,0};
static const byte rgba[]={255,0,0,255,0,255,0,255};
#ifdef PROVIDER
static int32_t count;
int32_t calls(void) { return count; }
static void enter(byte *p) {
    assert(p && !((uintptr_t)p%8) && *p==255 && p[1]==255);
    count++;
}
int32_t API(version)(byte *p) { enter(p); *p=0; int32_t version=1; memcpy(p+16,&version,4); return 0; }
int32_t API(length)(const byte *b,uint64_t n,byte *p) {
    enter(p); assert(b && ((!n && !*b) || (n==3 && !memcmp(b,data,3))));
    *p=0; put(p+16,n); return 0;
}
int32_t API(enabled)(byte b,byte *p) {
    enter(p); assert(p[16]==255); if(b>1) return 1;
    *p=0; p[16]=b; return 0;
}
int32_t API(flush)(byte *p) { enter(p); *p=0; return 0; }
int32_t API(mix)(MIX) {
    enter(p);
    double ds[]={d1,d2,d3,d4,d5,d6,d7,d8,d9,d10}, sum=0;
    int ns[]={n1,n2,n3,n4,n5,n6,n7,n8,n9,n10};
    for(int i=0;i<10;i++) { assert(ds[i]==i+0.5 && ns[i]==-1-i); sum+=ds[i]+ns[i]; }
    *p=0; memcpy(p+16,&sum,8); return 0;
}
int32_t API(limits)(LIMITS) {
    enter(p);
    assert(a==INT8_MIN && b==INT16_MIN && c==INT32_MIN && d==INT64_MIN &&
           e==UINT8_MAX && f==UINT16_MAX && g==UINT32_MAX && h==UINT64_MAX);
    uint32_t sign32=UINT32_C(1)<<31; uint64_t sign64=UINT64_C(1)<<63;
    assert(!memcmp(&i,&sign32,4) && !memcmp(&j,&sign64,8));
    assert(k==FLT_TRUE_MIN && l==DBL_TRUE_MIN);
    int args[]={m,n,o,q,r,s,t,u,v,w,x,y,z,aa,ab,ac,ad,ae,af};
    for(int idx=0;idx<19;idx++) assert(args[idx]==idx+1);
    *p=0; return 0;
}
int32_t API(decode)(const byte *b,uint64_t n,byte *p) {
    enter(p); assert(n==3 && !memcmp(b,data,3)); *p=0;
    uint32_t w=2,h=1; memcpy(p+WIDTH,&w,4); memcpy(p+HEIGHT,&h,4);
    put(p+PIXELS,8); memcpy(p+PIXELS+8,rgba,8); return 0;
}
int32_t measurement(byte *p) {
    enter(p); *p=0; p[24]=1; double v=1.5; memcpy(p+32,&v,8);
    put(p+40,2); memcpy(p+48,"AB",2); return 0;
}
int32_t nested(int32_t id,byte *p) {
    enter(p); assert(p[FLAG]==255 && p[OPT]==255);
    if(id>=18) return id==21 ? -1 : id-17;
    if(id==3) return 0;
    if(id==4) { *p=2; return 0; }
    if(id>=12) {
        *p=1; p[OPT]=p[FLAG]=2;
        int32_t code=id==15 ? 987 : 1; memcpy(p+4,&code,4);
        if(id!=12) p[1]=id==13 ? 2 : id==14 ? 0 : 1;
        if(id==15 || id==17) { put(p+8,id==15 ? 2 : 9); p[17]=255; }
        return 0;
    }
    *p=0; p[1]=2;
    if(id!=5) p[OPT]=id==6 ? 2 : id!=0;
    if(id!=7) p[FLAG]=id==8 ? 2 : 1;
    if(id!=9) put(p+FIRST,1);
    p[FIRST+8]='A'; put(p+SECOND,id==10 ? 4 : 1); p[SECOND+8]=id==11 ? 255 : 'B';
    if(!id) memset(p+MAYBE,0xfe,16);
    else { put(p+MAYBE,id==1 ? 0 : id==2 ? 3 : 1); memcpy(p+MAYBE+8,id==2?"a\0b":"C\0\0",3); }
    return 0;
}
#else
static byte *frame(size_t size,int boolean,int len) {
    byte *p=calloc(size,1); assert(p && !((uintptr_t)p%8));
    p[0]=p[1]=255; put(p+8,UINT64_MAX);
    if(boolean) p[boolean]=255;
    if(len) put(p+len,UINT64_MAX);
    if(size==END) { p[OPT]=255; put(p+SECOND,UINT64_MAX); put(p+MAYBE,UINT64_MAX); }
    return p;
}
static void hex(const byte *p,size_t n) { while(n--) printf("%02x",(unsigned)*p++); }
// Every nested read goes through this recorder, including rejected markers.
static uint64_t get(const byte *p,int off,int n) {
    uint64_t v=0; assert(n>0 && n<=8 && off>=0 && off+n<=END);
    printf(" %d:%d",off,n); memcpy(&v,p+off,(size_t)n); return v;
}
// Strict UTF-8 for slots of at most three bytes (no four-byte sequence fits).
static int text(const byte *b,int n) {
    for(int i=0;i<n;) {
        int a=b[i++]; if(a<128) continue;
        if(a<194 || a>=240 || i==n) return 0;
        int c=b[i++]; if((c&192)!=128) return 0;
        if(a>=224 && ((a==224 && c<160) || (a==237 && c>=160) || i==n || (b[i++]&192)!=128)) return 0;
    }
    return 1;
}
static const char *validate(const byte *p,int status,int wrong_offset) {
    if(status) return status>=1 && status<=3 ? "transport" : "protocol";
    uint64_t tag=get(p,0,1);
    if(tag>1) return "protocol";
    if(tag) {
        int32_t code=(int32_t)get(p,4,4); uint64_t present=get(p,1,1);
        if(present>1) return "protocol";
        if(!present) { assert(code==1); return "timeout"; }
        uint64_t len=get(p,8,8); if(len>8) return "protocol";
        assert(code==987 && len==2 && get(p,16,2)==0xff00); return "unknown987:00ff";
    }
    uint64_t present=get(p,OPT,1); if(present>1) return "protocol";
    int offsets[]={FIRST,SECOND,MAYBE}, count=present?3:2;
    uint64_t lens[3], values[3]={0};
    for(int i=0;i<count;i++) {
        lens[i]=get(p,wrong_offset && !i ? SECOND : offsets[i],8); if(lens[i]>3) return "protocol";
    }
    uint64_t flag=get(p,FLAG,1); if(flag>1) return "protocol";
    for(int i=0;i<count;i++) if(lens[i]) {
        values[i]=get(p,offsets[i]+8,(int)lens[i]);
        if(!text((byte*)&values[i],(int)lens[i])) return "protocol";
    }
    assert(flag && values[0]==65 && values[1]==66);
    if(!present) return "absent";
    if(!lens[2]) return "empty";
    assert(lens[2]==3 && values[2]==0x620061); return "610062";
}
void run(int control) {
    byte *p=frame(24,0,0);
    assert(!API(version)(p) && !*p && p[16]==1 && !p[17] && !p[18] && !p[19]); free(p);
    for(uint64_t n=0;n<=3;n+=3) {
        p=frame(24,0,0); assert(!API(length)(data,n,p) && !*p && !memcmp(p+16,&n,8)); free(p);
    }
    for(byte b=0;b<=2;b++) {
        p=frame(24,16,0); int s=API(enabled)(b,p);
        if(b==2) { assert(s==1); } else { assert(!s && !*p && p[16]==b); }
        free(p);
    }
    p=frame(16,0,0); assert(!API(flush)(p) && !*p); free(p);
    p=frame(24,0,0); double sum=-5;
    assert(!API(mix)(.5,-1,1.5,-2,2.5,-3,3.5,-4,4.5,-5,5.5,-6,6.5,-7,7.5,-8,8.5,-9,9.5,-10,p)
           && !*p && !memcmp(p+16,&sum,8)); free(p);
    p=frame(16,0,0);
    assert(!API(limits)(INT8_MIN,INT16_MIN,INT32_MIN,INT64_MIN,UINT8_MAX,UINT16_MAX,UINT32_MAX,UINT64_MAX,
        -0.0f,-0.0,FLT_TRUE_MIN,DBL_TRUE_MIN,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,p) && !*p); free(p);
    assert(calls()==9);
    p=frame(IMAGE,0,PIXELS); int before=calls();
    assert(!API(decode)(data,3,p) && !*p);
    uint64_t len=8; uint32_t w=2,h=1;
    assert(!memcmp(p+PIXELS,&len,8) && !memcmp(p+WIDTH,&w,4) && !memcmp(p+HEIGHT,&h,4) && !memcmp(p+48,rgba,8));
    printf("image %d ",calls()-before); hex(p,IMAGE); puts(""); free(p);
    p=frame(56,24,40); double value=1.5; len=2;
    assert(!measurement(p) && !*p && !memcmp(p+40,&len,8) && p[24]==1 && !memcmp(p+32,&value,8) && !memcmp(p+48,"AB",2)); free(p);
    for(int id=0;id<=21;id++) {
        p=frame(END,FLAG,FIRST);
        int status=nested(id,p); printf("%d %d",id,status);
        if(control==2 && id==3) p[0]=0;
        if(control==1 && !id) (void)get(p,MAYBE,8);
        const char *out=validate(p,status,control==3 && id==1); printf(" %s\n",out); free(p);
    }
    if(control==4) { p=frame(16,0,0); assert(!API(flush)(p)); free(p); }
    printf("calls %d\n",calls());
}
#endif
