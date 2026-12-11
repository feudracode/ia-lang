//! Minimal C runtime shim source linked with Cranelift `.o` files to produce
//! standalone native executables (`ia build --target native`), including
//! OS threads (`_beginthreadex` / `pthread`), mutex+condvar channels, HTTP, and trace stack.

pub const NATIVE_RUNTIME_SHIM_C: &str = r#"
#define _CRT_SECURE_NO_WARNINGS
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <process.h>
#include <fcntl.h>
#include <io.h>
#pragma comment(lib, "ws2_32.lib")
#else
#include <sys/time.h>
#include <sys/socket.h>
#include <netinet/in.h>
#include <netdb.h>
#include <dirent.h>
#include <unistd.h>
#include <pthread.h>
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>

#ifdef _WIN32
static CRITICAL_SECTION g_rt_lock;
static int g_rt_lock_init = 0;
static void ia_lock(void) {
    if (!g_rt_lock_init) { InitializeCriticalSection(&g_rt_lock); g_rt_lock_init = 1; }
    EnterCriticalSection(&g_rt_lock);
}
static void ia_unlock(void) { LeaveCriticalSection(&g_rt_lock); }
#else
static pthread_mutex_t g_rt_lock = PTHREAD_MUTEX_INITIALIZER;
static void ia_lock(void) { pthread_mutex_lock(&g_rt_lock); }
static void ia_unlock(void) { pthread_mutex_unlock(&g_rt_lock); }
#endif

typedef struct {
    void* ptr;
    int64_t size;
    uint8_t state;
} IaAllocSlot;

static IaAllocSlot* g_alloc_tbl = NULL;
static size_t g_alloc_cap = 0;
static size_t g_alloc_used = 0;
static int64_t g_live_allocs = 0;
static int64_t g_live_bytes = 0;
static int g_argc = 0;
static char** g_argv = NULL;

/* Per-thread symbolic trace stack */
#ifdef _WIN32
static __declspec(thread) int64_t t_trace_frames[64];
static __declspec(thread) int t_trace_depth = 0;
#else
static __thread int64_t t_trace_frames[64];
static __thread int t_trace_depth = 0;
#endif

void ia_rt_trace_push(int64_t label_ptr) {
    if (t_trace_depth < 64) t_trace_frames[t_trace_depth++] = label_ptr;
}
void ia_rt_trace_pop(void) {
    if (t_trace_depth > 0) t_trace_depth--;
}

static size_t ia_hash_ptr(void* p) {
    uintptr_t x = (uintptr_t)p;
    x = (x ^ (x >> 30)) * (uintptr_t)0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27)) * (uintptr_t)0x94d049bb133111ebULL;
    return (size_t)(x ^ (x >> 31));
}

static void ia_alloc_rehash(size_t new_cap) {
    IaAllocSlot* old = g_alloc_tbl;
    size_t old_cap = g_alloc_cap;
    g_alloc_tbl = (IaAllocSlot*)calloc(new_cap, sizeof(IaAllocSlot));
    if (!g_alloc_tbl) { fprintf(stderr, "ia: out of memory\n"); exit(1); }
    g_alloc_cap = new_cap;
    g_alloc_used = 0;
    for (size_t i = 0; i < old_cap; i++) {
        if (old[i].state == 1) {
            size_t idx = ia_hash_ptr(old[i].ptr) & (new_cap - 1);
            while (g_alloc_tbl[idx].state == 1) idx = (idx + 1) & (new_cap - 1);
            g_alloc_tbl[idx] = old[i];
            g_alloc_used++;
        }
    }
    free(old);
}

void ia_rt_print_i64(int64_t v) { ia_lock(); printf("%lld", (long long)v); ia_unlock(); }
void ia_rt_print_u64(int64_t v) { ia_lock(); printf("%llu", (unsigned long long)(uint64_t)v); ia_unlock(); }
void ia_rt_print_f64(double v) {
    ia_lock();
    if (isfinite(v) && floor(v) == v) { printf("%.1f", v); }
    else { printf("%g", v); }
    ia_unlock();
}
void ia_rt_print_bool(int64_t v) { ia_lock(); fputs(v ? "true" : "false", stdout); ia_unlock(); }
void ia_rt_print_str(int64_t ptr) {
    if (!ptr) return;
    ia_lock();
    const uint8_t* raw = (const uint8_t*)(uintptr_t)ptr;
    int64_t len = *(const int64_t*)raw;
    fwrite(raw + 8, 1, (size_t)len, stdout);
    ia_unlock();
}
void ia_rt_print_newline(void) { ia_lock(); putchar('\n'); ia_unlock(); }

int64_t ia_rt_alloc(int64_t size) {
    size_t n = (size < 8) ? 8 : (size_t)((size + 7) & ~7);
    void* p = calloc(1, n);
    if (!p) { fprintf(stderr, "ia: out of memory\n"); exit(1); }
    ia_lock();
    if ((g_alloc_used + 1) * 2 >= g_alloc_cap) {
        ia_alloc_rehash(g_alloc_cap ? g_alloc_cap * 2 : 1024);
    }
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    while (g_alloc_tbl[idx].state == 1) idx = (idx + 1) & (g_alloc_cap - 1);
    g_alloc_tbl[idx].ptr = p;
    g_alloc_tbl[idx].size = (int64_t)n;
    g_alloc_tbl[idx].state = 1;
    g_alloc_used++;
    g_live_allocs++;
    g_live_bytes += (int64_t)n;
    ia_unlock();
    return (int64_t)(uintptr_t)p;
}

