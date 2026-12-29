//! Host-side C probes for the production JSON adapters
//! (`yom_json_parse`, `yom_json_serialize`, `yom_json_field`,
//! `yom_json_at`, `yom_json_as_string`, `yom_json_as_int`,
//! `yom_json_as_bool`, `yom_json_is_null`, plus `yom_json_clone` /
//! `yom_json_drop`; P5.15, ADR-030, D-A4-3).
//!
//! The probes materialize the embedded runtime archive and link
//! tiny C programs with `cc` on Linux or MSVC `cl.exe` (`/MT`,
//! matching the runtime archive) on native Windows. They require
//! byte-for-byte parity with the private Rust engine: canonical
//! round-trips, every error tag with its exact offset and
//! precedence, the 8 MiB / 64-container / 262,144-value limits at
//! and over the boundary, maximal common-prefix keys and duplicate
//! detection, extraction independence after the parent is dropped,
//! presence versus absence, wrong-kind reads, `as_int` token
//! classes and range, invalid UTF-8 and BOM handling, string
//! escapes and surrogate pairs, descriptor leaf kind 8, defensive
//! NULL handling, and exact tracked-allocation accounting (three
//! per owned JsonValue, one per returned string, zero on
//! absent/error extraction and scalar reads).

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_runtime::runtime_archive;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "yom-runtime-json-production-{label}-{}-{counter}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir creates");
    path
}

fn compile_probe(label: &str, source: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(label);
    let c_file = dir.join("probe.c");
    let archive_name = if cfg!(windows) {
        "yom_runtime.lib"
    } else {
        "libyom_runtime.a"
    };
    let binary_name = if cfg!(windows) { "probe.exe" } else { "probe" };
    let archive = dir.join(archive_name);
    let binary = dir.join(binary_name);
    fs::write(&c_file, source).expect("C source writes");
    fs::write(&archive, runtime_archive()).expect("archive writes");
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cl.exe");
        command
            .current_dir(&dir)
            .args(["/nologo", "/std:c11", "/O2", "/MT", "/W4"])
            .arg(&c_file)
            .arg(&archive)
            .arg(format!("/Fe{}", binary.display()))
            .args(["/link", "/INCREMENTAL:NO"]);
        command
    } else {
        let mut command = Command::new("cc");
        command
            .arg("-std=c11")
            .arg(&c_file)
            .arg(&archive)
            .arg("-o")
            .arg(&binary);
        command
    };
    let output = command.output().expect("probe compiler spawns");
    assert!(
        output.status.success(),
        "probe compile failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (dir, binary)
}

fn run_probe(label: &str, source: &str) {
    let (dir, binary) = compile_probe(label, source);
    let run = Command::new(&binary).output().expect("probe runs");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run.status.success(),
        "{label} probe failed with {:?}: stdout={} stderr={}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        run.stdout.is_empty(),
        "{label} probe must not write to stdout: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    assert!(
        run.stderr.is_empty(),
        "{label} probe must not write to stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn roundtrip_canonical_bytes_and_scalar_roots() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column);
int64_t yom_json_field(const YomJsonValue *value, const char *key,
                       YomJsonValue **out, int64_t *out_present,
                       int64_t line, int64_t column);
int64_t yom_json_at(const YomJsonValue *value, int64_t index,
                    YomJsonValue **out, int64_t *out_present, int64_t line,
                    int64_t column);
int64_t yom_json_as_string(const YomJsonValue *value, char **out,
                           int64_t line, int64_t column);
int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out,
                        int64_t line, int64_t column);
int64_t yom_json_as_bool(const YomJsonValue *value, int64_t *out,
                         int64_t line, int64_t column);
int64_t yom_json_is_null(const YomJsonValue *value);
void yom_json_drop(YomJsonValue *value);

static char sentinel_storage;

static int parse_ok(const char *text, YomJsonValue **out) {
    int64_t detail = -777;
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_json_parse(text, out, &detail, 3, 5);
    if (status != -1 || *out == NULL) {
        return 1;
    }
    if (yom_live_allocations() != live_before + 3) {
        return 1;
    }
    return 0;
}

static int check_serialize(const YomJsonValue *value, const char *expected) {
    int64_t live_before = yom_live_allocations();
    char *actual = yom_json_serialize(value, 3, 5);
    if (actual == NULL) {
        return 1;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_string_drop(actual);
        return 1;
    }
    if (strcmp(actual, expected) != 0) {
        yom_string_drop(actual);
        return 1;
    }
    yom_string_drop(actual);
    return yom_live_allocations() == live_before ? 0 : 1;
}

static int check_as_string(const YomJsonValue *value, const char *expected) {
    int64_t live_before = yom_live_allocations();
    char *actual = NULL;
    int64_t status = yom_json_as_string(value, &actual, 3, 5);
    if (status != -1 || actual == NULL) {
        return 1;
    }
    if (yom_live_allocations() != live_before + 1) {
        yom_string_drop(actual);
        return 1;
    }
    if (strcmp(actual, expected) != 0) {
        yom_string_drop(actual);
        return 1;
    }
    yom_string_drop(actual);
    return yom_live_allocations() == live_before ? 0 : 1;
}

static int check_as_bool(const YomJsonValue *value, int64_t expected) {
    int64_t actual = 999;
    if (yom_json_as_bool(value, &actual, 3, 5) != -1) {
        return 1;
    }
    return actual == expected ? 0 : 1;
}

