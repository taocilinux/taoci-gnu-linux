// unit-exec: runs one unit for dinit, with the semantics systemd gives it.
//
//   unit-exec run UNIT          stay in the foreground and supervise the unit (dinit 'process' services)
//   unit-exec start|stop UNIT   run the start or stop half and return (dinit 'scripted' services)
//   unit-exec once UNIT INST    one connection of an Accept=yes socket, connection on fd 3
//   unit-exec booted            mark the end of the boot
//   unit-exec notify            receive sd_notify() messages and pass them on to the unit they come from
//
// The plan (/run/taoci-dinit/plans/UNIT, written by unit2dinit) has one 'key value ...' per line; the last value of
// a line may contain spaces, newlines are written \n and backslashes \\. State for systemctl and taoci-managerd goes
// to /run/taoci-dinit/state/UNIT.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <ctype.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <glob.h>
#include <grp.h>
#include <linux/kcmp.h>
#include <linux/capability.h>
#include <linux/netlink.h>
#include <limits.h>
#include <net/if.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pwd.h>
#include <sched.h>
#include <security/pam_appl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/swap.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#define RUN "/run/taoci-dinit"
#define CG "/sys/fs/cgroup"
#define DINITCTL "/usr/bin/dinitctl"
#define INF UINT64_MAX
#define MAXFD 64           // sockets of one unit
#define MAXSTORE 4352      // those and its fd store, journald keeps one for each service that logs
typedef uint64_t usec;

// ---------------------------------------------------------------- small helpers

static char unit[300];      // full name, instance filled in
static int kmsg_fd = -1;

static void say(int prio, const char *fmt, ...) {
    char b[1024], line[1400];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(b, sizeof b, fmt, ap);
    va_end(ap);
    int n = snprintf(line, sizeof line, "<%d>%s: %s\n", prio, unit[0] ? unit : "unit-exec", b);
    if (n >= (int)sizeof line) n = sizeof line - 1;
    // the journal once it runs, the kernel log before that
    int fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un a = {.sun_family = AF_UNIX, .sun_path = "/run/systemd/journal/socket"};
    char j[2600];
    int m = snprintf(j, sizeof j, "PRIORITY=%d\nSYSLOG_IDENTIFIER=dinit\nUNIT=%s\nMESSAGE=%s: %s\n", prio, unit, unit, b);
    if (m >= (int)sizeof j) m = sizeof j - 1;
    if (fd < 0 || sendto(fd, j, m, MSG_DONTWAIT | MSG_NOSIGNAL, (void *)&a, sizeof a) < 0) {
        if (kmsg_fd < 0) kmsg_fd = open("/dev/kmsg", O_WRONLY | O_CLOEXEC);
        if (kmsg_fd < 0 || write(kmsg_fd, line, n) < 0) fputs(line + 3, stderr);
    }
    if (fd >= 0) close(fd);
}

static void *must(void *p) {
    if (!p) { say(3, "out of memory"); _exit(1); }
    return p;
}

static usec now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (usec)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

static usec wall(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (usec)t.tv_sec * 1000000 + t.tv_nsec / 1000;
}

static char *fmtstr(const char *fmt, ...) {
    char *s;
    va_list ap;
    va_start(ap, fmt);
    if (vasprintf(&s, fmt, ap) < 0) s = NULL;
    va_end(ap);
    return must(s);
}

static int write_file(const char *path, const char *text) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) return -errno;
    ssize_t r = write(fd, text, strlen(text));
    int e = r < 0 ? -errno : 0;
    close(fd);
    return e;
}

static char *read_file(const char *path) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return NULL;
    size_t cap = 4096, n = 0;
    char *b = must(malloc(cap + 1));
    ssize_t r;
    while ((r = read(fd, b + n, cap - n)) > 0)
        if ((n += r) == cap) b = must(realloc(b, (cap *= 2) + 1));
    close(fd);
    b[n] = 0;
    return b;
}

static int mkdirs(const char *path, mode_t mode) {
    char p[PATH_MAX];
    snprintf(p, sizeof p, "%s", path);
    for (char *s = p + 1; *s; s++)
        if (*s == '/') {
            *s = 0;
            if (mkdir(p, 0755) < 0 && errno != EEXIST && errno != EROFS) return -errno;
            *s = '/';
        }
    return mkdir(p, mode) < 0 && errno != EEXIST ? -errno : 0;
}

typedef struct { char **v; int n; } list;

static void push(list *l, char *s) {
    l->v = must(realloc(l->v, (l->n + 2) * sizeof *l->v));
    l->v[l->n++] = s;
    l->v[l->n] = NULL;
}

// ---------------------------------------------------------------- the plan

typedef struct { char phase; char flags[8]; list argv; } command;   // phase: c p s P r x X

static struct {
    char *desc, *kind, *type, *restart, *notify, *killmode, *pidfile, *busname, *refuse, *user, *group, *workdir, *rootdir;
    char *in, *out, *err, *ttypath, *syslogid, *pam, *apparmor, *cgroup, *subgroup, *delegate, *dynamicuser, *psystem, *phome;
    char *what, *where, *fstype, *options, *service, *dservice, *fdname, *v6only, *startfailure, *stopfailure;
    command *cmd;
    int ncmd;
    list cond, env, envfile, passenv, unsetenv, supgroup, limit, dir, cred, setcred, rw, ro, hide, bind, bindro, tmpfs, cgset, sliceset;
    list pull, conflict, requisite, onfailure, onsuccess, stopafter, hold, ok, norestart, forcerestart, sockets, listen, sockopt, sockbuf, symlink;
    usec tstart, tstop, tabort, runtimemax, restartsec, watchdog, burst_interval;
    int remain, burst, reloadsig, killsig, finalsig, watchdogsig, restartsig, sendhup, sendkill, umask, nice, oom, ioclass, ioprio;
    int fdstore, fdkeep, sched, schedprio, schedreset, ttyreset, ttyvhangup, ttyvtdis, sigpipe, preserve, nnp, ptmp, pdev, pnet, pmnt, ptun, mdwe, pcg, nonblock;
    int accept, mode, dirmode, backlog, secbits;
    bool has_nice, has_oom, has_io, has_sched, has_bound, has_umask;
    uint64_t capbound, capambient;
} P;

static usec span(const char *s) { return !strcmp(s, "infinity") ? INF : strtoull(s, NULL, 10); }

static char *unquote(char *s) {
    char *w = s;
    for (char *r = s; *r; r++) {
        if (*r == '\\' && r[1]) *w++ = *++r == 'n' ? '\n' : *r;
        else *w++ = *r;
    }
    *w = 0;
    return s;
}

static char *fill_instance(const char *s, const char *inst) {
    if (!inst || !strchr(s, 1)) return must(strdup(s));
    size_t n = 1;
    for (const char *c = s; *c; c++) n += *c == 1 ? strlen(inst) : 1;
    char *o = must(malloc(n)), *w = o;
    for (const char *c = s; *c; c++) {
        if (*c == 1) w = stpcpy(w, inst);
        else *w++ = *c;
    }
    *w = 0;
    return o;
}

static bool load_plan(const char *name, const char *inst) {
    char path[PATH_MAX];
    snprintf(path, sizeof path, RUN "/plans/%s", name);
    char *text = read_file(path);
    if (!text) { say(3, "no plan for this unit: %m"); return false; }
    P.umask = 0022; P.burst = 5; P.burst_interval = 10000000; P.tstart = P.tstop = P.tabort = P.runtimemax = INF;
    P.killsig = SIGTERM; P.finalsig = SIGKILL; P.watchdogsig = SIGABRT; P.reloadsig = SIGHUP; P.sendkill = 1; P.mode = 0666; P.dirmode = 0755;
    P.backlog = 4096;
    P.kind = "service"; P.type = "simple"; P.restart = P.notify = "no"; P.killmode = "control-group"; P.in = "null"; P.out = "journal"; P.err = "inherit";
    P.options = P.fstype = "";
    char *save;
    for (char *line = strtok_r(text, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
        line = fill_instance(line, inst);
        char *v = strchr(line, ' ');
        if (v) *v++ = 0; else v = line + strlen(line);
        #define IS(k) (!strcmp(line, k))
        #define STR(k, f) if (IS(k)) P.f = unquote(v); else
        #define INT(k, f) if (IS(k)) P.f = strtol(v, NULL, 0); else
        #define OCT(k, f) if (IS(k)) P.f = strtol(v, NULL, 8); else
        #define SPAN(k, f) if (IS(k)) P.f = span(v); else
        #define LIST(k, f) if (IS(k)) push(&P.f, unquote(v)); else
        if (IS("unit")) snprintf(unit, sizeof unit, "%s", unquote(v));
        else if (IS("exec")) {
            char phase[16], flags[8]; int n;
            if (sscanf(v, "%15s %7s %d", phase, flags, &n) != 3) continue;
            P.cmd = must(realloc(P.cmd, (P.ncmd + 1) * sizeof *P.cmd));
            command *c = &P.cmd[P.ncmd++];
            memset(c, 0, sizeof *c);
            c->phase = !strcmp(phase, "condition") ? 'c' : !strcmp(phase, "pre") ? 'p' : !strcmp(phase, "start") ? 's' : !strcmp(phase, "post") ? 'P'
                : !strcmp(phase, "reload") ? 'r' : !strcmp(phase, "stop") ? 'x' : 'X';
            snprintf(c->flags, sizeof c->flags, "%s", flags);
        }
        else if (IS("arg")) push(&P.cmd[P.ncmd - 1].argv, unquote(v));
        else if (IS("cond") || IS("assert")) push(&P.cond, unquote(fmtstr("%c %s", *line, v)));
        else if (IS("umask")) { P.umask = strtol(v, NULL, 8); P.has_umask = true; }
        else if (IS("nice")) { P.nice = atoi(v); P.has_nice = true; }
        else if (IS("oom")) { P.oom = atoi(v); P.has_oom = true; }
        else if (IS("ioprio")) { sscanf(v, "%d %d", &P.ioclass, &P.ioprio); P.has_io = true; }
        else if (IS("sched")) { sscanf(v, "%d %d %d", &P.sched, &P.schedprio, &P.schedreset); P.has_sched = true; }
        else if (IS("capbound")) { P.capbound = strtoull(v, NULL, 16); P.has_bound = true; }
        else if (IS("capambient")) P.capambient = strtoull(v, NULL, 16);
        else if (IS("startlimit")) { char iv[32] = ""; sscanf(v, "%d %31s", &P.burst, iv); P.burst_interval = span(iv); }
        else if (IS("preserve")) P.preserve = !strcmp(v, "restart") ? 2 : atoi(v);
        else
        STR("desc", desc) STR("kind", kind) STR("type", type) STR("restart", restart) STR("notify", notify) STR("killmode", killmode)
        STR("pidfile", pidfile) STR("busname", busname) STR("refuse", refuse) STR("user", user) STR("group", group) STR("workdir", workdir)
        STR("rootdir", rootdir) STR("stdin", in) STR("stdout", out) STR("stderr", err) STR("ttypath", ttypath) STR("syslogid", syslogid)
        STR("pam", pam) STR("apparmor", apparmor) STR("cgroup", cgroup) STR("subgroup", subgroup) STR("delegate", delegate)
        STR("dynamicuser", dynamicuser) STR("protectsystem", psystem) STR("protecthome", phome) STR("what", what) STR("where", where)
        STR("fstype", fstype) STR("options", options) STR("service", service) STR("dservice", dservice) STR("fdname", fdname)
        STR("v6only", v6only) STR("startfailure", startfailure) STR("stopfailure", stopfailure)
        INT("remain", remain) INT("reloadsig", reloadsig) INT("killsig", killsig) INT("finalsig", finalsig) INT("watchdogsig", watchdogsig)
        INT("restartsig", restartsig) INT("sendhup", sendhup) INT("sendkill", sendkill) INT("ttyreset", ttyreset) INT("ttyvhangup", ttyvhangup)
        INT("ttyvtdisallocate", ttyvtdis) INT("sigpipe", sigpipe) INT("nnp", nnp) INT("privatetmp", ptmp) INT("privatedevices", pdev)
        INT("privatenetwork", pnet) INT("privatemounts", pmnt) INT("protecttunables", ptun) INT("mdwe", mdwe) INT("protectcgroups", pcg)
        INT("fdstore", fdstore) INT("fdkeep", fdkeep) INT("nonblock", nonblock) INT("accept", accept) INT("backlog", backlog) INT("securebits", secbits)
        OCT("mode", mode) OCT("dirmode", dirmode)
        SPAN("tstart", tstart) SPAN("tstop", tstop) SPAN("tabort", tabort) SPAN("runtimemax", runtimemax) SPAN("restartsec", restartsec)
        SPAN("watchdog", watchdog)
        LIST("env", env) LIST("envfile", envfile) LIST("passenv", passenv) LIST("unsetenv", unsetenv) LIST("supgroup", supgroup)
        LIST("limit", limit) LIST("dir", dir) LIST("cred", cred) LIST("setcred", setcred) LIST("rw", rw) LIST("ro", ro) LIST("hide", hide)
        LIST("bind", bind) LIST("bindro", bindro) LIST("tmpfs", tmpfs) LIST("cgset", cgset) LIST("sliceset", sliceset) LIST("pull", pull)
        LIST("conflict", conflict) LIST("requisite", requisite) LIST("onfailure", onfailure) LIST("onsuccess", onsuccess)
        LIST("stopafter", stopafter) LIST("hold", hold) LIST("okstatus", ok) LIST("norestart", norestart) LIST("forcerestart", forcerestart)
        LIST("socket", sockets) LIST("listen", listen) LIST("sockopt", sockopt) LIST("sockbuf", sockbuf) LIST("symlink", symlink)
        if (IS("fdname_") || IS("user_")) {}
        else { say(3, "plan has the unknown key '%s', refusing to run", line); return false; }
    }
    free(text);
    return true;
}

// ---------------------------------------------------------------- state for systemctl

static bool scripted;     // a dinit 'scripted' service: nobody stays behind to watch it

static struct {
    const char *active, *sub, *result;
    pid_t main;
    int code, status, restarts;     // CLD_* and value of the last main process
    bool condition;
    char id[33], text[256];
    usec changed, since, main_start, main_exit;
} S = {.active = "inactive", .sub = "dead", .result = "success", .condition = true};

static void save_state(const char *active, const char *sub) {
    if (strcmp(active, S.active)) S.changed = wall();
    if (!strcmp(active, "active") && strcmp(S.active, "active")) S.since = wall();
    S.active = active; S.sub = sub;
    char tmp[PATH_MAX], path[PATH_MAX];
    snprintf(path, sizeof path, RUN "/state/%s", unit);
    snprintf(tmp, sizeof tmp, RUN "/state/.%s", unit);
    FILE *f = fopen(tmp, "we");
    if (!f) return;
    fprintf(f, "ActiveState=%s\nSubState=%s\nResult=%s\nMainPID=%d\nExecMainCode=%d\nExecMainStatus=%d\nNRestarts=%d\nConditionResult=%s\n"
        "InvocationID=%s\nStatusText=%s\nStateChangeTimestamp=%llu\nActiveEnterTimestamp=%llu\nExecMainStartTimestamp=%llu\nExecMainExitTimestamp=%llu\n"
        "ControlGroup=%s%s\nSupervisorPID=%d\n",
        active, sub, S.result, S.main, S.code, S.status, S.restarts, S.condition ? "yes" : "no", S.id, S.text, (unsigned long long)S.changed,
        (unsigned long long)S.since, (unsigned long long)S.main_start, (unsigned long long)S.main_exit, P.cgroup ? "/" : "", P.cgroup ? P.cgroup : "",
        scripted && !strcmp(active, "active") ? 0 : getpid());
    if (fclose(f) == 0) rename(tmp, path);
}

static bool unit_state(const char *name, const char *want) {
    char path[PATH_MAX], key[64];
    snprintf(path, sizeof path, RUN "/state/%s", name);
    char *t = read_file(path);
    snprintf(key, sizeof key, "ActiveState=%s\n", want);
    bool r = t && !strncmp(t, key, strlen(key));
    free(t);
    return r;
}

// Runs dinitctl. wait: collect the result, else let init reap it.
static int dinitctl(bool wait, const char *a, const char *b, const char *c) {
    pid_t pid = fork();
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        if (!wait && fork() > 0) _exit(0);
        if (!wait) setsid();        // dinit kills the process group of a service whose start failed, this has to outlive it
        int n = open("/dev/null", O_RDWR);
        dup2(n, 0); dup2(n, 1); dup2(n, 2);
        execl(DINITCTL, "dinitctl", "--socket-path", "/run/dinitctl", a, b, c, NULL);
        _exit(127);
    }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 1;
}

