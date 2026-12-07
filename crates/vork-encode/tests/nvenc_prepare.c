/* The linker redirects the native preparation calls to this in-process loader. */
#include "../native/gpu_status.h"
#include "../native/nvcodec/dynlink_cuda.h"
#include <assert.h>
#include <dlfcn.h>
#include <stddef.h>
#include <string.h>

typedef struct NvSession NvSession;
NvSession *vork_nv_prepare(char *error, size_t error_size);

enum Failure { ALLOCATION, CUDA_LIBRARY, ENCODE_LIBRARY, INIT_SYMBOL, INIT_STATUS };
static enum Failure failure;
static char cuda_library, encode_library;
static char *loader_detail;
static int opened, closed, resolved, init_calls, reported_status;

void *__real_calloc(size_t count, size_t size);
void *__wrap_calloc(size_t count, size_t size) {
    return failure == ALLOCATION ? NULL : __real_calloc(count, size);
}

void *__wrap_dlopen(const char *name, int flags) {
    assert(flags == (RTLD_NOW | RTLD_LOCAL));
    if (++opened == 1) {
        assert(strcmp(name, "libcuda.so.1") == 0);
        if (failure != CUDA_LIBRARY) return &cuda_library;
        loader_detail = "CUDA loader detail";
    } else {
        assert(opened == 2 && strcmp(name, "libnvidia-encode.so.1") == 0);
        if (failure != ENCODE_LIBRARY) return &encode_library;
        loader_detail = "encode loader detail";
    }
    return NULL;
}

char *__wrap_dlerror(void) {
    char *detail = loader_detail;
    loader_detail = NULL;
    return detail;
}

int __wrap_dlclose(void *library) {
    assert(library == (closed == 0 && failure != ENCODE_LIBRARY
                       ? &encode_library : &cuda_library));
    ++closed;
    loader_detail = "cleanup loader detail";
    return 0;
}

static CUresult CUDAAPI mock_init(unsigned int flags) {
    assert(flags == 0);
    ++init_calls;
    return CUDA_ERROR_UNKNOWN;
}

void *__wrap_dlsym(void *library, const char *name) {
    assert(library == &cuda_library && strcmp(name, "cuInit") == 0);
    ++resolved;
    if (failure != INIT_SYMBOL) return (void *)mock_init;
    loader_detail = "symbol loader detail";
    return NULL;
}

void vork_gpu_report(enum VorkGpuDomain domain, int64_t code) {
    assert(domain == VORK_CUDA);
    reported_status = (int)code;
}

bool vork_gpu_stopped(void) { return false; }

static void check_failure(enum Failure scenario, const char *expected,
                          int expected_opens, int expected_closes) {
    failure = scenario;
    loader_detail = NULL;
    opened = closed = resolved = init_calls = reported_status = 0;
    char error[512] = {0};
    assert(vork_nv_prepare(error, sizeof(error)) == NULL);
    assert(strcmp(error, expected) == 0);
    assert(opened == expected_opens && closed == expected_closes);
    assert(resolved == (scenario == INIT_SYMBOL || scenario == INIT_STATUS));
    assert(init_calls == (scenario == INIT_STATUS));
    assert(reported_status == (scenario == INIT_STATUS ? CUDA_ERROR_UNKNOWN : 0));
}

int main(void) {
    check_failure(ALLOCATION, "could not allocate NVENC session", 0, 0);
    check_failure(CUDA_LIBRARY, "could not load libcuda.so.1: CUDA loader detail", 1, 0);
    check_failure(ENCODE_LIBRARY, "could not load libnvidia-encode.so.1: encode loader detail "
                  "(install libnvidia-encode-<driver> for the installed NVIDIA driver branch)", 2, 1);
    check_failure(INIT_SYMBOL, "could not resolve cuInit in libcuda.so.1: symbol loader detail", 2, 2);
    check_failure(INIT_STATUS, "cuInit returned status 999", 2, 2);
    return 0;
}