static int field_present(const YomJsonValue *value, const char *key,
                         YomJsonValue **out) {
    int64_t present = 99;
    int64_t live_before = yom_live_allocations();
    *out = (YomJsonValue *)(void *)&sentinel_storage;
    if (yom_json_field(value, key, out, &present, 3, 5) != -1) {
        return 1;
    }
    if (present != 1 || *out == NULL ||
        *out == (YomJsonValue *)(void *)&sentinel_storage) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int at_present(const YomJsonValue *value, int64_t index,
                      YomJsonValue **out) {
    int64_t present = 99;
    int64_t live_before = yom_live_allocations();
    *out = (YomJsonValue *)(void *)&sentinel_storage;
    if (yom_json_at(value, index, out, &present, 3, 5) != -1) {
        return 1;
    }
    if (present != 1 || *out == NULL ||
        *out == (YomJsonValue *)(void *)&sentinel_storage) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

int main(void) {
    static const char del_text[] = {'"', (char)0x7F, '"', 0};
    YomJsonValue *value = NULL;
    YomJsonValue *name = NULL;
    YomJsonValue *items = NULL;
    YomJsonValue *element = NULL;
    YomJsonValue *third = NULL;
    YomJsonValue *number = NULL;

    yom_runtime_init();

    if (parse_ok("{\"name\":\"\xE9\x9B\xAA\",\"items\":[null,true,{\"n\":1.20e+3}]}",
                 &value)) {
        return 10;
    }
    if (check_serialize(
            value,
            "{\"name\":\"\xE9\x9B\xAA\",\"items\":[null,true,{\"n\":1.20e+3}]}")) {
        yom_json_drop(value);
        return 11;
    }
    if (field_present(value, "name", &name)) return 12;
    if (check_as_string(name, "\xE9\x9B\xAA")) return 13;
    yom_json_drop(name);
    name = NULL;
    if (field_present(value, "items", &items)) return 14;
    if (at_present(items, 0, &element)) return 15;
    if (!yom_json_is_null(element)) return 16;
    yom_json_drop(element);
    element = NULL;
    if (at_present(items, 1, &element)) return 17;
    if (check_as_bool(element, 1)) return 18;
    yom_json_drop(element);
    element = NULL;
    if (at_present(items, 2, &third)) return 19;
    if (field_present(third, "n", &number)) return 20;
    if (check_serialize(number, "1.20e+3")) return 21;
    {
        int64_t out_int = 999;
        if (yom_json_as_int(number, &out_int, 3, 5) != 7 || out_int != 0) {
            return 22;
        }
    }
    yom_json_drop(number);
    yom_json_drop(third);
    yom_json_drop(items);
    yom_json_drop(value);
    value = NULL;

    if (parse_ok(" { \"b\" : [ 1.20e+3 , -0 , 0.0E-0 ] , \"a\" : { } } ",
                 &value)) {
        return 30;
    }
    if (check_serialize(value, "{\"b\":[1.20e+3,-0,0.0E-0],\"a\":{}}")) {
        return 31;
    }
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("\"hi\"", &value)) return 40;
    if (check_as_string(value, "hi")) return 41;
    if (yom_json_is_null(value)) return 42;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("true", &value)) return 43;
    if (check_as_bool(value, 1)) return 44;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("false", &value)) return 45;
    if (check_as_bool(value, 0)) return 46;
    if (yom_json_is_null(value)) return 47;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("null", &value)) return 48;
    if (!yom_json_is_null(value)) return 49;
    if (check_serialize(value, "null")) return 50;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("[]", &value)) return 51;
    if (check_serialize(value, "[]")) return 52;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("{}", &value)) return 53;
    if (check_serialize(value, "{}")) return 54;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("\"\"", &value)) return 55;
    if (check_as_string(value, "")) return 56;
    if (check_serialize(value, "\"\"")) return 57;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("\"a" "\\/" "b" "\\u0041" "\\n" "\\\\" "\\\"" "\\u00e9\"", &value)) {
        return 60;
    }
    if (check_serialize(value, "\"a/bA\\n" "\\\\" "\\\"" "\xC3\xA9\"")) return 61;
    if (check_as_string(value, "a/bA\n" "\\" "\"" "\xC3\xA9")) return 62;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("\"" "\\uD83D" "\\uDE00" "\"", &value)) return 63;
    if (check_serialize(value, "\"\xF0\x9F\x98\x80\"")) return 64;
    if (check_as_string(value, "\xF0\x9F\x98\x80")) return 65;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("\"" "\\u0001" "\\u001F" "\"", &value)) return 66;
    if (check_serialize(value, "\"\\u0001\\u001f\"")) return 67;
    if (check_as_string(value, "\x01\x1f")) return 68;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("\"" "\\n" "\\r" "\\t" "\\b" "\\f" "\\\\" "\\\"" "\"", &value)) {
        return 69;
    }
    if (check_serialize(value,
                        "\"" "\\n" "\\r" "\\t" "\\b" "\\f" "\\\\" "\\\"" "\"")) {
        return 70;
    }
    if (check_as_string(value, "\n\r\t\b\f" "\\" "\"")) return 71;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok(del_text, &value)) return 72;
    if (check_serialize(value, del_text)) return 73;
    if (check_as_string(value, "\x7F")) return 74;
    yom_json_drop(value);
    value = NULL;

    if (yom_live_allocations() != 0) return 80;
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("roundtrip", source);
}

#[test]
fn parse_errors_report_exact_tags_offsets_and_precedence() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column);
void yom_json_drop(YomJsonValue *value);

static char sentinel_storage;

typedef struct {
    const char *input;
    int64_t tag;
    int64_t detail;
} ErrorCase;

static const char bom_and_object[] = {
    (char)0xEF, (char)0xBB, (char)0xBF, '{', '}', 0};
static const char invalid_ff[] = {(char)0xFF, 0};
static const char invalid_inside[] = {'"', (char)0xC3, '(', '"', 0};
static const char truncated_inside[] = {'"', (char)0xE9, (char)0x9B, '"', 0};
static const char overlong_inside[] = {'"', (char)0xC0, (char)0xAF, '"', 0};

static const ErrorCase cases[] = {
    {"", 0, 0},
    {"   ", 0, 3},
    {bom_and_object, 0, 0},
    {invalid_ff, 0, 0},
    {invalid_inside, 0, 1},
    {truncated_inside, 0, 1},
    {overlong_inside, 0, 1},
    {"{}x", 1, 2},
    {"{} x", 1, 3},
    {"1 2", 1, 2},
    {"truex", 1, 4},
    {"01", 1, 1},
    {"[1,]", 0, 3},
    {"{\"\xE9\x9B\xAA\":}", 0, 7},
    {"{", 0, 1},
    {"[", 0, 1},
    {"\"abc", 0, 4},
    {"\"a\\x\"", 0, 3},
    {"\"a\nb\"", 0, 2},
    {"\"\\u00G0\"", 0, 5},
    {"\"\\u01", 0, 5},
    {"[1 2]", 0, 3},
    {"{\"a\" 1}", 0, 5},
    {"{\"a\":}", 0, 5},
    {"{\"a\":1,}", 0, 7},
    {"{\"a\":1 \"b\":2}", 0, 7},
    {"tru", 0, 3},
    {"trux", 0, 3},
    {"nulL", 0, 3},
    {"-", 0, 1},
    {"-x", 0, 1},
    {"[01]", 0, 2},
    {"1.", 0, 2},
    {"[1.]", 0, 3},
    {"1e", 0, 2},
    {"[1e+]", 0, 4},
    {"+1", 0, 0},
    {".5", 0, 0},
    {"NaN", 0, 0},
    {"{]", 0, 1},
    {"[}", 0, 1},
    {"{\"a\":1,\"a\":2}", 2, 7},
    {"{\"a\":1,\"\\u0061\":2}", 2, 7},
    {"{\"a\":1,\"a\"}", 2, 7},
    {"\"\\uD800\"", 3, 1},
    {"\"\\uDC00\"", 3, 1},
    {"\"\\uD800\\u0041\"", 3, 1},
    {"\"a\\uDFFF\"", 3, 2},
    {"\"\\u0000\"", 5, 1},
    {"{\"\\u0000\":1}", 5, 2},
};

