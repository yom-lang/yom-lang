/*
 * Single-translation-unit probe for the private bounded binary file engine
 * (F06-03A). `runtime.c` is included from the absolute include directory so
 * the probe exercises the exact production static read/write loops, real OS
 * callbacks and cleanup paths; no archive, symbol replacement, global hook or
 * test-only bypass is used. Scripted callbacks below are local per-operation
 * contexts passed through the production callback structs.
 *
 * The probe creates and removes its fixtures in the current working
 * directory (an isolated temporary directory owned by the Rust test) and
 * exits 0 only when every check passes. It never writes to stdout or stderr
 * on success.
 */
#include <runtime.c>

#define SCRIPT_WRITE_DEFAULT (-3)
#define SCRIPT_WRITE_ERROR (-1)
#define SCRIPT_WRITE_RETRY (-2)

static unsigned char g_sentinel_storage = 0x5A;
static char g_text_sentinel = 'x';
static const unsigned char g_sample[3] = {0x00, 0xFF, 0x80};
static unsigned char g_all_values[256];
static unsigned char g_pattern[131073];

/* ------------------------------------------------------------------ */
/* Real file helpers                                                   */
/* ------------------------------------------------------------------ */

static int check_write_bytes(const char *path, const unsigned char *data,
                             uint64_t length, int64_t expected_status) {
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_os_write_bytes(path, data, length, 17, 29);
    if (status != expected_status) {
        return 1;
    }
    if (yom_live_allocations() != live_before) {
        return 2;
    }
    return 0;
}

static int check_read_bytes(const char *path, int64_t limit,
                            int64_t expected_status,
                            const unsigned char *expected,
                            uint64_t expected_length) {
    int64_t live_before = yom_live_allocations();
    unsigned char *data = &g_sentinel_storage;
    uint64_t length = UINT64_MAX;
    int64_t status = yom_os_read_bytes(path, limit, &data, &length, 17, 29);
    if (status != expected_status) {
        return 1;
    }
    if (expected_status == -1) {
        if (data == NULL || data == &g_sentinel_storage) {
            return 2;
        }
        if (yom_live_allocations() != live_before + 1) {
            yom_free(data);
            return 3;
        }
        if (length != expected_length) {
            yom_free(data);
            return 4;
        }
        if (expected_length > 0 &&
            memcmp(data, expected, (size_t)expected_length) != 0) {
            yom_free(data);
            return 5;
        }
        yom_free(data);
        if (yom_live_allocations() != live_before) {
            return 6;
        }
    } else {
        if (data != NULL || length != 0) {
            return 7;
        }
        if (yom_live_allocations() != live_before) {
            return 8;
        }
    }
    return 0;
}

static int real_roundtrips(void) {
    int rc;
    static const unsigned char eight[8] = {0, 1, 2, 3, 4, 5, 6, 7};

    rc = check_write_bytes("bin-empty.dat", g_sample, 0, -1);
    if (rc != 0) return 10 + rc;
    rc = check_read_bytes("bin-empty.dat", 3, -1, g_sample, 0);
    if (rc != 0) return 20 + rc;
    {
        char *path = yom_string_new("bin-empty.dat", 13, 0, 0);
        int64_t live = yom_live_allocations();
        int grow;
        for (grow = 0; grow <= 1; ++grow) {
            YomBuffer *buffer = NULL;
            if (yom_fs_read_bytes_string(path, 0, &buffer, 0, 0) != -1 ||
                !buffer || !buffer->data || buffer->length || buffer->capacity ||
                yom_live_allocations() != live + 2) return 81;
            if (grow) {
                yom_buffer_push(buffer, 255, 0, 0);
                if (yom_buffer_get(buffer, 0, 0, 0) != 255) return 82;
            }
            yom_buffer_drop(buffer);
            if (yom_live_allocations() != live) return 83;
        }
        yom_string_drop(path);
    }
    if (remove("bin-empty.dat") != 0) return 29;

    rc = check_write_bytes("bin-sample.dat", g_sample, 3, -1);
    if (rc != 0) return 30 + rc;
    rc = check_read_bytes("bin-sample.dat", 3, -1, g_sample, 3);
    if (rc != 0) return 40 + rc;
    if (remove("bin-sample.dat") != 0) return 49;

    rc = check_write_bytes("bin-all.dat", g_all_values, 256, -1);
    if (rc != 0) return 50 + rc;
    rc = check_read_bytes("bin-all.dat", 256, -1, g_all_values, 256);
    if (rc != 0) return 60 + rc;
    if (remove("bin-all.dat") != 0) return 69;

    rc = check_write_bytes("bin-large.dat", g_pattern, 131073, -1);
    if (rc != 0) return 70 + rc;
    rc = check_read_bytes("bin-large.dat", 131073, -1, g_pattern, 131073);
    if (rc != 0) return 80 + rc;
    rc = check_read_bytes("bin-large.dat", 131072, 4, NULL, 0);
    if (rc != 0) return 90 + rc;
    if (remove("bin-large.dat") != 0) return 99;

    rc = check_write_bytes("bin-overwrite.dat", eight, 8, -1);
    if (rc != 0) return 100 + rc;
    rc = check_read_bytes("bin-overwrite.dat", 8, -1, eight, 8);
    if (rc != 0) return 110 + rc;
    rc = check_write_bytes("bin-overwrite.dat", g_sample, 3, -1);
    if (rc != 0) return 120 + rc;
    rc = check_read_bytes("bin-overwrite.dat", 8, -1, g_sample, 3);
    if (rc != 0) return 130 + rc;
    if (remove("bin-overwrite.dat") != 0) return 139;
    return 0;
}

