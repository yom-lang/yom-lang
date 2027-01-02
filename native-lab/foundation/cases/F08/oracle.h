#include <stdint.h>
#include <float.h>
#include <assert.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

_Static_assert(sizeof(void*) == 8 && sizeof(float) == 4 && sizeof(double) == 8 &&
               FLT_MANT_DIG == 24 && DBL_MANT_DIG == 53 && sizeof(int32_t) == 4 &&
               sizeof(uint64_t) == 8, "x64 wire widths");
typedef uint8_t byte;
#define API(name) yni4_picture_v1_##name
#define PAIR(i) double d##i, int32_t n##i
#define MIX PAIR(1),PAIR(2),PAIR(3),PAIR(4),PAIR(5),PAIR(6),PAIR(7),PAIR(8),PAIR(9),PAIR(10),byte *p
#define LIMITS int8_t a,int16_t b,int32_t c,int64_t d,uint8_t e,uint16_t f,uint32_t g,uint64_t h, \
 float i,double j,float k,double l,int32_t m,int32_t n,int32_t o,int32_t q,int32_t r,int32_t s, \
 int32_t t,int32_t u,int32_t v,int32_t w,int32_t x,int32_t y,int32_t z,int32_t aa,int32_t ab, \
 int32_t ac,int32_t ad,int32_t ae,int32_t af,byte *p
int32_t API(version)(byte *);
int32_t API(length)(const byte *,uint64_t,byte *);
int32_t API(enabled)(byte,byte *);
int32_t API(flush)(byte *);
int32_t API(mix)(MIX);
int32_t API(limits)(LIMITS);
int32_t API(decode)(const byte *,uint64_t,byte *);
int32_t measurement(byte *);
int32_t nested(int32_t,byte *);
int32_t calls(void);
