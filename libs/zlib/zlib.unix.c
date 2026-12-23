#include <dlfcn.h>
#include <stdint.h>
#include <limits.h>
#include <pthread.h>
#include <zlib.h>

#define API(X) X(deflateInit_) X(deflateSetDictionary) X(deflate) X(deflateEnd) X(inflateInit_) X(inflateSetDictionary) X(inflate) X(inflateEnd)
#define DECL(name) static __typeof__(&name) z_##name;
API(DECL)
static int ready;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static void load_zlib(void) {
#ifdef __APPLE__
    void *lib = dlopen("libz.dylib", RTLD_NOW);
#else
    void *lib = dlopen("libz.so.1", RTLD_NOW);
#endif
    if (!lib) return;
#define LOAD(name) if (!(z_##name = dlsym(lib, #name))) return;
    API(LOAD)
    ready = 1;
}

// -2 requests a larger destination. Never accept a partial stream.
int64_t sl_zlib(int32_t encode, const uint8_t *p, size_t n,
                const uint8_t *dict, size_t d, uint8_t *out, size_t cap) {
    pthread_once(&once, load_zlib);
    if (!ready || n > UINT_MAX || cap > UINT_MAX || d > UINT_MAX) return -1;
    z_stream s = {0};
    s.next_in = (Bytef *)p;
    s.avail_in = (uInt)n;
    s.next_out = out;
    s.avail_out = (uInt)cap;
    int rc;
    if (encode) {
        if (z_deflateInit_(&s, 9, ZLIB_VERSION, sizeof(s)) != Z_OK) return -1;
        rc = d ? z_deflateSetDictionary(&s, dict, (uInt)d) : Z_OK;
        if (rc == Z_OK) rc = z_deflate(&s, Z_FINISH);
        z_deflateEnd(&s);
    } else {
        if (z_inflateInit_(&s, ZLIB_VERSION, sizeof(s)) != Z_OK) return -1;
        rc = z_inflate(&s, Z_FINISH);
        if (rc == Z_NEED_DICT && d && z_inflateSetDictionary(&s, dict, (uInt)d) == Z_OK)
            rc = z_inflate(&s, Z_FINISH);
        z_inflateEnd(&s);
    }
    if (rc == Z_STREAM_END && !s.avail_in) return (int64_t)s.total_out;
    return (!s.avail_out && (rc == Z_BUF_ERROR || rc == Z_OK)) ? -2 : -1;
}
