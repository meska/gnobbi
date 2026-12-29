// A stand-in for the cpuinfo library, so the vendored ruy/cpuinfo.cc can be run
// with any cache layout, including none (some virtual machines).
// Usage: stub <l1d bytes> <l3 bytes>   (0 = that level is not reported)
#include <cpuinfo.h>

#include <cstdio>
#include <cstdlib>

#include "ruy/cpuinfo.h"

// Two cores: each has its own L1d and they share the L3, as ruy tells them apart.
static cpuinfo_core cores[2];
static cpuinfo_cache l1d[2], l3;
static cpuinfo_processor processors[2];

extern "C" {
#if CPUINFO_ARCH_X86 || CPUINFO_ARCH_X86_64
struct cpuinfo_x86_isa cpuinfo_isa;
#elif CPUINFO_ARCH_ARM64 || CPUINFO_ARCH_ARM
struct cpuinfo_arm_isa cpuinfo_isa;
#endif
bool cpuinfo_initialize(void) { return true; }
void cpuinfo_deinitialize(void) {}
uint32_t cpuinfo_get_processors_count(void) { return 2; }
const cpuinfo_processor* cpuinfo_get_processor(uint32_t i) { return &processors[i]; }
const cpuinfo_uarch_info* cpuinfo_get_uarch(uint32_t) { return nullptr; }
uint32_t cpuinfo_get_current_uarch_index(void) { return 0; }
}

int main(int, char** argv) {
#if CPUINFO_ARCH_X86 || CPUINFO_ARCH_X86_64
  cpuinfo_isa.avx = true;
#endif
  l3.size = std::atoi(argv[2]);
  l3.processor_count = 2;
  for (int i = 0; i < 2; i++) {
    processors[i].core = &cores[i];
    l1d[i].size = std::atoi(argv[1]);
    l1d[i].processor_start = i;
    l1d[i].processor_count = 1;
    if (l1d[i].size) processors[i].cache.l1d = &l1d[i];
    if (l3.size) processors[i].cache.l3 = &l3;
  }

  ruy::CpuInfo cpu;
  const auto& params = cpu.CacheParams();
  std::printf("%d %d %d\n", params.local_cache_size, params.last_level_cache_size,
              static_cast<int>(cpu.Avx()));
}