static int real_limits(void) {
    int rc;
    size_t index;
    static const unsigned char one[1] = {0xAB};
    static const unsigned char four[4] = {0x00, 0xFF, 0x80, 0x01};
    static const int64_t bounds[3] = {65535, 65536, 65537};

    /* Limit 0: empty succeeds, one byte is TooLarge. */
    rc = check_write_bytes("bin-limit.dat", g_sample, 0, -1);
    if (rc != 0) return 10 + rc;
    rc = check_read_bytes("bin-limit.dat", 0, -1, g_sample, 0);
    if (rc != 0) return 20 + rc;
    if (remove("bin-limit.dat") != 0) return 29;

    rc = check_write_bytes("bin-limit.dat", one, 1, -1);
    if (rc != 0) return 30 + rc;
    rc = check_read_bytes("bin-limit.dat", 0, 4, NULL, 0);
    if (rc != 0) return 40 + rc;
    if (remove("bin-limit.dat") != 0) return 49;

    /* Limit 3 with lengths 0, 3 and 4. */
    rc = check_write_bytes("bin-limit.dat", g_sample, 0, -1);
    if (rc != 0) return 50 + rc;
    rc = check_read_bytes("bin-limit.dat", 3, -1, g_sample, 0);
    if (rc != 0) return 60 + rc;
    if (remove("bin-limit.dat") != 0) return 69;

    rc = check_write_bytes("bin-limit.dat", g_sample, 3, -1);
    if (rc != 0) return 70 + rc;
    rc = check_read_bytes("bin-limit.dat", 3, -1, g_sample, 3);
    if (rc != 0) return 80 + rc;
    if (remove("bin-limit.dat") != 0) return 89;

    rc = check_write_bytes("bin-limit.dat", four, 4, -1);
    if (rc != 0) return 90 + rc;
    rc = check_read_bytes("bin-limit.dat", 3, 4, NULL, 0);
    if (rc != 0) return 100 + rc;
    if (remove("bin-limit.dat") != 0) return 109;

    /* Exact fits and one byte over at the transfer boundary. */
    for (index = 0; index < 3; index += 1) {
        int64_t bound = bounds[index];
        uint64_t size = (uint64_t)bound;
        rc = check_write_bytes("bin-bound.dat", g_pattern, size, -1);
        if (rc != 0) return 200 + (int)index * 20 + rc;
        rc = check_read_bytes("bin-bound.dat", bound, -1, g_pattern, size);
        if (rc != 0) return 210 + (int)index * 20 + rc;
        rc = check_write_bytes("bin-bound.dat", g_pattern, size + 1, -1);
        if (rc != 0) return 220 + (int)index * 20 + rc;
        rc = check_read_bytes("bin-bound.dat", bound, 4, NULL, 0);
        if (rc != 0) return 230 + (int)index * 20 + rc;
        if (remove("bin-bound.dat") != 0) return 240 + (int)index * 20;
    }

    /* INT64_MAX must allocate only the tiny initial capacity. */
    rc = check_write_bytes("bin-tiny.dat", g_pattern, 5, -1);
    if (rc != 0) return 300 + rc;
    rc = check_read_bytes("bin-tiny.dat", INT64_MAX, -1, g_pattern, 5);
    if (rc != 0) return 310 + rc;
    if (remove("bin-tiny.dat") != 0) return 319;

    /* Negative limit is rejected before path work/open; a nonnegative
     * limit on the same missing path reaches the open error mapping. */
    rc = check_read_bytes("bin-absent.dat", -1, 4, NULL, 0);
    if (rc != 0) return 330 + rc;
    rc = check_read_bytes("bin-absent.dat", INT64_MIN, 4, NULL, 0);
    if (rc != 0) return 340 + rc;
    rc = check_read_bytes("bin-absent.dat", 3, 1, NULL, 0);
    if (rc != 0) return 350 + rc;
    rc = check_read_bytes("bin-absent.dat", 0, 1, NULL, 0);
    if (rc != 0) return 360 + rc;
    return 0;
}

