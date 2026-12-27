/* 只给「在没有 root、并且沙箱禁 utime 的机器上真跑 dpkg -i」用（见 packaging/test-install.sh）。
 *
 * 背景：dpkg 解 control.tar 时由 `tar` 恢复 mtime；某些加固环境（本项目的开发沙箱就是）
 * 用 seccomp 把 utimensat/futimens 一律拒掉 → tar 报 EPERM、退出 2 → dpkg 判定包坏了。
 * 这个库只把「设置时间」变成空操作，**不吞** chown/chmod/open 的错误，
 * 所以装出来的属主与权限位仍然是真实的。
 *
 * 用法：
 *   gcc -shared -fPIC -O2 -o /tmp/noutime.so packaging/tools/noutime.c
 *   FLUXHUB_UTIME_SHIM=/tmp/noutime.so bash < packaging/test-install.sh
 *
 * 真实系统上 tar 能正常恢复 mtime，脚本会自己检测到「utime 可用」，根本不会用到它。
 */
#define _GNU_SOURCE
#include <sys/time.h>
#include <time.h>

int utimensat(int dirfd, const char *path, const struct timespec times[2], int flags) {
    (void)dirfd; (void)path; (void)times; (void)flags;
    return 0;
}

int futimens(int fd, const struct timespec times[2]) {
    (void)fd; (void)times;
    return 0;
}

int utimes(const char *path, const struct timeval times[2]) {
    (void)path; (void)times;
    return 0;
}

int utime(const char *path, const void *times) {
    (void)path; (void)times;
    return 0;
}
