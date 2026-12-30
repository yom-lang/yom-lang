
/* RFC 3629: restrict the first continuation to prevent overlong encodings,
   surrogates and scalar values beyond U+10FFFF. NUL is ordinary data. */
static int yni_utf8(const uint8_t *p, uint64_t n) {
    while (n) {
        unsigned lead = *p++;
        --n;
        if (lead < 0x80) continue;
        if (lead < 0xc2 || lead > 0xf4) return 0;
        unsigned rest = lead < 0xe0 ? 1u : lead < 0xf0 ? 2u : 3u;
        if (n < rest) return 0;
        if ((lead == 0xe0 && *p < 0xa0) || (lead == 0xed && *p >= 0xa0) ||
            (lead == 0xf0 && *p < 0x90) || (lead == 0xf4 && *p >= 0x90)) return 0;
        n -= rest;
        while (rest--) {
            if ((*p++ & 0xc0) != 0x80) return 0;
        }
    }
    return 1;
}