static void start_units(list *l) {
    for (int i = 0; i < l->n; i++) dinitctl(false, "--no-wait", "start", l->v[i]);
}

// ---------------------------------------------------------------- control groups

static char cgdir[PATH_MAX];     // the unit's own group

static int each_pid(const char *dir, int (*f)(pid_t, void *), void *arg, bool deep) {
    char p[PATH_MAX];
    int n = 0;
    snprintf(p, sizeof p, "%s/cgroup.procs", dir);
    FILE *fp = fopen(p, "re");
    if (fp) {
        int pid;
        while (fscanf(fp, "%d", &pid) == 1) { n++; if (f) f(pid, arg); }
        fclose(fp);
    }
    DIR *d = deep ? opendir(dir) : NULL;
    struct dirent *e;
    while (d && (e = readdir(d)))
        if (e->d_type == DT_DIR && e->d_name[0] != '.') {
            snprintf(p, sizeof p, "%s/%s", dir, e->d_name);
            n += each_pid(p, f, arg, true);
        }
    if (d) closedir(d);
    return n;
}

static int cg_count(void) { return cgdir[0] ? each_pid(cgdir, NULL, NULL, true) : 0; }

struct killarg { int sig; pid_t skip; };

static int kill_one(pid_t pid, void *a) {
    struct killarg *k = a;
    if (pid != k->skip && pid != getpid()) {
        kill(pid, k->sig);
        if (k->sig != SIGKILL && k->sig != SIGCONT) kill(pid, SIGCONT);
    }
    return 0;
}

static void cg_kill(int sig, pid_t skip) {
    if (!cgdir[0]) return;
    if (sig == SIGKILL && !skip) {
        char p[PATH_MAX];
        snprintf(p, sizeof p, "%s/cgroup.kill", cgdir);
        if (write_file(p, "1") == 0) return;
    }
    struct killarg k = {sig, skip};
    each_pid(cgdir, kill_one, &k, true);
}

static void rm_tree(const char *dir) {     // empty groups below, then the group
    char p[PATH_MAX];
    DIR *d = opendir(dir);
    struct dirent *e;
    while (d && (e = readdir(d)))
        if (e->d_type == DT_DIR && e->d_name[0] != '.') { snprintf(p, sizeof p, "%s/%s", dir, e->d_name); rm_tree(p); }
    if (d) closedir(d);
    rmdir(dir);
}

static void cg_set(const char *dir, const char *key, const char *value) {
    char p[PATH_MAX], v[128];
    snprintf(v, sizeof v, "%s", value);
    size_t n = strlen(value);
    if (n && value[n - 1] == '%') {
        double part = atof(value) / 100;
        unsigned long long total;
        if (!strncmp(key, "pids", 4)) {
            char *a = read_file("/proc/sys/kernel/threads-max"), *b = read_file("/proc/sys/kernel/pid_max");
            unsigned long long x = a ? strtoull(a, NULL, 10) : 32768, y = b ? strtoull(b, NULL, 10) : 32768;
            total = x < y ? x : y;
            free(a); free(b);
        } else total = (unsigned long long)sysconf(_SC_PHYS_PAGES) * sysconf(_SC_PAGESIZE);
        snprintf(v, sizeof v, "%llu", (unsigned long long)(total * part));
    }
    snprintf(p, sizeof p, "%s/%s", dir, key);
    int r = write_file(p, v);
    if (r < 0 && r != -ENOENT) say(4, "could not set %s to %s: %s", key, v, strerror(-r));
}

static bool cg_make(uid_t uid, gid_t gid) {
    if (!P.cgroup || access(CG "/cgroup.controllers", F_OK)) return false;
    char p[PATH_MAX], c[PATH_MAX + 32];
    snprintf(p, sizeof p, CG "/%s", P.cgroup);
    for (char *s = p + strlen(CG) + 1;; s++) {
        if (*s && *s != '/') continue;
        char was = *s;
        *s = 0;
        // parents hand their controllers down, one at a time so that a missing one does not block the others
        char *up = strrchr(p, '/');
        *up = 0;
        snprintf(c, sizeof c, "%s/cgroup.subtree_control", p);
        write_file(c, "+cpu"); write_file(c, "+memory"); write_file(c, "+pids"); write_file(c, "+io");
        *up = '/';
        if (mkdir(p, 0755) < 0 && errno != EEXIST) { say(4, "could not create control group %s: %m", p); return false; }
        *s = was;
        if (!was) break;
    }
    snprintf(cgdir, sizeof cgdir, "%s", p);
    for (int i = 0; i < P.sliceset.n; i++) {
        char s[512], k[64], v[128];
        if (sscanf(P.sliceset.v[i], "%511s %63s %127[^\n]", s, k, v) == 3) { snprintf(c, sizeof c, CG "/%s", s); cg_set(c, k, v); }
    }
    for (int i = 0; i < P.cgset.n; i++) {
        char k[64], v[128];
        if (sscanf(P.cgset.v[i], "%63s %127[^\n]", k, v) == 2) cg_set(cgdir, k, v);
    }
    if (P.delegate) {
        const char *f[] = {"", "/cgroup.procs", "/cgroup.subtree_control", "/cgroup.threads"};
        for (int i = 0; i < 4; i++) { snprintf(c, sizeof c, "%s%s", cgdir, f[i]); if (chown(c, uid, gid) < 0) say(4, "chown %s: %m", c); }
        write_file(strcat(strcpy(c, cgdir), "/cgroup.subtree_control"), "");
    }
    if (P.subgroup) {
        snprintf(c, sizeof c, "%s/%s", cgdir, P.subgroup);
        mkdir(c, 0755);
        if (P.delegate) {
            char q[PATH_MAX + 64];
            if (chown(c, uid, gid) < 0) say(4, "chown %s: %m", c);
            snprintf(q, sizeof q, "%s/cgroup.procs", c);
            if (chown(q, uid, gid) < 0) say(4, "chown %s: %m", q);
        }
    }
    return true;
}

// ---------------------------------------------------------------- conditions

static int run_quiet(char *const argv[]) {
    pid_t pid = fork();
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        int n = open("/dev/null", O_RDWR);
        dup2(n, 0); dup2(n, 1); dup2(n, 2);
        execv(argv[0], argv);
        _exit(127);
    }
    int st = 0;
    while (waitpid(pid, &st, 0) < 0 && errno == EINTR);
    return WIFEXITED(st) ? WEXITSTATUS(st) : 128;
}

static bool is_mount(const char *p) {
    struct statx a;
    return statx(AT_FDCWD, p, 0, STATX_BASIC_STATS, &a) == 0 && (a.stx_attributes_mask & STATX_ATTR_MOUNT_ROOT) && (a.stx_attributes & STATX_ATTR_MOUNT_ROOT);
}

static bool on_cmdline(const char *want) {
    char *t = read_file("/proc/cmdline"), *save;
    bool key = !strchr(want, '='), hit = false;
    for (char *w = t ? strtok_r(t, " \n", &save) : NULL; w && !hit; w = strtok_r(NULL, " \n", &save))
        hit = !strcmp(w, want) || (key && !strncmp(w, want, strlen(want)) && w[strlen(want)] == '=');
    free(t);
    return hit;
}

