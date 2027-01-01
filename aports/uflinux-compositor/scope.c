// SPDX-License-Identifier: GPL-3.0-only
// Optional greetd and remote desktop hook. Keep the login manager's session
// boundary intact and delegate only a bounded subtree to the account.
#define _GNU_SOURCE
#include <security/pam_modules.h>
#include <security/pam_ext.h>
#include <fcntl.h>
#include <dirent.h>
#include <pwd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define ROOT "/sys/fs/cgroup"
struct scope {
    char dir[96];
    char original[64];
    int nested;
    char stream[96];
    int moved;
};

static const struct { const char *name, *weight; } roles[] = {
    {"base", "100"}, {"compositor", "600"}, {"shell", "400"}, {"lock", "400"},
    {"stream", "300"}, {"background", "20"}, {"index", "10"},
};

static int put(const char *dir, const char *file, const char *value)
{
    char path[512];
    snprintf(path, sizeof(path), "%s/%s", dir, file);
    int fd = open(path, O_WRONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return 0;
    int ok = write(fd, value, strlen(value)) == (ssize_t)strlen(value);
    close(fd);
    return ok;
}

static void cleanup(pam_handle_t *pam, void *data, int status)
{
    struct scope *s = data;
    char path[128];
    if (s->moved && s->nested) {
        // The parent cannot take a process while domain controllers are enabled.
        snprintf(path, sizeof(path), "%s/apps", s->dir);
        const char *dirs[] = {path, s->dir, s->original};
        for (unsigned i = 0; i < 3; i++) {
            put(dirs[i], "cgroup.subtree_control", "-cpu");
            put(dirs[i], "cgroup.subtree_control", "-dmem");
        }
    }
    if (s->moved) put(s->original, "cgroup.procs", "0");
    if (*s->stream) rmdir(s->stream);
    for (unsigned i = 0; i < sizeof(roles) / sizeof(*roles); i++) {
        snprintf(path, sizeof(path), "%s/%s", s->dir, roles[i].name);
        rmdir(path);
    }
    snprintf(path, sizeof(path), "%s/apps", s->dir);
    DIR *apps = opendir(path);
    if (apps) {
        struct dirent *entry;
        while ((entry = readdir(apps)))
            if (!strncmp(entry->d_name, "app-", 4))
                unlinkat(dirfd(apps), entry->d_name, AT_REMOVEDIR);
        closedir(apps);
    }
    rmdir(path);
    rmdir(s->dir);
    free(s);
}

PAM_EXTERN int pam_sm_open_session(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    int remote = argc == 1 && !strcmp(argv[0], "remote");
    const void *service = NULL;
    if (remote && (pam_get_item(pam, PAM_SERVICE, &service) != PAM_SUCCESS ||
                   !service || strcmp(service, "uflinux-rds"))) return PAM_IGNORE;
    const char *name = NULL;
    if (geteuid() || pam_get_user(pam, &name, NULL) != PAM_SUCCESS || !name)
        return PAM_IGNORE;
    struct passwd *pw = getpwnam(name);
    if (!pw || pw->pw_uid < 1000 || pw->pw_uid == 65534) return PAM_IGNORE;
    uid_t uid = pw->pw_uid;
    FILE *f = fopen("/proc/self/cgroup", "re");
    if (!f) return PAM_IGNORE;
    char line[256];
    struct scope *s = calloc(1, sizeof(*s));
    const char *id = pam_getenv(pam, "XDG_SESSION_ID");
    while (s && fgets(line, sizeof(line), f)) {
        if (strncmp(line, "0::/", 4)) continue;
        line[strcspn(line, "\n")] = 0;
        const char *group = line + 4;
        // elogind puts the PAM caller in /cN before this hook. Never move
        // a process out of another manager's hierarchy.
        s->nested = id && id[0] == 'c' && id[1] && strlen(id) <= 16 &&
                    !id[1 + strspn(id + 1, "0123456789")] && !strcmp(group, id);
        if (!*group || s->nested ||
            (!remote && (!strcmp(group, "openrc.greetd") || !strcmp(group, "openrc/greetd"))) ||
            (remote && (!strcmp(group, "openrc.uflinux-rds") ||
                        !strcmp(group, "openrc.uflinux-rds-moonlight") ||
                        !strcmp(group, "openrc/uflinux-rds") ||
                        !strcmp(group, "openrc/uflinux-rds-moonlight"))))
            snprintf(s->original, sizeof(s->original), ROOT "/%.40s", group);
        break;
    }
    fclose(f);
    if (!s || !*s->original) { free(s); return PAM_IGNORE; }
    const char *parent = s->nested ? s->original : ROOT;
    snprintf(s->dir, sizeof(s->dir), "%s/uflinux-%u-%d", parent, uid, getpid());
    if (mkdir(s->dir, 0755)) { free(s); return PAM_IGNORE; }
    char base[128], apps[128], path[160];
    snprintf(base, sizeof(base), "%s/base", s->dir);
    snprintf(apps, sizeof(apps), "%s/apps", s->dir);
    put(ROOT, "cgroup.subtree_control", "+cpu");
    put(ROOT, "cgroup.subtree_control", "+dmem");
    if (mkdir(base, 0755)) goto fail;
    // RDS opens PAM in the authenticated per-session host. Keep that host
    // and its encoders outside the user's delegated migration boundary.
    if (remote) {
        snprintf(path, sizeof(path), "%s/uflinux-stream-%d", parent, getpid());
        if (mkdir(path, 0755)) goto fail;
        snprintf(s->stream, sizeof(s->stream), "%s/uflinux-stream-%d", parent, getpid());
    }
    if (!put(remote ? s->stream : base, "cgroup.procs", "0")) goto fail;
    s->moved = 1;
    if (s->nested) {
        put(parent, "cgroup.subtree_control", "+cpu");
        put(parent, "cgroup.subtree_control", "+dmem");
    }
    if (remote) put(s->stream, "cpu.weight", "300");
    put(s->dir, "cgroup.subtree_control", "+cpu");
    put(s->dir, "cgroup.subtree_control", "+dmem");
    for (unsigned i = 0; i < sizeof(roles) / sizeof(*roles); i++) {
        char dir[128];
        snprintf(dir, sizeof(dir), "%s/%s", s->dir, roles[i].name);
        if (strcmp(roles[i].name, "base") && mkdir(dir, 0755)) goto fail;
        put(dir, "cpu.weight", roles[i].weight);
        snprintf(path, sizeof(path), "%s/cgroup.procs", dir);
        if (chown(path, uid, -1)) goto fail;
    }
    if (mkdir(apps, 0755)) goto fail;
    put(apps, "cpu.weight", "400");
    put(apps, "cgroup.subtree_control", "+cpu");
    put(apps, "cgroup.subtree_control", "+dmem");
    if (!put(apps, "cgroup.max.depth", "1") ||
        !put(apps, "cgroup.max.descendants", "256")) goto fail;
    // Parent protection bounds the total available to all app groups.
    put(s->dir, "cpu.weight", "100");
    f = fopen(ROOT "/dmem.capacity", "re");
    if (f) {
        char key[128], value[160];
        unsigned long long bytes;
        while (fscanf(f, "%127s %llu", key, &bytes) == 2) {
            if (strncmp(key, "drm/", 4) || !strstr(key, "/vram")) continue;
            snprintf(value, sizeof(value), "%s %llu", key, bytes / 10 * 9);
            if (s->nested) put(parent, "dmem.low", value);
            put(s->dir, "dmem.low", value);
            put(apps, "dmem.low", value);
        }
        fclose(f);
    }
    // Permit migration only between descendants of this login.
    const char *dirs[] = {s->dir, apps};
    for (unsigned i = 0; i < 2; i++) {
        snprintf(path, sizeof(path), "%s/cgroup.procs", dirs[i]);
        if (chown(path, uid, -1)) goto fail;
    }
    if (chown(apps, uid, -1)) goto fail;
    if (pam_set_data(pam, "uflinux-scope", s, cleanup) != PAM_SUCCESS) goto fail;
    return PAM_SUCCESS;
fail:
    cleanup(pam, s, 0);
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_close_session(pam_handle_t *pam, int flags, int argc, const char **argv)
{
    return PAM_IGNORE;
}
