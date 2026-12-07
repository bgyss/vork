// Linux/glibc test interposer. The test process owns the recording epoch.
// Keep pointer metadata outside the allocator being measured.
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <unistd.h>

extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);

enum { slots = 1 << 20 };
struct allocation { void *pointer; size_t size; };
static struct allocation table[slots];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static size_t live, peak;

static size_t bucket(void *pointer) {
    return (((uintptr_t)pointer >> 3) * UINT64_C(11400714819323198485)) >> 44;
}
static size_t lookup(void *pointer) {
    size_t i = bucket(pointer);
    for (size_t probes = 0; probes < slots; ++probes) {
        if (!table[i].pointer || table[i].pointer == pointer) return i;
        i = (i + 1) % slots;
    }
    _exit(125);
}
static void insert(void *pointer, size_t size) {
    if (!pointer) return;
    table[lookup(pointer)] = (struct allocation){pointer, size};
    live += size;
    if (live > peak) peak = live;
}
static void remove_pointer(void *pointer) {
    if (!pointer) return;
    size_t hole = lookup(pointer);
    if (!table[hole].pointer) return;
    live -= table[hole].size;
    table[hole].pointer = NULL;
    // Shift displaced entries back across the hole, preserving probe chains.
    for (size_t i = (hole + 1) % slots; table[i].pointer; i = (i + 1) % slots) {
        size_t home = bucket(table[i].pointer);
        if (((hole - home) % slots) < ((i - home) % slots)) {
            table[hole] = table[i];
            table[i].pointer = NULL;
            hole = i;
        }
    }
}
static void *record(void *pointer, size_t size) {
    pthread_mutex_lock(&lock);
    insert(pointer, size);
    pthread_mutex_unlock(&lock);
    return pointer;
}
void *malloc(size_t n) { return record(__libc_malloc(n), n); }
void *calloc(size_t n, size_t size) { return record(__libc_calloc(n, size), n * size); }
void *memalign(size_t align, size_t n) { return record(__libc_memalign(align, n), n); }
void *aligned_alloc(size_t align, size_t n) { return memalign(align, n); }
int posix_memalign(void **out, size_t align, size_t n) {
    if (align < sizeof(void *) || (align & (align - 1))) return EINVAL;
    void *p = memalign(align, n);
    if (!p) return ENOMEM;
    *out = p;
    return 0;
}
void free(void *pointer) {
    pthread_mutex_lock(&lock);
    remove_pointer(pointer);
    __libc_free(pointer);
    pthread_mutex_unlock(&lock);
}
void *realloc(void *pointer, size_t n) {
    pthread_mutex_lock(&lock);
    void *result = __libc_realloc(pointer, n);
    if (result || !n) {
        remove_pointer(pointer);
        insert(result, n);
    }
    pthread_mutex_unlock(&lock);
    return result;
}
size_t vork_test_heap_begin(void) {
    pthread_mutex_lock(&lock);
    peak = live;
    size_t baseline = live;
    pthread_mutex_unlock(&lock);
    return baseline;
}
void vork_test_heap_read(size_t *held, size_t *high) {
    pthread_mutex_lock(&lock);
    *held = live;
    *high = peak;
    pthread_mutex_unlock(&lock);
}