void ia_rt_free(int64_t ptr) {
    if (!ptr) return;
    ia_lock();
    if (!g_alloc_tbl || !g_alloc_cap) { ia_unlock(); return; }
    void* p = (void*)(uintptr_t)ptr;
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    for (size_t probe = 0; probe < g_alloc_cap; probe++) {
        uint8_t st = g_alloc_tbl[idx].state;
        if (st == 0) { ia_unlock(); return; }
        if (st == 1 && g_alloc_tbl[idx].ptr == p) {
            g_live_allocs--;
            g_live_bytes -= g_alloc_tbl[idx].size;
            g_alloc_tbl[idx].state = 2;
            g_alloc_tbl[idx].ptr = NULL;
            free(p);
            ia_unlock();
            return;
        }
        idx = (idx + 1) & (g_alloc_cap - 1);
    }
    ia_unlock();
}

int64_t ia_rt_is_live(int64_t ptr) {
    if (!ptr) return 0;
    ia_lock();
    if (!g_alloc_tbl || !g_alloc_cap) { ia_unlock(); return 0; }
    void* p = (void*)(uintptr_t)ptr;
    size_t idx = ia_hash_ptr(p) & (g_alloc_cap - 1);
    for (size_t probe = 0; probe < g_alloc_cap; probe++) {
        uint8_t st = g_alloc_tbl[idx].state;
        if (st == 0) { ia_unlock(); return 0; }
        if (st == 1 && g_alloc_tbl[idx].ptr == p) { ia_unlock(); return 1; }
        idx = (idx + 1) & (g_alloc_cap - 1);
    }
    ia_unlock();
    return 0;
}

int64_t ia_rt_live_allocs(void) { ia_lock(); int64_t r = g_live_allocs; ia_unlock(); return r; }
int64_t ia_rt_live_bytes(void) { ia_lock(); int64_t r = g_live_bytes; ia_unlock(); return r; }

static int64_t ia_alloc_str_bytes(const char* s, size_t len) {
    int64_t ptr = ia_rt_alloc((int64_t)(8 + len));
    uint8_t* raw = (uint8_t*)(uintptr_t)ptr;
    int64_t ilen = (int64_t)len;
    memcpy(raw, &ilen, 8);
    if (len > 0) memcpy(raw + 8, s, len);
    return ptr;
}
static int64_t ia_alloc_cstr(const char* s) { return ia_alloc_str_bytes(s, strlen(s)); }
static int64_t ia_alloc_tagged_1(int64_t tag, int64_t val) {
    int64_t ptr = ia_rt_alloc(16);
    int64_t* p = (int64_t*)(uintptr_t)ptr;
    p[0] = tag; p[1] = val;
    return ptr;
}
static int64_t ia_alloc_none(void) {
    int64_t ptr = ia_rt_alloc(8);
    *(int64_t*)(uintptr_t)ptr = 1;
    return ptr;
}
static char* ia_str_to_cstr(int64_t ptr) {
    if (!ptr) { char* z = (char*)calloc(1, 1); return z; }
    const uint8_t* raw = (const uint8_t*)(uintptr_t)ptr;
    int64_t len = *(const int64_t*)raw;
    char* s = (char*)malloc((size_t)len + 1);
    if (len > 0) memcpy(s, raw + 8, (size_t)len);
    s[len] = '\0';
    return s;
}

int64_t ia_rt_f64_to_str(double v) {
    char buf[64];
    if (isfinite(v) && floor(v) == v) snprintf(buf, sizeof(buf), "%.1f", v);
    else snprintf(buf, sizeof(buf), "%g", v);
    return ia_alloc_cstr(buf);
}

