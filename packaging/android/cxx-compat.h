// Force-included in the C++ of CMake crates on Android (whisper-toolchain.cmake).
// CTranslate2 calls pthread_setaffinity_np, which bionic only has from API 36.
#pragma once
#include <errno.h>
#include <pthread.h>
#include <sched.h>
static inline int gnobbi_setaffinity(pthread_t thread, size_t size, const cpu_set_t* set) {
  return sched_setaffinity(pthread_gettid_np(thread), size, set) == 0 ? 0 : errno;
}
#define pthread_setaffinity_np gnobbi_setaffinity
