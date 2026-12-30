#define PNG_PROVIDER_IMPLEMENTATION
#include <setjmp.h>
#include <stdlib.h>
#include <string.h>

#include "provider.h"
#include "png.h"

/* YNI status codes (ADR-038): 1 invalid input, 2 range/capacity,
   3 provider/protocol failure. */
enum { INVALID = 1, LIMIT = 2, FAILURE = 3 };

#define CHUNK_MALLOC_MAX 1048576
#define DIMENSION_MAX 2147483647U

typedef struct {
    int active;
    int failed;
    const uint8_t *src;
    uint64_t len;
    uint64_t offset;
    uint8_t *dst;
    uint64_t cap;
    uint64_t used;
    int overflow;
    uint32_t width;
    uint32_t height;
} io_state;

static void provider_error(png_structp png_ptr, png_const_charp message) {
    io_state *state = (io_state *)png_get_error_ptr(png_ptr);
    (void)message;
    if (state != NULL) {
        state->failed = 1;
        if (state->active)
            png_longjmp(png_ptr, 1);
    }
    /* Inactive (create phase): returning lets png_error fall through
       to libpng's own temporary create jmpbuf, which makes
       png_create_*_struct return NULL. */
}

static void provider_warn(png_structp png_ptr, png_const_charp message) {
    (void)png_ptr;
    (void)message;
}

static void memory_read(png_structp png_ptr, png_bytep out, size_t need) {
    io_state *state = (io_state *)png_get_io_ptr(png_ptr);
    if (state == NULL || need > state->len - state->offset)
        png_error(png_ptr, "truncated PNG");
    memcpy(out, state->src + state->offset, need);
    state->offset += need;
}

static void memory_write(png_structp png_ptr, png_bytep data, size_t need) {
    io_state *state = (io_state *)png_get_io_ptr(png_ptr);
    if (state == NULL) {
        png_error(png_ptr, "invalid PNG write state");
        return;
    }
    if (!state->overflow) {
        if (need > state->cap - state->used) {
            state->overflow = 1;
            state->used = state->cap;
        } else {
            memcpy(state->dst + state->used, data, need);
            state->used += need;
        }
    }
    /* Past capacity: discard and flag; the provider reports LIMIT
       after png_write_end instead of longjmping from a callback. */
}

static void memory_flush(png_structp png_ptr) { (void)png_ptr; }

/* Runs inside the caller's setjmp-guarded region: every call here may
   png_error, which error_fn turns into a longjmp back to the caller.
   The keep-unknown setting makes libpng skip (never store or
   decompress) every ancillary chunk except IHDR/PLTE/tRNS/IDAT/IEND;
   see INTERFACE.md B3 for the allocation audit behind these bounds. */
static void apply_read_settings(png_structp png_ptr, io_state *state) {
    png_set_sig_bytes(png_ptr, 8);
    png_set_read_fn(png_ptr, state, memory_read);
    png_set_chunk_malloc_max(png_ptr, CHUNK_MALLOC_MAX);
    png_set_user_limits(png_ptr, DIMENSION_MAX, DIMENSION_MAX);
    png_set_keep_unknown_chunks(png_ptr, PNG_HANDLE_CHUNK_NEVER,
                                NULL, -1);
}

