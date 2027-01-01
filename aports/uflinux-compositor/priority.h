// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <glib.h>
#include <glib/gstdio.h>
#include "workload.h"

typedef struct {
    char *session;
    char *boosted;
    gboolean fullscreen;
    MetaWindow *window; // cleared on unmanage
    guint timer;
} UfPriority;

static char *uf_group(pid_t pid)
{
    g_autofree char *file = g_strdup_printf("/proc/%d/cgroup", pid);
    g_autofree char *lines = NULL;
    if (!g_file_get_contents(file, &lines, NULL, NULL)) return NULL;
    g_auto(GStrv) groups = g_strsplit(lines, "\n", -1);
    for (int i = 0; groups[i]; i++)
        if (g_str_has_prefix(groups[i], "0::/"))
            return g_strdup(groups[i] + 3);
    return NULL;
}

static gboolean uf_put(const char *path, const char *key, const char *value)
{
    g_autofree char *file = g_build_filename(CGROOT, path, key, NULL);
    int fd = open(file, O_CLOEXEC | O_WRONLY | O_NOFOLLOW);
    if (fd < 0) return FALSE;
    gboolean ok = write(fd, value, strlen(value)) == (ssize_t)strlen(value);
    close(fd);
    return ok;
}

static void uf_vram(const char *group, gboolean protect)
{
    g_autofree char *capacity = NULL;
    if (!g_file_get_contents(CGROOT "/dmem.capacity", &capacity, NULL, NULL)) return;
    g_auto(GStrv) regions = g_strsplit(capacity, "\n", -1);
    for (int i = 0; regions[i]; i++) {
        char *sep = strchr(regions[i], ' ');
        if (!sep || !g_str_has_prefix(regions[i], "drm/") || !strstr(regions[i], "/vram")) continue;
        *sep++ = 0;
        guint64 bytes = g_ascii_strtoull(sep, NULL, 10);
        g_autofree char *value = g_strdup_printf("%s %" G_GUINT64_FORMAT, regions[i],
            protect ? bytes / 10 * 9 : 0);
        uf_put(group, "dmem.low", value);
    }
}

static void uf_init_priority(UfPriority *p)
{
    g_autofree char *group = uf_group(getpid());
    if (g_strcmp0(uf_workload(group), "/base")) return;
    p->session = g_path_get_dirname(group);
    g_autofree char *role = g_strconcat(p->session, "/compositor", NULL);
    uf_put(role, "cgroup.procs", "0");
}

// The kernel enforces delegation at the common ancestor. Never use a client
// supplied PID to move anything outside this login's base group.
static char *uf_application(UfPriority *p, pid_t pid, gboolean wayland)
{
    if (!p->session || pid <= 1 || pid == getpid()) return NULL;
    g_autofree char *group = uf_group(pid);
    if (!group) return NULL;
    g_autofree char *prefix = g_strconcat(p->session, "/apps/app-", NULL);
    if (g_str_has_prefix(group, prefix)) {
        const char *id = group + strlen(prefix);
        if (*id && !id[strspn(id, "0123456789")]) return g_steal_pointer(&group);
    }
    // X clients may supply their own PID. Only use existing app groups.
    if (!wayland) return NULL;
    g_autofree char *base = g_strconcat(p->session, "/base", NULL);
    if (!g_str_equal(group, base)) return NULL;
    g_autofree char *path = g_strconcat(CGROOT, p->session, NULL);
    int session = open(path, O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (session < 0) return NULL;
    gboolean placed = uf_join_app(session, pid);
    close(session);
    return placed ? g_strdup_printf("%s%d", prefix, pid) : NULL;
}

static void uf_reset_priority(UfPriority *p)
{
    g_clear_handle_id(&p->timer, g_source_remove);
    if (p->boosted) {
        uf_put(p->boosted, "cpu.weight", "100");
        if (p->fullscreen) uf_vram(p->boosted, FALSE);
        g_clear_pointer(&p->boosted, g_free);
    }
    p->fullscreen = FALSE;
    p->window = NULL;
}

static void uf_clear_priority(UfPriority *p)
{
    uf_reset_priority(p);
    g_clear_pointer(&p->session, g_free);
}
