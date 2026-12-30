#define ZLIB_PROVIDER_IMPLEMENTATION
#include "provider.h"
#include "zlib.h"

enum { INVALID = 1, LIMIT = 2, FAILURE = 3 };

int32_t package_zlib_compress(const uint8_t *src, uint64_t len, uint8_t *dst,
                              uint64_t cap, uint64_t *written) {
    if (len > UINT32_MAX || cap > UINT32_MAX) return LIMIT;
    uLongf size = (uLongf)cap;
    int rc = compress2(dst, &size, src, (uLong)len, Z_DEFAULT_COMPRESSION);
    if (rc == Z_BUF_ERROR) return LIMIT;
    if (rc != Z_OK) return FAILURE;
    *written = size;
    return 0;
}

int32_t package_zlib_decompress(const uint8_t *src, uint64_t len, uint8_t *dst,
                                uint64_t cap, uint64_t *written) {
    if (len > UINT32_MAX || cap > UINT32_MAX) return LIMIT;
    z_stream stream = {0};
    stream.next_in = src;
    stream.avail_in = (uInt)len;
    stream.next_out = dst;
    stream.avail_out = (uInt)cap;
    if (inflateInit(&stream) != Z_OK) return FAILURE;

    int rc = inflate(&stream, Z_FINISH);
    /* A full buffer may still have a checksum to consume. */
    uint8_t extra;
    if (rc == Z_BUF_ERROR && !stream.avail_out) {
        stream.next_out = &extra;
        stream.avail_out = 1;
        rc = inflate(&stream, Z_FINISH);
    }
    uint64_t size = stream.total_out;
    uInt remaining = stream.avail_in;
    if (inflateEnd(&stream) != Z_OK) return FAILURE;
    if (size > cap) return LIMIT;
    if (rc == Z_DATA_ERROR || rc == Z_NEED_DICT || rc == Z_BUF_ERROR) return INVALID;
    if (rc != Z_STREAM_END) return FAILURE;
    if (remaining) return INVALID;
    *written = size;
    return 0;
}