static int32_t decode_impl(const uint8_t *src, uint64_t len, uint8_t *dst,
                           uint64_t cap, uint64_t *written) {
    io_state *state = (io_state *)calloc(1, sizeof *state);
    png_structp png_ptr = NULL;
    png_infop info_ptr = NULL;
    int32_t status = FAILURE;

    if (state == NULL)
        return FAILURE;
    state->src = src;
    state->len = len;
    state->offset = 8; /* png_set_sig_bytes(8) below */
    state->dst = dst;
    state->cap = cap;

    png_ptr = png_create_read_struct(PNG_LIBPNG_VER_STRING, state,
                                     provider_error, provider_warn);
    if (png_ptr == NULL) {
        free(state);
        return FAILURE;
    }
    info_ptr = png_create_info_struct(png_ptr);
    if (info_ptr == NULL) {
        png_destroy_read_struct(&png_ptr, NULL, NULL);
        free(state);
        return FAILURE;
    }

    state->active = 1;
    if (setjmp(png_jmpbuf(png_ptr))) {
        status = INVALID;
        goto cleanup;
    }
    {
        uint32_t width = 0, height = 0;
        int bit_depth = 0, color_type = 0, interlace = 0;
        int compression = 0, filter = 0;
        int passes;
        uint64_t stride;
        uint32_t row;

        apply_read_settings(png_ptr, state);
        png_read_info(png_ptr, info_ptr);
        if (!png_get_IHDR(png_ptr, info_ptr, &width, &height, &bit_depth,
                          &color_type, &interlace, &compression, &filter)) {
            status = FAILURE;
            goto cleanup;
        }
        (void)bit_depth;
        (void)color_type;
        (void)interlace;
        (void)compression;
        (void)filter;
        if (width < 1 || height < 1) {
            status = INVALID;
            goto cleanup;
        }
        state->width = width;
        state->height = height;
        /* Division-first: width*height*4 cannot overflow here. */
        if ((uint64_t)width > (cap / 4) / (uint64_t)height) {
            status = LIMIT;
            goto cleanup;
        }
        stride = (uint64_t)width * 4;

        png_set_expand(png_ptr);
        png_set_strip_16(png_ptr);
        png_set_gray_to_rgb(png_ptr);
        png_set_add_alpha(png_ptr, 0xff, PNG_FILLER_AFTER);
        passes = png_set_interlace_handling(png_ptr);
        png_read_update_info(png_ptr, info_ptr);
        if (png_get_rowbytes(png_ptr, info_ptr) != (size_t)stride) {
            status = FAILURE;
            goto cleanup;
        }
        for (int pass = 0; pass < passes; pass++) {
            for (row = 0; row < height; row++)
                png_read_row(png_ptr, dst + (uint64_t)row * stride, NULL);
        }
        png_read_end(png_ptr, info_ptr);
        if (state->offset != state->len) {
            status = INVALID; /* trailing bytes after IEND */
            goto cleanup;
        }
        status = 0;
    }

cleanup:
    state->active = 0;
    png_destroy_read_struct(&png_ptr, &info_ptr, NULL);
    if (status == 0)
        *written = (uint64_t)state->width * (uint64_t)state->height * 4;
    free(state);
    return status;
}

static int32_t dimensions_impl(const uint8_t *src, uint64_t len,
                               uint8_t *dst, uint64_t cap,
                               uint64_t *written) {
    io_state *state = (io_state *)calloc(1, sizeof *state);
    png_structp png_ptr = NULL;
    png_infop info_ptr = NULL;
    int32_t status = FAILURE;

    if (state == NULL)
        return FAILURE;
    if (cap != 8) {
        free(state);
        return LIMIT;
    }
    state->src = src;
    state->len = len;
    state->offset = 8;

    png_ptr = png_create_read_struct(PNG_LIBPNG_VER_STRING, state,
                                     provider_error, provider_warn);
    if (png_ptr == NULL) {
        free(state);
        return FAILURE;
    }
    info_ptr = png_create_info_struct(png_ptr);
    if (info_ptr == NULL) {
        png_destroy_read_struct(&png_ptr, NULL, NULL);
        free(state);
        return FAILURE;
    }

    state->active = 1;
    if (setjmp(png_jmpbuf(png_ptr))) {
        status = INVALID;
        goto cleanup;
    }
    {
        uint32_t width = 0, height = 0;
        int bit_depth = 0, color_type = 0, interlace = 0;
        int compression = 0, filter = 0;

        apply_read_settings(png_ptr, state);
        png_read_info(png_ptr, info_ptr);
        if (!png_get_IHDR(png_ptr, info_ptr, &width, &height, &bit_depth,
                          &color_type, &interlace, &compression, &filter)) {
            status = FAILURE;
            goto cleanup;
        }
        if (width < 1 || height < 1) {
            status = INVALID;
            goto cleanup;
        }
        state->width = width;
        state->height = height;
        status = 0;
    }

cleanup:
    state->active = 0;
    png_destroy_read_struct(&png_ptr, &info_ptr, NULL);
    if (status == 0) {
        uint32_t width = state->width;
        uint32_t height = state->height;
        dst[0] = (uint8_t)(width & 0xff);
        dst[1] = (uint8_t)((width >> 8) & 0xff);
        dst[2] = (uint8_t)((width >> 16) & 0xff);
        dst[3] = (uint8_t)((width >> 24) & 0xff);
        dst[4] = (uint8_t)(height & 0xff);
        dst[5] = (uint8_t)((height >> 8) & 0xff);
        dst[6] = (uint8_t)((height >> 16) & 0xff);
        dst[7] = (uint8_t)((height >> 24) & 0xff);
        *written = 8;
    }
    free(state);
    return status;
}

