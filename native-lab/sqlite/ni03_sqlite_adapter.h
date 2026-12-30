#ifndef NI03_SQLITE_ADAPTER_H
#define NI03_SQLITE_ADAPTER_H

#include <stdint.h>

/*
 * NI-03 standalone SQLite adapter (manual reviewed C, not generated).
 *
 * Ownership: ni03_db and ni03_stmt are opaque owned handles. Output
 * slots for open/prepare must initially be null. Finalize and close
 * take a pointer to the caller's owned slot; finalize always consumes
 * the statement handle, close consumes the connection only on success.
 * Input strings are borrowed only for the duration of each call and
 * are never retained by the adapter.
 *
 * The statistics are a single-process, single-threaded fixture probe,
 * not a thread-safe production facility.
 */

typedef struct ni03_db ni03_db;
typedef struct ni03_stmt ni03_stmt;

typedef enum ni03_status {
    NI03_OK = 0,
    NI03_INVALID_ARGUMENT = 1,
    NI03_SQLITE_ERROR = 2,
    NI03_CONVERSION_ERROR = 3,
    NI03_BUSY = 4,
    NI03_NO_ROW = 5
} ni03_status;

typedef struct ni03_stats {
    uint64_t connections_opened;
    uint64_t connections_closed;
    uint64_t statements_prepared;
    uint64_t statements_finalized;
    uint64_t conversion_errors;
    uint64_t busy_close_refusals;
    uint64_t finalize_errors;
    uint64_t close_errors;
} ni03_stats;

ni03_status ni03_db_open(const char *path, ni03_db **out);
ni03_status ni03_db_prepare(ni03_db *db, const char *sql, ni03_stmt **out);
ni03_status ni03_stmt_execute(ni03_stmt *stmt);
ni03_status ni03_stmt_read_int64(ni03_stmt *stmt, int64_t *out);
ni03_status ni03_stmt_finalize(ni03_stmt **stmt);
ni03_status ni03_db_close(ni03_db **db);
ni03_status ni03_stats_read(ni03_stats *out);

#endif /* NI03_SQLITE_ADAPTER_H */