int64_t ia_rt_fs_read(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "rb");
    free(path);
    if (!f) return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to open file"));
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    size_t len = sz > 0 ? (size_t)sz : 0;
    int64_t sp = ia_rt_alloc((int64_t)(8 + len));
    uint8_t* raw = (uint8_t*)(uintptr_t)sp;
    int64_t ilen = (int64_t)len;
    memcpy(raw, &ilen, 8);
    if (len > 0) { size_t n = fread(raw + 8, 1, len, f); (void)n; }
    fclose(f);
    return ia_alloc_tagged_1(0, sp);
}
int64_t ia_rt_fs_write(int64_t path_ptr, int64_t content_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "wb");
    free(path);
    if (!f) return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to write file"));
    if (content_ptr) {
        const uint8_t* raw = (const uint8_t*)(uintptr_t)content_ptr;
        int64_t len = *(const int64_t*)raw;
        if (len > 0) fwrite(raw + 8, 1, (size_t)len, f);
    }
    fclose(f);
    return ia_alloc_tagged_1(0, 0);
}
int64_t ia_rt_fs_exists(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    FILE* f = fopen(path, "rb");
    free(path);
    if (f) { fclose(f); return 1; }
    return 0;
}
int64_t ia_rt_fs_remove(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    int rc = remove(path);
    free(path);
    if (rc == 0) return ia_alloc_tagged_1(0, 0);
    return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to remove file"));
}
static int ia_cmp_cstr(const void* a, const void* b) { return strcmp(*(const char* const*)a, *(const char* const*)b); }
int64_t ia_rt_fs_list_dir(int64_t path_ptr) {
    char* path = ia_str_to_cstr(path_ptr);
    size_t cap = 16, len = 0;
    char** names = (char**)malloc(cap * sizeof(char*));
#ifdef _WIN32
    size_t plen = strlen(path);
    char* pattern = (char*)malloc(plen + 4);
    snprintf(pattern, plen + 4, "%s/*", path);
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(pattern, &fd);
    free(pattern);
    if (h == INVALID_HANDLE_VALUE) { free(names); free(path); return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to list directory")); }
    do {
        if (strcmp(fd.cFileName, ".") == 0 || strcmp(fd.cFileName, "..") == 0) continue;
        if (len == cap) { cap *= 2; names = (char**)realloc(names, cap * sizeof(char*)); }
        names[len++] = _strdup(fd.cFileName);
    } while (FindNextFileA(h, &fd));
    FindClose(h);
#else
    DIR* d = opendir(path);
    if (!d) { free(names); free(path); return ia_alloc_tagged_1(1, ia_alloc_cstr("failed to list directory")); }
    struct dirent* ent;
    while ((ent = readdir(d)) != NULL) {
        if (strcmp(ent->d_name, ".") == 0 || strcmp(ent->d_name, "..") == 0) continue;
        if (len == cap) { cap *= 2; names = (char**)realloc(names, cap * sizeof(char*)); }
        names[len++] = strdup(ent->d_name);
    }
    closedir(d);
#endif
    free(path);
    if (len > 1) qsort(names, len, sizeof(char*), ia_cmp_cstr);
    size_t lcap = len < 4 ? 4 : len;
    int64_t hdr = ia_rt_alloc(24);
    int64_t data = ia_rt_alloc((int64_t)(lcap * 8));
    int64_t* hp = (int64_t*)(uintptr_t)hdr;
    int64_t* dp = (int64_t*)(uintptr_t)data;
    hp[0] = (int64_t)len; hp[1] = (int64_t)lcap; hp[2] = data;
    for (size_t i = 0; i < len; i++) { dp[i] = ia_alloc_cstr(names[i]); free(names[i]); }
    free(names);
    return ia_alloc_tagged_1(0, hdr);
}

static int64_t ia_http_request_impl(const char* method, int64_t url_ptr, const char* extra_hdrs, const char* body, size_t body_len, const char* ct) {
    char* url = ia_str_to_cstr(url_ptr);
    if (strncmp(url, "http://", 7) != 0) {
        free(url);
        return ia_alloc_tagged_1(1, ia_alloc_cstr("AOT shim supports http:// (use JIT/runtime for https://)"));
    }
    char* rest = url + 7;
    char* slash = strchr(rest, '/');
    const char* path = slash ? slash : "/";
    size_t hp_len = slash ? (size_t)(slash - rest) : strlen(rest);
    char host[256]; char port[32];
    const char* colon = (const char*)memchr(rest, ':', hp_len);
    if (colon) {
        size_t hl = (size_t)(colon - rest);
        size_t pl = hp_len - hl - 1;
        if (hl >= sizeof(host) || pl >= sizeof(port)) { free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("host too long")); }
        memcpy(host, rest, hl); host[hl] = '\0';
        memcpy(port, colon + 1, pl); port[pl] = '\0';
    } else {
        if (hp_len >= sizeof(host)) { free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("host too long")); }
        memcpy(host, rest, hp_len); host[hp_len] = '\0';
        strcpy(port, "80");
    }
#ifdef _WIN32
    WSADATA wsa; WSAStartup(MAKEWORD(2, 2), &wsa);
#endif
    struct addrinfo hints; struct addrinfo* res = NULL;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC; hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(host, port, &hints, &res) != 0 || !res) { free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("DNS resolution failed")); }
#ifdef _WIN32
    SOCKET sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock == INVALID_SOCKET || connect(sock, res->ai_addr, (int)res->ai_addrlen) != 0) {
        if (sock != INVALID_SOCKET) closesocket(sock);
        freeaddrinfo(res); free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("HTTP connect failed"));
    }
#else
    int sock = socket(res->ai_family, res->ai_socktype, res->ai_protocol);
    if (sock < 0 || connect(sock, res->ai_addr, res->ai_addrlen) != 0) {
        if (sock >= 0) close(sock);
        freeaddrinfo(res); free(url); return ia_alloc_tagged_1(1, ia_alloc_cstr("HTTP connect failed"));
    }
#endif
    freeaddrinfo(res);
    char hdr[2048];
    int hdr_len = body
        ? snprintf(hdr, sizeof(hdr), "%s %s HTTP/1.1\r\nHost: %.*s\r\n%s%sContent-Type: %s\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n", method, path, (int)hp_len, rest, extra_hdrs ? extra_hdrs : "", (extra_hdrs && extra_hdrs[0]) ? "\r\n" : "", ct ? ct : "text/plain", body_len)
        : snprintf(hdr, sizeof(hdr), "%s %s HTTP/1.1\r\nHost: %.*s\r\n%s%sConnection: close\r\n\r\n", method, path, (int)hp_len, rest, extra_hdrs ? extra_hdrs : "", (extra_hdrs && extra_hdrs[0]) ? "\r\n" : "");
    free(url);
    send(sock, hdr, hdr_len, 0);
    if (body && body_len > 0) send(sock, body, (int)body_len, 0);
    size_t cap = 4096, len = 0;
    char* buf = (char*)malloc(cap);
    for (;;) {
        if (len + 2048 > cap) { cap *= 2; buf = (char*)realloc(buf, cap); }
        int n = (int)recv(sock, buf + len, 2048, 0);
        if (n <= 0) break;
        len += (size_t)n;
    }
