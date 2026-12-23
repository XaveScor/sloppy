#include <dlfcn.h>
#include <stdint.h>
#include <string.h>
#include <limits.h>
#include <sqlite3.h>
#include <pthread.h>

#define API(X) X(open_v2) X(close_v2) X(prepare_v2) X(bind_blob) X(step) X(column_blob) X(column_bytes) X(finalize) X(bind_parameter_count)
#define DECL(name) static __typeof__(&sqlite3_##name) db_##name;
API(DECL)
static int ready;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static void load_sqlite(void) {
#ifdef __APPLE__
    void *lib = dlopen("libsqlite3.dylib", RTLD_NOW);
#else
    void *lib = dlopen("libsqlite3.so.0", RTLD_NOW);
#endif
    if (!lib) return;
#define LOAD(name) if (!(db_##name = dlsym(lib, "sqlite3_" #name))) return;
    API(LOAD)
    ready = 1;
}

int64_t sl_sql_open(const char *p, size_t n) {
    pthread_once(&once, load_sqlite);
    if (!ready || strlen(p) != n) return -1;
    sqlite3 *db = NULL;
    int flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
#ifdef SQLITE_OPEN_NOFOLLOW
    flags |= SQLITE_OPEN_NOFOLLOW;
#endif
    int rc = db_open_v2(p, &db, flags, NULL);
    if (!rc) return (intptr_t)db;
    if (db) db_close_v2(db);
    return -rc;
}
void sl_sql_close(int64_t h) { db_close_v2((sqlite3 *)(intptr_t)h); }
#define ST ((sqlite3_stmt *)(intptr_t)h)
int64_t sl_sql_prepare(int64_t h, const char *sql, size_t n, int64_t count) {
    sqlite3_stmt *st = NULL;
    const char *tail = NULL;
    if (n > INT_MAX || strlen(sql) != n) return -1;
    int rc = db_prepare_v2((sqlite3 *)(intptr_t)h, sql, (int)n, &st, &tail);
    if (rc) return -rc;
    if (!st || tail != sql+n || db_bind_parameter_count(st) != count) {
        db_finalize(st);
        return -SQLITE_MISUSE;
    }
    return (intptr_t)st;
}
void sl_sql_finalize(int64_t h) { db_finalize(ST); }
int32_t sl_sql_bind(int64_t h, int64_t i, const char *data, size_t n) {
    if (n > INT_MAX || i > INT_MAX) return SQLITE_TOOBIG;
    return db_bind_blob(ST, (int)i, data, (int)n, SQLITE_TRANSIENT);
}
int32_t sl_sql_step(int64_t h) { return db_step(ST); }
int64_t sl_sql_column(int64_t h, void *out, size_t cap) {
    const void *p = db_column_blob(ST, 0);
    int n = db_column_bytes(ST, 0);
    if (n && !p) return -1;
    if (n && (size_t)n <= cap) memcpy(out, p, n);
    return n;
}
