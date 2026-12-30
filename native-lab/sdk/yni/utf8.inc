
/* RFC 3629: restrict the first continuation to prevent overlong encodings,
   surrogates and scalar values beyond U+10FFFF. NUL is ordinary data. */
static int yni_utf8(const uint8_t *_p, uint64_t _n) {
    while (_n) {
        unsigned _lead = *_p++;
        --_n;
        if (_lead < 0x80) continue;
        if (_lead < 0xc2 || _lead > 0xf4) return 0;
        unsigned _rest = _lead < 0xe0 ? 1u : _lead < 0xf0 ? 2u : 3u;
        if (_n < _rest) return 0;
        if ((_lead == 0xe0 && *_p < 0xa0) || (_lead == 0xed && *_p >= 0xa0) ||
            (_lead == 0xf0 && *_p < 0x90) || (_lead == 0xf4 && *_p >= 0x90)) return 0;
        _n -= _rest;
        while (_rest--) {
            if ((*_p++ & 0xc0) != 0x80) return 0;
        }
    }
    return 1;
}