#ifdef _WIN32
    closesocket(sock);
#else
    close(sock);
#endif
    buf[len] = '\0';
    const char* sep = strstr(buf, "\r\n\r\n");
    const char* resp_body = sep ? sep + 4 : ((sep = strstr(buf, "\n\n")) ? sep + 2 : buf);
    int64_t out = ia_alloc_str_bytes(resp_body, len - (size_t)(resp_body - buf));
    free(buf);
    return ia_alloc_tagged_1(0, out);
}

int64_t ia_rt_net_http_get(int64_t url_ptr) { return ia_http_request_impl("GET", url_ptr, NULL, NULL, 0, NULL); }
int64_t ia_rt_net_http_post(int64_t u, int64_t b, int64_t c) { char* bs = ia_str_to_cstr(b); char* cs = ia_str_to_cstr(c); int64_t r = ia_http_request_impl("POST", u, NULL, bs, strlen(bs), cs); free(bs); free(cs); return r; }
int64_t ia_rt_net_http_put(int64_t u, int64_t b, int64_t c) { char* bs = ia_str_to_cstr(b); char* cs = ia_str_to_cstr(c); int64_t r = ia_http_request_impl("PUT", u, NULL, bs, strlen(bs), cs); free(bs); free(cs); return r; }
int64_t ia_rt_net_http_patch(int64_t u, int64_t b, int64_t c) { char* bs = ia_str_to_cstr(b); char* cs = ia_str_to_cstr(c); int64_t r = ia_http_request_impl("PATCH", u, NULL, bs, strlen(bs), cs); free(bs); free(cs); return r; }
int64_t ia_rt_net_http_delete(int64_t u) { return ia_http_request_impl("DELETE", u, NULL, NULL, 0, NULL); }
int64_t ia_rt_net_http_request(int64_t m, int64_t u, int64_t h, int64_t b) {
    char* ms = ia_str_to_cstr(m); char* hs = ia_str_to_cstr(h); char* bs = ia_str_to_cstr(b);
    int64_t r = ia_http_request_impl(ms, u, hs, bs[0] ? bs : NULL, strlen(bs), "text/plain");
    free(ms); free(hs); free(bs); return r;
}

typedef struct { int active; int64_t sock; uint16_t port; } IaHttpSrv;
typedef struct { int active; int64_t sock; char* method; char* path; char* query; char* raw_hdrs; char* body; } IaHttpReq;
static IaHttpSrv g_http_srvs[32];
static IaHttpReq g_http_reqs[64];

int64_t ia_rt_http_listen(int64_t addr_ptr) {
    char* addr_s = ia_str_to_cstr(addr_ptr);
    const char* colon = strrchr(addr_s, ':');
    int port = colon ? atoi(colon + 1) : 8080;
    free(addr_s);
#ifdef _WIN32
    WSADATA wsa; WSAStartup(MAKEWORD(2, 2), &wsa);
    SOCKET s = socket(AF_INET, SOCK_STREAM, 0);
    if (s == INVALID_SOCKET) return ia_alloc_tagged_1(1, ia_alloc_cstr("socket failed"));
#else
    int s = socket(AF_INET, SOCK_STREAM, 0);
    if (s < 0) return ia_alloc_tagged_1(1, ia_alloc_cstr("socket failed"));
#endif
    int yes = 1; setsockopt(s, SOL_SOCKET, SO_REUSEADDR, (const char*)&yes, sizeof(yes));
    struct sockaddr_in sa; memset(&sa, 0, sizeof(sa));
    sa.sin_family = AF_INET; sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK); sa.sin_port = htons((uint16_t)port);
    if (bind(s, (struct sockaddr*)&sa, sizeof(sa)) != 0 || listen(s, 32) != 0) {
#ifdef _WIN32
        closesocket(s);
#else
        close(s);
#endif
        return ia_alloc_tagged_1(1, ia_alloc_cstr("bind/listen failed"));
    }
    struct sockaddr_in bound;
#ifdef _WIN32
    int blen = sizeof(bound);
#else
    socklen_t blen = sizeof(bound);
