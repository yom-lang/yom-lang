#include <stddef.h>
#include <stdlib.h>

#include "ni03_sqlite_adapter.h"

#ifdef _WIN32
#include <winsqlite/winsqlite3.h>
#else
#include <sqlite3.h>
#endif

/*
 * Manual reviewed C adapter for NI-03 (not produced by the closed
 * NI-02 generator profile). It follows the same rules as NI-02:
 * explicit statuses, private initialized storage, check every native
 * result before writing caller outputs, and release each handle
 * exactly once through its owning slot.
 */

struct ni03_db {
    sqlite3 *raw;
    uint64_t active_statements;
};

struct ni03_stmt {
    sqlite3_stmt *raw;
    ni03_db *db;
};

/* Single-process, single-threaded fixture counters (see header). */
static ni03_stats g_stats;

ni03_status ni03_db_open(const char *path, ni03_db **out)
{
    sqlite3 *raw = NULL;
    ni03_db *db;
    int rc;

    if (out == NULL || path == NULL || *out != NULL) {
        return NI03_INVALID_ARGUMENT;
    }

    rc = sqlite3_open_v2(path, &raw,
                         SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, NULL);
    if (rc != SQLITE_OK) {
        if (raw != NULL) {
            (void)sqlite3_close(raw);
        }
        return NI03_SQLITE_ERROR;
    }

    db = (ni03_db *)calloc(1, sizeof(*db));
    if (db == NULL) {
        (void)sqlite3_close(raw);
        return NI03_SQLITE_ERROR;
    }

    db->raw = raw;
    db->active_statements = 0;
    *out = db;
    g_stats.connections_opened += 1;
    return NI03_OK;
}

ni03_status ni03_db_prepare(ni03_db *db, const char *sql, ni03_stmt **out)
{
    sqlite3_stmt *raw = NULL;
    ni03_stmt *stmt;
    int rc;

    if (db == NULL || sql == NULL || out == NULL || *out != NULL) {
        return NI03_INVALID_ARGUMENT;
    }

    rc = sqlite3_prepare_v2(db->raw, sql, -1, &raw, NULL);
    if (rc != SQLITE_OK) {
        if (raw != NULL) {
            (void)sqlite3_finalize(raw);
        }
        return NI03_SQLITE_ERROR;
    }
    if (raw == NULL) {
        return NI03_SQLITE_ERROR;
    }

    stmt = (ni03_stmt *)calloc(1, sizeof(*stmt));
    if (stmt == NULL) {
        (void)sqlite3_finalize(raw);
        return NI03_SQLITE_ERROR;
    }

    stmt->raw = raw;
    stmt->db = db;
    *out = stmt;
    db->active_statements += 1;
    g_stats.statements_prepared += 1;
    return NI03_OK;
}

ni03_status ni03_stmt_execute(ni03_stmt *stmt)
{
    int rc;

    if (stmt == NULL) {
        return NI03_INVALID_ARGUMENT;
    }
    rc = sqlite3_step(stmt->raw);
    if (rc == SQLITE_DONE) {
        return NI03_OK;
    }
    return NI03_SQLITE_ERROR;
}

ni03_status ni03_stmt_read_int64(ni03_stmt *stmt, int64_t *out)
{
    int rc;
    int64_t value;

    if (stmt == NULL || out == NULL) {
        return NI03_INVALID_ARGUMENT;
    }
    rc = sqlite3_step(stmt->raw);
    if (rc == SQLITE_DONE) {
        return NI03_NO_ROW;
    }
    if (rc != SQLITE_ROW) {
        return NI03_SQLITE_ERROR;
    }
    if (sqlite3_column_type(stmt->raw, 0) != SQLITE_INTEGER) {
        g_stats.conversion_errors += 1;
        return NI03_CONVERSION_ERROR;
    }
    value = sqlite3_column_int64(stmt->raw, 0);
    *out = value;
    return NI03_OK;
}

ni03_status ni03_stmt_finalize(ni03_stmt **stmt)
{
    ni03_stmt *handle;
    ni03_db *db;
    int rc;

    if (stmt == NULL || *stmt == NULL) {
        return NI03_INVALID_ARGUMENT;
    }

    handle = *stmt;
    db = handle->db;
    rc = sqlite3_finalize(handle->raw);
    g_stats.statements_finalized += 1;
    if (db != NULL && db->active_statements > 0) {
        db->active_statements -= 1;
    }
    free(handle);
    *stmt = NULL;

    if (rc != SQLITE_OK) {
        g_stats.finalize_errors += 1;
        return NI03_SQLITE_ERROR;
    }
    return NI03_OK;
}

ni03_status ni03_db_close(ni03_db **db)
{
    ni03_db *handle;
    int rc;

    if (db == NULL || *db == NULL) {
        return NI03_INVALID_ARGUMENT;
    }
    handle = *db;

    if (handle->active_statements > 0) {
        g_stats.busy_close_refusals += 1;
        return NI03_BUSY;
    }

    rc = sqlite3_close(handle->raw);
    if (rc == SQLITE_OK) {
        g_stats.connections_closed += 1;
        free(handle);
        *db = NULL;
        return NI03_OK;
    }
    if (rc == SQLITE_BUSY) {
        g_stats.close_errors += 1;
        return NI03_BUSY;
    }
    g_stats.close_errors += 1;
    return NI03_SQLITE_ERROR;
}

ni03_status ni03_stats_read(ni03_stats *out)
{
    if (out == NULL) {
        return NI03_INVALID_ARGUMENT;
    }
    *out = g_stats;
    return NI03_OK;
}
