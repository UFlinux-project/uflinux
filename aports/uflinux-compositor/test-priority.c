// SPDX-License-Identifier: GPL-3.0-only
// Exercise the compositor's file writes without needing a discrete GPU.
#include <assert.h>
#include "workload.h"
#undef CGROOT
#define CGROOT "test-cgroup"
typedef struct _MetaWindow MetaWindow;
#include "priority.h"

static void check_file(const char *file, const char *expected)
{
    g_autofree char *value = NULL;
    assert(g_file_get_contents(file, &value, NULL, NULL));
    assert(!strcmp(expected, value));
}

int main(void)
{
    g_autofree char *local = g_strdup_printf("/c17/uflinux-%u-150/base", getuid());
    g_autofree char *direct = g_strdup_printf("/uflinux-%u-150/apps/app-33", getuid());
    g_autofree char *other = g_strdup_printf("/uflinux-%u-150/base", getuid() + 1);
    assert(!g_strcmp0(uf_workload(local), "/base"));
    assert(!g_strcmp0(uf_workload(direct), "/apps/app-33"));
    assert(!uf_workload(other));
    assert(!uf_workload("/c1/unrelated/base"));
    assert(!uf_workload("/openrc/greetd"));
    assert(!uf_workload(NULL));

    assert(!g_mkdir_with_parents(CGROOT "/app", 0700));
    const char *cpu = CGROOT "/app/cpu.weight";
    const char *low = CGROOT "/app/dmem.low";
    const char *capacity = CGROOT "/dmem.capacity";
    assert(g_file_set_contents(cpu, "400", -1, NULL));
    assert(g_file_set_contents(low, "", -1, NULL));
    assert(g_file_set_contents(capacity, "drm/card0/vram 1000\ndrm/card0/gtt 2000\n", -1, NULL));
    UfPriority p = {.boosted = g_strdup("/app"), .fullscreen = TRUE};
    uf_vram(p.boosted, TRUE);
    check_file(low, "drm/card0/vram 900");
    // A regular file needs truncation between writes to emulate cgroupfs.
    assert(g_file_set_contents(low, "", -1, NULL));
    uf_reset_priority(&p);
    check_file(cpu, "100");
    check_file(low, "drm/card0/vram 0");
    assert(!p.boosted && !p.fullscreen);
    assert(!g_unlink(capacity));
    uf_vram("/app", TRUE);
    check_file(low, "drm/card0/vram 0");
    g_unlink(cpu);
    g_unlink(low);
    g_rmdir(CGROOT "/app");
    g_rmdir(CGROOT);
    return 0;
}