static int text_wrapper_checks(void) {
    int rc;
    char *out = &g_text_sentinel;
    int64_t live_before;
    int64_t status;

    /* Binary payload reading skips UTF-8 validation; the text wrapper still
     * validates after a successful in-limit read and reports InvalidText 3. */
    rc = check_write_bytes("bin-text.dat", g_sample, 3, -1);
    if (rc != 0) return 10 + rc;
    live_before = yom_live_allocations();
    status = yom_fs_read_text("bin-text.dat", &out, 17, 29);
    if (status != 3 || out != NULL ||
        yom_live_allocations() != live_before) {
        (void)remove("bin-text.dat");
        return 20;
    }
    if (remove("bin-text.dat") != 0) return 29;

    /* The text wrapper keeps its preflight validation and ownership. */
    out = &g_text_sentinel;
    status = yom_fs_write_text("bin-text.txt", "hello", 17, 29);
    if (status != -1 || yom_live_allocations() != live_before) {
        (void)remove("bin-text.txt");
        return 30;
    }
    status = yom_fs_read_text("bin-text.txt", &out, 17, 29);
    if (status != -1 || out == NULL || out == &g_text_sentinel) {
        (void)remove("bin-text.txt");
        return 40;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_string_drop(out);
        (void)remove("bin-text.txt");
        return 50;
    }
    if (strcmp(out, "hello") != 0) {
        yom_string_drop(out);
        (void)remove("bin-text.txt");
        return 60;
    }
    yom_string_drop(out);
    if (yom_live_allocations() != live_before) {
        (void)remove("bin-text.txt");
        return 70;
    }
    if (remove("bin-text.txt") != 0) return 79;
    return 0;
}

/* ------------------------------------------------------------------ */
/* Scripted callbacks for the shared production loops                  */
/* ------------------------------------------------------------------ */

static void trace_append(char *trace, uint64_t *length, char event) {
    if (*length < 15) {
        trace[*length] = event;
        *length += 1;
        trace[*length] = '\0';
    }
}

typedef struct {
    const unsigned char *data;
    uint64_t data_length;
    uint64_t position;
    uint64_t chunk_caps[8];
    int64_t error_on_call;
    int64_t retry_on_call;
    int64_t error_tag;
    uint64_t call_count;
    uint64_t requests[16];
    uint64_t close_count;
    char trace[16];
    uint64_t trace_length;
} ScriptRead;

static void script_read_init(ScriptRead *script,
                             const unsigned char *data,
                             uint64_t data_length) {
    memset(script, 0, sizeof(*script));
    script->data = data;
    script->data_length = data_length;
}

static int64_t script_read(void *context, unsigned char *data,
                           uint64_t capacity, uint64_t *out_count) {
    ScriptRead *script = (ScriptRead *)context;
    uint64_t index = script->call_count;
    uint64_t cap;
    uint64_t amount;
    script->call_count += 1;
    if (index < 16) {
        script->requests[index] = capacity;
    }
    trace_append(script->trace, &script->trace_length, 'r');
    *out_count = 0;
    if (script->retry_on_call == (int64_t)script->call_count) {
        return YOM_OS_IO_RETRY;
    }
    if (script->error_on_call == (int64_t)script->call_count) {
        return script->error_tag;
    }
    if (script->position >= script->data_length) {
        return YOM_OS_IO_OK;
    }
    amount = script->data_length - script->position;
    cap = capacity;
    if (index < 8 && script->chunk_caps[index] != 0 &&
        script->chunk_caps[index] < cap) {
        cap = script->chunk_caps[index];
    }
    if (amount > cap) {
        amount = cap;
    }
    memcpy(data, script->data + (size_t)script->position, (size_t)amount);
    script->position += amount;
    *out_count = amount;
    return YOM_OS_IO_OK;
}

