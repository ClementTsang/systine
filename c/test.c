#include <stdio.h>
#include "info.h"

int main(void) {
	uint64_t cpu_speed;
	MemInfo mi;

	printf("os type: %s\n", get_os_type());
	printf("os release: %s\n", get_os_release());

	printf("\ncpu num: %u\n", get_cpu_num());
#if defined(__APPLE__) || defined(_WIN32)
	if (get_cpu_speed(&cpu_speed) != 0) {
		fprintf(stderr, "failed to get CPU speed\n");
		return 1;
	}
#else
	cpu_speed = get_cpu_speed();
#endif
	printf("cpu speed: %llu\n", (unsigned long long)cpu_speed);

	LoadAvg la = get_loadavg();
	printf("\nloadavg: %f %f %f\n", la.one, la.five, la.fifteen);

	printf("proc total: %lu\n", get_proc_total());

#if defined(__APPLE__)
	if (get_mem_info(&mi) != 0) {
		fprintf(stderr, "failed to get memory information\n");
		return 1;
	}
#else
	mi = get_mem_info();
#endif
	printf("\nmem:\ntotal %llu, avail %llu, free %llu\n",
	     mi.total, mi.avail, mi.free);
	printf("buffers %llu, cached %llu\n", mi.buffers, mi.cached);
	printf("swap: total %llu, free %llu\n", mi.swap_total, mi.swap_free);

	DiskInfo di = get_disk_info();
	printf("\ndisk: total %llu, free %llu\n", di.total, di.free);

	return 0;
}