#endif
    uint16_t bport = (uint16_t)port;
    if (getsockname(s, (struct sockaddr*)&bound, &blen) == 0) bport = ntohs(bound.sin_port);
    ia_lock();
    for (int i = 0; i < 32; i++) {
        if (!g_http_srvs[i].active) {
            g_http_srvs[i].active = 1; g_http_srvs[i].sock = (int64_t)s; g_http_srvs[i].port = bport;
            ia_unlock();
            return ia_alloc_tagged_1(0, (int64_t)(i + 1));
        }
    }
    ia_unlock();
    return ia_alloc_tagged_1(1, ia_alloc_cstr("too many http servers"));
}
int64_t ia_rt_http_local_port(int64_t srv) {
    if (srv < 1 || srv > 32 || !g_http_srvs[srv - 1].active) return 0;
    return (int64_t)g_http_srvs[srv - 1].port;
}
int64_t ia_rt_http_accept(int64_t srv) {
    if (srv < 1 || srv > 32 || !g_http_srvs[srv - 1].active) return ia_alloc_tagged_1(1, ia_alloc_cstr("invalid server"));
#ifdef _WIN32
    SOCKET cs = accept((SOCKET)g_http_srvs[srv - 1].sock, NULL, NULL);
    if (cs == INVALID_SOCKET) return ia_alloc_tagged_1(1, ia_alloc_cstr("accept failed"));
#else
    int cs = accept((int)g_http_srvs[srv - 1].sock, NULL, NULL);
    if (cs < 0) return ia_alloc_tagged_1(1, ia_alloc_cstr("accept failed"));
#endif
    char buf[8192];
    int n = (int)recv(cs, buf, sizeof(buf) - 1, 0);
    if (n < 0) n = 0;
    buf[n] = '\0';
    char method[32] = "GET"; char path[1024] = "/"; char query[1024] = "";
    sscanf(buf, "%31s %1023s", method, path);
    char* qm = strchr(path, '?');
    if (qm) { strncpy(query, qm + 1, sizeof(query) - 1); *qm = '\0'; }
    const char* sep = strstr(buf, "\r\n\r\n");
    const char* bstart = sep ? sep + 4 : "";
    ia_lock();
    for (int i = 0; i < 64; i++) {
        if (!g_http_reqs[i].active) {
            g_http_reqs[i].active = 1; g_http_reqs[i].sock = (int64_t)cs;
#ifdef _WIN32
            g_http_reqs[i].method = _strdup(method); g_http_reqs[i].path = _strdup(path);
            g_http_reqs[i].query = _strdup(query); g_http_reqs[i].raw_hdrs = _strdup(buf); g_http_reqs[i].body = _strdup(bstart);
#else
            g_http_reqs[i].method = strdup(method); g_http_reqs[i].path = strdup(path);
            g_http_reqs[i].query = strdup(query); g_http_reqs[i].raw_hdrs = strdup(buf); g_http_reqs[i].body = strdup(bstart);
#endif
            ia_unlock();
            return ia_alloc_tagged_1(0, (int64_t)(i + 1));
        }
    }
    ia_unlock();
    return ia_alloc_tagged_1(1, ia_alloc_cstr("too many active requests"));
}
int64_t ia_rt_http_req_method(int64_t req) { return (req >= 1 && req <= 64 && g_http_reqs[req - 1].active) ? ia_alloc_cstr(g_http_reqs[req - 1].method) : ia_alloc_cstr(""); }
int64_t ia_rt_http_req_path(int64_t req) { return (req >= 1 && req <= 64 && g_http_reqs[req - 1].active) ? ia_alloc_cstr(g_http_reqs[req - 1].path) : ia_alloc_cstr(""); }
int64_t ia_rt_http_req_body(int64_t req) { return (req >= 1 && req <= 64 && g_http_reqs[req - 1].active) ? ia_alloc_cstr(g_http_reqs[req - 1].body) : ia_alloc_cstr(""); }
int64_t ia_rt_http_req_query(int64_t req) { return (req >= 1 && req <= 64 && g_http_reqs[req - 1].active) ? ia_alloc_cstr(g_http_reqs[req - 1].query) : ia_alloc_cstr(""); }
int64_t ia_rt_http_req_header(int64_t req, int64_t name_ptr) { (void)req; (void)name_ptr; return ia_alloc_none(); }
int64_t ia_rt_http_req_query_param(int64_t req, int64_t key_ptr) { (void)req; (void)key_ptr; return ia_alloc_none(); }
int64_t ia_rt_http_respond_headers(int64_t req, int64_t status, int64_t hdr_ptr, int64_t body_ptr) {
    if (req < 1 || req > 64 || !g_http_reqs[req - 1].active) return ia_alloc_tagged_1(1, ia_alloc_cstr("invalid request"));
    char* hs = ia_str_to_cstr(hdr_ptr); char* body = ia_str_to_cstr(body_ptr);
    size_t blen = strlen(body);
    char hdr[1024];
    int hl = snprintf(hdr, sizeof(hdr), "HTTP/1.1 %lld OK\r\n%s\r\nContent-Length: %zu\r\nConnection: close\r\n\r\n", (long long)status, hs, blen);
#ifdef _WIN32
    SOCKET cs = (SOCKET)g_http_reqs[req - 1].sock;
    send(cs, hdr, hl, 0); if (blen > 0) send(cs, body, (int)blen, 0); closesocket(cs);
#else
    int cs = (int)g_http_reqs[req - 1].sock;
    send(cs, hdr, hl, 0); if (blen > 0) send(cs, body, blen, 0); close(cs);
#endif
    free(hs); free(body);
    free(g_http_reqs[req - 1].method); free(g_http_reqs[req - 1].path);
    free(g_http_reqs[req - 1].query); free(g_http_reqs[req - 1].raw_hdrs); free(g_http_reqs[req - 1].body);
    g_http_reqs[req - 1].active = 0;
    return ia_alloc_tagged_1(0, 0);
}
int64_t ia_rt_http_respond(int64_t req, int64_t status, int64_t ct_ptr, int64_t body_ptr) {
    char* ct = ia_str_to_cstr(ct_ptr);
    char hdr[256]; snprintf(hdr, sizeof(hdr), "Content-Type: %s", ct); free(ct);
    int64_t hp = ia_alloc_cstr(hdr);
    int64_t r = ia_rt_http_respond_headers(req, status, hp, body_ptr);
    ia_rt_free(hp);
    return r;
}
int64_t ia_rt_http_close(int64_t srv) {
    if (srv >= 1 && srv <= 32 && g_http_srvs[srv - 1].active) {
#ifdef _WIN32
        closesocket((SOCKET)g_http_srvs[srv - 1].sock);
#else
        close((int)g_http_srvs[srv - 1].sock);
#endif
        g_http_srvs[srv - 1].active = 0;
    }
    return 0;
}

