#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

#include "ni03_sqlite_adapter.h"

#ifdef _WIN32
#include <winsqlite/winsqlite3.h>
#else
#include <sqlite3.h>
#endif

/*
 * NI-03 harness. Prints one machine-readable line per case:
 *
 *   version=<sqlite3_libversion()>
 *   case=<name> statuses=<int,...> value=<int|absent>
 *       sentinel_preserved=<0|1> <all eight cumulative counter totals>
 *
 * The expected statuses and values below are the harness's own checks
 * (exit is nonzero if any fail); check.py independently verifies the
 * printed lines, counter deltas, and oracle values.
 */

#define NI03_SENTINEL INT64_C(-777777)
#define NI03_MAX_STATUSES 32

static ni03_status case_statuses[NI03_MAX_STATUSES];
static int case_status_count;
static int failures;
static const char *current_case = "";

static ni03_status record(const char *what, ni03_status got, ni03_status want)
{
    if (case_status_count < NI03_MAX_STATUSES) {
        case_statuses[case_status_count] = got;
    } else {
        failures += 1;
    }
    case_status_count += 1;
    if (got != want) {
        fprintf(stderr, "FAIL %s %s status=%d want=%d\n",
                current_case, what, (int)got, (int)want);
        failures += 1;
    }
    return got;
}

static void print_case(const char *name, int has_value, int64_t value,
                       int sentinel_preserved)
{
    ni03_stats stats = {0};
    int i;

    if (ni03_stats_read(&stats) != NI03_OK) {
        fprintf(stderr, "FAIL %s stats_read\n", current_case);
        failures += 1;
    }

    printf("case=%s statuses=", name);
    for (i = 0; i < case_status_count && i < NI03_MAX_STATUSES; i += 1) {
        printf("%s%d", i == 0 ? "" : ",", (int)case_statuses[i]);
    }
    printf(" value=");
    if (has_value) {
        printf("%" PRId64, value);
    } else {
        printf("absent");
    }
    printf(" sentinel_preserved=%d"
           " connections_opened=%" PRIu64
           " connections_closed=%" PRIu64
           " statements_prepared=%" PRIu64
           " statements_finalized=%" PRIu64
           " conversion_errors=%" PRIu64
           " busy_close_refusals=%" PRIu64
           " finalize_errors=%" PRIu64
           " close_errors=%" PRIu64 "\n",
           sentinel_preserved,
           stats.connections_opened,
           stats.connections_closed,
           stats.statements_prepared,
           stats.statements_finalized,
           stats.conversion_errors,
           stats.busy_close_refusals,
           stats.finalize_errors,
           stats.close_errors);
}

static void begin_case(const char *name)
{
    current_case = name;
    case_status_count = 0;
}