// 1 yes, 0 no, -1 the condition is not known here
static int check(const char *type, const char *arg) {
    struct stat st;
    #define T(x) (!strcmp(type, x))
    if (T("PathExists")) return access(arg, F_OK) == 0;
    if (T("PathExistsGlob")) { glob_t g; int r = glob(arg, GLOB_NOSORT, NULL, &g); if (!r) globfree(&g); return r == 0; }
    if (T("PathIsDirectory")) return stat(arg, &st) == 0 && S_ISDIR(st.st_mode);
    if (T("PathIsSymbolicLink")) return lstat(arg, &st) == 0 && S_ISLNK(st.st_mode);
    if (T("PathIsSocket")) return stat(arg, &st) == 0 && S_ISSOCK(st.st_mode);
    if (T("PathIsMountPoint")) return is_mount(arg);
    if (T("PathIsReadWrite")) { struct statvfs v; return statvfs(arg, &v) == 0 && !(v.f_flag & ST_RDONLY); }
    if (T("FileNotEmpty")) return stat(arg, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0;
    if (T("FileIsExecutable")) return stat(arg, &st) == 0 && S_ISREG(st.st_mode) && (st.st_mode & 0111);
    if (T("DirectoryNotEmpty")) {
        DIR *d = opendir(arg);
        struct dirent *e;
        bool found = false;
        while (d && !found && (e = readdir(d))) found = strcmp(e->d_name, ".") && strcmp(e->d_name, "..");
        if (d) closedir(d);
        return found;
    }
    if (T("KernelCommandLine")) return on_cmdline(arg);
    if (T("Virtualization")) {     // asked by many units, so the answer is kept
        char *v = read_file(RUN "/virt");
        if (!v) return -1;
        v[strcspn(v, "\n")] = 0;
        char *kind = strchr(v, ' ');
        if (kind) *kind++ = 0; else kind = "";
        bool virt = strcmp(v, "none");
        int r = !strcasecmp(arg, "yes") || !strcasecmp(arg, "true") || !strcmp(arg, "1") ? virt : !strcasecmp(arg, "no") || !strcasecmp(arg, "false") || !strcmp(arg, "0") ? !virt
            : !strcmp(arg, "vm") || !strcmp(arg, "container") ? !strcmp(kind, arg) : !strcmp(arg, "private-users") ? -1 : !strcmp(v, arg);
        free(v);
        return r;
    }
    if (T("NeedsUpdate") && access("/usr", F_OK) == 0) {
        struct stat a, b;
        char p[PATH_MAX];
        snprintf(p, sizeof p, "%s/.updated", arg);
        if (stat("/usr", &a) < 0) return 0;
        if (stat(p, &b) < 0) return 1;
        return a.st_mtime > b.st_mtime;
    }
    return -1;
}

// systemd's rule: every plain condition, and at least one of those marked '|'. what is set to the one that failed.
static bool conditions(char kind, char *what, size_t len) {
    bool any = false, triggered = false;
    for (int i = 0; i < P.cond.n; i++) {
        char k, type[64];
        int trig, neg, off = 0;
        if (sscanf(P.cond.v[i], "%c %d %d %63s %n", &k, &trig, &neg, type, &off) < 4 || k != kind) continue;
        const char *arg = off ? P.cond.v[i] + off : "";
        int r = check(type, arg);
        if (r < 0) {
            char *c = fmtstr("Condition%s=%s", type, arg);
            r = run_quiet((char *[]){"/usr/bin/systemd-analyze", "condition", c, NULL}) == 0;
            free(c);
        }
        bool good = neg ? !r : r;
        if (trig) { any = true; triggered |= good; }
        else if (!good) { snprintf(what, len, "%s=%s%s", type, neg ? "!" : "", arg); return false; }
    }
    if (any && !triggered) snprintf(what, len, "none of the alternatives");
    return !any || triggered;
}

// ---------------------------------------------------------------- environment

static list env;

static void set_env(const char *kv) {
    size_t n = strchrnul(kv, '=') - kv;
    for (int i = 0; i < env.n; i++)
        if (!strncmp(env.v[i], kv, n) && env.v[i][n] == '=') { env.v[i] = must(strdup(kv)); return; }
    push(&env, must(strdup(kv)));
}

static void set_env2(const char *k, const char *v) { char *s = fmtstr("%s=%s", k, v); set_env(s); free(s); }

static const char *get_env(const char *k, size_t n) {
    for (int i = 0; i < env.n; i++)
        if (!strncmp(env.v[i], k, n) && env.v[i][n] == '=') return env.v[i] + n + 1;
    return NULL;
}

// EnvironmentFile: shell-like assignments, quotes, line continuation, no expansion.
static bool env_file(const char *path) {
    bool optional = *path == '-';
    glob_t g;
    if (glob(path + optional, 0, NULL, &g)) return optional;
    bool ok = true;
    for (size_t i = 0; i < g.gl_pathc; i++) {
        char *t = read_file(g.gl_pathv[i]);
        if (!t) { ok = optional; continue; }
        char *c = t;
        while (*c) {
            while (*c && isspace((unsigned char)*c)) c++;
            if (*c == '#' || *c == ';') { while (*c && *c != '\n') c++; continue; }
            char *k = c;
            while (*c && *c != '=' && *c != '\n') c++;
            if (*c != '=') continue;
            char *ke = c++;
            while (ke > k && isspace((unsigned char)ke[-1])) ke--;
            while (*c == ' ' || *c == '\t') c++;
            char *val = must(malloc(strlen(c) + 1)), *w = val, *keep = val, q = 0;
            for (; *c && (q || *c != '\n'); c++) {
                if (*c == '\\' && q != '\'' && c[1]) {
                    c++;
                    if (*c == '\n') continue;
                    if (q == '"' && !strchr("\"\\`$", *c)) *w++ = '\\';
                    *w++ = *c;
                    keep = w;
                } else if (!q && (*c == '"' || *c == '\'') ) { q = *c; keep = w; }
                else if (q && *c == q) { q = 0; keep = w; }
                else { *w++ = *c; if (q || !isspace((unsigned char)*c)) keep = w; }
            }
            *keep = 0;
            char *kv = fmtstr("%.*s=%s", (int)(ke - k), k, val);
            if (isalpha((unsigned char)*k) || *k == '_') set_env(kv);
            free(kv); free(val);
        }
        free(t);
    }
    globfree(&g);
    return ok;
}

// ${VAR} anywhere in a word, $VAR as a whole word is split at white space, $$ is a dollar sign.
static void expand(list *out, const char *word) {
    if (word[0] == '$' && (isalpha((unsigned char)word[1]) || word[1] == '_') && word[1 + strspn(word + 1, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_")] == 0) {
        const char *v = get_env(word + 1, strlen(word + 1));
        if (!v) return;
        char *copy = must(strdup(v)), *w = copy, *o = must(malloc(strlen(v) + 1)), *r = copy;
        while (*r) {
            while (isspace((unsigned char)*r)) r++;
            if (!*r) break;
            char q = 0;
            w = o;
            for (; *r && (q || !isspace((unsigned char)*r)); r++) {
                if (!q && (*r == '"' || *r == '\'')) q = *r;
                else if (q && *r == q) q = 0;
                else if (*r == '\\' && r[1]) *w++ = *++r;
                else *w++ = *r;
            }
            *w = 0;
            push(out, must(strdup(o)));
        }
        free(copy); free(o);
        return;
    }
    size_t cap = strlen(word) + 1, n = 0;
    char *o = must(malloc(cap));
    for (const char *c = word; *c; c++) {
        const char *add = NULL, *end;
        size_t len = 1;
        if (c[0] == '$' && c[1] == '$') { add = c++; }
        else if (c[0] == '$' && c[1] == '{' && (end = strchr(c, '}'))) { add = get_env(c + 2, end - c - 2); len = add ? strlen(add) : 0; c = end; }
        else add = c;
        if (n + len + 1 > cap) o = must(realloc(o, cap = (n + len + 1) * 2));
        if (len) memcpy(o + n, add, len);
        n += len;
        if (n + strlen(c) + 1 > cap) o = must(realloc(o, cap = n + strlen(c) + 1));
    }
    o[n] = 0;
    push(out, o);
}

// ---------------------------------------------------------------- user, directories, credentials

static uid_t uid; static gid_t gid; static bool switch_user; static char *uname_, *uhome = "/root", *ushell = "/bin/sh";

static bool find_user(void) {
    if (P.dynamicuser) {
        unsigned h = 5381;
        for (char *c = P.dynamicuser; *c; c++) h = h * 33 + *c;
        for (int i = 0; i < 4000; i++) {     // systemd's dynamic range, 61184 to 65519
            uid = gid = 61184 + (h + i) % 4336;
            char p[64];
            snprintf(p, sizeof p, RUN "/dynamic/%u", uid);
            mkdirs(RUN "/dynamic", 0755);
            char *t = read_file(p);
            bool mine = !t || !strcmp(t, unit);
            free(t);
            if (getpwuid(uid) || !mine) continue;
            FILE *f = fopen(p, "we");
            if (f) { fputs(unit, f); fclose(f); }
            break;
        }
        uname_ = P.dynamicuser; uhome = "/"; switch_user = true;
        struct passwd *pw = getpwnam(P.dynamicuser);
        if (pw) { uid = pw->pw_uid; gid = pw->pw_gid; }     // a static user of that name is used as it is
    } else if (P.user) {
        char *end;
        unsigned long n = strtoul(P.user, &end, 10);
        struct passwd *pw = *end ? getpwnam(P.user) : getpwuid(n);
        if (!pw && *end) { say(3, "no such user: %s", P.user); return false; }
        uid = pw ? pw->pw_uid : n; gid = pw ? pw->pw_gid : n;
        uname_ = pw ? must(strdup(pw->pw_name)) : NULL;
        if (pw) { uhome = must(strdup(pw->pw_dir)); ushell = must(strdup(*pw->pw_shell ? pw->pw_shell : "/bin/sh")); }
        switch_user = true;
    }
    if (P.group) {
        char *end;
        unsigned long n = strtoul(P.group, &end, 10);
        struct group *gr = *end ? getgrnam(P.group) : NULL;
        if (*end && !gr) { say(3, "no such group: %s", P.group); return false; }
        gid = gr ? gr->gr_gid : n;
    }
    return true;
}

static void own_tree(const char *path, uid_t u, gid_t g, int depth) {
    struct stat st;
    if (lstat(path, &st) < 0 || depth > 32) return;
    if (lchown(path, u, g) < 0) return;
    DIR *d = S_ISDIR(st.st_mode) ? opendir(path) : NULL;
    struct dirent *e;
    char p[PATH_MAX];
    while (d && (e = readdir(d)))
        if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) { snprintf(p, sizeof p, "%s/%s", path, e->d_name); own_tree(p, u, g, depth + 1); }
    if (d) closedir(d);
}

static const struct { const char *kind, *base, *env; } dirs[] = {
    {"run", "/run", "RUNTIME_DIRECTORY"}, {"state", "/var/lib", "STATE_DIRECTORY"}, {"cache", "/var/cache", "CACHE_DIRECTORY"},
    {"logs", "/var/log", "LOGS_DIRECTORY"}, {"conf", "/etc", "CONFIGURATION_DIRECTORY"}};

static bool make_dirs(void) {
    for (int k = 0; k < 5; k++) {
        char all[4096] = "";
        for (int i = 0; i < P.dir.n; i++) {
            char kind[8], name[512], link[512] = "", p[PATH_MAX], target[PATH_MAX];
            unsigned mode;
            if (sscanf(P.dir.v[i], "%7s %o %511s %511s", kind, &mode, name, link) < 3 || strcmp(kind, dirs[k].kind)) continue;
            snprintf(p, sizeof p, "%s/%s", dirs[k].base, name);
            struct stat st;
            if (P.dynamicuser && k >= 1 && k <= 3) {        // private/ keeps other users out of recycled IDs, as systemd does
                char priv[PATH_MAX];
                snprintf(priv, sizeof priv, "%s/private", dirs[k].base);
                mkdirs(priv, 0700);
                snprintf(target, sizeof target, "%s/%s", priv, name);
                mkdirs(target, mode);
                if (lstat(p, &st) < 0) { char *to = fmtstr("private/%s", name); if (symlink(to, p) < 0) say(4, "symlink %s: %m", p); free(to); }
            } else snprintf(target, sizeof target, "%s", p);
            int r = mkdirs(target, mode);
            if (r < 0) { say(3, "could not create %s: %s", target, strerror(-r)); return false; }
            if (stat(target, &st) == 0 && k < 4) {
                if (chmod(target, mode) < 0) say(4, "chmod %s: %m", target);
                if (st.st_uid != uid || st.st_gid != gid) own_tree(target, uid, gid, 0);
            }
            if (*link) { char *l = fmtstr("%s/%s", dirs[k].base, link); if (symlink(p, l) < 0 && errno != EEXIST) say(4, "symlink %s: %m", l); free(l); }
            if (*all) strncat(all, ":", sizeof all - strlen(all) - 1);
            strncat(all, p, sizeof all - strlen(all) - 1);
        }
        if (*all) set_env2(dirs[k].env, all);
    }
    return true;
}

static int remove_tree(const char *path) {
    struct stat st;
    if (lstat(path, &st) < 0) return 0;
    if (S_ISDIR(st.st_mode) && !is_mount(path)) {
        DIR *d = opendir(path);
        struct dirent *e;
        char p[PATH_MAX];
        while (d && (e = readdir(d)))
            if (strcmp(e->d_name, ".") && strcmp(e->d_name, "..")) { snprintf(p, sizeof p, "%s/%s", path, e->d_name); remove_tree(p); }
        if (d) closedir(d);
        return rmdir(path);
    }
    return unlink(path);
}

static void drop_dirs(bool restarting) {
    if (P.preserve == 1 || (P.preserve == 2 && restarting)) return;
    for (int i = 0; i < P.dir.n; i++) {
        char name[512], p[PATH_MAX];
        if (sscanf(P.dir.v[i], "run %*o %511s", name) != 1) continue;
        snprintf(p, sizeof p, "/run/%s", name);
        remove_tree(p);
    }
}

static char creddir[PATH_MAX];

static bool put_cred(const char *id, const char *data, size_t n) {
    char p[PATH_MAX];
    snprintf(p, sizeof p, "%s/%s", creddir, id);
    int fd = open(p, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0400);
    bool ok = fd >= 0 && write(fd, data, n) == (ssize_t)n && fchown(fd, uid, gid) == 0;
    if (fd >= 0) close(fd);
    return ok;
}

static bool make_creds(void) {
    if (!P.cred.n && !P.setcred.n) return true;
    snprintf(creddir, sizeof creddir, "/run/credentials/%s", unit);
    bool any = false;
    #define NEED_DIR if (!any) { mkdirs(creddir, 0700); any = true; }
    for (int i = 0; i < P.setcred.n; i++) {
        char *c = strchr(P.setcred.v[i], ':');
        if (!c) continue;
        NEED_DIR
        *c = 0;
        put_cred(P.setcred.v[i], c + 1, strlen(c + 1));
        *c = ':';
    }
    for (int i = 0; i < P.cred.n; i++) {
        char id[256], path[PATH_MAX];
        char *c = strchr(P.cred.v[i], ':');
        bool load = c && c[1] == '/';
        if (load) {     // LoadCredential=ID:PATH
            snprintf(id, sizeof id, "%.*s", (int)(c - P.cred.v[i]), P.cred.v[i]);
            snprintf(path, sizeof path, "%s", c + 1);
            int fd = open(path, O_RDONLY | O_CLOEXEC);
            char buf[65536];
            size_t n = 0;
            ssize_t r = 0;
            while (fd >= 0 && n < sizeof buf && (r = read(fd, buf + n, sizeof buf - n)) > 0) n += r;
            if (fd < 0 || r < 0) { say(3, "could not read credential %s from %s: %m", id, path); if (fd >= 0) close(fd); return false; }
            close(fd);
            NEED_DIR
            if (!put_cred(id, buf, n)) return false;
            continue;
        }
        // ImportCredential=GLOB[:NEW], LoadCredential=ID: from the credentials handed to the system
        const char *from[] = {"/run/credentials/@system", "/etc/credstore", "/run/credstore", "/usr/lib/credstore"};
        for (int k = 0; k < 4; k++) {
            snprintf(path, sizeof path, "%s/%.*s", from[k], (int)strcspn(P.cred.v[i], ":"), P.cred.v[i]);
            glob_t g;
            if (glob(path, 0, NULL, &g)) continue;
            for (size_t m = 0; m < g.gl_pathc; m++) {
                char *t = read_file(g.gl_pathv[m]);
                if (!t) continue;
                NEED_DIR
                const char *base = strrchr(g.gl_pathv[m], '/') + 1;
                size_t fixed = strcspn(P.cred.v[i], "*?[:");
                if (c) snprintf(id, sizeof id, "%s%s", c + 1, strlen(base) > fixed ? base + fixed : "");
                put_cred(c ? id : base, t, strlen(t));
                free(t);
            }
            globfree(&g);
        }
    }
    if (any) { if (chown(creddir, uid, gid) < 0) say(4, "chown %s: %m", creddir); set_env2("CREDENTIALS_DIRECTORY", creddir); }
    return true;
}

static void base_env(void) {
    env = (list){0};
    set_env("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin");
    const char *l = getenv("LANG");
    if (l) set_env2("LANG", l);
    char *loc = read_file("/etc/locale.conf");
    if (loc) { env_file("/etc/locale.conf"); free(loc); }
    else if (access("/etc/default/locale", F_OK) == 0) env_file("/etc/default/locale");
    char *r = read_file("/proc/sys/kernel/random/uuid");
    int n = 0;
    for (char *c = r; c && *c && n < 32; c++) if (isxdigit((unsigned char)*c)) S.id[n++] = *c;
    S.id[n] = 0;
    free(r);
    set_env2("INVOCATION_ID", S.id);
    if (switch_user) {
        if (uname_) { set_env2("USER", uname_); set_env2("LOGNAME", uname_); }
        set_env2("HOME", uhome); set_env2("SHELL", ushell);
    }
    bool tty = !strncmp(P.in, "tty", 3) || !strncmp(P.out, "tty", 3);
    if (tty) set_env2("TERM", getenv("TERM") && strcmp(getenv("TERM"), "dumb") ? getenv("TERM") : "linux");
    for (int i = 0; i < P.passenv.n; i++) if (getenv(P.passenv.v[i])) set_env2(P.passenv.v[i], getenv(P.passenv.v[i]));
}

static bool user_env(void) {
    for (int i = 0; i < P.env.n; i++) set_env(P.env.v[i]);
    for (int i = 0; i < P.envfile.n; i++)
        if (!env_file(P.envfile.v[i])) { say(3, "could not read EnvironmentFile=%s", P.envfile.v[i]); return false; }
    for (int i = 0; i < P.unsetenv.n; i++) {
        const char *u = P.unsetenv.v[i];
        for (int k = 0; k < env.n; k++)
            if (strchr(u, '=') ? !strcmp(env.v[k], u) : !strncmp(env.v[k], u, strlen(u)) && env.v[k][strlen(u)] == '=') {
                memmove(&env.v[k], &env.v[k + 1], (env.n - k) * sizeof *env.v);
                env.n--; k--;
            }
    }
    return true;
}

// ---------------------------------------------------------------- running a command

static int sock_fds[MAXSTORE], nsock;       // from socket units, then the service's own fd store
static char *sock_names[MAXSTORE];
static struct rlimit files_before;        // our own limit is raised for the fd store
static int conn_fd = -1;                 // Accept=yes connection
static int notify_fd = -1;
static char notify_path[108];
static char private_tmp[64];
static pam_handle_t *pamh;

static int journal_stream(int prio) {
    struct sockaddr_un a = {.sun_family = AF_UNIX, .sun_path = "/run/systemd/journal/stdout"};
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0 || connect(fd, (void *)&a, sizeof a) < 0) {
        if (fd >= 0) close(fd);
        return open("/dev/kmsg", O_WRONLY | O_CLOEXEC);
    }
    shutdown(fd, SHUT_RD);
    int size = 8 << 20;
    setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &size, sizeof size);
    const char *id = P.syslogid;
    char h[1024];
    int n = snprintf(h, sizeof h, "%s\n%s\n%d\n1\n0\n0\n0\n", id ? id : "", unit, prio);
    if (write(fd, h, n) != n) { close(fd); return open("/dev/null", O_WRONLY | O_CLOEXEC); }
    return fd;
}