int64_t ia_rt_ws_connect(int64_t u) { (void)u; return ia_alloc_tagged_1(1, ia_alloc_cstr("ws_connect requires JIT runtime")); }
int64_t ia_rt_ws_send(int64_t w, int64_t m) { (void)w; (void)m; return ia_alloc_tagged_1(1, ia_alloc_cstr("ws_send requires JIT runtime")); }
int64_t ia_rt_ws_recv(int64_t w) { (void)w; return ia_alloc_tagged_1(1, ia_alloc_cstr("ws_recv requires JIT runtime")); }
int64_t ia_rt_ws_close(int64_t w) { (void)w; return 0; }
int64_t ia_rt_http_upgrade_ws(int64_t r) { (void)r; return ia_alloc_tagged_1(1, ia_alloc_cstr("http_upgrade_ws requires JIT runtime")); }

int64_t ia_rt_db_open(int64_t p) { (void)p; return ia_alloc_tagged_1(1, ia_alloc_cstr("SQLite requires JIT runtime")); }
int64_t ia_rt_db_exec(int64_t d, int64_t s) { (void)d; (void)s; return ia_alloc_tagged_1(1, ia_alloc_cstr("SQLite requires JIT runtime")); }
int64_t ia_rt_db_exec_params(int64_t d, int64_t s, int64_t p) { (void)d; (void)s; (void)p; return ia_alloc_tagged_1(1, ia_alloc_cstr("SQLite requires JIT runtime")); }
int64_t ia_rt_db_query(int64_t d, int64_t s) { (void)d; (void)s; return ia_alloc_tagged_1(1, ia_alloc_cstr("SQLite requires JIT runtime")); }
int64_t ia_rt_db_query_params(int64_t d, int64_t s, int64_t p) { (void)d; (void)s; (void)p; return ia_alloc_tagged_1(1, ia_alloc_cstr("SQLite requires JIT runtime")); }
int64_t ia_rt_db_close(int64_t d) { (void)d; return 0; }

/* Thread-safe OS channels & threads for AOT native binaries */
typedef struct {
    int64_t* data;
    size_t head, tail, len, cap;
    int closed;
} IaChan;

int64_t ia_rt_chan_new(void) {
    IaChan* ch = (IaChan*)calloc(1, sizeof(IaChan));
    ch->cap = 16;
    ch->data = (int64_t*)calloc(ch->cap, sizeof(int64_t));
    return (int64_t)(uintptr_t)ch;
}
int64_t ia_rt_chan_send(int64_t ch_ptr, int64_t val) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return 0;
    ia_lock();
    if (ch->closed) { ia_unlock(); return 0; }
    if (ch->len >= ch->cap) {
        size_t ncap = ch->cap * 2;
        int64_t* nd = (int64_t*)calloc(ncap, sizeof(int64_t));
        for (size_t i = 0; i < ch->len; i++) nd[i] = ch->data[(ch->head + i) % ch->cap];
        free(ch->data);
        ch->data = nd; ch->head = 0; ch->tail = ch->len; ch->cap = ncap;
    }
    ch->data[ch->tail] = val;
    ch->tail = (ch->tail + 1) % ch->cap;
    ch->len++;
    ia_unlock();
    return 1;
}
int64_t ia_rt_chan_send_f64(int64_t ch_ptr, double val) {
    int64_t bits = 0; memcpy(&bits, &val, 8);
    return ia_rt_chan_send(ch_ptr, bits);
}
int64_t ia_rt_chan_try_recv(int64_t ch_ptr) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return ia_alloc_none();
    ia_lock();
    if (ch->len == 0) { ia_unlock(); return ia_alloc_none(); }
    int64_t val = ch->data[ch->head];
    ch->head = (ch->head + 1) % ch->cap;
    ch->len--;
    ia_unlock();
    return ia_alloc_tagged_1(0, val);
}
int64_t ia_rt_chan_recv(int64_t ch_ptr) { return ia_rt_chan_try_recv(ch_ptr); }
int64_t ia_rt_chan_len(int64_t ch_ptr) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return 0;
    ia_lock(); int64_t l = (int64_t)ch->len; ia_unlock(); return l;
}
void ia_rt_chan_close(int64_t ch_ptr) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return;
    ia_lock(); ch->closed = 1; ia_unlock();
}
int64_t ia_rt_chan_is_closed(int64_t ch_ptr) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return 1;
    ia_lock(); int64_t c = ch->closed ? 1 : 0; ia_unlock(); return c;
}
void ia_rt_chan_free(int64_t ch_ptr) {
    IaChan* ch = (IaChan*)(uintptr_t)ch_ptr;
    if (!ch) return;
    free(ch->data); free(ch);
}

