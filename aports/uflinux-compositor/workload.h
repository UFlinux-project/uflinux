// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CGROOT "/sys/fs/cgroup"

// Only accept the two layouts created by PAM, /uflinux-UID-PID and
// /cN/uflinux-UID-PID. Return the slash before the workload name.
static const char *uf_workload(const char *group)
{
    if (!group || *group++ != '/') return NULL;
    if (*group == 'c') {
        size_t digits = strspn(++group, "0123456789");
        if (!digits || group[digits] != '/') return NULL;
        group += digits + 1;
    }
    char prefix[32];
    int n = snprintf(prefix, sizeof(prefix), "uflinux-%u-", getuid());
    if (strncmp(group, prefix, n)) return NULL;
    group += n;
    size_t digits = strspn(group, "0123456789");
    return digits && group[digits] == '/' ? group + digits : NULL;
}

static int uf_join(int parent, const char *name, const char *id)
{
    int dir = openat(parent, name, O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dir < 0) return 0;
    int fd = openat(dir, "cgroup.procs", O_WRONLY | O_CLOEXEC | O_NOFOLLOW);
    close(dir);
    if (fd < 0) return 0;
    int ok = write(fd, id, strlen(id)) == (ssize_t)strlen(id);
    close(fd);
    return ok;
}

// Retry on a recycled PID or a full subtree. The kernel refuses removal
// of populated groups, including apps still running without any windows.
static int uf_create_app(int apps, const char *name)
{
    if (!mkdirat(apps, name, 0755)) return 1;
    if (errno == EEXIST) {
        if (unlinkat(apps, name, AT_REMOVEDIR)) return 0;
    } else if (errno == EAGAIN) {
        int fd = dup(apps);
        if (fd < 0) return 0;
        DIR *dir = fdopendir(fd);
        if (!dir) { close(fd); return 0; }
        struct dirent *entry;
        while ((entry = readdir(dir)))
            if (!strncmp(entry->d_name, "app-", 4))
                unlinkat(apps, entry->d_name, AT_REMOVEDIR);
        closedir(dir);
    } else return 0;
    return !mkdirat(apps, name, 0755);
}

static int uf_join_app(int session, pid_t pid)
{
    int apps = openat(session, "apps", O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (apps < 0) return 0;
    char name[32];
    snprintf(name, sizeof(name), "app-%d", pid);
    int ok = 0;
    if (uf_create_app(apps, name)) {
        ok = uf_join(apps, name, pid == getpid() ? "0" : name + 4);
        if (!ok) unlinkat(apps, name, AT_REMOVEDIR);
    }
    close(apps);
    return ok;
}