static int open_tty(void) {
    const char *t = P.ttypath ? P.ttypath : "/dev/console";
    int fd = open(t, O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (fd < 0) { say(3, "could not open %s: %m", t); return -1; }
    if (P.ttyreset) {
        struct termios o;
        if (tcgetattr(fd, &o) == 0) {
            o.c_iflag = (o.c_iflag & ~(IGNBRK | BRKINT | ISTRIP | INLCR | IGNCR | IUCLC)) | ICRNL | IMAXBEL | IUTF8;
            o.c_oflag |= ONLCR | OPOST;
            o.c_cflag |= CREAD;
            o.c_lflag = ISIG | ICANON | IEXTEN | ECHO | ECHOE | ECHOK | ECHOCTL | ECHOKE;
            o.c_cc[VINTR] = 3; o.c_cc[VQUIT] = 28; o.c_cc[VERASE] = 127; o.c_cc[VKILL] = 21; o.c_cc[VEOF] = 4; o.c_cc[VMIN] = 1; o.c_cc[VTIME] = 0;
            tcsetattr(fd, TCSANOW, &o);
        }
    }
    if (P.ttyvhangup) {     // throw out whoever still has the terminal, then take it again
        ioctl(fd, TIOCVHANGUP);
        close(fd);
        fd = open(t, O_RDWR | O_NOCTTY | O_CLOEXEC);
        if (fd < 0) return -1;
    }
    if (P.ttyvtdis && write(fd, "\033[r\033[H\033[3J\033[2J", 14) < 0) {}
    return fd;
}

static int open_out(const char *how, int in, int out, int prio) {
    if (!strcmp(how, "null")) return open("/dev/null", O_WRONLY | O_CLOEXEC);
    if (!strncmp(how, "journal", 7)) return journal_stream(prio);
    if (!strncmp(how, "kmsg", 4)) return open("/dev/kmsg", O_WRONLY | O_CLOEXEC);
    if (!strcmp(how, "tty")) return !strncmp(P.in, "tty", 3) ? dup(in) : open_tty();
    if (!strcmp(how, "socket")) return dup(conn_fd >= 0 ? conn_fd : nsock ? sock_fds[0] : in);
    if (!strncmp(how, "file:", 5)) return open(how + 5, O_WRONLY | O_CREAT | O_CLOEXEC | O_NOCTTY, 0644);
    if (!strncmp(how, "append:", 7)) return open(how + 7, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC | O_NOCTTY, 0644);
    if (!strncmp(how, "truncate:", 9)) return open(how + 9, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOCTTY, 0644);
    if (!strcmp(how, "inherit")) return prio == 6 && !strcmp(P.in, "null") ? open("/dev/null", O_WRONLY | O_CLOEXEC) : dup(out >= 0 ? out : in);
    errno = EINVAL;
    return -1;
}

#define FAIL(code, ...) do { say(3, __VA_ARGS__); _exit(code); } while (0)

static int bind_tree(const char *from, const char *to, bool rdonly) {
    if (mount(from, to, NULL, MS_BIND | MS_REC, NULL) < 0) return -1;
    struct mount_attr a = {.attr_set = MOUNT_ATTR_RDONLY};
    return rdonly ? mount_setattr(AT_FDCWD, to, AT_RECURSIVE, &a, sizeof a) : 0;
}

static void set_ro(const char *path, bool rdonly) {
    // bind the path over itself so that only this tree changes
    const char *p = path + strspn(path, "-+");
    if (access(p, F_OK)) { if (*path != '-' && *path != '+') FAIL(226, "could not set up %s: %m", p); return; }
    if (mount(p, p, NULL, MS_BIND | MS_REC, NULL) < 0) FAIL(226, "bind %s: %m", p);
    struct mount_attr a = {0};
    if (rdonly) a.attr_set = MOUNT_ATTR_RDONLY; else a.attr_clr = MOUNT_ATTR_RDONLY;
    // clearing it can hit file systems that are read-only themselves, which is fine
    if (mount_setattr(AT_FDCWD, p, AT_RECURSIVE, &a, sizeof a) < 0 && rdonly) FAIL(226, "read-only %s: %m", p);
}

static void hide(const char *path) {
    const char *p = path + strspn(path, "-+");
    struct stat st;
    if (stat(p, &st) < 0) { if (*path != '-') FAIL(226, "InaccessiblePaths %s: %m", p); return; }
    mkdirs(RUN "/hidden", 0755);
    if (S_ISDIR(st.st_mode)) {
        mkdir(RUN "/hidden/dir", 0);
        if (mount(RUN "/hidden/dir", p, NULL, MS_BIND, NULL) < 0) FAIL(226, "hide %s: %m", p);
    } else {
        int fd = open(RUN "/hidden/file", O_CREAT | O_CLOEXEC, 0);
        if (fd >= 0) close(fd);
        if (mount(RUN "/hidden/file", p, NULL, MS_BIND, NULL) < 0) FAIL(226, "hide %s: %m", p);
    }
}

static void private_dev(void) {
    char t[] = "/run/taoci-dinit/dev.XXXXXX", a[PATH_MAX], b[PATH_MAX];
    if (!mkdtemp(t) || mount("tmpfs", t, "tmpfs", MS_NOSUID | MS_STRICTATIME, "mode=0755,size=4m") < 0) FAIL(226, "private /dev: %m");
    const char *nodes[] = {"null", "zero", "full", "random", "urandom", "tty"};
    for (int i = 0; i < 6; i++) {
        snprintf(a, sizeof a, "/dev/%s", nodes[i]);
        snprintf(b, sizeof b, "%s/%s", t, nodes[i]);
        int fd = open(b, O_CREAT | O_CLOEXEC, 0);
        if (fd >= 0) close(fd);
        if (mount(a, b, NULL, MS_BIND, NULL) < 0) FAIL(226, "private /dev/%s: %m", nodes[i]);
    }
    const char *sub[] = {"pts", "shm", "mqueue", "hugepages"};
    for (int i = 0; i < 4; i++) {
        snprintf(a, sizeof a, "/dev/%s", sub[i]);
        snprintf(b, sizeof b, "%s/%s", t, sub[i]);
        if (access(a, F_OK) || mkdir(b, 0755) < 0) continue;
        if (mount(a, b, NULL, MS_BIND | MS_REC, NULL) < 0) FAIL(226, "private %s: %m", a);
    }
    const char *links[][2] = {{"pts/ptmx", "ptmx"}, {"/proc/self/fd", "fd"}, {"/proc/self/fd/0", "stdin"}, {"/proc/self/fd/1", "stdout"},
        {"/proc/self/fd/2", "stderr"}, {"/run/systemd/journal/dev-log", "log"}};
    for (int i = 0; i < 6; i++) { snprintf(b, sizeof b, "%s/%s", t, links[i][1]); if (symlink(links[i][0], b) < 0) FAIL(226, "%s: %m", b); }
    if (mount(t, "/dev", NULL, MS_MOVE, NULL) < 0) FAIL(226, "private /dev: %m");
    rmdir(t);
}

static void do_binds(list *l, bool ro) {
    for (int i = 0; i < l->n; i++) {
        char *s = l->v[i];
        bool opt = *s == '-';
        char *from = must(strdup(s + opt)), *to = strchr(from, ':');
        if (to) { *to++ = 0; char *o = strchr(to, ':'); if (o) *o = 0; } else to = from;
        struct stat st;
        if (stat(from, &st) < 0) { if (opt) continue; FAIL(226, "BindPaths %s: %m", from); }
        if (S_ISDIR(st.st_mode)) mkdirs(to, 0755);
        else { int fd = open(to, O_CREAT | O_CLOEXEC, 0644); if (fd >= 0) close(fd); }
        if (bind_tree(from, to, ro) < 0) FAIL(226, "bind %s on %s: %m", from, to);
    }
}

static bool wants_ns(void) {
    return P.ptmp || P.pdev || P.pmnt || P.ptun || P.pcg || P.psystem || P.phome || P.rw.n || P.ro.n || P.hide.n || P.bind.n || P.bindro.n || P.tmpfs.n;
}

static void namespaces(void) {
    if (P.pnet) {
        if (unshare(CLONE_NEWNET) < 0) FAIL(225, "private network: %m");
        int s = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
        struct ifreq r = {.ifr_name = "lo", .ifr_flags = IFF_UP | IFF_RUNNING};
        if (s < 0 || ioctl(s, SIOCSIFFLAGS, &r) < 0) say(4, "loopback in the private network: %m");
        if (s >= 0) close(s);
    }
    if (!wants_ns()) return;
    if (unshare(CLONE_NEWNS) < 0 || mount(NULL, "/", NULL, MS_REC | MS_SLAVE, NULL) < 0) FAIL(226, "mount namespace: %m");
    if (P.ptmp) {
        char p[PATH_MAX];
        snprintf(p, sizeof p, "%s/var", private_tmp);     // first: the source is below /tmp, which the next one covers
        if (mount(p, "/var/tmp", NULL, MS_BIND, NULL) < 0) FAIL(226, "private /var/tmp: %m");
        snprintf(p, sizeof p, "%s/tmp", private_tmp);
        if (mount(p, "/tmp", NULL, MS_BIND, NULL) < 0) FAIL(226, "private /tmp: %m");
    }
    if (P.pdev) private_dev();
    do_binds(&P.bind, false);
    do_binds(&P.bindro, true);
    for (int i = 0; i < P.tmpfs.n; i++) {
        char *p = must(strdup(P.tmpfs.v[i])), *o = strchr(p, ':');
        if (o) *o++ = 0;
        mkdirs(p, 0755);
        unsigned long fl = MS_NOSUID | MS_NODEV | MS_STRICTATIME;
        char opt[256] = "mode=0755";
        if (o && !strcmp(o, "ro")) { fl |= MS_RDONLY; o = NULL; }
        if (o) snprintf(opt, sizeof opt, "mode=0755,%s", o);
        if (mount("tmpfs", p, "tmpfs", fl, opt) < 0) FAIL(226, "tmpfs on %s: %m", p);
    }
    bool strict = P.psystem && !strcmp(P.psystem, "strict");
    // what stays writable is cloned before everything turns read-only and put back on top afterwards
    int keep[256], nk = 0;
    char *kp[256];
    if (strict) {
        const char *api[] = {"/dev", "/proc", "/sys", "/tmp", "/var/tmp"};
        int n = P.ptmp ? 5 : 3;
        for (int i = 0; i < n; i++) kp[nk++] = (char *)api[i];
    }
    for (int i = 0; i < P.rw.n && nk < 200; i++) {
        char *p = P.rw.v[i];
        bool opt = strchr("-+", *p) != NULL;
        if (access(p + strspn(p, "-+"), F_OK)) { if (opt) continue; FAIL(226, "ReadWritePaths %s: %m", p); }
        kp[nk++] = p + strspn(p, "-+");
    }
    for (int i = 0; i < P.dir.n && nk < 250; i++) {
        char kind[8], name[512];
        if (sscanf(P.dir.v[i], "%7s %*o %511s", kind, name) != 2 || !strcmp(kind, "conf")) continue;
        for (int k = 0; k < 4; k++)
            if (!strcmp(kind, dirs[k].kind)) kp[nk++] = realpath(fmtstr("%s/%s", dirs[k].base, name), NULL);
        if (!kp[nk - 1]) nk--;
    }
    for (int i = 0; i < nk; i++) keep[i] = open_tree(AT_FDCWD, kp[i], OPEN_TREE_CLONE | OPEN_TREE_CLOEXEC | AT_RECURSIVE);
    if (strict) {
        struct mount_attr a = {.attr_set = MOUNT_ATTR_RDONLY};
        if (mount_setattr(AT_FDCWD, "/", AT_RECURSIVE, &a, sizeof a) < 0) FAIL(226, "ProtectSystem=strict: %m");
    } else if (P.psystem) {
        set_ro("/usr", true); set_ro("-/boot", true); set_ro("-/efi", true);
        if (!strcmp(P.psystem, "full")) set_ro("/etc", true);
    }
    if (P.phome && !strcmp(P.phome, "yes")) { hide("-/home"); hide("-/root"); hide("-/run/user"); }
    else if (P.phome && !strcmp(P.phome, "read-only")) { set_ro("-/home", true); set_ro("-/root", true); set_ro("-/run/user", true); }
    else if (P.phome) {
        const char *h[] = {"/home", "/root", "/run/user"};
        for (int i = 0; i < 3; i++) if (!access(h[i], F_OK) && mount("tmpfs", h[i], "tmpfs", MS_NOSUID | MS_NODEV | MS_RDONLY, "mode=0755") < 0) FAIL(226, "ProtectHome: %m");
    }
    for (int i = 0; i < P.ro.n; i++)      // under ProtectSystem=strict it says nothing new, so it may be missing
        if (!strict || !access(P.ro.v[i] + strspn(P.ro.v[i], "-+"), F_OK)) set_ro(P.ro.v[i], true);
    for (int i = 0; i < nk; i++) {
        if (keep[i] < 0) FAIL(226, "keep %s writable: %m", kp[i]);
        if (move_mount(keep[i], "", AT_FDCWD, kp[i], MOVE_MOUNT_F_EMPTY_PATH) < 0) {
            if (P.phome && (!strncmp(kp[i], "/home", 5) || !strncmp(kp[i], "/root", 5))) continue;
            FAIL(226, "keep %s writable: %m", kp[i]);
        }
        close(keep[i]);
    }
    if (P.ptun) {
        const char *t[] = {"-/proc/sys", "-/proc/sysrq-trigger", "-/proc/latency_stats", "-/proc/mtrr", "-/proc/apm", "-/proc/acpi", "-/proc/timer_stats", "-/proc/asound",
            "-/proc/bus", "-/proc/fs", "-/proc/irq", "-/sys"};
        for (int i = 0; i < 12; i++) set_ro(t[i], true);
    }
    if (P.pcg) set_ro("-" CG, true);
    for (int i = 0; i < P.hide.n; i++) hide(P.hide.v[i]);
}

static void limits(void) {
    static const struct { const char *n; int r; } t[] = {{"cpu", RLIMIT_CPU}, {"fsize", RLIMIT_FSIZE}, {"data", RLIMIT_DATA}, {"stack", RLIMIT_STACK},
        {"core", RLIMIT_CORE}, {"rss", RLIMIT_RSS}, {"nofile", RLIMIT_NOFILE}, {"as", RLIMIT_AS}, {"nproc", RLIMIT_NPROC}, {"memlock", RLIMIT_MEMLOCK},
        {"locks", RLIMIT_LOCKS}, {"sigpending", RLIMIT_SIGPENDING}, {"msgqueue", RLIMIT_MSGQUEUE}, {"nice", RLIMIT_NICE}, {"rtprio", RLIMIT_RTPRIO}, {"rttime", RLIMIT_RTTIME}};
    for (int i = 0; i < P.limit.n; i++) {
        char name[16], a[32], b[32];
        if (sscanf(P.limit.v[i], "%15s %31s %31s", name, a, b) != 3) continue;
        struct rlimit r = {strcmp(a, "infinity") ? strtoull(a, NULL, 10) : RLIM_INFINITY, strcmp(b, "infinity") ? strtoull(b, NULL, 10) : RLIM_INFINITY};
        for (size_t k = 0; k < sizeof t / sizeof *t; k++)
            if (!strcmp(t[k].n, name) && setrlimit(t[k].r, &r) < 0) FAIL(205, "limit %s: %m", name);
    }
}

static void privileges(bool full, bool keep_user) {
    bool su = switch_user && !full && !keep_user;
    if (!full) {
        for (int c = 0; P.has_bound && c <= CAP_LAST_CAP; c++)
            if (!(P.capbound >> c & 1) && prctl(PR_CAPBSET_DROP, c) < 0 && errno != EINVAL) FAIL(218, "capabilities: %m");
        if (P.secbits && prctl(PR_SET_SECUREBITS, P.secbits) < 0) FAIL(213, "SecureBits: %m");
    }
    if (su || (P.group && !full) || (P.supgroup.n && !full)) {
        gid_t gs[256];
        int n = 0;
        if (su && uname_ && !P.dynamicuser) { n = 256; if (getgrouplist(uname_, gid, gs, &n) < 0) n = 256; }
        else gs[n++] = gid;
        for (int i = 0; i < P.supgroup.n && n < 256; i++) {
            struct group *g = getgrnam(P.supgroup.v[i]);
            if (!g && !isdigit((unsigned char)*P.supgroup.v[i])) FAIL(216, "no such group: %s", P.supgroup.v[i]);
            gs[n++] = g ? g->gr_gid : (gid_t)atoi(P.supgroup.v[i]);
        }
        if (setgroups(n, gs) < 0 || setresgid(gid, gid, gid) < 0) FAIL(216, "changing group: %m");
    }
    if (full) return;
    struct __user_cap_header_struct h = {_LINUX_CAPABILITY_VERSION_3, 0};
    struct __user_cap_data_struct d[2];
    if (su && uid) {
        if (P.capambient && prctl(PR_SET_KEEPCAPS, 1) < 0) FAIL(218, "capabilities: %m");
        if (setresuid(uid, uid, uid) < 0) FAIL(217, "changing user: %m");
    }
    if (P.capambient || P.has_bound) {
        if (syscall(SYS_capget, &h, d) < 0) FAIL(218, "capabilities: %m");
        for (int i = 0; i < 2; i++) {
            uint32_t amb = P.capambient >> (32 * i), bound = P.has_bound ? P.capbound >> (32 * i) : ~0u;
            d[i].permitted &= (su && uid) ? amb : (bound | amb);
            d[i].effective = d[i].permitted;
            d[i].inheritable = amb;
        }
        if (syscall(SYS_capset, &h, d) < 0) FAIL(218, "capabilities: %m");
        for (int c = 0; c <= CAP_LAST_CAP; c++)
            if (P.capambient >> c & 1 && prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE, c, 0, 0) < 0) FAIL(218, "AmbientCapabilities: %m");
    }
    if (P.nnp && prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0) FAIL(227, "NoNewPrivileges: %m");
    if (P.mdwe && prctl(PR_SET_MDWE, PR_MDWE_REFUSE_EXEC_GAIN, 0, 0, 0) < 0 && errno != EINVAL) FAIL(228, "MemoryDenyWriteExecute: %m");
}

static void exec_child(command *c, int errfd, bool main_cmd) {
    bool full = strchr(c->flags, '+'), keep = strchr(c->flags, '!'), noexp = strchr(c->flags, ':');
    if (cgdir[0]) {
        char p[PATH_MAX + 64];
        snprintf(p, sizeof p, "%s%s%s/cgroup.procs", cgdir, P.subgroup ? "/" : "", P.subgroup ? P.subgroup : "");
        int r = write_file(p, "0");
        if (r < 0) FAIL(219, "control group: %s", strerror(-r));
    }
    struct sigaction dfl = {.sa_handler = SIG_DFL}, ign = {.sa_handler = SIG_IGN};
    for (int s = 1; s < 65; s++) if (s != SIGKILL && s != SIGSTOP && s != 32 && s != 33) sigaction(s, &dfl, NULL);
    if (!P.sigpipe) sigaction(SIGPIPE, &ign, NULL);
    sigset_t none;
    sigemptyset(&none);
    sigprocmask(SIG_SETMASK, &none, NULL);
    setsid();
    // input and output
    int in;
    if (!strncmp(P.in, "tty", 3)) {
        in = open_tty();
        if (in < 0) _exit(208);
        if (ioctl(in, TIOCSCTTY, !strcmp(P.in, "tty-force") || !strcmp(P.in, "tty")) < 0) FAIL(208, "controlling terminal: %m");
    } else if (!strcmp(P.in, "socket")) in = dup(conn_fd >= 0 ? conn_fd : nsock ? sock_fds[0] : -1);
    else if (!strncmp(P.in, "file:", 5)) in = open(P.in + 5, O_RDONLY | O_NOCTTY);
    else in = open("/dev/null", O_RDONLY);
    if (in < 0) FAIL(208, "StandardInput=%s: %m", P.in);
    int out = open_out(P.out, in, -1, 6);
    if (out < 0) FAIL(209, "StandardOutput=%s: %m", P.out);
    int err = open_out(P.err, in, out, 3);
    if (err < 0) FAIL(222, "StandardError=%s: %m", P.err);
    struct stat st;
    if (fstat(err, &st) == 0 && S_ISSOCK(st.st_mode)) { char j[64]; snprintf(j, sizeof j, "%lu:%lu", (unsigned long)st.st_dev, (unsigned long)st.st_ino); set_env2("JOURNAL_STREAM", j); }
    // resources
    if (P.has_oom) { char b[16]; snprintf(b, sizeof b, "%d", P.oom); write_file("/proc/self/oom_score_adj", b); }
    if (P.has_nice && setpriority(PRIO_PROCESS, 0, P.nice) < 0) FAIL(201, "Nice=%d: %m", P.nice);
    if (P.has_sched) {
        struct sched_param sp = {P.schedprio};
        if (sched_setscheduler(0, P.sched | (P.schedreset ? SCHED_RESET_ON_FORK : 0), &sp) < 0) FAIL(214, "CPU scheduling: %m");
    }
    if (P.has_io && syscall(SYS_ioprio_set, 1, 0, P.ioclass << 13 | P.ioprio) < 0) FAIL(211, "IO scheduling: %m");
    umask(P.umask);
    limits();
    list argv = {0};
    for (int i = 0; i < c->argv.n; i++) {
        if (noexp || (i == 0 && !strchr(c->argv.v[i], '$'))) push(&argv, c->argv.v[i]);
        else expand(&argv, c->argv.v[i]);
    }
    if (!argv.n) FAIL(203, "empty command");
    if (!full) namespaces();
    if (!full && P.rootdir && (chroot(P.rootdir) < 0 || chdir("/") < 0)) FAIL(210, "RootDirectory=%s: %m", P.rootdir);
    if (P.apparmor && !full) {
        bool opt = *P.apparmor == '-';
        char *x = fmtstr("exec %s", P.apparmor + opt);
        int r = write_file("/proc/self/attr/apparmor/exec", x);
        if (r < 0 && !opt) FAIL(231, "AppArmorProfile=%s: %s", P.apparmor, strerror(-r));
    }
    privileges(full, keep);
    if (P.workdir) {
        const char *w = P.workdir;
        bool opt = *w == '-';
        w += opt;
        if (!strcmp(w, "~")) w = uhome;
        if (chdir(w) < 0) { if (!opt) FAIL(200, "WorkingDirectory=%s: %m", w); if (chdir("/") < 0) {} }
    } else if (chdir("/") < 0) {}
    // file descriptors: 0 1 2, then the sockets from 3 on
    int high = nsock + 16 > 700 ? nsock + 16 : 700;
    in = fcntl(in, F_DUPFD, high); out = fcntl(out, F_DUPFD, high); err = fcntl(err, F_DUPFD, high);
    errfd = fcntl(errfd, F_DUPFD_CLOEXEC, high);
    static int pass[MAXSTORE + 1];
    int n = 0;
    if (conn_fd >= 0) { if (strcmp(P.in, "socket")) pass[n++] = fcntl(conn_fd, F_DUPFD, high); }
    else if (main_cmd) for (int i = 0; i < nsock; i++) pass[n++] = fcntl(sock_fds[i], F_DUPFD, high);
    dup2(in, 0); dup2(out, 1); dup2(err, 2);
    if (n) {
        size_t len = 1, at = 0;
        for (int i = 0; i < nsock; i++) len += strlen(sock_names[i]) + 1;
        char *names = must(calloc(1, len + sizeof "connection")), b[32];
        for (int i = 0; i < n; i++) {
            dup2(pass[i], 3 + i);
            const char *name = conn_fd >= 0 ? "connection" : sock_names[i];
            int fl = fcntl(3 + i, F_GETFL);         // stored ones stay as the service left them
            if (*name != '\2') fcntl(3 + i, F_SETFL, P.nonblock ? fl | O_NONBLOCK : fl & ~O_NONBLOCK);
            at += sprintf(names + at, "%s%s", i ? ":" : "", name + (*name == '\2'));
        }
        snprintf(b, sizeof b, "%d", n); set_env2("LISTEN_FDS", b);
        snprintf(b, sizeof b, "%d", getpid()); set_env2("LISTEN_PID", b);
        set_env2("LISTEN_FDNAMES", names);
    }
    close_range(3 + n, errfd - 1, 0);
    close_range(errfd + 1, ~0u, 0);
    bool limited = false;
    for (int i = 0; i < P.limit.n; i++) limited |= !strncmp(P.limit.v[i], "nofile ", 7);
    if (files_before.rlim_max && !limited) setrlimit(RLIMIT_NOFILE, &files_before);
    if (P.watchdog && main_cmd) { char b[32]; snprintf(b, sizeof b, "%llu", (unsigned long long)P.watchdog); set_env2("WATCHDOG_USEC", b); snprintf(b, sizeof b, "%d", getpid()); set_env2("WATCHDOG_PID", b); }
    char *path = argv.v[0], **av = argv.v;
    if (strchr(c->flags, '@')) av++;
    if (strchr(c->flags, '|')) {
        list sh = {0};
        push(&sh, ushell); push(&sh, "-c");
        char *all = must(strdup(argv.v[0]));
        for (int i = 1; i < argv.n; i++) all = fmtstr("%s %s", all, argv.v[i]);
        push(&sh, all);
        path = ushell; av = sh.v;
    }
    environ = env.v;
    if (strchr(path, '/')) execve(path, av, env.v);
    else {      // a bare name is looked up in systemd's fixed path
        const char *d[] = {"/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin"};
        for (int i = 0; i < 4; i++) { char p[PATH_MAX]; snprintf(p, sizeof p, "%s/%s", d[i], path); execve(p, av, env.v); if (errno != ENOENT) break; }
    }
    int e = errno;
    if (write(errfd, &e, sizeof e) < 0) {}
    if (!strchr(c->flags, '-')) FAIL(203, "could not run %s: %s", path, strerror(e));
    _exit(203);
}