static int expect_error(const char *input, int64_t tag, int64_t detail) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t detail_out = -777;
    int64_t live_before = yom_live_allocations();
    int64_t status = yom_json_parse(input, &out, &detail_out, 9, 4);
    if (status != tag) return 1;
    if (out != NULL) return 1;
    if (detail_out != detail) return 1;
    if (yom_live_allocations() != live_before) return 1;
    return 0;
}

int main(void) {
    uint64_t index;
    YomJsonValue *out = NULL;
    int64_t detail = -777;
    int64_t live_before;
    int64_t alloc_before;
    int64_t free_before;

    yom_runtime_init();
    for (index = 0; index < sizeof(cases) / sizeof(cases[0]); index += 1) {
        if (expect_error(cases[index].input, cases[index].tag,
                         cases[index].detail)) {
            return 20 + (int)index;
        }
    }

    if (yom_json_parse("{\"a\":}", &out, NULL, 9, 4) != 0 || out != NULL) {
        return 100;
    }
    if (yom_json_parse("\"ok\"", &out, NULL, 9, 4) != -1 || out == NULL) {
        return 101;
    }
    yom_json_drop(out);
    out = NULL;

    live_before = yom_live_allocations();
    alloc_before = yom_alloc_count();
    free_before = yom_free_count();
    out = (YomJsonValue *)(void *)&sentinel_storage;
    detail = 99;
    if (yom_json_parse(NULL, &out, &detail, 9, 4) != 0 || out != NULL ||
        detail != 0) {
        return 110;
    }
    if (yom_json_parse("1", NULL, &detail, 9, 4) != 0 || detail != 0) {
        return 111;
    }
    if (yom_json_parse("1", NULL, NULL, 9, 4) != 0) {
        return 112;
    }
    if (yom_live_allocations() != live_before ||
        yom_alloc_count() != alloc_before ||
        yom_free_count() != free_before) {
        return 113;
    }

    detail = -777;
    if (yom_json_parse("{\"a\":[1]}", &out, &detail, 9, 4) != -1 ||
        out == NULL) {
        return 120;
    }
    {
        char *serialized = yom_json_serialize(out, 9, 4);
        int failed = serialized == NULL || strcmp(serialized, "{\"a\":[1]}") != 0;
        yom_string_drop(serialized);
        if (failed) return 121;
    }
    yom_json_drop(out);
    out = NULL;

    if (yom_live_allocations() != 0) return 122;
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("parse-errors", source);
}

#[test]
fn limits_at_and_over_each_boundary() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column);
int64_t yom_json_at(const YomJsonValue *value, int64_t index,
                    YomJsonValue **out, int64_t *out_present, int64_t line,
                    int64_t column);
int64_t yom_json_as_string(const YomJsonValue *value, char **out,
                           int64_t line, int64_t column);
void yom_json_drop(YomJsonValue *value);

static char sentinel_storage;

static int parse_ok(const char *text, YomJsonValue **out) {
    int64_t detail = -777;
    int64_t live_before = yom_live_allocations();
    if (yom_json_parse(text, out, &detail, 6, 2) != -1 || *out == NULL) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int expect_error(const char *input, int64_t tag, int64_t detail) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t detail_out = -777;
    int64_t live_before = yom_live_allocations();
    if (yom_json_parse(input, &out, &detail_out, 6, 2) != tag) return 1;
    if (out != NULL || detail_out != detail) return 1;
    return yom_live_allocations() == live_before ? 0 : 1;
}

static int check_serialize_text(const YomJsonValue *value, const char *expected) {
    char *actual = yom_json_serialize(value, 6, 2);
    int failed;
    if (actual == NULL) return 1;
    failed = strcmp(actual, expected) != 0;
    yom_string_drop(actual);
    return failed;
}

static uint64_t build_values(char *buffer, uint64_t elements) {
    uint64_t position = 0;
    uint64_t index;
    buffer[position++] = '[';
    for (index = 0; index < elements; index += 1) {
        if (index > 0) buffer[position++] = ',';
        buffer[position++] = '0';
    }
    buffer[position++] = ']';
    buffer[position] = '\0';
    return position;
}