static int32_t encode_impl(const uint8_t *src, uint64_t len, int64_t width,
                           int64_t height, uint8_t *dst, uint64_t cap,
                           uint64_t *written) {
    io_state *state;
    png_structp png_ptr = NULL;
    png_infop info_ptr = NULL;
    int32_t status = FAILURE;
    uint64_t expected;
    uint64_t stride;
    int64_t row;

    if (len > (uint64_t)INT64_MAX)
        return LIMIT;
    if (width < 1 || height < 1)
        return INVALID;
    /* Division-first: (UINT64_MAX/4)/height cannot wrap. */
    if ((uint64_t)width > (UINT64_MAX / 4) / (uint64_t)height)
        return INVALID;
    expected = (uint64_t)width * (uint64_t)height * 4;
    if (len != expected)
        return INVALID;
    if (width > 4294967295LL || height > 4294967295LL)
        return LIMIT;
    stride = (uint64_t)width * 4;

    state = (io_state *)calloc(1, sizeof *state);
    if (state == NULL)
        return FAILURE;
    state->src = src;
    state->len = len;
    state->dst = dst;
    state->cap = cap;

    png_ptr = png_create_write_struct(PNG_LIBPNG_VER_STRING, state,
                                      provider_error, provider_warn);
    if (png_ptr == NULL) {
        free(state);
        return FAILURE;
    }
    info_ptr = png_create_info_struct(png_ptr);
    if (info_ptr == NULL) {
        png_destroy_write_struct(&png_ptr, NULL);
        free(state);
        return FAILURE;
    }

    state->active = 1;
    if (setjmp(png_jmpbuf(png_ptr))) {
        status = state->overflow ? LIMIT : FAILURE;
        goto cleanup;
    }
    png_set_write_fn(png_ptr, state, memory_write, memory_flush);
    png_set_IHDR(png_ptr, info_ptr, (uint32_t)width, (uint32_t)height, 8,
                 PNG_COLOR_TYPE_RGBA, PNG_INTERLACE_NONE,
                 PNG_COMPRESSION_TYPE_DEFAULT, PNG_FILTER_TYPE_DEFAULT);
    png_write_info(png_ptr, info_ptr);
    for (row = 0; row < height; row++)
        png_write_row(png_ptr, src + (uint64_t)row * stride);
    png_write_end(png_ptr, NULL);
    status = state->overflow ? LIMIT : 0;

cleanup:
    state->active = 0;
    png_destroy_write_struct(&png_ptr, &info_ptr);
    if (status == 0)
        *written = state->used;
    free(state);
    return status;
}

int32_t package_png_decode(const uint8_t *src, uint64_t len, uint8_t *dst,
                           uint64_t cap, uint64_t *written) {
    if (len > (uint64_t)INT64_MAX)
        return LIMIT;
    if (len < 8 || png_sig_cmp(src, 0, 8) != 0)
        return INVALID;
    return decode_impl(src, len, dst, cap, written);
}

int32_t package_png_dimensions(const uint8_t *src, uint64_t len,
                               uint8_t *dst, uint64_t cap,
                               uint64_t *written) {
    if (len > (uint64_t)INT64_MAX)
        return LIMIT;
    if (len < 8 || png_sig_cmp(src, 0, 8) != 0)
        return INVALID;
    return dimensions_impl(src, len, dst, cap, written);
}

int32_t package_png_encode(const uint8_t *src, uint64_t len, int64_t width,
                           int64_t height, uint8_t *dst, uint64_t cap,
                           uint64_t *written) {
    return encode_impl(src, len, width, height, dst, cap, written);
}