// Starts a command. exec_ok: wait until the program itself runs.
static pid_t spawn(command *c, bool main_cmd, bool *exec_ok) {
    int p[2];
    if (pipe2(p, O_CLOEXEC) < 0) return -1;
    pid_t pid = fork();
    if (pid == 0) { close(p[0]); exec_child(c, p[1], main_cmd); }
    close(p[1]);
    int e;
    ssize_t r = 0;
    if (exec_ok) { while ((r = read(p[0], &e, sizeof e)) < 0 && errno == EINTR); *exec_ok = r == 0; }
    close(p[0]);
    return pid;
}

// ---------------------------------------------------------------- supervision

static int sfd = -1, ready_fd = -1;
static bool stopping, reload_wanted, is_ready, got_ready, main_done, watchdog_hit;
static int main_status;
static usec watchdog_at = INF, extend_until;
static bool reloading;

static void write_ready(void) {
    if (ready_fd < 0) return;
    if (write(ready_fd, "\n", 1) < 0) {}
    // Leaving before dinit has read it would look like a failed start. It keeps its end open, so watch the pipe drain.
    usec d = now() + 5000000;
    for (int left = 1; ioctl(ready_fd, FIONREAD, &left) == 0 && left > 0 && now() < d;) usleep(500);
    close(ready_fd);
    ready_fd = -1;
}

static bool in_unit(pid_t pid) {
    char p[64], want[600];
    snprintf(p, sizeof p, "/proc/%d/cgroup", pid);
    char *t = read_file(p);
    snprintf(want, sizeof want, "/%s", P.cgroup ? P.cgroup : "");
    char *hit = t ? strstr(t, want) : NULL;
    bool r = hit && strchr("/\n", hit[strlen(want)]);
    free(t);
    return r;
}

static int nstored(void) {
    int n = 0;
    for (int i = 0; i < nsock; i++) n += sock_names[i][0] == '\2';
    return n;
}

static void forget_stored(int i) {
    close(sock_fds[i]);
    free(sock_names[i]);
    memmove(&sock_fds[i], &sock_fds[i + 1], (nsock - i - 1) * sizeof *sock_fds);
    memmove(&sock_names[i], &sock_names[i + 1], (nsock - i - 1) * sizeof *sock_names);
    nsock--;
}

// As systemd does it: what the other end has closed goes, and the same file is kept once however often it is sent.
static void store_fd(int fd, const char *name) {
    for (int i = nsock; i-- > 0;) {
        if (sock_names[i][0] != '\2') continue;
        struct pollfd p = {sock_fds[i], 0, 0};
        if (poll(&p, 1, 0) > 0 && p.revents & (POLLHUP | POLLERR)) { forget_stored(i); continue; }
        if (syscall(SYS_kcmp, getpid(), getpid(), KCMP_FILE, fd, sock_fds[i]) == 0) { close(fd); return; }
    }
    if (nstored() >= P.fdstore || nsock >= MAXSTORE) { close(fd); return; }
    sock_fds[nsock] = fd;
    sock_names[nsock++] = fmtstr("\2%s", name);
}

static bool send_fd(int s, const char *text, int fd) {
    char ctl[CMSG_SPACE(sizeof(int))] = {0};
    struct iovec io = {(char *)text, strlen(text)};
    struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1};
    if (fd >= 0) {
        m.msg_control = ctl; m.msg_controllen = sizeof ctl;
        struct cmsghdr *c = CMSG_FIRSTHDR(&m);
        c->cmsg_level = SOL_SOCKET; c->cmsg_type = SCM_RIGHTS; c->cmsg_len = CMSG_LEN(sizeof fd);
        memcpy(CMSG_DATA(c), &fd, sizeof fd);
    }
    return sendmsg(s, &m, MSG_NOSIGNAL) > 0;
}

static ssize_t recv_fd(int s, char *text, size_t size, int *fd) {
    char ctl[CMSG_SPACE(sizeof(int))];
    struct iovec io = {text, size - 1};
    struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = sizeof ctl};
    *fd = -1;
    ssize_t n = recvmsg(s, &m, MSG_CMSG_CLOEXEC);
    text[n > 0 ? n : 0] = 0;
    struct cmsghdr *c = n > 0 ? CMSG_FIRSTHDR(&m) : NULL;
    if (c && c->cmsg_type == SCM_RIGHTS) memcpy(fd, CMSG_DATA(c), sizeof *fd);
    return n;
}

// The fd store has to survive 'systemctl restart', which ends this process: 'unit-exec notify' keeps it meanwhile.
static int stash(const char *verb) {
    struct sockaddr_un a = {.sun_family = AF_UNIX, .sun_path = RUN "/stash"};
    struct timeval limit = {5, 0};
    int s = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof limit);
    setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof limit);
    char *head = fmtstr("%s %s", verb, unit);
    if (connect(s, (void *)&a, sizeof a) < 0 || !send_fd(s, head, -1)) { say(4, "file descriptor store: %m"); close(s); s = -1; }
    free(head);
    return s;
}

static void stash_put(void) {
    int s, fd;
    char end[8];
    if (!nstored() || !access(RUN "/shutting-down", F_OK) || (s = stash(P.fdkeep ? "keep" : "hold")) < 0) return;
    for (int i = 0; i < nsock; i++) if (sock_names[i][0] == '\2') send_fd(s, sock_names[i] + 1, sock_fds[i]);
    shutdown(s, SHUT_WR);
    recv_fd(s, end, sizeof end, &fd);       // returns once everything has arrived
    close(s);
}

static void stash_take(void) {
    struct rlimit r;
    if (P.fdstore <= 0) return;
    if (!getrlimit(RLIMIT_NOFILE, &r) && r.rlim_cur < 3 * MAXSTORE) {
        files_before = r;
        r.rlim_cur = 3 * MAXSTORE;
        if (r.rlim_max < r.rlim_cur) r.rlim_max = r.rlim_cur;
        setrlimit(RLIMIT_NOFILE, &r);
    }
    int s = stash("take"), fd;
    char name[300];
    while (s >= 0 && recv_fd(s, name, sizeof name, &fd) > 0) {
        if (fd < 0) continue;
        store_fd(fd, name);
    }
    if (s >= 0) close(s);
}

static void drop_stored(const char *name) {
    for (int i = 0; i < nsock; i++)
        if (sock_names[i][0] == '\2' && !strcmp(sock_names[i] + 1, name)) {
            forget_stored(i--);
        }
}

static void on_notify(void) {
    char b[8192], ctl[CMSG_SPACE(sizeof(struct ucred)) + CMSG_SPACE(sizeof(int) * 32)];
    struct iovec io = {b, sizeof b - 1};
    struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = sizeof ctl};
    ssize_t n = recvmsg(notify_fd, &m, MSG_DONTWAIT | MSG_CMSG_CLOEXEC);
    if (n < 0) return;
    b[n] = 0;
    char *text = strchr(b, '\n');      // the dispatcher puts the sender's PID on the first line
    pid_t from = atoi(b);
    if (!text) return;
    int fds[32], nf = 0;
    for (struct cmsghdr *c = CMSG_FIRSTHDR(&m); c; c = CMSG_NXTHDR(&m, c)) {
        if (c->cmsg_type == SCM_RIGHTS) { nf = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int); memcpy(fds, CMSG_DATA(c), nf * sizeof(int)); }
    }
    bool ok = !strcmp(P.notify, "all") || !strcmp(P.notify, "exec") ? in_unit(from) : from == S.main;
    char *name = NULL, *save;
    bool store = false, removes = false;
    for (char *l = strtok_r(text + 1, "\n", &save); ok && l; l = strtok_r(NULL, "\n", &save)) {
        if (!strcmp(l, "READY=1")) { got_ready = true; if (reloading) { reloading = false; save_state("active", "running"); } }
        else if (!strcmp(l, "RELOADING=1")) { reloading = true; save_state("reloading", "reload"); }
        else if (!strcmp(l, "STOPPING=1")) save_state("deactivating", "stop-sigterm");
        else if (!strncmp(l, "STATUS=", 7)) { snprintf(S.text, sizeof S.text, "%s", l + 7); save_state(S.active, S.sub); }
        else if (!strncmp(l, "MAINPID=", 8)) { pid_t p = atoi(l + 8); if (p > 0 && in_unit(p)) { S.main = p; save_state(S.active, S.sub); } }
        else if (!strcmp(l, "WATCHDOG=1")) watchdog_at = P.watchdog ? now() + P.watchdog : INF;
        else if (!strcmp(l, "WATCHDOG=trigger")) watchdog_at = 0;
        else if (!strncmp(l, "WATCHDOG_USEC=", 14)) { P.watchdog = strtoull(l + 14, NULL, 10); watchdog_at = P.watchdog ? now() + P.watchdog : INF; }
        else if (!strncmp(l, "EXTEND_TIMEOUT_USEC=", 20)) extend_until = now() + strtoull(l + 20, NULL, 10);
        else if (!strcmp(l, "FDSTORE=1")) store = true;
        else if (!strcmp(l, "FDSTOREREMOVE=1")) removes = true;
        else if (!strncmp(l, "FDNAME=", 7)) name = l + 7;
    }
    if (removes && name) drop_stored(name);
    for (int i = 0; i < nf; i++) {
        if (store) store_fd(fds[i], name ? name : "stored");
        else close(fds[i]);
    }
}

static void on_signal(void) {
    struct signalfd_siginfo si;
    while (read(sfd, &si, sizeof si) == sizeof si) {
        if (si.ssi_signo == SIGTERM || si.ssi_signo == SIGINT) stopping = true;
        else if (si.ssi_signo == SIGHUP) reload_wanted = true;
    }
}

static pid_t ctl_pid; static int ctl_status; static bool ctl_done;

static void reap(void) {
    int st;
    pid_t p;
    while ((p = waitpid(-1, &st, WNOHANG)) > 0) {
        if (p == ctl_pid) { ctl_done = true; ctl_status = st; }
        if (p == S.main && !main_done) { main_done = true; main_status = st; S.main_exit = wall(); }
    }
    // MAINPID= can name a process that is not our child
    if (S.main > 0 && !main_done && p < 0 && errno == ECHILD && kill(S.main, 0) < 0) { main_done = true; main_status = 0; S.main_exit = wall(); }
}

// One round of the event loop, until 'deadline' at the latest.
static void turn(usec deadline) {
    usec t = now(), until = deadline < watchdog_at ? deadline : watchdog_at;
    int ms = until == INF ? -1 : until <= t ? 0 : (until - t + 999) / 1000 > INT_MAX ? INT_MAX : (int)((until - t + 999) / 1000);
    struct pollfd p[2] = {{sfd, POLLIN, 0}, {notify_fd, POLLIN, 0}};
    poll(p, notify_fd >= 0 ? 2 : 1, ms);
    if (notify_fd >= 0 && p[1].revents) on_notify();     // before exits are looked at: READY=1 can come right before one
    if (p[0].revents) on_signal();
    reap();
}

static usec deadline_in(usec span_) { return span_ == INF ? INF : now() + span_; }
static bool late(usec d) { usec x = d == INF ? INF : d > extend_until ? d : extend_until; return now() >= x; }

static bool in_list(list *l, int st) {
    for (int i = 0; i < l->n; i++) {
        char k[8]; int v;
        if (sscanf(l->v[i], "%7s %d", k, &v) == 2 && (*k == 'e' ? WIFEXITED(st) && WEXITSTATUS(st) == v : WIFSIGNALED(st) && WTERMSIG(st) == v)) return true;
    }
    return false;
}

static bool clean(int st) {
    if (WIFEXITED(st) && WEXITSTATUS(st) == 0) return true;
    if (strcmp(P.type, "oneshot") && WIFSIGNALED(st)) { int s = WTERMSIG(st); if (s == SIGHUP || s == SIGINT || s == SIGTERM || s == SIGPIPE) return true; }
    return in_list(&P.ok, st);
}

// Runs every command of a phase in order. Returns 0, or 1 for a failure, 2 for a timeout, 3 when the unit is to stop.
static int phase(char which, usec deadline, bool interruptible, int *status) {
    for (int i = 0; i < P.ncmd; i++) {
        command *c = &P.cmd[i];
        if (c->phase != which) continue;
        bool started = false;
        ctl_done = false;
        ctl_pid = spawn(c, false, &started);
        while (!ctl_done) {
            if (interruptible && stopping) { cg_kill(P.killsig, S.main); usec d = now() + 5000000; while (!ctl_done && !late(d)) turn(d); if (!ctl_done) kill(ctl_pid, SIGKILL); ctl_pid = 0; return 3; }
            if (late(deadline)) {
                say(4, "%s timed out", c->argv.v[0]);
                kill(-ctl_pid, SIGTERM); kill(ctl_pid, SIGTERM);
                usec d = now() + 2000000;
                while (!ctl_done && !late(d)) turn(d);
                kill(-ctl_pid, SIGKILL); kill(ctl_pid, SIGKILL);
                while (!ctl_done) turn(now() + 100000);
                ctl_pid = 0;
                return 2;
            }
            turn(deadline > extend_until ? deadline : extend_until);
        }
        ctl_pid = 0;
        if (status) *status = ctl_status;
        bool bad = !(WIFEXITED(ctl_status) && WEXITSTATUS(ctl_status) == 0);
        if (which == 's') { S.code = WIFEXITED(ctl_status) ? CLD_EXITED : CLD_KILLED; S.status = WIFEXITED(ctl_status) ? WEXITSTATUS(ctl_status) : WTERMSIG(ctl_status); bad = !clean(ctl_status); }
        if (bad && !strchr(c->flags, '-')) {
            if (which != 'c') say(3, "%s %s %d", c->argv.v[0], WIFEXITED(ctl_status) ? "exited with status" : "was killed by signal", WIFEXITED(ctl_status) ? WEXITSTATUS(ctl_status) : WTERMSIG(ctl_status));
            return 1;
        }
    }
    return 0;
}

