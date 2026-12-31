#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/sysctl.h>
#include <mach/mach_init.h>
#include <mach/mach_host.h>
#include <sys/mount.h>

#include "info.h"

#define LEN 20
#define MNT_IGNORE 0

/* Internal Declarations */
static size_t regetmntinfo(struct statfs **mntbufp,
			   long mntsize, const char **vfslist);
static const char **makevfslist(char *fslist);
static int checkvfsname(const char *vfsname, const char **vfslist);
static char *makenetvfslist(void);

static int skipvfs;

/* Get information */
const char *get_os_type(void) {
	char *buf;
	size_t len;
	int mib[2];

	mib[0] = CTL_KERN;
	mib[1] = KERN_OSTYPE;
	buf = malloc(LEN);
	len = LEN;

	if (sysctl(mib, 2, buf, &len, NULL, 0) == -1) {
		// At this point `len` is _most likely_ set to `0` (e.g. in case of ENOMEM).
		// We copy our string and reset the length.
		strncpy(buf, "Darwin", LEN);
		len = LEN;
	}

	// Ensure null termination at the end.
	buf[len-1] = '\0';

	return buf;
}

const char *get_os_release(void) {
	char *buf;
	size_t len;
	int mib[2];

	mib[0] = CTL_KERN;
	mib[1] = KERN_OSRELEASE;
	buf = malloc(LEN);
	len = LEN;

	if (sysctl(mib, 2, buf, &len, NULL, 0) == -1) {
		// At this point `len` is _most likely_ set to `0` (e.g. in case of ENOMEM).
		// We copy our string and reset the length.
		strncpy(buf, "Unknown", LEN);
		len = LEN;
	}

	// Ensure null termination at the end.
	buf[len-1] = '\0';

	return buf;
}

unsigned int get_cpu_num(void) {
	unsigned int num;
	int mib[2];
	size_t len;

	mib[0] = CTL_HW;
	mib[1] = HW_NCPU;
	len = sizeof(num);

	if (sysctl(mib, 2, &num, &len, NULL, 0) == -1 || !len)
		num = 1;

	return num;
}

int32_t get_cpu_speed(uint64_t *speed) {
	uint64_t frequency = 0;
	size_t len;

	if (speed == NULL)
		return -1;

	len = sizeof(frequency);
	if (sysctlbyname("hw.cpufrequency", &frequency, &len, NULL, 0) == -1 ||
	    len != sizeof(frequency))
		return -1;

	*speed = frequency / 1000000;
	return 0;
}

uint64_t get_proc_total(void) {
	int mib[3];
	size_t len;

	mib[0] = CTL_KERN;
	mib[1] = KERN_PROC;
	mib[2] = KERN_PROC_ALL;

	sysctl(mib, 3, NULL, &len, NULL, 0);

	return (uint64_t)(len / sizeof(struct kinfo_proc));
}

int32_t get_mem_info(MemInfo *mi) {
	unsigned long long size = 0;
	size_t len;
	int mib[2];
	vm_statistics_data_t vm_stat = {0};
	struct xsw_usage swap_info = {0};
	mach_msg_type_number_t count = HOST_VM_INFO_COUNT;
	kern_return_t status;

	if (mi == NULL)
		return -1;

	memset(mi, 0, sizeof(*mi));
	mib[0] = CTL_HW;
	mib[1] = HW_MEMSIZE;
	len = sizeof(size);
	if (sysctl(mib, 2, &size, &len, NULL, 0) == -1 || len != sizeof(size))
		return -1;

	mib[0] = CTL_VM;
	mib[1] = VM_SWAPUSAGE;
	len = sizeof(swap_info);
	if (sysctl(mib, 2, &swap_info, &len, NULL, 0) == -1 ||
	    len != sizeof(swap_info))
		return -1;

	status = host_statistics(mach_host_self(), HOST_VM_INFO,
				 (host_info_t)&vm_stat, &count);
	if (status != KERN_SUCCESS || count < HOST_VM_INFO_COUNT)
		return -1;

	mi->total = size / 1024;
	mi->avail = ((uint64_t)vm_stat.free_count + vm_stat.inactive_count) *
		    PAGE_SIZE / 1024;
	mi->free = ((uint64_t)vm_stat.free_count - vm_stat.speculative_count) *
		   PAGE_SIZE / 1024;
	mi->swap_total = swap_info.xsu_total / 1024;
	mi->swap_free = swap_info.xsu_avail / 1024;

	return 0;
}