int main(void) {
    YomJsonValue *value = NULL;
    YomJsonValue *element = NULL;
    char *buffer;
    char *text;
    char *decoded;
    uint64_t index;
    uint64_t position;
    uint64_t over_object_quote;
    int64_t present;
    int64_t status;

    yom_runtime_init();

    buffer = (char *)malloc((size_t)8388608 + 2);
    if (buffer == NULL) return 10;
    buffer[0] = '"';
    memset(buffer + 1, 'a', (size_t)8388606);
    buffer[8388607] = '"';
    buffer[8388608] = '\0';
    if (parse_ok(buffer, &value)) return 11;
    if (check_serialize_text(value, buffer)) return 12;
    decoded = NULL;
    if (yom_json_as_string(value, &decoded, 6, 2) != -1 || decoded == NULL) {
        return 13;
    }
    if ((uint64_t)strlen(decoded) != 8388606ULL || decoded[0] != 'a' ||
        decoded[8388605] != 'a') {
        return 14;
    }
    yom_string_drop(decoded);
    decoded = NULL;
    yom_json_drop(value);
    value = NULL;

    memset(buffer + 1, 'a', (size_t)8388607);
    buffer[8388608] = '"';
    buffer[8388609] = '\0';
    if (expect_error(buffer, 4, 8388608)) return 15;

    buffer[0] = (char)0xEF;
    buffer[1] = (char)0xBB;
    buffer[2] = (char)0xBF;
    memset(buffer + 3, 'b', (size_t)8388606);
    buffer[8388609] = '\0';
    if (expect_error(buffer, 4, 8388608)) return 16;
    free(buffer);
    buffer = NULL;

    {
        char depth_ok[129];
        char depth_scalar[130];
        char depth_over[131];
        for (index = 0; index < 64; index += 1) {
            depth_ok[index] = '[';
            depth_ok[64 + index] = ']';
            depth_scalar[index] = '[';
            depth_scalar[65 + index] = ']';
        }
        for (index = 0; index < 65; index += 1) {
            depth_over[index] = '[';
            depth_over[65 + index] = ']';
        }
        depth_ok[128] = '\0';
        depth_scalar[64] = '1';
        depth_scalar[129] = '\0';
        depth_over[130] = '\0';
        if (parse_ok(depth_ok, &value)) return 20;
        if (check_serialize_text(value, depth_ok)) return 21;
        yom_json_drop(value);
        value = NULL;
        if (parse_ok(depth_scalar, &value)) return 22;
        yom_json_drop(value);
        value = NULL;
        if (expect_error(depth_over, 4, 64)) return 23;
    }

    {
        char object_ok[512];
        char object_over[512];
        position = 0;
        for (index = 0; index < 64; index += 1) {
            memcpy(object_ok + position, "{\"a\":", 5);
            position += 5;
        }
        object_ok[position++] = '1';
        for (index = 0; index < 64; index += 1) object_ok[position++] = '}';
        object_ok[position] = '\0';
        if (parse_ok(object_ok, &value)) return 30;
        yom_json_drop(value);
        value = NULL;
        position = 0;
        over_object_quote = 0;
        for (index = 0; index < 65; index += 1) {
            if (index == 64) over_object_quote = position;
            memcpy(object_over + position, "{\"a\":", 5);
            position += 5;
        }
        object_over[position++] = '1';
        for (index = 0; index < 65; index += 1) object_over[position++] = '}';
        object_over[position] = '\0';
        if (over_object_quote != 320) return 31;
        if (expect_error(object_over, 4, (int64_t)over_object_quote)) return 32;
    }

    text = (char *)malloc((size_t)600000);
    if (text == NULL) return 40;
    position = build_values(text, 262143);
    if (position != 524287) return 41;
    if (parse_ok(text, &value)) return 42;
    if (check_serialize_text(value, text)) return 43;
    present = 99;
    element = (YomJsonValue *)(void *)&sentinel_storage;
    status = yom_json_at(value, 262142, &element, &present, 6, 2);
    if (status != -1 || present != 1 || element == NULL) return 44;
    {
        char *serialized = yom_json_serialize(element, 6, 2);
        int failed = serialized == NULL || strcmp(serialized, "0") != 0;
        yom_string_drop(serialized);
        if (failed) return 45;
    }
    yom_json_drop(element);
    element = NULL;
    yom_json_drop(value);
    value = NULL;

    position = build_values(text, 262144);
    if (position != 524289) return 46;
    if (expect_error(text, 4, 524287)) return 47;
    free(text);
    text = NULL;

    if (yom_live_allocations() != 0) return 50;
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("limits", source);
}

#[test]
fn maximal_common_prefix_keys_and_duplicate_offset() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
int64_t yom_json_field(const YomJsonValue *value, const char *key,
                       YomJsonValue **out, int64_t *out_present,
                       int64_t line, int64_t column);
int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out,
                        int64_t line, int64_t column);
void yom_json_drop(YomJsonValue *value);

static char sentinel_storage;

static uint64_t decimal_digits(uint64_t value) {
    uint64_t count = 1;
    while (value >= 10) {
        value /= 10;
        count += 1;
    }
    return count;
}

static void append_decimal(char *buffer, uint64_t *position, uint64_t value) {
    char tmp[32];
    uint64_t count = 0;
    do {
        tmp[count++] = (char)('0' + (value % 10));
        value /= 10;
    } while (value > 0);
    while (count > 0) {
        buffer[(*position)++] = tmp[--count];
    }
}

static int field_absent(const YomJsonValue *value, const char *key) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t present = 99;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_field(value, key, &out, &present, 4, 8) != -1) return 1;
    if (present != 0 || out != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int check_field_int(const YomJsonValue *value, const char *key,
                           int64_t expected) {
    YomJsonValue *member = NULL;
    int64_t present = 99;
    int64_t actual = 999;
    if (yom_json_field(value, key, &member, &present, 4, 8) != -1) return 1;
    if (present != 1 || member == NULL) return 1;
    if (yom_json_as_int(member, &actual, 4, 8) != -1 || actual != expected) {
        yom_json_drop(member);
        return 1;
    }
    yom_json_drop(member);
    return 0;
}

int main(void) {
    char *buffer = (char *)malloc((size_t)8388609);
    char *next_key;
    char *last_key;
    YomJsonValue *value = NULL;
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t detail = -777;
    uint64_t position = 0;
    uint64_t key_length = 0;
    uint64_t last_quote = 0;

    if (buffer == NULL) return 10;
    yom_runtime_init();
    buffer[position++] = '{';
    for (;;) {
        uint64_t member_length = 2 + key_length + 1 + decimal_digits(key_length);
        uint64_t separator = key_length == 0 ? 0 : 1;
        if (position + separator + member_length + 1 > 8388608ULL) break;
        if (separator != 0) buffer[position++] = ',';
        last_quote = position;
        buffer[position++] = '"';
        memset(buffer + position, 'a', (size_t)key_length);
        position += key_length;
        buffer[position++] = '"';
        buffer[position++] = ':';
        append_decimal(buffer, &position, key_length);
        key_length += 1;
    }
    buffer[position++] = '}';
    buffer[position] = '\0';
    if (position <= 8388608ULL - 5000ULL) return 11;

    if (yom_json_parse(buffer, &value, &detail, 4, 8) != -1 || value == NULL) {
        return 12;
    }
    if (yom_live_allocations() != 3) return 13;
    if (check_field_int(value, "", 0)) return 14;

    next_key = (char *)malloc((size_t)key_length + 1);
    if (next_key == NULL) return 15;
    memset(next_key, 'a', (size_t)key_length);
    next_key[key_length] = '\0';
    if (field_absent(value, next_key)) return 16;
    free(next_key);
    next_key = NULL;

    key_length -= 1;
    last_key = (char *)malloc((size_t)key_length + 1);
    if (last_key == NULL) return 17;
    memset(last_key, 'a', (size_t)key_length);
    last_key[key_length] = '\0';
    if (check_field_int(value, last_key, (int64_t)key_length)) return 18;
    free(last_key);
    last_key = NULL;
    yom_json_drop(value);
    value = NULL;

    memmove(buffer + last_quote + 1, buffer + last_quote + 2,
            (size_t)(position - (last_quote + 2) + 1));
    position -= 1;
    buffer[position] = '\0';
    detail = -777;
    if (yom_json_parse(buffer, &out, &detail, 4, 8) != 2) return 20;
    if (out != NULL || detail != (int64_t)last_quote) return 21;
    if (yom_live_allocations() != 0) return 22;
    free(buffer);
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("maximal-prefix", source);
}

#[test]
fn extraction_presence_wrong_kinds_and_as_int_classes() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
int64_t yom_live_allocations(void);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column);
int64_t yom_json_field(const YomJsonValue *value, const char *key,
                       YomJsonValue **out, int64_t *out_present,
                       int64_t line, int64_t column);