static pid_t read_pidfile(void) {
    char *t = P.pidfile ? read_file(P.pidfile) : NULL;
    pid_t p = t ? atoi(t) : 0;
    free(t);
    return p > 1 && kill(p, 0) == 0 && in_unit(p) ? p : 0;
}

struct guess { pid_t pid; int n; };
static int guess_one(pid_t pid, void *a) {
    struct guess *g = a;
    char p[64];
    int pp = 0;
    snprintf(p, sizeof p, "/proc/%d/stat", pid);
    char *t = read_file(p), *e = t ? strrchr(t, ')') : NULL;
    if (e && sscanf(e + 2, "%*c %d", &pp) == 1 && pp == getpid()) { g->pid = pid; g->n++; }
    free(t);
    return 0;
}

static bool bus_name_waiter(void) {     // in a child: returns once the name has an owner
    void *l = dlopen("libsystemd.so.0", RTLD_NOW);
    if (!l) return false;
    int (*open_)(void **) = dlsym(l, "sd_bus_open_system");
    int (*call)(void *, const char *, const char *, const char *, const char *, void *, void **, const char *, ...) = dlsym(l, "sd_bus_call_method");
    int (*readm)(void *, const char *, ...) = dlsym(l, "sd_bus_message_read");
    void *(*unref)(void *) = dlsym(l, "sd_bus_message_unref"), *(*closeb)(void *) = dlsym(l, "sd_bus_flush_close_unref");
    if (!open_ || !call || !readm || !unref || !closeb) return false;
    void *bus = NULL;
    for (;;) {
        void *reply = NULL;
        int owned = 0;
        if (!bus && open_(&bus) < 0) bus = NULL;
        if (bus) {
            int r = call(bus, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", NULL, &reply, "s", P.busname);
            if (r >= 0) readm(reply, "b", &owned);
            else { closeb(bus); bus = NULL; }
            if (reply) unref(reply);
            if (owned) return true;
        }
        usleep(20000);
    }
}

static void kill_all(usec timeout, int sig) {
    // KillMode= decides who gets the first signal and who the last one
    bool cg = !strcmp(P.killmode, "control-group"), mixed = !strcmp(P.killmode, "mixed");
    if (!strcmp(P.killmode, "none")) return;
    if (cg) { cg_kill(sig, 0); if (P.sendhup) cg_kill(SIGHUP, 0); }
    if ((!cg || !cgdir[0]) && S.main > 0 && !main_done) { kill(S.main, sig); if (sig != SIGKILL) kill(S.main, SIGCONT); if (P.sendhup) kill(S.main, SIGHUP); }
    usec d = deadline_in(timeout);
    while ((S.main > 0 && !main_done) || (cg && cg_count() > 0)) {
        if (late(d)) {
            if (!P.sendkill) { say(4, "still running after the stop timeout, SendSIGKILL=no"); break; }
            say(4, "did not stop in time, sending signal %d", P.finalsig);
            S.result = "timeout";
            if (cg || mixed) cg_kill(P.finalsig, 0);
            if (S.main > 0 && !main_done) kill(S.main, P.finalsig);
            usec e = now() + 5000000;
            while (((S.main > 0 && !main_done) || ((cg || mixed) && cg_count() > 0)) && !late(e)) turn(now() + 50000);
            break;
        }
        usec step = now() + 50000;
        turn(cg && step < d ? step : d);
    }
    if (mixed && cg_count() > 0 && P.sendkill) { cg_kill(P.finalsig, 0); usec e = now() + 5000000; while (cg_count() > 0 && !late(e)) turn(now() + 20000); }
}

// Where the dispatcher hands a unit its messages. Unit names can be longer than a socket address.
static bool notify_address(const char *name, struct sockaddr_un *a) {
    *a = (struct sockaddr_un){.sun_family = AF_UNIX};
    if (strlen(name) < 80) snprintf(a->sun_path, sizeof a->sun_path, RUN "/notify/%s", name);
    else {
        uint64_t h = 5381;
        for (const char *c = name; *c; c++) h = h * 33 + (unsigned char)*c;
        snprintf(a->sun_path, sizeof a->sun_path, RUN "/notify/%016llx", (unsigned long long)h);
    }
    return access(a->sun_path, F_OK) == 0;
}

static bool open_notify(void) {
    bool want = !strncmp(P.type, "notify", 6) || P.watchdog || (strcmp(P.notify, "no") && strcmp(P.notify, "none"));
    if (!want) return true;
    if (notify_fd < 0) {
        mkdirs(RUN "/notify", 0700);
        struct sockaddr_un a;
        notify_address(unit, &a);
        snprintf(notify_path, sizeof notify_path, "%s", a.sun_path);
        unlink(notify_path);
        notify_fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
        if (notify_fd < 0 || bind(notify_fd, (void *)&a, sizeof a) < 0) { say(3, "notification socket: %m"); return false; }
    }
    set_env2("NOTIFY_SOCKET", "/run/systemd/notify");
    return true;
}

static struct { char *unit, *name; int fd; usec until; } kept[4 * MAXSTORE];
static int nkept;

static void forget(int i) {
    close(kept[i].fd); free(kept[i].unit); free(kept[i].name);
    kept[i] = kept[--nkept];
}

static void serve_stash(int s) {
    struct timeval limit = {5, 0};
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof limit);
    setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof limit);
    char head[320], name[300];
    int fd;
    if (recv_fd(s, head, sizeof head, &fd) <= 5 || head[4] != ' ') return;
    const char *who = head + 5;
    if (!strncmp(head, "take", 4)) {
        for (int i = 0; i < nkept; i++) if (!strcmp(kept[i].unit, who)) send_fd(s, kept[i].name, kept[i].fd);
        for (int i = nkept; i-- > 0;) if (!strcmp(kept[i].unit, who)) forget(i);
        return;
    }
    // systemd empties the store of a unit that stays stopped, unless FileDescriptorStorePreserve=yes
    usec until = !strncmp(head, "keep", 4) ? INF : now() + 10000000;
    while (recv_fd(s, name, sizeof name, &fd) > 0) {
        if (fd < 0) continue;
        if (nkept == (int)(sizeof kept / sizeof *kept)) { close(fd); continue; }
        kept[nkept].unit = must(strdup(who)); kept[nkept].name = must(strdup(name)); kept[nkept].fd = fd; kept[nkept++].until = until;
    }
}

// One socket for everybody, at the address systemd uses: AppArmor profiles allow no other. The sender's control group
// says which unit a message belongs to.
static int run_dispatcher(void) {
    struct sockaddr_un sa = {.sun_family = AF_UNIX, .sun_path = RUN "/stash"};
    struct rlimit many = {5 * MAXSTORE, 5 * MAXSTORE};
    setrlimit(RLIMIT_NOFILE, &many);
    signal(SIGPIPE, SIG_IGN);
    int store = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    unlink(sa.sun_path);
    if (store < 0 || bind(store, (void *)&sa, sizeof sa) < 0 || chmod(sa.sun_path, 0600) < 0 || listen(store, 64) < 0) { say(3, "%s: %m", sa.sun_path); return 1; }
    struct sockaddr_un a = {.sun_family = AF_UNIX, .sun_path = "/run/systemd/notify"};
    int one = 1, fd = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0), out = socket(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    unlink(a.sun_path);
    if (fd < 0 || out < 0 || bind(fd, (void *)&a, sizeof a) < 0 || chmod(a.sun_path, 0777) < 0 || setsockopt(fd, SOL_SOCKET, SO_PASSCRED, &one, sizeof one) < 0) {
        say(3, "%s: %m", a.sun_path);
        return 1;
    }
    write_ready();
    for (;;) {
        struct pollfd w[2] = {{fd, POLLIN, 0}, {store, POLLIN, 0}};
        bool expires = false;
        for (int i = nkept; i-- > 0;) if (kept[i].until <= now()) forget(i); else expires |= kept[i].until != INF;
        poll(w, 2, expires ? 1000 : -1);
        if (w[1].revents) {
            int s = accept4(store, NULL, NULL, SOCK_CLOEXEC);
            if (s >= 0) { serve_stash(s); close(s); }
        }
        if (!w[0].revents) continue;
        char b[8192 + 32], ctl[CMSG_SPACE(sizeof(struct ucred)) + CMSG_SPACE(sizeof(int) * 32)], fwd[CMSG_SPACE(sizeof(int) * 32)] = {0};
        struct iovec io = {b, 8192};
        struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = sizeof ctl};
        ssize_t n = recvmsg(fd, &m, MSG_CMSG_CLOEXEC);
        if (n < 0) { if (errno == EINTR || errno == EAGAIN) continue; return 1; }
        pid_t from = 0;
        int fds[32], nf = 0;
        for (struct cmsghdr *c = CMSG_FIRSTHDR(&m); c; c = CMSG_NXTHDR(&m, c)) {
            if (c->cmsg_type == SCM_CREDENTIALS) from = ((struct ucred *)CMSG_DATA(c))->pid;
            if (c->cmsg_type == SCM_RIGHTS) { nf = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int); memcpy(fds, CMSG_DATA(c), nf * sizeof(int)); }
        }
        char p[64], *save;
        snprintf(p, sizeof p, "/proc/%d/cgroup", from);
        char *t = read_file(p), *path = t ? strstr(t, "::/") : NULL;
        if (path) path[strcspn(path, "\n")] = 0;
        for (char *part = path ? strtok_r(path + 3, "/", &save) : NULL; part; part = strtok_r(NULL, "/", &save)) {
            struct sockaddr_un to;
            size_t len = strlen(part);
            if (len < 8 || strcmp(part + len - 8, ".service") || !notify_address(part, &to)) continue;
            char head[32];
            struct iovec o[2] = {{head, snprintf(head, sizeof head, "%d\n", from)}, {b, n}};
            struct msghdr s = {.msg_name = &to, .msg_namelen = sizeof to, .msg_iov = o, .msg_iovlen = 2};
            if (nf) {
                s.msg_control = fwd; s.msg_controllen = CMSG_SPACE(sizeof(int) * nf);
                struct cmsghdr *c = CMSG_FIRSTHDR(&s);
                c->cmsg_level = SOL_SOCKET; c->cmsg_type = SCM_RIGHTS; c->cmsg_len = CMSG_LEN(sizeof(int) * nf);
                memcpy(CMSG_DATA(c), fds, sizeof(int) * nf);
            }
            sendmsg(out, &s, MSG_NOSIGNAL | MSG_DONTWAIT);
            break;
        }
        free(t);
        for (int i = 0; i < nf; i++) close(fds[i]);
    }
}

// Listening sockets from the unit-exec of each socket unit. The connection stays open while the service runs.
static int holder[16], nholder;

static void take_sockets(void) {
    for (int i = 0; i < P.sockets.n && nholder < 16; i++) {
        struct sockaddr_un a = {.sun_family = AF_UNIX};
        if (snprintf(a.sun_path, sizeof a.sun_path, RUN "/sock/%s", P.sockets.v[i]) >= (int)sizeof a.sun_path) continue;
        int s = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
        if (s < 0 || connect(s, (void *)&a, sizeof a) < 0) { if (s >= 0) close(s); continue; }
        char name[256], ctl[CMSG_SPACE(sizeof(int) * MAXFD)];
        struct iovec io = {name, sizeof name - 1};
        struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = sizeof ctl};
        ssize_t n = recvmsg(s, &m, MSG_CMSG_CLOEXEC);
        if (n <= 0) { close(s); continue; }
        name[n] = 0;
        for (struct cmsghdr *c = CMSG_FIRSTHDR(&m); c; c = CMSG_NXTHDR(&m, c)) {
            if (c->cmsg_type != SCM_RIGHTS) continue;
            int k = (c->cmsg_len - CMSG_LEN(0)) / sizeof(int), *f = (int *)CMSG_DATA(c);
            for (int j = 0; j < k && nsock < MAXFD; j++) { sock_fds[nsock] = f[j]; sock_names[nsock++] = must(strdup(name)); }
        }
        holder[nholder++] = s;
    }
}

static int pam_quiet(int n, const struct pam_message **m, struct pam_response **r, void *x) { (void)n; (void)m; (void)r; (void)x; return PAM_CONV_ERR; }

static bool open_pam(void) {
    if (!P.pam || !uname_ || pamh) return true;
    static struct pam_conv conv = {pam_quiet, NULL};
    int r = pam_start(P.pam, uname_, &conv, &pamh);
    if (r == PAM_SUCCESS) {
        if (P.ttypath) pam_set_item(pamh, PAM_TTY, P.ttypath + (!strncmp(P.ttypath, "/dev/", 5) ? 5 : 0));
        for (int i = 0; i < env.n; i++) pam_putenv(pamh, env.v[i]);
        r = pam_acct_mgmt(pamh, PAM_SILENT);
        if (r == PAM_SUCCESS) { pam_setcred(pamh, PAM_ESTABLISH_CRED | PAM_SILENT); r = pam_open_session(pamh, PAM_SILENT); }
    }
    if (r != PAM_SUCCESS) { say(3, "PAM service %s: %s", P.pam, pam_strerror(pamh, r)); return false; }
    char **e = pam_getenvlist(pamh);
    for (int i = 0; e && e[i]; i++) set_env(e[i]);
    return true;
}

static void close_pam(void) {
    if (!pamh) return;
    pam_close_session(pamh, PAM_SILENT);
    pam_setcred(pamh, PAM_DELETE_CRED | PAM_SILENT);
    pam_end(pamh, PAM_SUCCESS);
    pamh = NULL;
}

static bool prepare(void) {
    if (!find_user()) { S.result = "resources"; return false; }
    base_env();
    if (nholder == 0) take_sockets();
    cg_make(uid, gid);
    if (!make_dirs() || !make_creds() || !user_env() || !open_notify() || !open_pam()) { S.result = "resources"; return false; }
    if (P.ptmp && !private_tmp[0]) {
        strcpy(private_tmp, "/tmp/taoci-private.XXXXXX");
        char p[PATH_MAX];
        if (!mkdtemp(private_tmp)) { say(3, "private /tmp: %m"); private_tmp[0] = 0; S.result = "resources"; return false; }
        mode_t o = umask(0);
        snprintf(p, sizeof p, "%s/tmp", private_tmp); mkdir(p, 01777);
        snprintf(p, sizeof p, "%s/var", private_tmp); mkdir(p, 01777);
        umask(o);
    }
    return true;
}

static void cleanup(bool restarting) {
    if (!restarting) {
        if (private_tmp[0]) { remove_tree(private_tmp); private_tmp[0] = 0; }
        if (notify_fd >= 0) { unlink(notify_path); close(notify_fd); notify_fd = -1; }
        close_pam();
        if (P.dynamicuser) { char p[64]; snprintf(p, sizeof p, RUN "/dynamic/%u", uid); unlink(p); }
    }
    if (creddir[0]) remove_tree(creddir);
    drop_dirs(restarting);
    if (P.pidfile) unlink(P.pidfile);
    if (cgdir[0] && cg_count() == 0 && !restarting) rm_tree(cgdir);
}

static void exit_env(void) {
    set_env2("SERVICE_RESULT", S.result);
    if (!S.main_exit) return;
    char b[16];
    set_env2("EXIT_CODE", S.code == CLD_EXITED ? "exited" : S.code == CLD_DUMPED ? "dumped" : "killed");
    if (S.code == CLD_EXITED) snprintf(b, sizeof b, "%d", S.status); else snprintf(b, sizeof b, "%s", sigabbrev_np(S.status) ? sigabbrev_np(S.status) : "?");
    set_env2("EXIT_STATUS", b);
}

static void wait_booted(usec limit) {
    usec d = now() + limit;
    while (access(RUN "/booted", F_OK) && now() < d) usleep(50000);
}

// On shutdown, dinit stops everything that is only ordered and not dependent at once. Hold back until the units that
// started after this one are gone, like systemd does.
static void stop_in_order(void) {
    if (access(RUN "/shutting-down", F_OK)) return;
    usec d = now() + 90000000;
    for (int i = 0; i < P.stopafter.n; i++)
        while ((unit_state(P.stopafter.v[i], "active") || unit_state(P.stopafter.v[i], "deactivating") || unit_state(P.stopafter.v[i], "activating") || unit_state(P.stopafter.v[i], "reloading")) && now() < d) {
            // a unit whose supervisor is gone will not change its state any more
            char p[PATH_MAX]; int pid = 0;
            snprintf(p, sizeof p, RUN "/state/%s", P.stopafter.v[i]);
            char *t = read_file(p), *s = t ? strstr(t, "SupervisorPID=") : NULL;
            if (s) pid = atoi(s + 14);
            free(t);
            if (pid && kill(pid, 0) < 0) break;
            usleep(20000);
        }
}

