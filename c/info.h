#ifndef INFO_H_
#define INFO_H_

#include <stdint.h>

typedef struct LoadAvg {
        double one;
        double five;
        double fifteen;
} LoadAvg;

typedef struct MemInfo {
        unsigned long long total;
        unsigned long long free;
        unsigned long long avail;

        unsigned long long buffers;
        unsigned long long cached;

        unsigned long long swap_total;
        unsigned long long swap_free;
} MemInfo;

typedef struct DiskInfo {
        unsigned long long total;
        unsigned long long free;
} DiskInfo;

const char *get_os_type(void);
const char *get_os_release(void);

unsigned int get_cpu_num(void);
#if defined(__APPLE__) || defined(_WIN32)
int32_t get_cpu_speed(uint64_t *speed);
#else
uint64_t get_cpu_speed(void);
#endif

LoadAvg get_loadavg(void);
uint64_t get_proc_total(void);

#if defined(__APPLE__)
int32_t get_mem_info(MemInfo *mi);
#else
MemInfo get_mem_info(void);
#endif
DiskInfo get_disk_info(void);

#endif
  