int64_t yom_json_at(const YomJsonValue *value, int64_t index,
                    YomJsonValue **out, int64_t *out_present, int64_t line,
                    int64_t column);
int64_t yom_json_as_string(const YomJsonValue *value, char **out,
                           int64_t line, int64_t column);
int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out,
                        int64_t line, int64_t column);
int64_t yom_json_as_bool(const YomJsonValue *value, int64_t *out,
                         int64_t line, int64_t column);
int64_t yom_json_is_null(const YomJsonValue *value);
void yom_json_drop(YomJsonValue *value);

static char sentinel_storage;

static int parse_ok(const char *text, YomJsonValue **out) {
    int64_t detail = -777;
    int64_t live_before = yom_live_allocations();
    if (yom_json_parse(text, out, &detail, 5, 6) != -1 || *out == NULL) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int check_serialize(const YomJsonValue *value, const char *expected) {
    char *actual = yom_json_serialize(value, 5, 6);
    int failed = actual == NULL || strcmp(actual, expected) != 0;
    yom_string_drop(actual);
    return failed;
}

static int check_as_int_ok(const YomJsonValue *value, int64_t expected) {
    int64_t actual = 999;
    if (yom_json_as_int(value, &actual, 5, 6) != -1) return 1;
    return actual == expected ? 0 : 1;
}

static int expect_as_int_error(const YomJsonValue *value, int64_t tag) {
    int64_t actual = 999;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_as_int(value, &actual, 5, 6) != tag) return 1;
    if (actual != 0) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int expect_as_string_wrong_kind(const YomJsonValue *value) {
    char *actual = &sentinel_storage;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_as_string(value, &actual, 5, 6) != 6) return 1;
    if (actual != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int field_present(const YomJsonValue *value, const char *key,
                         YomJsonValue **out) {
    int64_t present = 99;
    int64_t live_before = yom_live_allocations();
    *out = (YomJsonValue *)(void *)&sentinel_storage;
    if (yom_json_field(value, key, out, &present, 5, 6) != -1) return 1;
    if (present != 1 || *out == NULL ||
        *out == (YomJsonValue *)(void *)&sentinel_storage) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int field_absent(const YomJsonValue *value, const char *key) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t present = 99;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_field(value, key, &out, &present, 5, 6) != -1) return 1;
    if (present != 0 || out != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int field_wrong_kind(const YomJsonValue *value, const char *key) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t present = 99;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_field(value, key, &out, &present, 5, 6) != 6) return 1;
    if (present != 0 || out != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int at_present(const YomJsonValue *value, int64_t index,
                      YomJsonValue **out) {
    int64_t present = 99;
    int64_t live_before = yom_live_allocations();
    *out = (YomJsonValue *)(void *)&sentinel_storage;
    if (yom_json_at(value, index, out, &present, 5, 6) != -1) return 1;
    if (present != 1 || *out == NULL ||
        *out == (YomJsonValue *)(void *)&sentinel_storage) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int at_absent(const YomJsonValue *value, int64_t index) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t present = 99;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_at(value, index, &out, &present, 5, 6) != -1) return 1;
    if (present != 0 || out != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int at_wrong_kind(const YomJsonValue *value, int64_t index) {
    YomJsonValue *out = (YomJsonValue *)(void *)&sentinel_storage;
    int64_t present = 99;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_at(value, index, &out, &present, 5, 6) != 6) return 1;
    if (present != 0 || out != NULL) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

static int expect_bool_wrong_kind(const YomJsonValue *value) {
    int64_t actual = 999;
    int64_t alloc_before = yom_alloc_count();
    int64_t free_before = yom_free_count();
    if (yom_json_as_bool(value, &actual, 5, 6) != 6) return 1;
    if (actual != 0) return 1;
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 1;
    }
    return 0;
}

int main(void) {
    static const char e_acute[] = {(char)0xC3, (char)0xA9, 0};
    static const char combining[] = {'e', (char)0xCC, (char)0x81, 0};
    static const char *field_wrong_inputs[] = {"[]", "null", "\"x\"", "1", "true"};
    static const char *at_wrong_inputs[] = {"{}", "\"x\"", "null", "0"};
    static const char *string_wrong_inputs[] = {"1", "null", "true", "[]", "{}"};
    static const char *int_wrong_inputs[] = {"\"1\"", "true", "null", "[]", "{}"};
    static const char *bool_wrong_inputs[] = {"null", "0", "\"true\"", "[]", "{}"};
    static const char *not_integer_inputs[] = {
        "1.0", "1e0", "1E3", "0.5", "-9223372036854775808.0"};
    static const char *out_of_range_inputs[] = {
        "9223372036854775808", "-9223372036854775809",
        "9999999999999999999999999999999"};
    YomJsonValue *root = NULL;
    YomJsonValue *level = NULL;
    YomJsonValue *extracted = NULL;
    YomJsonValue *list = NULL;
    YomJsonValue *element = NULL;
    YomJsonValue *parent = NULL;
    YomJsonValue *items = NULL;
    YomJsonValue *nested = NULL;
    YomJsonValue *value = NULL;
    uint64_t index;

    yom_runtime_init();

    if (parse_ok("[[{\"k\":[10,20]}]]", &root)) return 10;
    if (at_present(root, 0, &level)) return 11;
    if (at_present(level, 0, &extracted)) return 12;
    yom_json_drop(root);
    root = NULL;
    yom_json_drop(level);
    level = NULL;
    if (check_serialize(extracted, "{\"k\":[10,20]}")) return 13;
    if (field_present(extracted, "k", &list)) return 14;
    if (at_present(list, 1, &element)) return 15;
    if (check_as_int_ok(element, 20)) return 16;
    yom_json_drop(element);
    element = NULL;
    if (at_present(list, 1, &element)) return 17;
    if (check_as_int_ok(element, 20)) return 18;
    yom_json_drop(element);
    element = NULL;
    yom_json_drop(list);
    list = NULL;
    yom_json_drop(extracted);
    extracted = NULL;

    if (parse_ok("{\"a\":[1,[2,3],4],\"b\":5}", &parent)) return 20;
    if (field_present(parent, "b", &element)) return 21;
    if (check_as_int_ok(element, 5)) return 22;
    yom_json_drop(element);
    element = NULL;
    if (field_present(parent, "a", &items)) return 23;
    if (at_present(items, 2, &element)) return 24;
    if (check_as_int_ok(element, 4)) return 25;
    yom_json_drop(element);
    element = NULL;
    if (at_present(items, 1, &nested)) return 26;
    if (check_serialize(nested, "[2,3]")) return 27;
    yom_json_drop(nested);
    nested = NULL;
    if (at_present(items, 1, &nested)) return 28;
    if (check_serialize(nested, "[2,3]")) return 29;
    yom_json_drop(nested);
    nested = NULL;
    if (field_absent(parent, "missing")) return 30;
    if (at_absent(items, -1)) return 31;
    if (at_absent(items, 3)) return 32;
    if (at_absent(items, INT64_MIN)) return 33;
    yom_json_drop(items);
    items = NULL;
    yom_json_drop(parent);
    parent = NULL;

    if (parse_ok("{\"a\":null,\"b\":[null]}", &value)) return 40;
    if (field_present(value, "a", &element)) return 41;
    if (!yom_json_is_null(element)) return 42;
    yom_json_drop(element);
    element = NULL;
    if (field_absent(value, "missing")) return 43;
    if (field_present(value, "b", &items)) return 44;
    if (at_present(items, 0, &element)) return 45;
    if (!yom_json_is_null(element)) return 46;
    yom_json_drop(element);
    element = NULL;
    if (at_absent(items, 1)) return 47;
    if (at_absent(items, -1)) return 48;
    yom_json_drop(items);
    items = NULL;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("{\"\":7}", &value)) return 50;
    if (field_present(value, "", &element)) return 51;
    if (check_as_int_ok(element, 7)) return 52;
    yom_json_drop(element);
    element = NULL;
    yom_json_drop(value);
    value = NULL;

    if (parse_ok("{\"\\u00e9\":1,\"e\\u0301\":2}", &value)) return 60;
    if (field_present(value, e_acute, &element)) return 61;
    if (check_as_int_ok(element, 1)) return 62;
    yom_json_drop(element);
    element = NULL;
    if (field_present(value, combining, &element)) return 63;
    if (check_as_int_ok(element, 2)) return 64;
    yom_json_drop(element);
    element = NULL;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("{\"e\\u0301\":2}", &value)) return 65;
    if (field_absent(value, e_acute)) return 66;
    if (field_present(value, combining, &element)) return 67;
    if (check_as_int_ok(element, 2)) return 68;
    yom_json_drop(element);
    element = NULL;
    yom_json_drop(value);
    value = NULL;

    for (index = 0; index < sizeof(field_wrong_inputs) / sizeof(field_wrong_inputs[0]);
         index += 1) {
        if (parse_ok(field_wrong_inputs[index], &value)) return 70 + (int)index;
        if (field_wrong_kind(value, "a")) return 80 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }
    for (index = 0; index < sizeof(at_wrong_inputs) / sizeof(at_wrong_inputs[0]);
         index += 1) {
        if (parse_ok(at_wrong_inputs[index], &value)) return 90 + (int)index;
        if (at_wrong_kind(value, 0)) return 100 + (int)index;
        if (at_wrong_kind(value, -1)) return 110 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }
    for (index = 0; index < sizeof(string_wrong_inputs) / sizeof(string_wrong_inputs[0]);
         index += 1) {
        if (parse_ok(string_wrong_inputs[index], &value)) return 120 + (int)index;
        if (expect_as_string_wrong_kind(value)) return 130 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }
    for (index = 0; index < sizeof(int_wrong_inputs) / sizeof(int_wrong_inputs[0]);
         index += 1) {
        if (parse_ok(int_wrong_inputs[index], &value)) return 160 + (int)index;
        if (expect_as_int_error(value, 6)) return 170 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }
    for (index = 0; index < sizeof(bool_wrong_inputs) / sizeof(bool_wrong_inputs[0]);
         index += 1) {
        if (parse_ok(bool_wrong_inputs[index], &value)) return 180 + (int)index;
        if (expect_bool_wrong_kind(value)) return 190 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }

    if (parse_ok("0", &value)) return 200;
    if (check_as_int_ok(value, 0)) return 201;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("-0", &value)) return 202;
    if (check_as_int_ok(value, 0)) return 203;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("42", &value)) return 204;
    if (check_as_int_ok(value, 42)) return 205;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("9223372036854775807", &value)) return 206;
    if (check_as_int_ok(value, INT64_MAX)) return 207;
    yom_json_drop(value);
    value = NULL;
    if (parse_ok("-9223372036854775808", &value)) return 208;
    if (check_as_int_ok(value, INT64_MIN)) return 209;
    yom_json_drop(value);
    value = NULL;

    for (index = 0; index < sizeof(not_integer_inputs) / sizeof(not_integer_inputs[0]);
         index += 1) {
        if (parse_ok(not_integer_inputs[index], &value)) return 210 + (int)index;
        if (expect_as_int_error(value, 7)) return 220 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }
    for (index = 0; index < sizeof(out_of_range_inputs) / sizeof(out_of_range_inputs[0]);
         index += 1) {
        if (parse_ok(out_of_range_inputs[index], &value)) return 230 + (int)index;
        if (expect_as_int_error(value, 8)) return 240 + (int)index;
        yom_json_drop(value);
        value = NULL;
    }

    if (yom_live_allocations() != 0) return 250;
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("extraction-kinds", source);
}

