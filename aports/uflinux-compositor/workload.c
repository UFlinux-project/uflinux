// SPDX-License-Identifier: GPL-3.0-only
// Unprivileged, exec-only desktop launcher. Placement is always best effort.
#define _GNU_SOURCE
#include "workload.h"

static int session_dir(void)
{
    FILE *f = fopen("/proc/self/cgroup", "re");
    if (!f) return -1;
    char line[256];
    int fd = -1;
    while (fgets(line, sizeof(line), f)) {
        if (strncmp(line, "0::/", 4)) continue;
        const char *role = uf_workload(line + 3);
        if (!role) break;
        char path[272];
        snprintf(path, sizeof(path), CGROOT "%.*s", (int)(role - (line + 3)), line + 3);
        fd = open(path, O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
        break;
    }
    fclose(f);
    return fd;
}

int main(int argc, char **argv)
{
    if (argc < 3) return 2;
    const char *role = argv[1];
    int app = !strcmp(role, "app");
    if (!app && strcmp(role, "base") && strcmp(role, "shell") &&
        strcmp(role, "lock") && strcmp(role, "stream")) return 2;
    int session = session_dir();
    if (session >= 0) {
        int placed = app ? uf_join_app(session, getpid()) : uf_join(session, role, "0");
        if (!placed) uf_join(session, "base", "0");
        close(session);
    }
    execvp(argv[2], argv + 2);
    int status = errno == ENOENT ? 127 : 126;
    perror(argv[2]);
    return status;
}