extern int64_t ia_aot_dispatch_closure(int64_t fn_idx, int64_t env_ptr, int64_t ret_kind);
typedef struct {
    int64_t env_ptr;
    int64_t ret_kind;
    int64_t free_env;
    int64_t result_bits;
    volatile int done;
#ifdef _WIN32
    HANDLE handle;
#else
    pthread_t handle;
    int joined;
#endif
} IaTask;

#ifdef _WIN32
static unsigned __stdcall ia_task_entry(void* arg) {
    IaTask* t = (IaTask*)arg;
    int64_t fn_idx = *(int64_t*)(uintptr_t)t->env_ptr;
    t->result_bits = ia_aot_dispatch_closure(fn_idx, t->env_ptr, t->ret_kind);
    if (t->free_env) ia_rt_free(t->env_ptr);
    t->done = 1;
    return 0;
}
#else
static void* ia_task_entry(void* arg) {
    IaTask* t = (IaTask*)arg;
    int64_t fn_idx = *(int64_t*)(uintptr_t)t->env_ptr;
    t->result_bits = ia_aot_dispatch_closure(fn_idx, t->env_ptr, t->ret_kind);
    if (t->free_env) ia_rt_free(t->env_ptr);
    t->done = 1;
    return NULL;
}
#endif

int64_t ia_rt_thread_spawn(int64_t env_ptr, int64_t ret_kind, int64_t free_env) {
    IaTask* t = (IaTask*)calloc(1, sizeof(IaTask));
    t->env_ptr = env_ptr; t->ret_kind = ret_kind; t->free_env = free_env;
#ifdef _WIN32
    t->handle = (HANDLE)_beginthreadex(NULL, 0, ia_task_entry, t, 0, NULL);
#else
    pthread_create(&t->handle, NULL, ia_task_entry, t);
#endif
    return (int64_t)(uintptr_t)t;
}
int64_t ia_rt_thread_join(int64_t task_ptr) {
    IaTask* t = (IaTask*)(uintptr_t)task_ptr;
    if (!t) return 0;
#ifdef _WIN32
    if (t->handle) { WaitForSingleObject(t->handle, INFINITE); CloseHandle(t->handle); t->handle = NULL; }
#else
    if (!t->joined) { pthread_join(t->handle, NULL); t->joined = 1; }
#endif
    return t->result_bits;
}
double ia_rt_thread_join_f64(int64_t task_ptr) {
    int64_t bits = ia_rt_thread_join(task_ptr);
    double d = 0.0; memcpy(&d, &bits, 8); return d;
}
int64_t ia_rt_thread_is_done(int64_t task_ptr) {
    IaTask* t = (IaTask*)(uintptr_t)task_ptr;
    return t ? (int64_t)t->done : 1;
}
void ia_rt_thread_free(int64_t task_ptr) {
    IaTask* t = (IaTask*)(uintptr_t)task_ptr;
    if (!t) return;
    ia_rt_thread_join(task_ptr);
    free(t);
}

typedef struct { int used; char* k; char* v; } IaKV;
static IaKV g_kv[256];
int64_t ia_rt_storage_set(int64_t k_ptr, int64_t v_ptr) {
    char* k = ia_str_to_cstr(k_ptr); char* v = ia_str_to_cstr(v_ptr);
    ia_lock();
    for (int i = 0; i < 256; i++) { if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { free(g_kv[i].v); free(k); g_kv[i].v = v; ia_unlock(); return 0; } }
    for (int i = 0; i < 256; i++) { if (!g_kv[i].used) { g_kv[i].used = 1; g_kv[i].k = k; g_kv[i].v = v; ia_unlock(); return 0; } }
    ia_unlock(); free(k); free(v); return 0;
}
int64_t ia_rt_storage_get(int64_t k_ptr) {
    char* k = ia_str_to_cstr(k_ptr);
    ia_lock();
    for (int i = 0; i < 256; i++) { if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { int64_t r = ia_alloc_tagged_1(0, ia_alloc_cstr(g_kv[i].v)); ia_unlock(); free(k); return r; } }
    ia_unlock(); free(k); return ia_alloc_none();
}
int64_t ia_rt_storage_remove(int64_t k_ptr) {
    char* k = ia_str_to_cstr(k_ptr);
    ia_lock();
    for (int i = 0; i < 256; i++) { if (g_kv[i].used && strcmp(g_kv[i].k, k) == 0) { free(g_kv[i].k); free(g_kv[i].v); g_kv[i].used = 0; break; } }
    ia_unlock(); free(k); return 0;
}
int64_t ia_rt_env_get(int64_t name_ptr) {
    char* name = ia_str_to_cstr(name_ptr);
    const char* val = getenv(name);
    free(name);
    if (!val) return ia_alloc_none();
    return ia_alloc_tagged_1(0, ia_alloc_cstr(val));
}
int64_t ia_rt_args_len(void) { return (int64_t)g_argc; }
int64_t ia_rt_args_get(int64_t idx) {
    if (idx < 0 || idx >= g_argc || !g_argv) return ia_alloc_none();
    return ia_alloc_tagged_1(0, ia_alloc_cstr(g_argv[idx]));
}
int64_t ia_rt_clock_ms(void) {
#ifdef _WIN32
    FILETIME ft; GetSystemTimeAsFileTime(&ft);
    uint64_t t = (((uint64_t)ft.dwHighDateTime) << 32) | ft.dwLowDateTime;
    return (int64_t)((t - 116444736000000000ULL) / 10000ULL);
#else
    struct timeval tv; gettimeofday(&tv, NULL);
    return (int64_t)tv.tv_sec * 1000LL + (int64_t)tv.tv_usec / 1000LL;
#endif
}
int64_t ia_rt_time_local_offset_min(void) {
    time_t now = time(NULL);
    struct tm lt_buf, gm_buf;
#ifdef _WIN32
    localtime_s(&lt_buf, &now); gmtime_s(&gm_buf, &now);
#else
    localtime_r(&now, &lt_buf); gmtime_r(&now, &gm_buf);
#endif
    int diff = (lt_buf.tm_hour - gm_buf.tm_hour) * 60 + (lt_buf.tm_min - gm_buf.tm_min);
    if (lt_buf.tm_yday != gm_buf.tm_yday) {
        if ((lt_buf.tm_year > gm_buf.tm_year) || (lt_buf.tm_year == gm_buf.tm_year && lt_buf.tm_yday > gm_buf.tm_yday)) diff += 1440;
        else diff -= 1440;
    }
    return (int64_t)diff;
}
int64_t ia_rt_sleep_ms(int64_t ms) {
    if (ms <= 0) return 0;
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    usleep((useconds_t)(ms * 1000));
#endif
    return 0;
}