static void case_success(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;
    ni03_status read_status;

    begin_case("success");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare", ni03_db_prepare(db, "SELECT 42", &stmt), NI03_OK);
    read_status = record("read", ni03_stmt_read_int64(stmt, &out), NI03_OK);
    record("finalize", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("success", read_status == NI03_OK, out, out == NI03_SENTINEL);
}

static void case_create_insert_select(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;
    ni03_status read_status;

    begin_case("create_insert_select");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare_create",
           ni03_db_prepare(db, "CREATE TABLE items(id INTEGER NOT NULL)", &stmt),
           NI03_OK);
    record("execute_create", ni03_stmt_execute(stmt), NI03_OK);
    record("finalize_create", ni03_stmt_finalize(&stmt), NI03_OK);
    record("prepare_insert",
           ni03_db_prepare(db, "INSERT INTO items(id) VALUES (42)", &stmt),
           NI03_OK);
    record("execute_insert", ni03_stmt_execute(stmt), NI03_OK);
    record("finalize_insert", ni03_stmt_finalize(&stmt), NI03_OK);
    record("prepare_select",
           ni03_db_prepare(db, "SELECT id FROM items", &stmt), NI03_OK);
    read_status = record("read_select", ni03_stmt_read_int64(stmt, &out), NI03_OK);
    record("finalize_select", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("create_insert_select", read_status == NI03_OK, out,
               out == NI03_SENTINEL);
}

static void case_malformed_then_success(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;
    ni03_status read_status;

    begin_case("malformed_then_success");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare_malformed", ni03_db_prepare(db, "SELEC 42", &stmt),
           NI03_SQLITE_ERROR);
    record("prepare", ni03_db_prepare(db, "SELECT 42", &stmt), NI03_OK);
    read_status = record("read", ni03_stmt_read_int64(stmt, &out), NI03_OK);
    record("finalize", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("malformed_then_success", read_status == NI03_OK, out,
               out == NI03_SENTINEL);
}

static void case_conversion_error_cleanup(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;

    begin_case("conversion_error_cleanup");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare", ni03_db_prepare(db, "SELECT 'text'", &stmt), NI03_OK);
    record("read", ni03_stmt_read_int64(stmt, &out), NI03_CONVERSION_ERROR);
    if (out != NI03_SENTINEL) {
        fprintf(stderr, "FAIL conversion_error_cleanup sentinel changed\n");
        failures += 1;
    }
    record("finalize", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("conversion_error_cleanup", 0, out, out == NI03_SENTINEL);
}

static void case_busy_close_then_finalize(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;
    ni03_status read_status;

    begin_case("busy_close_then_finalize");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare", ni03_db_prepare(db, "SELECT 42", &stmt), NI03_OK);
    read_status = record("read", ni03_stmt_read_int64(stmt, &out), NI03_OK);
    record("close_busy", ni03_db_close(&db), NI03_BUSY);
    record("finalize", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("busy_close_then_finalize", read_status == NI03_OK, out,
               out == NI03_SENTINEL);
}

static void case_no_row_cleanup(void)
{
    ni03_db *db = NULL;
    ni03_stmt *stmt = NULL;
    int64_t out = NI03_SENTINEL;

    begin_case("no_row_cleanup");
    record("open", ni03_db_open(":memory:", &db), NI03_OK);
    record("prepare", ni03_db_prepare(db, "SELECT 42 WHERE 0", &stmt), NI03_OK);
    record("read", ni03_stmt_read_int64(stmt, &out), NI03_NO_ROW);
    if (out != NI03_SENTINEL) {
        fprintf(stderr, "FAIL no_row_cleanup sentinel changed\n");
        failures += 1;
    }
    record("finalize", ni03_stmt_finalize(&stmt), NI03_OK);
    record("close", ni03_db_close(&db), NI03_OK);
    print_case("no_row_cleanup", 0, out, out == NI03_SENTINEL);
}

static void case_invalid_and_double_release(void)
{
    ni03_db *db = NULL;
    /* Non-null output-slot probe: a correct adapter only compares the
     * slot value with null, rejects, and leaves it unchanged; this
     * value is never dereferenced as a ni03_db. */
    ni03_db *db_nonnull = (ni03_db *)(uintptr_t)1;
    ni03_stmt *stmt = NULL;
    int64_t sentinel = NI03_SENTINEL;

    begin_case("invalid_and_double_release");
    record("open_null_path", ni03_db_open(NULL, &db), NI03_INVALID_ARGUMENT);
    record("open_null_out", ni03_db_open(":memory:", NULL), NI03_INVALID_ARGUMENT);
    record("open_nonnull_slot", ni03_db_open(":memory:", &db_nonnull),
           NI03_INVALID_ARGUMENT);
    record("prepare_null_db", ni03_db_prepare(NULL, "SELECT 42", &stmt),
           NI03_INVALID_ARGUMENT);
    record("prepare_null_sql", ni03_db_prepare(NULL, NULL, &stmt),
           NI03_INVALID_ARGUMENT);
    record("prepare_null_out", ni03_db_prepare(NULL, "SELECT 42", NULL),
           NI03_INVALID_ARGUMENT);
    record("execute_null", ni03_stmt_execute(NULL), NI03_INVALID_ARGUMENT);
    record("read_null_stmt", ni03_stmt_read_int64(NULL, &sentinel),
           NI03_INVALID_ARGUMENT);
    record("read_null_out", ni03_stmt_read_int64(NULL, NULL),
           NI03_INVALID_ARGUMENT);
    record("finalize_null_ptr", ni03_stmt_finalize(NULL), NI03_INVALID_ARGUMENT);
    record("finalize_null_slot", ni03_stmt_finalize(&stmt), NI03_INVALID_ARGUMENT);
    record("finalize_double_release", ni03_stmt_finalize(&stmt),
           NI03_INVALID_ARGUMENT);
    record("close_null_ptr", ni03_db_close(NULL), NI03_INVALID_ARGUMENT);
    record("close_null_slot", ni03_db_close(&db), NI03_INVALID_ARGUMENT);
    record("close_double_release", ni03_db_close(&db), NI03_INVALID_ARGUMENT);
    record("stats_null_out", ni03_stats_read(NULL), NI03_INVALID_ARGUMENT);
    if (db != NULL || stmt != NULL || db_nonnull != (ni03_db *)(uintptr_t)1 ||
        sentinel != NI03_SENTINEL) {
        fprintf(stderr, "FAIL invalid_and_double_release slot/sentinel changed\n");
        failures += 1;
    }
    print_case("invalid_and_double_release", 0, sentinel,
               sentinel == NI03_SENTINEL);
}

static void case_open_failure(const char *path)
{
    ni03_db *db = NULL;
    int64_t sentinel = NI03_SENTINEL;

    begin_case("open_failure");
    record("open", ni03_db_open(path, &db), NI03_SQLITE_ERROR);
    if (db != NULL) {
        fprintf(stderr, "FAIL open_failure output slot not null\n");
        failures += 1;
    }
    /* Sentinel control: this slot is not passed to the provider. */
    print_case("open_failure", 0, sentinel, sentinel == NI03_SENTINEL);
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "usage: harness OPEN_FAILURE_PATH\n");
        return 2;
    }

    printf("version=%s\n", sqlite3_libversion());

    case_success();
    case_create_insert_select();
    case_malformed_then_success();
    case_conversion_error_cleanup();
    case_busy_close_then_finalize();
    case_no_row_cleanup();
    case_invalid_and_double_release();
    case_open_failure(argv[1]);

    return failures == 0 ? 0 : 1;
}
