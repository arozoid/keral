#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>

#include "lkl.h"
#include "lkl_host.h"

static int keral_started = 0;

static int keral_prepare_mountpoints(void) {
    long ret;

    ret = lkl_sys_mkdir("/proc", 0777);
    if (ret < 0 && ret != -LKL_EEXIST) {
        return (int)ret;
    }

    ret = lkl_sys_mkdir("/sys", 0777);
    if (ret < 0 && ret != -LKL_EEXIST) {
        return (int)ret;
    }

    ret = lkl_sys_mkdir("/tmp", 0777);
    if (ret < 0 && ret != -LKL_EEXIST) {
        return (int)ret;
    }

    return 0;
}

static void keral_copy_stat(struct stat *out, const struct lkl_stat *in) {
    memset(out, 0, sizeof(*out));
    out->st_dev = in->st_dev;
    out->st_ino = in->st_ino;
    out->st_mode = in->st_mode;
    out->st_nlink = in->st_nlink;
    out->st_uid = in->st_uid;
    out->st_gid = in->st_gid;
    out->st_rdev = in->st_rdev;
    out->st_size = in->st_size;
    out->st_blksize = in->st_blksize;
    out->st_blocks = in->st_blocks;
    out->st_atim.tv_sec = in->lkl_st_atime;
    out->st_atim.tv_nsec = in->st_atime_nsec;
    out->st_mtim.tv_sec = in->lkl_st_mtime;
    out->st_mtim.tv_nsec = in->st_mtime_nsec;
    out->st_ctim.tv_sec = in->lkl_st_ctime;
    out->st_ctim.tv_nsec = in->st_ctime_nsec;
}

int keral_lkl_boot(const char *cmdline) {
    int ret;

    if (keral_started) {
        return 0;
    }

    ret = lkl_init(&lkl_host_ops);
    if (ret < 0) {
        return ret;
    }

    ret = lkl_start_kernel("%s", cmdline ? cmdline : "mem=128M");
    if (ret < 0) {
        lkl_cleanup();
        return ret;
    }

    ret = keral_prepare_mountpoints();
    if (ret < 0) {
        lkl_sys_halt();
        lkl_cleanup();
        return ret;
    }

    ret = lkl_mount_fs("proc");
    if (ret < 0 && ret != 1) {
        lkl_sys_halt();
        lkl_cleanup();
        return ret;
    }

    ret = lkl_mount_fs("sysfs");
    if (ret < 0 && ret != 1) {
        lkl_sys_halt();
        lkl_cleanup();
        return ret;
    }

    keral_started = 1;
    return 0;
}

void keral_lkl_shutdown(void) {
    if (!keral_started) {
        return;
    }

    lkl_sys_halt();
    lkl_cleanup();
    keral_started = 0;
}

long keral_lkl_open(const char *path, int flags, int mode) {
    return lkl_sys_open(path, flags, mode);
}

long keral_lkl_close(int fd) {
    return lkl_sys_close(fd);
}

long keral_lkl_read(int fd, void *buf, size_t len) {
    return lkl_sys_read(fd, buf, len);
}

long keral_lkl_write(int fd, const void *buf, size_t len) {
    return lkl_sys_write(fd, (void *)buf, len);
}

long long keral_lkl_lseek(int fd, long long offset, int whence) {
    return lkl_sys_lseek(fd, offset, whence);
}

long keral_lkl_getdents64(int fd, void *buf, unsigned int count) {
    return lkl_sys_getdents64(fd, (struct lkl_linux_dirent64 *)buf, count);
}

long keral_lkl_fstat(int fd, struct stat *out) {
    struct lkl_stat st;
    long ret = lkl_sys_fstat(fd, &st);
    if (ret < 0) {
        return ret;
    }

    keral_copy_stat(out, &st);
    return ret;
}

long keral_lkl_fstatat(int dirfd, const char *path, struct stat *out, int flags) {
    struct lkl_stat st;
    long ret = lkl_sys_fstatat(dirfd, path, &st, flags);
    if (ret < 0) {
        return ret;
    }

    keral_copy_stat(out, &st);
    return ret;
}
