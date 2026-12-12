// Linux/glibc accidental-signal guard, not a sandbox. OMP runs kill and pkill
// inside its own process; looking at shell text misses expansions, nested shells,
// eval kernels and scripts. Check the resolved targets instead. This is inherited
// by dynamically linked tools, not by Paseo or the user's terminal. Static tools,
// direct syscalls and processes that discard LD_PRELOAD are outside its scope.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static pid_t root;
static char root_env[64], preload_env[PATH_MAX + 16];
extern long paseo_raw_syscall(long number, ...);

long paseo_syscall_error(long result) {
    errno = -result;
    return -1;
}

__attribute__((constructor)) static void init_guard(void) {
    const char *value = getenv("PASEO_OMP_ROOT_PID");
    if (!value) return;
    root = atoi(value);
    snprintf(root_env, sizeof(root_env), "PASEO_OMP_ROOT_PID=%d", root);
    const char *libs = getenv("LD_PRELOAD");
    if (libs) snprintf(preload_env, sizeof(preload_env), "LD_PRELOAD=%.*s",
                       (int)strcspn(libs, ": "), libs);
}

// OMP starts its retained Python interpreter with a small env allowlist.
// Restore just our two entries at the runner's exec boundary. Leave interpreter
// selection (project venv, managed venv, explicit python) and other execs alone.
// This may run between vfork and exec: no allocation or mutation of environ.
int execve(const char *path, char *const argv[], char *const envp[]) {
    if (root && argv[0] && argv[1] && !strcmp(argv[1], "-u") && argv[2] &&
        strstr(argv[2], "/omp-python-runner-")) {
        char *env[256];
        size_t n = 0;
        for (size_t i = 0; envp[i]; ++i) {
            if (!strncmp(envp[i], "LD_PRELOAD=", 11) || !strncmp(envp[i], "PASEO_OMP_ROOT_PID=", 19)) continue;
            if (n == 253) { errno = E2BIG; return -1; }
            env[n++] = envp[i];
        }
        env[n++] = root_env;
        env[n++] = preload_env;
        env[n] = NULL;
        return syscall(SYS_execve, path, argv, env);
    }
    return syscall(SYS_execve, path, argv, envp);
}

static ssize_t proc_read(pid_t pid, const char *file, char *buf, size_t size) {
    char path[64];
    snprintf(path, sizeof(path), "/proc/%d/%s", pid, file);
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    ssize_t n = read(fd, buf, size - 1);
    close(fd);
    if (n >= 0) buf[n] = '\0';
    return n;
}

// kill(2) also accepts a thread id. Check the owning process, not the
// potentially different name or id of an OMP worker thread.
static pid_t process_info(pid_t pid, pid_t *parent) {
    char status[1024];
    if (proc_read(pid, "status", status, sizeof(status)) <= 0) return -1;
    const char *tgid = strstr(status, "\nTgid:");
    const char *ppid = strstr(status, "\nPPid:");
    if (!tgid || !ppid) return -1;
    *parent = atoi(ppid + 6);
    return atoi(tgid + 6);
}

// Both proc files contain NUL-separated strings. A prompt can be much
// longer than our read buffer; skip long fields, not the rest of argv.
enum field_search { RPC_MODE, OWNER };
static bool has_field(pid_t pid, enum field_search search) {
    char path[64], buf[4096], field[sizeof(root_env)];
    snprintf(path, sizeof(path), "/proc/%d/%s", pid, search == RPC_MODE ? "cmdline" : "environ");
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return search == RPC_MODE;
    bool mode = false, found = false;
    size_t len = 0;
    ssize_t n;
    while ((n = read(fd, buf, sizeof(buf))) > 0) {
        for (ssize_t i = 0; i < n; i++) {
            if (buf[i]) {
                if (len < sizeof(field)) field[len++] = buf[i];
                continue;
            }
            if (len == sizeof(field)) {
                mode = false;
            } else {
                field[len] = '\0';
                if (search == OWNER) {
                    found = !strcmp(field, root_env);
                } else {
                    found = !strcmp(field, "--mode=rpc") || !strcmp(field, "--mode=rpc-ui") ||
                            (mode && (!strcmp(field, "rpc") || !strcmp(field, "rpc-ui")));
                    mode = !strcmp(field, "--mode");
                }
                if (found) goto done;
            }
            len = 0;
        }
    }
    if (n < 0) found = search == RPC_MODE; // never infer ownership on error
done:
    close(fd);
    return found;
}

static bool rpc_host(pid_t pid) {
    char comm[64];
    return proc_read(pid, "comm", comm, sizeof(comm)) > 0 &&
           !strcmp(comm, "omp\n") && has_field(pid, RPC_MODE);
}