static void script_read_close(void *context) {
    ScriptRead *script = (ScriptRead *)context;
    script->close_count += 1;
    trace_append(script->trace, &script->trace_length, 'c');
}

typedef struct {
    int64_t steps[8];
    int64_t error_tag;
    int64_t flush_tag;
    uint64_t call_count;
    uint64_t requests[16];
    uint64_t sink_length;
    unsigned char sink[16];
    uint64_t flush_count;
    uint64_t close_count;
    char trace[16];
    uint64_t trace_length;
} ScriptWrite;

static void script_write_init(ScriptWrite *script) {
    size_t index;
    memset(script, 0, sizeof(*script));
    for (index = 0; index < 8; index += 1) {
        script->steps[index] = SCRIPT_WRITE_DEFAULT;
    }
    script->flush_tag = YOM_OS_IO_OK;
}

static int64_t script_write(void *context, const unsigned char *data,
                            uint64_t capacity, uint64_t *out_count) {
    ScriptWrite *script = (ScriptWrite *)context;
    uint64_t index = script->call_count;
    int64_t step;
    uint64_t amount;
    script->call_count += 1;
    if (index < 16) {
        script->requests[index] = capacity;
    }
    trace_append(script->trace, &script->trace_length, 'w');
    *out_count = 0;
    step = index < 8 ? script->steps[index] : SCRIPT_WRITE_DEFAULT;
    if (step == SCRIPT_WRITE_RETRY) {
        return YOM_OS_IO_RETRY;
    }
    if (step == SCRIPT_WRITE_ERROR) {
        return script->error_tag;
    }
    amount = step == SCRIPT_WRITE_DEFAULT ? capacity : (uint64_t)step;
    if (amount > capacity) {
        amount = capacity;
    }
    if (amount > 0) {
        if (amount > sizeof(script->sink) - script->sink_length) {
            return 5;
        }
        memcpy(script->sink + (size_t)script->sink_length, data,
               (size_t)amount);
        script->sink_length += amount;
    }
    *out_count = amount;
    return YOM_OS_IO_OK;
}

static int64_t script_flush(void *context) {
    ScriptWrite *script = (ScriptWrite *)context;
    script->flush_count += 1;
    trace_append(script->trace, &script->trace_length, 'f');
    if (script->flush_tag != YOM_OS_IO_OK) {
        return script->flush_tag;
    }
    return YOM_OS_IO_OK;
}

static void script_write_close(void *context) {
    ScriptWrite *script = (ScriptWrite *)context;
    script->close_count += 1;
    trace_append(script->trace, &script->trace_length, 'c');
}

static void bind_read_callbacks(YomOsReadCallbacks *callbacks,
                                ScriptRead *script) {
    callbacks->context = script;
    callbacks->read = script_read;
    callbacks->close = script_read_close;
}

static void bind_write_callbacks(YomOsWriteCallbacks *callbacks,
                                 ScriptWrite *script) {
    callbacks->context = script;
    callbacks->write = script_write;
    callbacks->flush = script_flush;
    callbacks->close = script_write_close;
}

static int scripted_read_split(void) {
    ScriptRead script;
    YomOsReadCallbacks callbacks;
    unsigned char *data = &g_sentinel_storage;
    uint64_t length = UINT64_MAX;
    int64_t live_before = yom_live_allocations();
    int64_t status;

    script_read_init(&script, g_sample, 3);
    script.chunk_caps[0] = 1;
    script.chunk_caps[1] = 2;
    bind_read_callbacks(&callbacks, &script);
    status = yom_os_read_loop(&callbacks, 3, &data, &length, 17, 29);
    if (status != -1 || data == NULL || data == &g_sentinel_storage ||
        length != 3 || memcmp(data, g_sample, 3) != 0) {
        if (data != NULL && data != &g_sentinel_storage) {
            yom_free(data);
        }
        return 1;
    }
    if (script.call_count != 3 || script.requests[0] != 3 ||
        script.requests[1] != 2 || script.requests[2] != 1) {
        yom_free(data);
        return 2;
    }
    if (script.position != 3 || script.close_count != 1 ||
        script.trace_length != 4 || memcmp(script.trace, "rrrc", 4) != 0) {
        yom_free(data);
        return 3;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_free(data);
        return 4;
    }
    yom_free(data);
    if (yom_live_allocations() != live_before) {
        return 5;
    }
    return 0;
}