#[test]
fn clone_descriptor_leaf_and_defensive_nulls_balance_allocations() {
    let source = r#"
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct YomJsonValue YomJsonValue;
void yom_runtime_init(void);
void yom_string_drop(char *string);
void *yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t column);
int64_t yom_live_allocations(void);
int64_t yom_alloc_count(void);
int64_t yom_free_count(void);
void yom_check_leaks(void);
int64_t yom_json_parse(const char *text, YomJsonValue **out,
                       int64_t *out_detail, int64_t line, int64_t column);
char *yom_json_serialize(const YomJsonValue *value, int64_t line,
                         int64_t column);
int64_t yom_json_field(const YomJsonValue *value, const char *key,
                       YomJsonValue **out, int64_t *out_present,
                       int64_t line, int64_t column);
int64_t yom_json_at(const YomJsonValue *value, int64_t index,
                    YomJsonValue **out, int64_t *out_present, int64_t line,
                    int64_t column);
int64_t yom_json_as_string(const YomJsonValue *value, char **out,
                           int64_t line, int64_t column);
int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out,
                        int64_t line, int64_t column);
int64_t yom_json_as_bool(const YomJsonValue *value, int64_t *out,
                         int64_t line, int64_t column);
int64_t yom_json_is_null(const YomJsonValue *value);
YomJsonValue *yom_json_clone(const YomJsonValue *value, int64_t line,
                             int64_t column);
