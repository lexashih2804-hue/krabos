/* Genuine static Linux x86_64 ELF64 binary (raw Linux syscall ABI, zero OS-specific deps).
 * Runs unchanged on both real Linux x86_64 and KrabOS Linux Compatibility Layer!
 */

struct utsname {
    char sysname[65];
    char nodename[65];
    char release[65];
    char version[65];
    char machine[65];
    char domainname[65];
};

static long sc3(long nr, long a1, long a2, long a3) {
    long ret;
    __asm__ volatile(
        "syscall"
        : "=a"(ret)
        : "a"(nr), "D"(a1), "S"(a2), "d"(a3)
        : "rcx", "r11", "memory"
    );
    return ret;
}

static long sc1(long nr, long a1) {
    return sc3(nr, a1, 0, 0);
}

static long sc0(long nr) {
    return sc3(nr, 0, 0, 0);
}

static long str_len(const char *s) {
    long n = 0;
    while (s[n]) n++;
    return n;
}

static void puts_fd(const char *s) {
    sc3(1 /* SYS_write */, 1, (long)s, str_len(s));
}

static void put_u64(unsigned long v) {
    char buf[24];
    int i = 0;
    if (v == 0) {
        buf[i++] = '0';
    } else {
        while (v > 0) {
            buf[i++] = (char)('0' + (v % 10));
            v /= 10;
        }
    }
    char out[24];
    for (int j = 0; j < i; j++) out[j] = buf[i - 1 - j];
    sc3(1 /* SYS_write */, 1, (long)out, i);
}

void _start(void) {
    struct utsname u;
    puts_fd("Hello from real Linux x86_64 ELF64!\n");
    if (sc1(63 /* SYS_uname */, (long)&u) == 0) {
        puts_fd("Kernel: ");
        puts_fd(u.sysname);
        puts_fd(" ");
        puts_fd(u.nodename);
        puts_fd(" ");
        puts_fd(u.release);
        puts_fd(" ");
        puts_fd(u.machine);
        puts_fd("\n");
    }
    puts_fd("PID: ");
    put_u64((unsigned long)sc0(39 /* SYS_getpid */));
    puts_fd("  UID: ");
    put_u64((unsigned long)sc0(102 /* SYS_getuid */));
    puts_fd("\nSyscall ABI: x86_64 OK\n");
    sc1(231 /* SYS_exit_group */, 0);
    for (;;) {}
}