DiskInfo get_disk_info(void) {
	DiskInfo di;
	struct statfs *mntbuf;
	const char **vfslist;
	char *str;
	size_t i, mntsize;
	double dtotal = 0.0, dfree = 0.0;

	str = makenetvfslist();
	vfslist = makevfslist(str);
	free(str);

	mntsize = getmntinfo(&mntbuf, MNT_NOWAIT);
	mntsize = regetmntinfo(&mntbuf, mntsize, vfslist);

	for (i = 0; i < mntsize; i++) {
		if ((mntbuf[i].f_flags & MNT_IGNORE) == 0) {
			dtotal += (double)mntbuf[i].f_blocks * mntbuf[i].f_bsize;
			dfree += (double)mntbuf[i].f_bavail * mntbuf[i].f_bsize;
		}
	}

	free(vfslist);
	di.total = (uint64_t)(dtotal / 1024.0);
	di.free = (uint64_t)(dfree / 1024.0);
	return di;
}

/* Internal definitions */
const char **makevfslist(char *fslist) {
	const char **av;
	int i;
	char *nextcp;

	if (fslist == NULL)
		return (NULL);
	if (fslist[0] == 'n' && fslist[1] == 'o') {
		fslist += 2;
		skipvfs = 1;
	}
	for (i = 0, nextcp = fslist; *nextcp; nextcp++)
		if (*nextcp == ',')
			i++;
	if ((av = (const char**)malloc((size_t)(i + 2) * sizeof(char *))) == NULL) {
		return (NULL);
	}
	nextcp = fslist;
	i = 0;
	av[i++] = nextcp;
	while ((nextcp = strchr(nextcp, ',')) != NULL) {
		*nextcp++ = '\0';
		av[i++] = nextcp;
	}
	av[i++] = NULL;

	return (av);

}

size_t regetmntinfo(struct statfs **mntbufp, long mntsize,
		    const char **vfslist) {
	int i, j;
	struct statfs *mntbuf;

	if (vfslist == NULL)
		return (getmntinfo(mntbufp, MNT_WAIT));

	mntbuf = *mntbufp;
	for (j = 0, i = 0; i < mntsize; i++) {
		if (checkvfsname(mntbuf[i].f_fstypename, vfslist))
			continue;
		(void)statfs(mntbuf[i].f_mntonname,&mntbuf[j]);
		j++;
	}
	return (j);
}

int checkvfsname(const char *vfsname, const char **vfslist) {

	if (vfslist == NULL)
		return (0);
	while (*vfslist != NULL) {
		if (strcmp(vfsname, *vfslist) == 0)
			return (skipvfs);
		++vfslist;
	}
	return (!skipvfs);
}

char *makenetvfslist(void){
	char *str, *strptr, **listptr;
	int mib[4], maxvfsconf, cnt=0, i;
	size_t miblen;
	struct vfsconf vfc;

	mib[0] = CTL_VFS;
	mib[1] = VFS_GENERIC;
	mib[2] = VFS_MAXTYPENUM;
	miblen=sizeof(maxvfsconf);
	if (sysctl(mib, 3, &maxvfsconf, &miblen, NULL, 0)) {
		return (NULL);
	}

	if ((listptr = (char**)malloc(sizeof(char*)*maxvfsconf)) == NULL) {
		return (NULL);
	}

	miblen = sizeof (struct vfsconf);
	mib[2] = VFS_CONF;
	for (i = 0; i < maxvfsconf; i++) {
		mib[3] = i;
		if (sysctl(mib, 4, &vfc, &miblen, NULL, 0) == 0) {
			if (!(vfc.vfc_flags & MNT_LOCAL)) {
				listptr[cnt++] = strdup(vfc.vfc_name);
				if (listptr[cnt-1] == NULL) {
					return (NULL);
				}
			}
		}
	}

	if (cnt == 0 ||
	    (str = (char*)malloc(sizeof(char) * (32 * cnt + cnt + 2))) == NULL) {
		free(listptr);
		return (NULL);
	}

	*str = 'n';
	*(str + 1) = 'o';
	for (i = 0, strptr = str + 2; i < cnt; i++, strptr++) {
		strncpy(strptr, listptr[i], 32);
		strptr += strlen(listptr[i]);
		*strptr = ',';
		free(listptr[i]);
	}
	*(--strptr) = '\0';
	free(listptr);
	return (str);
}