static void before_start(void) {
    // dinit stops a dependency again once nobody needs it, systemd leaves it running. One that has already finished must
    // not be asked for, it would run a second time.
    for (int i = 0; i < P.hold.n; i++) {
        char u[300], d[300];
        if (sscanf(P.hold.v[i], "%299s %299s", u, d) == 2 && unit_state(u, "active")) dinitctl(false, "--no-wait", "start", d);
    }
    // Wants= without After=: started along with us. During the boot, dinit has already queued those.
    bool booted = access(RUN "/booted", F_OK) == 0;
    char *boot = booted ? NULL : read_file(RUN "/bootset");
    for (int i = 0; i < P.pull.n; i++) {
        char u[300], d[300], line[310];
        if (sscanf(P.pull.v[i], "%299s %299s", u, d) != 2) continue;
        snprintf(line, sizeof line, "%s\n", u);
        char *hit = boot ? strstr(boot, line) : NULL;
        if (hit && (hit == boot || hit[-1] == '\n')) continue;
        if (!unit_state(u, "active") && !unit_state(u, "activating")) dinitctl(false, "--no-wait", "start", d);
    }
    free(boot);
    for (int i = 0; i < P.conflict.n; i++) {
        char u[300], d[300];
        if (sscanf(P.conflict.v[i], "%299s %299s", u, d) == 2 && (unit_state(u, "active") || unit_state(u, "activating") || unit_state(u, "reloading"))) {
            say(6, "stopping %s, which conflicts with this unit", u);
            dinitctl(true, "stop", "--force", d);
        }
    }
}

// Refusal, requisites, conditions. Returns 0 to go on, 1 failed, 2 skipped.
static int admit(void) {
    char why[512];
    if (P.refuse) { say(3, "not started, this unit cannot run under dinit: %s", P.refuse); S.result = "refused"; return 1; }
    for (int i = 0; i < P.requisite.n; i++)
        if (!unit_state(P.requisite.v[i], "active")) { say(3, "%s is not active, which Requisite= asks for", P.requisite.v[i]); S.result = "dependency"; return 1; }
    if (!conditions('c', why, sizeof why)) { say(6, "skipped, condition not met: %s", why); S.condition = false; return 2; }
    if (!conditions('a', why, sizeof why)) { say(3, "assertion failed: %s", why); S.result = "assert"; return 1; }
    return 0;
}

static void fresh(void) {
    S.main = 0; S.code = S.status = 0; S.main_start = S.main_exit = 0; S.result = "success"; S.text[0] = 0;
    is_ready = got_ready = main_done = watchdog_hit = reloading = false;
    watchdog_at = INF; extend_until = 0;
}

// Runs the start half. Returns 0 when started, 1 on failure, 2 when skipped by ExecCondition, 3 when told to stop.
static int start_half(void) {
    usec d = deadline_in(P.tstart);
    int st = 0, r;
    save_state("activating", "start-pre");
    if (!prepare()) return 1;
    r = phase('c', d, true, &st);
    if (r == 1 && WIFEXITED(st) && WEXITSTATUS(st) < 255) { say(6, "skipped by ExecCondition"); S.result = "exec-condition"; S.condition = false; return 2; }
    if (r) goto bad;
    if ((r = phase('p', d, true, NULL))) goto bad;
    save_state("activating", "start");
    S.main_start = wall();
    bool oneshot = !strcmp(P.type, "oneshot"), forking = !strcmp(P.type, "forking");
    if (oneshot) {
        if ((r = phase('s', d, true, NULL))) goto bad;
        S.main_exit = wall();
    } else if (forking) {
        if ((r = phase('s', d, true, NULL))) goto bad;
        while (P.pidfile && !(S.main = read_pidfile()) && cg_count() > 0 && !late(d) && !stopping) turn(now() + 20000);
        if (!S.main) { struct guess g = {0}; if (cgdir[0]) each_pid(cgdir, guess_one, &g, true); if (g.n == 1) S.main = g.pid; }
        if (P.pidfile && !S.main) { say(3, "%s names no process of this unit", P.pidfile); S.result = "protocol"; return 1; }
    } else {
        command *c = NULL;
        for (int i = 0; i < P.ncmd; i++) if (P.cmd[i].phase == 's') c = &P.cmd[i];
        if (!c) return 1;
        bool idle = !strcmp(P.type, "idle"), ran = true;
        if (idle) { write_ready(); wait_booted(5000000); }     // like systemd: keeps the login prompt out of the boot messages
        main_done = false;
        S.main = spawn(c, true, &ran);
        watchdog_at = P.watchdog ? now() + P.watchdog : INF;
        save_state("activating", "start");
        if (!ran && !strcmp(P.type, "exec")) { S.result = "exec-command"; }
        pid_t waiter = 0;
        if (!strcmp(P.type, "dbus")) {
            waiter = fork();
            if (waiter == 0) { prctl(PR_SET_PDEATHSIG, SIGKILL); if (sfd >= 0) close(sfd); _exit(bus_name_waiter() ? 0 : 1); }
            ctl_pid = waiter; ctl_done = false;
        }
        while (!strncmp(P.type, "notify", 6) || waiter) {
            if (waiter ? ctl_done : got_ready) break;
            if (main_done) {     // READY=1 may still be waiting in the socket
                if (notify_fd >= 0) on_notify();
                if (!waiter && got_ready) break;
                S.result = "protocol";
                say(3, "stopped before it was ready");
                break;
            }
            if (stopping || late(d)) break;
            turn(d > extend_until ? d : extend_until);
        }
        if (waiter && !ctl_done) { kill(waiter, SIGKILL); while (!ctl_done) turn(now() + 100000); ctl_pid = 0; r = 1; }
        ctl_pid = 0;
        if (stopping) return 3;
        if (!main_done && ((!strncmp(P.type, "notify", 6) && !got_ready) || r)) { say(3, "timed out while starting"); S.result = "timeout"; return 1; }
        if (main_done && !clean(main_status)) return 1;
        if (main_done && strcmp(S.result, "success")) return 1;
    }
    if (S.main) { char b[16]; snprintf(b, sizeof b, "%d", S.main); set_env2("MAINPID", b); }
    if ((r = phase('P', d, true, NULL))) goto bad;
    return 0;
bad:
    if (r == 2) S.result = "timeout"; else if (r == 1) S.result = S.code && S.code != CLD_EXITED ? "signal" : "exit-code";
    return r == 3 ? 3 : 1;
}

static void stop_half(bool run_stop) {
    save_state("deactivating", "stop");
    usec d = deadline_in(P.tstop);
    if (run_stop) phase('x', d, false, NULL);
    save_state("deactivating", "stop-sigterm");
    kill_all(watchdog_hit ? P.tabort : P.tstop, watchdog_hit ? P.watchdogsig : P.killsig);
    if (main_done) {
        S.code = WIFEXITED(main_status) ? CLD_EXITED : WCOREDUMP(main_status) ? CLD_DUMPED : CLD_KILLED;
        S.status = WIFEXITED(main_status) ? WEXITSTATUS(main_status) : WTERMSIG(main_status);
    }
    exit_env();
    save_state("deactivating", "stop-post");
    phase('X', deadline_in(P.tstop), false, NULL);
    if (!strcmp(P.killmode, "control-group") && cg_count() > 0) { cg_kill(SIGKILL, 0); usec e = now() + 2000000; while (cg_count() > 0 && !late(e)) turn(now() + 20000); }
}

static bool wants_restart(int st, bool failed, bool timed_out) {
    if (stopping) return false;
    if (in_list(&P.norestart, st)) return false;
    if (in_list(&P.forcerestart, st)) return true;
    const char *r = P.restart;
    bool sig = !failed ? false : WIFSIGNALED(st) || WCOREDUMP(st);
    if (!strcmp(r, "always")) return true;
    if (!strcmp(r, "on-success")) return !failed;
    if (!strcmp(r, "on-failure")) return failed;
    if (!strcmp(r, "on-abnormal")) return failed && (sig || timed_out || watchdog_hit);
    if (!strcmp(r, "on-abort")) return failed && sig && !timed_out && !watchdog_hit;
    if (!strcmp(r, "on-watchdog")) return watchdog_hit;
    return false;
}

static void do_reload(void) {
    reload_wanted = false;
    char was[32];
    snprintf(was, sizeof was, "%s", S.sub);
    save_state("reloading", "reload");
    if (!strcmp(P.type, "notify-reload") && S.main > 0) { reloading = true; got_ready = false; kill(S.main, P.reloadsig); }
    usec d = deadline_in(P.tstart);
    int r = phase('r', d, true, NULL);
    while (reloading && !main_done && !stopping && !late(d)) turn(d);
    if (r == 1) say(3, "reload failed");
    reloading = false;
    save_state("active", !strcmp(was, "exited") ? "exited" : "running");
}

static int run_service(void) {
    usec starts[64];
    int ns = 0;
    bool first = true;
    prctl(PR_SET_CHILD_SUBREAPER, 1);
    before_start();
    for (;;) {
        fresh();
        if (P.burst > 0 && P.burst_interval && !first) {
            int k = 0;
            for (int i = 0; i < ns; i++) if (P.burst_interval == INF || starts[i] + P.burst_interval > now()) starts[k++] = starts[i];
            ns = k;
            if (ns >= P.burst) { say(3, "restarted too often, giving up"); S.result = "start-limit-hit"; break; }
        }
        if (ns < 64) starts[ns++] = now();
        int a = admit();
        if (a == 2) { save_state("inactive", "dead"); write_ready(); return 0; }
        if (a == 1) { save_state("failed", "failed"); start_units(&P.onfailure); return 1; }
        int r = start_half();
        bool failed = r == 1, timed_out = !strcmp(S.result, "timeout");
        if (r == 2) { stop_half(false); cleanup(false); save_state("inactive", "dead"); write_ready(); return 0; }
        if (r == 0) {
            bool oneshot = !strcmp(P.type, "oneshot");
            if (oneshot) { save_state(P.remain ? "active" : "inactive", P.remain ? "exited" : "dead"); }
            else save_state("active", main_done ? "exited" : "running");
            write_ready();
            is_ready = true;
            usec end = deadline_in(P.runtimemax);
            bool group = !S.main && !oneshot;       // forking without a known main process: alive while the group has members
            while (!oneshot && !stopping) {
                if (main_done && S.main && !P.remain) break;
                if (group && !P.remain && cg_count() == 0) break;
                if (main_done && P.remain && strcmp(S.sub, "exited")) save_state("active", "exited");
                if (reload_wanted) do_reload();
                if (now() >= watchdog_at && !main_done) { say(3, "watchdog timeout, no WATCHDOG=1 in time"); watchdog_hit = true; S.result = "watchdog"; break; }
                if (now() >= end) { say(4, "ran longer than RuntimeMaxSec"); S.result = "timeout"; timed_out = true; break; }
                usec step = group ? now() + 500000 : INF;
                turn(step < end ? step : end);
            }
            if (oneshot && P.remain) while (!stopping) { if (reload_wanted) do_reload(); turn(INF); }
            if (stopping) stop_in_order();
            if (main_done && !clean(main_status)) { failed = true; if (!strcmp(S.result, "success")) S.result = WIFEXITED(main_status) ? "exit-code" : WCOREDUMP(main_status) ? "core-dump" : "signal"; }
            failed |= watchdog_hit || timed_out;
            // ExecStop runs for a unit that had started, whichever way it ends
            stop_half(true);
        } else stop_half(false);
        int st = main_done ? main_status : S.code == CLD_EXITED ? W_EXITCODE(S.status, 0) : S.code ? S.status : 0;
        if (failed && !strcmp(S.result, "success")) S.result = "exit-code";
        if (stopping && r == 3) failed = false;
        bool again = wants_restart(st, failed, timed_out);
        cleanup(again);
        if (failed && main_done) say(4, "failed with result '%s', status %d", S.result, S.status);
        if (!again) {
            save_state(failed && !stopping ? "failed" : "inactive", failed && !stopping ? "failed" : "dead");
            cleanup(false);
            if (failed && !stopping) { start_units(&P.onfailure); return 1; }
            if (!stopping) start_units(&P.onsuccess);
            write_ready();
            return 0;
        }
        S.restarts++;
        save_state("activating", "auto-restart");
        S.main = 0;
        usec d = deadline_in(P.restartsec);
        while (!stopping && now() < d) turn(d);
        if (stopping) { cleanup(false); save_state("inactive", "dead"); return 0; }
        first = false;
    }
    cleanup(false);
    save_state("failed", "failed");
    start_units(&P.onfailure);
    return 1;
}

// ---------------------------------------------------------------- mounts, swap, devices

static int run_prog(usec limit, char *const argv[]) {
    pid_t pid = fork();
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        int j = journal_stream(4);
        dup2(open("/dev/null", O_RDONLY), 0); dup2(j, 1); dup2(j, 2);
        execv(argv[0], argv);
        _exit(127);
    }
    usec d = deadline_in(limit);
    int st;
    for (;;) {
        pid_t r = waitpid(pid, &st, WNOHANG);
        if (r == pid) return WIFEXITED(st) ? WEXITSTATUS(st) : 128;
        if (now() >= d) { kill(pid, SIGKILL); waitpid(pid, &st, 0); return 124; }
        usleep(5000);
    }
}

static bool in_options(const char *all, const char *want) {
    size_t n = strlen(want);
    for (const char *c = all; c; c = strchr(c, ',') ? strchr(c, ',') + 1 : NULL) if (!strncmp(c, want, n) && (!c[n] || c[n] == ',')) return true;
    return false;
}

static int start_other(void) {
    if (!strcmp(P.kind, "target")) return 0;
    if (!strcmp(P.kind, "watch")) {
        char p[PATH_MAX];
        mkdirs(RUN "/watch", 0755);
        snprintf(p, sizeof p, RUN "/watch/%s", unit);
        int fd = open(p, O_CREAT | O_WRONLY | O_TRUNC | O_CLOEXEC, 0644);
        if (fd >= 0) close(fd);
        return fd < 0;
    }
    if (!strcmp(P.kind, "device")) {
        // sys-subsystem-... names are paths below /sys, everything else is a device node
        usec d = deadline_in(P.tstart);
        while (access(P.what, F_OK)) {
            if (now() >= d) { say(3, "%s did not appear in time", P.what); S.result = "timeout"; return 1; }
            usleep(20000);
        }
        if (!strncmp(P.what, "/dev/", 5)) run_quiet((char *[]){"/usr/bin/udevadm", "wait", "--initialized=yes", "--timeout=10", P.what, NULL});
        return 0;
    }
    if (!strcmp(P.kind, "swap")) {
        return run_prog(P.tstart, *P.options ? (char *[]){"/usr/sbin/swapon", "-o", P.options, P.what, NULL} : (char *[]){"/usr/sbin/swapon", P.what, NULL});
    }
    if (is_mount(P.where)) return 0;     // the initramfs or the first stage did it already
    mkdirs(P.where, P.dirmode);
    list a = {0};
    push(&a, "/usr/bin/mount"); push(&a, P.what); push(&a, P.where);
    if (*P.fstype) { push(&a, "-t"); push(&a, P.fstype); }
    if (*P.options) { push(&a, "-o"); push(&a, P.options); }
    int r = run_prog(P.tstart, a.v);
    if (r && in_options(P.options, "nofail")) say(4, "could not be mounted");
    return r;
}

static int stop_other(void) {
    if (!strcmp(P.kind, "watch")) { char p[PATH_MAX]; snprintf(p, sizeof p, RUN "/watch/%s", unit); unlink(p); return 0; }
    if (!strcmp(P.kind, "swap")) return swapoff(P.what) < 0 && errno != EINVAL && errno != ENOENT;
    if (!strcmp(P.kind, "mount")) {
        if (!is_mount(P.where) || !strcmp(P.where, "/") || !strcmp(P.where, "/usr")) return 0;
        for (int i = 0; i < (access(RUN "/shutting-down", F_OK) ? 50 : 10); i++) { if (umount2(P.where, UMOUNT_NOFOLLOW) == 0 || errno == EINVAL) return 0; if (errno != EBUSY) break; usleep(100000); }
        if (access(RUN "/shutting-down", F_OK) == 0) return 0;      // dinit unmounts what is left after the last process
        say(3, "could not unmount %s: %m", P.where);
        return 1;
    }
    return 0;
}