double ia_rt_math_sin(double x) { return sin(x); }
double ia_rt_math_cos(double x) { return cos(x); }
double ia_rt_math_tan(double x) { return tan(x); }
double ia_rt_math_pow(double a, double b) { return pow(a, b); }
double ia_rt_math_log(double x) { return log(x); }
double ia_rt_math_exp(double x) { return exp(x); }
int64_t ia_rt_gzip_compress(int64_t s) { (void)s; return ia_alloc_tagged_1(1, ia_alloc_cstr("gzip requires ia_rt_native")); }
int64_t ia_rt_gzip_decompress(int64_t b) { (void)b; return ia_alloc_tagged_1(1, ia_alloc_cstr("gzip requires ia_rt_native")); }
int64_t ia_rt_stdin_read_line(void) {
    char buf[4096];
    if (!fgets(buf, sizeof(buf), stdin)) return ia_alloc_tagged_1(1, ia_alloc_cstr("eof"));
    size_t n = strlen(buf);
    while (n > 0 && (buf[n - 1] == '\n' || buf[n - 1] == '\r')) buf[--n] = '\0';
    return ia_alloc_tagged_1(0, ia_alloc_str_bytes(buf, n));
}
int64_t ia_rt_cmd_run(int64_t prog, int64_t args) { (void)prog; (void)args; return ia_alloc_tagged_1(1, ia_alloc_cstr("cmd_run requires ia_rt_native")); }
int64_t ia_rt_fs_mkdir(int64_t p) { (void)p; return ia_alloc_tagged_1(1, ia_alloc_cstr("fs_mkdir requires ia_rt_native")); }
int64_t ia_rt_fs_walk_dir(int64_t p) { (void)p; return ia_alloc_tagged_1(1, ia_alloc_cstr("fs_walk_dir requires ia_rt_native")); }
int64_t ia_rt_fs_is_dir(int64_t p) { (void)p; return 0; }
int64_t ia_rt_http_try_accept(int64_t srv) { (void)srv; return ia_alloc_none(); }

int64_t ia_rt_str_eq(int64_t a, int64_t b) {
    if (a == b) return 1;
    if (!a || !b) return 0;
    const uint8_t* pa = (const uint8_t*)(uintptr_t)a;
    const uint8_t* pb = (const uint8_t*)(uintptr_t)b;
    int64_t la = *(const int64_t*)pa;
    int64_t lb = *(const int64_t*)pb;
    if (la != lb) return 0;
    return memcmp(pa + 8, pb + 8, (size_t)la) == 0 ? 1 : 0;
}
void ia_rt_trap(int64_t msg_ptr) {
    fputs("ia runtime trap: ", stderr);
    if (msg_ptr) {
        const uint8_t* raw = (const uint8_t*)(uintptr_t)msg_ptr;
        int64_t len = *(const int64_t*)raw;
        fwrite(raw + 8, 1, (size_t)len, stderr);
    }
    fputc('\n', stderr);
    if (t_trace_depth > 0) {
        fputs("stack backtrace:\n", stderr);
        for (int i = t_trace_depth - 1, n = 0; i >= 0; i--, n++) {
            fprintf(stderr, "  %d: ", n);
            int64_t fp = t_trace_frames[i];
            if (fp) {
                const uint8_t* raw = (const uint8_t*)(uintptr_t)fp;
                int64_t len = *(const int64_t*)raw;
                fwrite(raw + 8, 1, (size_t)len, stderr);
            }
            fputc('\n', stderr);
        }
    }
    exit(1);
}
int64_t ia_rt_is_trapped(void) { return 0; }
void ia_rt_memcpy(int64_t dst, int64_t src, int64_t len) {
    if (len <= 0 || !dst || !src) return;
    memmove((void*)(uintptr_t)dst, (const void*)(uintptr_t)src, (size_t)len);
}

extern void ia_user_main(void);
int main(int argc, char** argv) {
    g_argc = argc;
    g_argv = argv;
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ia_user_main();
    return 0;
}
"#;