void yom_json_drop(YomJsonValue *value);
void *yom_clone_value(const void *payload, const uint8_t *descriptor,
                      int64_t line, int64_t column);
void yom_drop_value(void *payload, const uint8_t *descriptor);

static char sentinel_storage;

/* Leaf kind 8 header only: size/align unused (0, like leaves 1/2/6/7). */
static const unsigned char json_descriptor[] = {
    0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0,
};

/* Kind-5 descriptor: variant 0 (discriminant 10) carries a JsonValue
 * leaf (kind 8) at offset 8; variant 1 (discriminant 20) is a unit
 * variant. Only the active variant's child is cloned/dropped. */
static const unsigned char enum_descriptor[] = {
    24, 0, 0, 0, 8, 0, 5, 0, 2, 0, 0, 0, 0, 0, 0, 0,
    10, 0, 0, 0, 1, 0, 0, 0,
    8, 0, 0, 0, 16, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    20, 0, 0, 0, 0, 0, 0, 0,
};

static void store_u32(unsigned char *at, uint32_t value) {
    memcpy(at, &value, sizeof(value));
}
static void store_ptr(unsigned char *at, void *value) {
    memcpy(at, &value, sizeof(value));
}
static void *load_ptr(const unsigned char *at) {
    void *value = NULL;
    memcpy(&value, at, sizeof(value));
    return value;
}

static int parse_ok(const char *text, YomJsonValue **out) {
    int64_t detail = -777;
    int64_t live_before = yom_live_allocations();
    if (yom_json_parse(text, out, &detail, 2, 9) != -1 || *out == NULL) {
        return 1;
    }
    return yom_live_allocations() == live_before + 3 ? 0 : 1;
}

static int check_serialize(const YomJsonValue *value, const char *expected) {
    char *actual = yom_json_serialize(value, 2, 9);
    int failed = actual == NULL || strcmp(actual, expected) != 0;
    yom_string_drop(actual);
    return failed;
}