static int scripted_read_error_after_first(void) {
    ScriptRead script;
    YomOsReadCallbacks callbacks;
    unsigned char *data = &g_sentinel_storage;
    uint64_t length = UINT64_MAX;
    int64_t live_before = yom_live_allocations();
    int64_t status;

    script_read_init(&script, g_sample, 3);
    script.chunk_caps[0] = 1;
    script.error_on_call = 2;
    script.error_tag = 2;
    bind_read_callbacks(&callbacks, &script);
    status = yom_os_read_loop(&callbacks, 3, &data, &length, 17, 29);
    if (status != 2 || data != NULL || length != 0) {
        return 1;
    }
    if (script.call_count != 2 || script.requests[0] != 3 ||
        script.requests[1] != 2 || script.position != 1) {
        return 2;
    }
    if (script.close_count != 1 || script.trace_length != 3 ||
        memcmp(script.trace, "rrc", 3) != 0) {
        return 3;
    }
    if (yom_live_allocations() != live_before) {
        return 4;
    }
    return 0;
}

static int scripted_read_retry_and_empty(void) {
    ScriptRead script;
    YomOsReadCallbacks callbacks;
    unsigned char *data = &g_sentinel_storage;
    uint64_t length = UINT64_MAX;
    int64_t live_before = yom_live_allocations();
    int64_t status;

    script_read_init(&script, g_sample, 3);
    script.retry_on_call = 1;
    bind_read_callbacks(&callbacks, &script);
    status = yom_os_read_loop(&callbacks, 3, &data, &length, 17, 29);
    if (status != -1 || data == NULL || data == &g_sentinel_storage ||
        length != 3 || memcmp(data, g_sample, 3) != 0) {
        if (data != NULL && data != &g_sentinel_storage) {
            yom_free(data);
        }
        return 1;
    }
    if (script.call_count != 3 || script.requests[0] != 3 ||
        script.requests[1] != 3 || script.requests[2] != 1) {
        yom_free(data);
        return 2;
    }
    if (script.close_count != 1 || script.trace_length != 4 ||
        memcmp(script.trace, "rrrc", 4) != 0 ||
        yom_live_allocations() != live_before + 1) {
        yom_free(data);
        return 3;
    }
    yom_free(data);
    if (yom_live_allocations() != live_before) {
        return 4;
    }

    script_read_init(&script, g_sample, 0);
    bind_read_callbacks(&callbacks, &script);
    data = &g_sentinel_storage;
    length = UINT64_MAX;
    status = yom_os_read_loop(&callbacks, 3, &data, &length, 17, 29);
    if (status != -1 || data == NULL || data == &g_sentinel_storage ||
        length != 0 || script.call_count != 1 || script.close_count != 1 ||
        script.trace_length != 2 || memcmp(script.trace, "rc", 2) != 0) {
        if (data != NULL && data != &g_sentinel_storage) {
            yom_free(data);
        }
        return 5;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_free(data);
        return 6;
    }
    yom_free(data);
    if (yom_live_allocations() != live_before) {
        return 7;
    }
    return 0;
}

static int scripted_read_cases(void) {
    int rc = scripted_read_split();
    if (rc != 0) return 10 + rc;
    rc = scripted_read_error_after_first();
    if (rc != 0) return 20 + rc;
    rc = scripted_read_retry_and_empty();
    if (rc != 0) return 30 + rc;
    return 0;
}