// TERM can reap the leader before OMP escalates to KILL. In that case
// ancestry may be gone too. Only on this slow path check each surviving
// member's inherited launch identity; never trust a previously seen pgid.
static bool owned_survivors(pid_t group) {
    DIR *proc = opendir("/proc");
    if (!proc) return false;
    bool owned = false;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(proc);
        if (!entry) {
            if (errno) owned = false;
            break;
        }
        pid_t pid = atoi(entry->d_name);
        if (pid <= 1 || getpgid(pid) != group) continue;
        char status[256];
        if (proc_read(pid, "status", status, sizeof(status)) > 0 &&
            strstr(status, "\nState:\tZ")) continue;
        if (pid == root || rpc_host(pid) || !has_field(pid, OWNER)) {
            if (getpgid(pid) != group) continue; // exited during the scan
            owned = false;
            break;
        }
        owned = true;
    }
    closedir(proc);
    return owned;
}

static bool protected_target(pid_t target) {
    if (target == -1 || target == INT_MIN) return true; // broadcast / invalid group
    if (target <= 0) {
        pid_t leader = target == 0 ? getpgrp() : -target;
        if (leader == root || leader == getpgid(root) || rpc_host(leader)) return true;
        for (pid_t pid = leader; pid > 1;) {
            pid_t parent;
            if (process_info(pid, &parent) < 0) return !owned_survivors(leader);
            if (parent == root) return false;
            pid = parent;
        }
        return true;
    }
    pid_t parent;
    pid_t pid = process_info(target, &parent);
    if (pid < 0) return errno != ENOENT && errno != ESRCH;
    if (pid == root || pid == 1 || rpc_host(pid)) return true;
    // Look up ancestry at delivery, not at agent launch: a daemon can go away
    // and a surviving service must not permanently blacklist a recycled pid.
    for (pid_t ancestor = root; ancestor > 1; ancestor = parent) {
        if (process_info(ancestor, &parent) < 0) break;
        if (pid == parent) return true;
    }
    return false;
}

static bool denied(pid_t pid, int sig) {
    if (!root || !sig) return false; // liveness probes are safe
    int saved = errno;
    if (!protected_target(pid)) {
        errno = saved;
        return false;
    }
    static const char message[] = "Paseo: protected agent, ancestor or unsafe signal group. "
        "Stop owned jobs via proc://<id>/kill.\n";
    if (getpid() != root) {
        ssize_t written = write(STDERR_FILENO, message, sizeof(message) - 1);
        (void)written;
    }
    errno = EPERM;
    return true;
}

long paseo_kill(pid_t pid, int sig) {
    if (denied(pid, sig)) return -1;
    return paseo_raw_syscall(SYS_kill, pid, sig);
}

int kill(pid_t pid, int sig) {
    return paseo_kill(pid, sig);
}

int killpg(pid_t group, int sig) {
    if (group < 0) { errno = EINVAL; return -1; }
    return kill(-group, sig);
}

int sigqueue(pid_t pid, int sig, const union sigval value) {
    if (denied(pid, sig)) return -1;
    siginfo_t info = {.si_signo = sig, .si_code = SI_QUEUE, .si_pid = getpid(),
                      .si_uid = getuid(), .si_value = value};
    return syscall(SYS_rt_sigqueueinfo, pid, sig, &info);
}

// OMP's bundled pkill and Python's signal.pidfd_send_signal use libc's
// syscall() rather than kill(). Resolve the *already open* handle, not a
// process name or the pid that was originally passed to pidfd_open().
static bool denied_fd(int fd, int sig, unsigned flags) {
    if (!root || !sig) return false;
    char file[32], info[512];
    snprintf(file, sizeof(file), "fdinfo/%d", fd);
    if (proc_read(getpid(), file, info, sizeof(info)) > 0) {
        const char *field = strstr(info, "\nPid:");
        if (field) {
            pid_t pid = atoi(field + 5);
            if (pid == -1) return false; // dead pidfd: let the kernel return ESRCH
            if (flags & (1U << 2)) pid = -getpgid(pid); // PIDFD_SIGNAL_PROCESS_GROUP
            if (pid != 0) return denied(pid, sig);
        }
    }
    errno = EPERM;
    return true;
}

long paseo_pidfd_signal(int fd, int sig, siginfo_t *info, unsigned flags) {
    if (denied_fd(fd, sig, flags)) return -1;
    return paseo_raw_syscall(SYS_pidfd_send_signal, fd, sig, info, flags);
}

int pidfd_send_signal(int fd, int sig, siginfo_t *info, unsigned flags) {
    return paseo_pidfd_signal(fd, sig, info, flags);
}