int main(void) {
    YomJsonValue *value = NULL;
    YomJsonValue *cloned = NULL;
    YomJsonValue *fresh = NULL;
    YomJsonValue *descriptor_clone = NULL;
    YomJsonValue *object = NULL;
    YomJsonValue *array = NULL;
    YomJsonValue *text_value = NULL;
    YomJsonValue *number_value = NULL;
    YomJsonValue *bool_value = NULL;
    YomJsonValue *member = NULL;
    void *payload;
    void *payload_copy;
    void *unit;
    void *unit_copy;
    void *cloned_json;
    uint32_t tag = 0;
    int64_t live_before;
    int64_t alloc_before;
    int64_t free_before;
    int64_t present;
    int64_t scalar;
    char *string_out;
    YomJsonValue *out_value;

    yom_runtime_init();

    if (parse_ok("{\"a\":[1,2]}", &value)) return 10;
    live_before = yom_live_allocations();
    cloned = yom_json_clone(value, 2, 9);
    if (cloned == NULL || cloned == value) return 11;
    if (yom_live_allocations() != live_before + 3) return 12;
    if (check_serialize(cloned, "{\"a\":[1,2]}")) return 13;
    yom_json_drop(value);
    value = NULL;
    if (yom_live_allocations() != live_before) return 14;
    if (check_serialize(cloned, "{\"a\":[1,2]}")) return 15;
    present = 99;
    if (yom_json_field(cloned, "a", &member, &present, 2, 9) != -1 ||
        present != 1 || member == NULL) {
        return 16;
    }
    {
        YomJsonValue *element = NULL;
        int64_t element_present = 99;
        int64_t element_status;
        if (yom_json_at(member, 1, &element, &element_present, 2, 9) != -1 ||
            element_present != 1 || element == NULL) {
            return 17;
        }
        element_status = yom_json_as_int(element, &scalar, 2, 9);
        yom_json_drop(element);
        if (element_status != -1 || scalar != 2) return 18;
    }
    yom_json_drop(member);
    member = NULL;
    yom_json_drop(cloned);
    cloned = NULL;
    if (yom_live_allocations() != 0) return 19;

    if (parse_ok("{\"x\":\"y\"}", &fresh)) return 20;
    live_before = yom_live_allocations();
    descriptor_clone =
        (YomJsonValue *)yom_clone_value(fresh, json_descriptor, 2, 9);
    if (descriptor_clone == NULL || descriptor_clone == fresh) return 21;
    if (yom_live_allocations() != live_before + 3) return 22;
    yom_drop_value(fresh, json_descriptor);
    fresh = NULL;
    if (yom_live_allocations() != live_before) return 23;
    if (check_serialize(descriptor_clone, "{\"x\":\"y\"}")) return 24;
    yom_drop_value(descriptor_clone, json_descriptor);
    descriptor_clone = NULL;
    if (yom_live_allocations() != 0) return 25;

    payload = (unsigned char *)yom_alloc(24, 8, 2, 9);
    store_u32((unsigned char *)payload, 10);
    if (parse_ok("[1,2]", &value)) return 30;
    store_ptr((unsigned char *)payload + 8, value);
    value = NULL;
    if (yom_live_allocations() != 4) return 31;
    payload_copy = yom_clone_value(payload, enum_descriptor, 2, 9);
    if (payload_copy == NULL || payload_copy == payload) return 32;
    memcpy(&tag, payload_copy, sizeof(tag));
    if (tag != 10) return 33;
    cloned_json = load_ptr((const unsigned char *)payload_copy + 8);
    if (cloned_json == NULL ||
        cloned_json == load_ptr((const unsigned char *)payload + 8)) {
        return 34;
    }
    if (yom_live_allocations() != 8) return 35;
    if (check_serialize((const YomJsonValue *)cloned_json, "[1,2]")) return 36;
    yom_drop_value(payload, enum_descriptor);
    payload = NULL;
    if (yom_live_allocations() != 4) return 37;
    if (check_serialize((const YomJsonValue *)cloned_json, "[1,2]")) return 38;
    yom_drop_value(payload_copy, enum_descriptor);
    payload_copy = NULL;
    if (yom_live_allocations() != 0) return 39;

    unit = (unsigned char *)yom_alloc(24, 8, 2, 9);
    store_u32((unsigned char *)unit, 20);
    store_ptr((unsigned char *)unit + 8, (void *)(uintptr_t)0xDEAD);
    unit_copy = yom_clone_value(unit, enum_descriptor, 2, 9);
    if (unit_copy == NULL || unit_copy == unit) return 40;
    if (yom_live_allocations() != 2) return 41;
    yom_drop_value(unit_copy, enum_descriptor);
    yom_drop_value(unit, enum_descriptor);
    unit = NULL;
    unit_copy = NULL;
    if (yom_live_allocations() != 0) return 42;

    if (parse_ok("{\"a\":1}", &object)) return 50;
    if (parse_ok("[1]", &array)) return 51;
    if (parse_ok("\"hello\"", &text_value)) return 52;
    if (parse_ok("42", &number_value)) return 53;
    if (parse_ok("true", &bool_value)) return 54;

    live_before = yom_live_allocations();
    alloc_before = yom_alloc_count();
    free_before = yom_free_count();
    if (yom_json_clone(NULL, 2, 9) != NULL) return 60;
    yom_json_drop(NULL);
    if (yom_json_serialize(NULL, 2, 9) != NULL) return 61;
    if (yom_json_is_null(NULL) != 0) return 62;
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    if (yom_json_field(NULL, "a", &out_value, &present, 2, 9) != 6 ||
        out_value != NULL || present != 0) {
        return 63;
    }
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    if (yom_json_field(object, NULL, &out_value, &present, 2, 9) != -1 ||
        out_value != NULL || present != 0) {
        return 64;
    }
    present = 99;
    if (yom_json_field(object, "a", NULL, &present, 2, 9) != 6 || present != 0) {
        return 65;
    }
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    if (yom_json_field(object, "a", &out_value, NULL, 2, 9) != 6 ||
        out_value != NULL) {
        return 66;
    }
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    if (yom_json_at(NULL, 0, &out_value, &present, 2, 9) != 6 ||
        out_value != NULL || present != 0) {
        return 67;
    }
    present = 99;
    if (yom_json_at(array, 0, NULL, &present, 2, 9) != 6 || present != 0) {
        return 68;
    }
    string_out = &sentinel_storage;
    if (yom_json_as_string(NULL, &string_out, 2, 9) != 6 || string_out != NULL) {
        return 69;
    }
    if (yom_json_as_string(text_value, NULL, 2, 9) != 6) return 70;
    scalar = 999;
    if (yom_json_as_int(NULL, &scalar, 2, 9) != 6 || scalar != 0) return 71;
    if (yom_json_as_int(number_value, NULL, 2, 9) != 6) return 72;
    scalar = 999;
    if (yom_json_as_bool(NULL, &scalar, 2, 9) != 6 || scalar != 0) return 73;
    if (yom_json_as_bool(bool_value, NULL, 2, 9) != 6) return 74;
    if (yom_live_allocations() != live_before ||
        yom_alloc_count() != alloc_before ||
        yom_free_count() != free_before) {
        return 75;
    }

    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    alloc_before = yom_alloc_count();
    free_before = yom_free_count();
    if (yom_json_field(object, "missing", &out_value, &present, 2, 9) != -1 ||
        out_value != NULL || present != 0) {
        return 80;
    }
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    if (yom_json_at(array, 5, &out_value, &present, 2, 9) != -1 ||
        out_value != NULL || present != 0) {
        return 81;
    }
    out_value = (YomJsonValue *)(void *)&sentinel_storage;
    present = 99;
    if (yom_json_field(array, "a", &out_value, &present, 2, 9) != 6 ||
        out_value != NULL || present != 0) {
        return 82;
    }
    if (yom_alloc_count() != alloc_before || yom_free_count() != free_before) {
        return 83;
    }

    live_before = yom_live_allocations();
    string_out = NULL;
    if (yom_json_as_string(text_value, &string_out, 2, 9) != -1 ||
        string_out == NULL || strcmp(string_out, "hello") != 0) {
        return 90;
    }
    if (yom_live_allocations() != live_before + 1) return 91;
    yom_string_drop(string_out);
    string_out = NULL;
    string_out = yom_json_serialize(text_value, 2, 9);
    if (string_out == NULL || strcmp(string_out, "\"hello\"") != 0) return 92;
    if (yom_live_allocations() != live_before + 1) return 93;
    yom_string_drop(string_out);
    string_out = NULL;

    yom_json_drop(object);
    yom_json_drop(array);
    yom_json_drop(text_value);
    yom_json_drop(number_value);
    yom_json_drop(bool_value);
    if (yom_live_allocations() != 0) return 100;
    if (yom_alloc_count() != yom_free_count()) return 101;
    if (yom_alloc_count() == 0) return 102;
    yom_check_leaks();
    return 0;
}
"#;
    run_probe("clone-descriptor-nulls", source);
}