// ---------------------------------------------------------------- socket units

static int listen_on(const char *spec) {
    char kind[16], addr[PATH_MAX];
    if (sscanf(spec, "%15s %4095[^\n]", kind, addr) != 2) return -1;
    int one = 1, type = !strcmp(kind, "stream") ? SOCK_STREAM : !strcmp(kind, "dgram") ? SOCK_DGRAM : SOCK_SEQPACKET, fd = -1;
    struct passwd *pw = P.user ? getpwnam(P.user) : NULL;
    struct group *gr = P.group ? getgrnam(P.group) : NULL;
    if ((P.user && !pw && !isdigit((unsigned char)*P.user)) || (P.group && !gr && !isdigit((unsigned char)*P.group))) { say(3, "unknown SocketUser or SocketGroup"); return -1; }
    uid_t u = pw ? pw->pw_uid : P.user ? (uid_t)atoi(P.user) : 0;
    gid_t g = gr ? gr->gr_gid : P.group ? (gid_t)atoi(P.group) : pw ? pw->pw_gid : 0;
    if (addr[0] == '/') { char *up = strdup(addr); *strrchr(up, '/') = 0; if (*up) mkdirs(up, P.dirmode); free(up); }
    if (!strcmp(kind, "fifo")) {
        if (mkfifo(addr, P.mode) < 0 && errno != EEXIST) return -1;
        if (chmod(addr, P.mode) < 0 || chown(addr, u, g) < 0) return -1;
        return open(addr, O_RDWR | O_NONBLOCK | O_CLOEXEC);
    }
    if (!strcmp(kind, "special")) return open(addr, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (!strcmp(kind, "netlink")) {
        static const struct { const char *n; int p; } f[] = {{"route", 0}, {"firewall", 3}, {"inet-diag", 4}, {"nflog", 5}, {"xfrm", 6}, {"selinux", 7}, {"iscsi", 8}, {"audit", 9},
            {"fib-lookup", 10}, {"netfilter", 12}, {"ip6-fw", 13}, {"dnrtmsg", 14}, {"kobject-uevent", 15}, {"generic", 16}, {"scsitransport", 18}, {"rdma", 20}};
        char fam[32]; unsigned grp = 0;
        sscanf(addr, "%31s %u", fam, &grp);
        for (size_t i = 0; i < sizeof f / sizeof *f; i++)
            if (!strcmp(f[i].n, fam)) {
                struct sockaddr_nl n = {.nl_family = AF_NETLINK, .nl_groups = grp};
                fd = socket(AF_NETLINK, SOCK_RAW | SOCK_CLOEXEC | SOCK_NONBLOCK, f[i].p);
                if (fd >= 0 && bind(fd, (void *)&n, sizeof n) < 0) { close(fd); return -1; }
            }
        goto options;
    }
    union { struct sockaddr sa; struct sockaddr_un un; struct sockaddr_in in; struct sockaddr_in6 in6; } a = {0};
    socklen_t len;
    if (addr[0] == '/' || addr[0] == '@') {
        size_t n = strlen(addr);
        if (n >= sizeof a.un.sun_path) { errno = ENAMETOOLONG; return -1; }
        a.un.sun_family = AF_UNIX;
        memcpy(a.un.sun_path, addr, n);
        if (addr[0] == '@') a.un.sun_path[0] = 0;
        len = offsetof(struct sockaddr_un, sun_path) + n + (addr[0] == '/');
        struct stat st;
        if (addr[0] == '/' && lstat(addr, &st) == 0 && S_ISSOCK(st.st_mode)) unlink(addr);
    } else {
        char *colon = strrchr(addr, ':');
        int port = atoi(colon ? colon + 1 : addr);
        if (port <= 0 || port > 65535) { errno = EINVAL; return -1; }
        if (colon) *colon = 0;
        if (colon && addr[0] == '[') { memmove(addr, addr + 1, strlen(addr)); addr[strcspn(addr, "]")] = 0; }
        if (colon && inet_pton(AF_INET, addr, &a.in.sin_addr) == 1) { a.in.sin_family = AF_INET; a.in.sin_port = htons(port); len = sizeof a.in; }
        else {
            a.in6.sin6_family = AF_INET6; a.in6.sin6_port = htons(port); len = sizeof a.in6;
            if (colon && inet_pton(AF_INET6, addr, &a.in6.sin6_addr) != 1) { errno = EINVAL; return -1; }
            if (!colon && access("/proc/net/if_inet6", F_OK)) { a = (typeof(a)){0}; a.in.sin_family = AF_INET; a.in.sin_port = htons(port); len = sizeof a.in; }
        }
    }
    fd = socket(a.sa.sa_family, type | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) return -1;
    if (a.sa.sa_family != AF_UNIX) setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    if (a.sa.sa_family == AF_INET6 && P.v6only && strcmp(P.v6only, "default")) { int v = !strcmp(P.v6only, "ipv6-only"); setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &v, sizeof v); }
    #define OPT(o) for (int i = 0; i < P.sockopt.n; i++) if (!strcmp(P.sockopt.v[i], o))
    OPT("ReusePort") setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
    OPT("FreeBind") setsockopt(fd, IPPROTO_IP, IP_FREEBIND, &one, sizeof one);
    mode_t old = umask(~P.mode & 0777);
    int r = bind(fd, &a.sa, len);
    int e = errno;
    umask(old);
    if (r < 0) { close(fd); errno = e; return -1; }
    if (addr[0] == '/' && (chmod(addr, P.mode) < 0 || chown(addr, u, g) < 0)) { close(fd); return -1; }
    if (type != SOCK_DGRAM && listen(fd, P.backlog) < 0) { close(fd); return -1; }
    OPT("NoDelay") if (a.sa.sa_family != AF_UNIX) setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
options:
    if (fd < 0) return -1;
    OPT("PassCredentials") setsockopt(fd, SOL_SOCKET, SO_PASSCRED, &one, sizeof one);
    OPT("KeepAlive") setsockopt(fd, SOL_SOCKET, SO_KEEPALIVE, &one, sizeof one);
    for (int i = 0; i < P.sockbuf.n; i++) {
        char k[32]; int v;
        if (sscanf(P.sockbuf.v[i], "%31s %d", k, &v) == 2) setsockopt(fd, SOL_SOCKET, *k == 'R' ? SO_RCVBUFFORCE : SO_SNDBUFFORCE, &v, sizeof v);
    }
    return fd;
}

static void accept_one(int l, const char *plan) {
    static unsigned long serial;
    int c = accept4(l, NULL, NULL, SOCK_CLOEXEC);
    if (c < 0) return;
    char inst[96];
    struct ucred u = {0};
    socklen_t n = sizeof u;
    getsockopt(c, SOL_SOCKET, SO_PEERCRED, &u, &n);
    snprintf(inst, sizeof inst, "%lu-%d-%u", serial++, u.pid, u.uid);
    pid_t pid = fork();
    if (pid == 0) {
        sigset_t none;
        sigemptyset(&none);
        sigprocmask(SIG_SETMASK, &none, NULL);
        setsid();
        if (c == 3) fcntl(3, F_SETFD, 0); else dup2(c, 3);
        close_range(4, ~0u, 0);
        execl("/proc/self/exe", "unit-exec", "once", plan, inst, NULL);
        _exit(127);
    }
    close(c);
}

static int run_socket(void) {
    int fds[MAXFD], n = 0, users[64], nu = 0;
    int a = admit();
    if (a == 2) { save_state("inactive", "dead"); write_ready(); return 0; }
    if (a == 1) { save_state("failed", "failed"); return 1; }
    before_start();
    for (int i = 0; i < P.listen.n && n < MAXFD; i++) {
        fds[n] = listen_on(P.listen.v[i]);
        if (fds[n] < 0) { say(3, "could not listen on %s: %m", P.listen.v[i]); S.result = "resources"; save_state("failed", "failed"); start_units(&P.onfailure); return 1; }
        n++;
    }
    for (int i = 0; i < P.symlink.n; i++) {
        char *to = strchr(P.listen.v[0], ' ') + 1;
        char *up = must(strdup(P.symlink.v[i]));
        *strrchr(up, '/') = 0;
        if (*up) mkdirs(up, 0755);
        free(up);
        unlink(P.symlink.v[i]);
        if (symlink(to, P.symlink.v[i]) < 0) say(4, "symlink %s: %m", P.symlink.v[i]);
    }
    struct sockaddr_un un = {.sun_family = AF_UNIX};
    mkdirs(RUN "/sock", 0700);
    if (snprintf(un.sun_path, sizeof un.sun_path, RUN "/sock/%s", unit) >= (int)sizeof un.sun_path) { say(3, "unit name too long"); return 1; }
    unlink(un.sun_path);
    int hand = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (hand < 0 || bind(hand, (void *)&un, sizeof un) < 0 || listen(hand, 16) < 0) { say(3, "hand-over socket: %m"); return 1; }
    save_state("active", "listening");
    write_ready();
    usec quiet = 0, hits[20] = {0};     // no second trigger until the service had time to take the sockets
    int h = 0;
    bool dead = false;
    while (!stopping) {
        struct pollfd p[2 + 64 + MAXFD];
        int np = 0;
        p[np++] = (struct pollfd){sfd, POLLIN, 0};
        p[np++] = (struct pollfd){hand, POLLIN, 0};
        for (int i = 0; i < nu; i++) p[np++] = (struct pollfd){users[i], POLLIN, 0};
        int base = np;
        bool watch = !dead && (P.accept || (nu == 0 && now() >= quiet));
        for (int i = 0; watch && i < n; i++) p[np++] = (struct pollfd){fds[i], POLLIN, 0};
        poll(p, np, !watch && nu == 0 && !dead ? 200 : -1);
        if (p[0].revents) on_signal();
        while (waitpid(-1, NULL, WNOHANG) > 0);
        for (int i = nu - 1; i >= 0; i--)
            if (p[2 + i].revents) {     // the service is gone
                close(users[i]);
                users[i] = users[--nu];
                save_state("active", nu ? "running" : "listening");
            }
        if (p[1].revents && nu < 64) {
            int c = accept4(hand, NULL, NULL, SOCK_CLOEXEC);
            if (c >= 0) {
                char ctl[CMSG_SPACE(sizeof(int) * MAXFD)] = {0};
                struct iovec io = {P.fdname, strlen(P.fdname)};
                struct msghdr m = {.msg_iov = &io, .msg_iovlen = 1, .msg_control = ctl, .msg_controllen = CMSG_SPACE(sizeof(int) * n)};
                struct cmsghdr *cm = CMSG_FIRSTHDR(&m);
                cm->cmsg_level = SOL_SOCKET; cm->cmsg_type = SCM_RIGHTS; cm->cmsg_len = CMSG_LEN(sizeof(int) * n);
                memcpy(CMSG_DATA(cm), fds, sizeof(int) * n);
                if (sendmsg(c, &m, MSG_NOSIGNAL) < 0) close(c);
                else { users[nu++] = c; save_state("active", "running"); }
            }
        }
        for (int i = base; watch && i < np; i++) {
            if (!p[i].revents) continue;
            if (P.accept) { accept_one(p[i].fd, P.service); continue; }
            if (nu) break;
            if (hits[h] && now() - hits[h] < 2000000) { say(3, "triggered too often, not listening any more"); S.result = "trigger-limit-hit"; save_state("failed", "failed"); dead = true; break; }
            hits[h] = now(); h = (h + 1) % 20;
            quiet = now() + 2000000;
            dinitctl(false, "--no-wait", "start", P.dservice);
            break;
        }
    }
    save_state("deactivating", "stop-pre");
    stop_in_order();
    unlink(un.sun_path);
    for (int i = 0; i < P.listen.n; i++) OPT("RemoveOnStop") { char *p = strchr(P.listen.v[i], ' ') + 1; if (*p == '/') unlink(p); break; }
    save_state("inactive", "dead");
    return 0;
}

// ---------------------------------------------------------------- entry points

static int scripted_start(void) {
    before_start();
    int a = admit();
    if (a == 2) { save_state("inactive", "dead"); return 0; }
    if (a == 1) { save_state("failed", "failed"); start_units(&P.onfailure); return 1; }
    if (!P.ncmd || strcmp(P.kind, "service")) {
        save_state("activating", "start");
        int r = strcmp(P.kind, "service") ? start_other() : 0;
        const char *sub = !strcmp(P.kind, "mount") ? "mounted" : !strcmp(P.kind, "device") ? "plugged" : !strcmp(P.kind, "watch") ? "waiting" : "active";
        if (r) { if (!strcmp(S.result, "success")) S.result = "exit-code"; save_state("failed", "failed"); start_units(&P.onfailure); }
        else save_state("active", sub);
        return r != 0;
    }
    prctl(PR_SET_CHILD_SUBREAPER, 1);
    for (int tries = 0;; tries++) {
        fresh();
        int r = start_half();
        if (r == 0) { save_state("active", "exited"); if (creddir[0]) remove_tree(creddir); return 0; }
        bool failed = r == 1;
        int st = S.code == CLD_EXITED ? W_EXITCODE(S.status, 0) : S.status;
        stop_half(false);
        bool again = failed && wants_restart(st, true, !strcmp(S.result, "timeout")) && (P.burst <= 0 || tries + 1 < P.burst);
        cleanup(again);
        if (again) { S.restarts++; save_state("activating", "auto-restart"); usec d = deadline_in(P.restartsec); while (!stopping && now() < d) turn(d); if (!stopping) continue; }
        save_state(failed ? "failed" : "inactive", failed ? "failed" : "dead");
        if (failed) start_units(&P.onfailure);
        return failed;
    }
}

static int scripted_stop(void) {
    char path[PATH_MAX];
    snprintf(path, sizeof path, RUN "/state/%s", unit);
    char *t = read_file(path);
    bool ran = t && !strncmp(t, "ActiveState=active\n", 19);
    free(t);
    save_state("deactivating", "stop");
    if (ran) {
        stop_in_order();
        if (strcmp(P.kind, "service")) {
            int r = stop_other();
            if (r) { save_state("active", "mounted"); return 1; }
        } else if (P.ncmd) {
            find_user();
            base_env();
            user_env();
            snprintf(cgdir, sizeof cgdir, CG "/%s", P.cgroup ? P.cgroup : "");
            if (!P.cgroup || !cg_make(uid, gid)) cgdir[0] = 0;
            stop_half(true);
            cleanup(false);
        }
    }
    save_state("inactive", "dead");
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "booted")) {
        int fd = open(RUN "/booted", O_CREAT | O_WRONLY | O_CLOEXEC, 0644);
        return fd < 0;
    }
    if (argc == 2 && !strcmp(argv[1], "notify")) {
        const char *f = getenv("TAOCI_READY_FD");
        if (f) ready_fd = atoi(f);
        return run_dispatcher();
    }
    if (argc < 3 || (strcmp(argv[1], "run") && strcmp(argv[1], "start") && strcmp(argv[1], "stop") && strcmp(argv[1], "once"))) {
        fprintf(stderr, "usage: unit-exec run|start|stop UNIT, unit-exec once TEMPLATE INSTANCE, unit-exec booted\n");
        return 2;
    }
    snprintf(unit, sizeof unit, "%s", argv[2]);
    bool once = !strcmp(argv[1], "once");
    const char *r = getenv("TAOCI_READY_FD");
    if (r) { ready_fd = atoi(r); fcntl(ready_fd, F_SETFD, FD_CLOEXEC); unsetenv("TAOCI_READY_FD"); }
    mkdirs(RUN "/state", 0755);
    if (once) conn_fd = 3, fcntl(3, F_SETFD, FD_CLOEXEC);
    if (!load_plan(argv[2], once ? argv[3] : NULL)) return 1;
    sigset_t s;
    sigemptyset(&s);
    sigaddset(&s, SIGTERM); sigaddset(&s, SIGINT); sigaddset(&s, SIGHUP); sigaddset(&s, SIGCHLD);
    sigprocmask(SIG_BLOCK, &s, NULL);
    signal(SIGPIPE, SIG_IGN);
    sfd = signalfd(-1, &s, SFD_CLOEXEC | SFD_NONBLOCK);
    scripted = !strcmp(argv[1], "start") || !strcmp(argv[1], "stop");
    if (!strcmp(argv[1], "start")) return scripted_start();
    if (!strcmp(argv[1], "stop")) return scripted_stop();
    if (!strcmp(P.kind, "socket")) return run_socket();
    if (P.refuse && strcmp(P.kind, "service")) { admit(); save_state("failed", "failed"); return 1; }
    stash_take();
    int rc = run_service();
    stash_put();
    if (once) { char p[PATH_MAX]; snprintf(p, sizeof p, RUN "/state/%s", unit); unlink(p); }
    return rc;
}