static int scripted_write_cases(void) {
    ScriptWrite script;
    YomOsWriteCallbacks callbacks;
    int64_t live_before;
    int64_t status;

    /* Progress 1 then 2, then flush and one close. */
    script_write_init(&script);
    script.steps[0] = 1;
    script.steps[1] = 2;
    bind_write_callbacks(&callbacks, &script);
    live_before = yom_live_allocations();
    status = yom_os_write_loop(&callbacks, g_sample, 3);
    if (status != -1 || script.call_count != 2 || script.requests[0] != 3 ||
        script.requests[1] != 2) {
        return 1;
    }
    if (script.sink_length != 3 || memcmp(script.sink, g_sample, 3) != 0 ||
        script.flush_count != 1 || script.close_count != 1 ||
        script.trace_length != 4 || memcmp(script.trace, "wwfc", 4) != 0 ||
        yom_live_allocations() != live_before) {
        return 2;
    }

    /* Error after one byte: prefix stays, no flush, one close. */
    script_write_init(&script);
    script.steps[0] = 1;
    script.steps[1] = SCRIPT_WRITE_ERROR;
    script.error_tag = 2;
    bind_write_callbacks(&callbacks, &script);
    status = yom_os_write_loop(&callbacks, g_sample, 3);
    if (status != 2 || script.call_count != 2 || script.requests[0] != 3 ||
        script.requests[1] != 2) {
        return 3;
    }
    if (script.sink_length != 1 || script.sink[0] != 0x00 ||
        script.flush_count != 0 || script.close_count != 1 ||
        script.trace_length != 3 || memcmp(script.trace, "wwc", 3) != 0 ||
        yom_live_allocations() != live_before) {
        return 4;
    }

    /* Zero progress is Io 5 with no retry, no flush and one close. */
    script_write_init(&script);
    script.steps[0] = 0;
    bind_write_callbacks(&callbacks, &script);
    status = yom_os_write_loop(&callbacks, g_sample, 3);
    if (status != 5 || script.call_count != 1 || script.requests[0] != 3 ||
        script.sink_length != 0 || script.flush_count != 0 ||
        script.close_count != 1 || script.trace_length != 2 ||
        memcmp(script.trace, "wc", 2) != 0 ||
        yom_live_allocations() != live_before) {
        return 5;
    }

    /* Flush failure overrides success and still closes once. */
    script_write_init(&script);
    script.steps[0] = 1;
    script.steps[1] = 2;
    script.flush_tag = 2;
    bind_write_callbacks(&callbacks, &script);
    status = yom_os_write_loop(&callbacks, g_sample, 3);
    if (status != 2 || script.call_count != 2 || script.sink_length != 3 ||
        memcmp(script.sink, g_sample, 3) != 0 || script.flush_count != 1 ||
        script.close_count != 1 || script.trace_length != 4 ||
        memcmp(script.trace, "wwfc", 4) != 0 ||
        yom_live_allocations() != live_before) {
        return 6;
    }

    /* Interrupted write retries without advancing before completing. */
    script_write_init(&script);
    script.steps[0] = SCRIPT_WRITE_RETRY;
    bind_write_callbacks(&callbacks, &script);
    status = yom_os_write_loop(&callbacks, g_sample, 3);
    if (status != -1 || script.call_count != 2 || script.requests[0] != 3 ||
        script.requests[1] != 3 || script.sink_length != 3 ||
        memcmp(script.sink, g_sample, 3) != 0 || script.flush_count != 1 ||
        script.close_count != 1 || script.trace_length != 4 ||
        memcmp(script.trace, "wwfc", 4) != 0 ||
        yom_live_allocations() != live_before) {
        return 7;
    }

    /* Empty write still flushes on hosts that require it and closes once. */
    script_write_init(&script);
    bind_write_callbacks(&callbacks, &script);
    status = yom_os_write_loop(&callbacks, g_sample, 0);
    if (status != -1 || script.call_count != 0 || script.sink_length != 0 ||
        script.flush_count != 1 || script.close_count != 1 ||
        script.trace_length != 2 || memcmp(script.trace, "fc", 2) != 0 ||
        yom_live_allocations() != live_before) {
        return 8;
    }
    return 0;
}

int main(void) {
    uint64_t index;
    int rc;

    yom_runtime_init();
    for (index = 0; index < 256; index += 1) {
        g_all_values[index] = (unsigned char)index;
    }
    for (index = 0; index < 131073; index += 1) {
        g_pattern[index] = (unsigned char)(index % 256);
    }
    rc = real_roundtrips();
    if (rc != 0) return 1000 + rc;
    rc = real_limits();
    if (rc != 0) return 2000 + rc;
    rc = text_wrapper_checks();
    if (rc != 0) return 3000 + rc;
    rc = scripted_read_cases();
    if (rc != 0) return 4000 + rc;
    rc = scripted_write_cases();
    if (rc != 0) return 5000 + rc;
    if (yom_live_allocations() != 0) {
        return 6000;
    }
    yom_check_leaks();
    return 0;
}
