// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <glib.h>
#include <libudev.h>
#include <sys/stat.h>
#include <string.h>

typedef struct udev_device UfEvent;
G_DEFINE_AUTOPTR_CLEANUP_FUNC(UfEvent, udev_device_unref)

static UfEvent *uf_event(const char *node)
{
    struct stat st;
    if (!node || stat(node, &st) || !S_ISCHR(st.st_mode)) return NULL;
    struct udev *udev = udev_new();
    if (!udev) return NULL;
    UfEvent *dev = udev_device_new_from_devnum(udev, 'c', st.st_rdev);
    udev_unref(udev);
    return dev;
}

// Kernel bitmaps print the least significant word last on both 32 and 64 bit.
// X and Y are bits 0 and 1 for both relative and absolute axes.
static gboolean uf_xy(const char *bits)
{
    if (!bits) return FALSE;
    const char *last = strrchr(bits, ' ');
    return (g_ascii_strtoull(last ? last + 1 : bits, NULL, 16) & 3) == 3;
}

static int uf_motion_rank(const char *rel, const char *abs_axes, gboolean mouse, gboolean keyboard)
{
    // A horizontal wheel on a keyboard interface also gives it CAP_POINTER.
    gboolean relative = uf_xy(rel);
    if (!relative && !uf_xy(abs_axes)) {
        if (rel && abs_axes) return 0;
        return keyboard && !mouse ? 0 : 1;
    }
    // Prefer a tagged mouse, then relative motion, then a dedicated pointer.
    return 2 + 4 * !!mouse + 2 * relative + !keyboard;
}

typedef struct {
    int rank;
    const char *usb, *uniq, *path, *node;
} UfMouseNode;

// All strings borrow the event's lifetime.
static UfMouseNode uf_mouse_node(UfEvent *dev)
{
    if (!dev) return (UfMouseNode){ .rank = 1 };
    UfEvent *input = udev_device_get_parent_with_subsystem_devtype(dev, "input", NULL);
    UfEvent *usb = udev_device_get_parent_with_subsystem_devtype(dev, "usb", "usb_device");
    const char *rel = input ? udev_device_get_sysattr_value(input, "capabilities/rel") : NULL;
    const char *abs_axes = input ? udev_device_get_sysattr_value(input, "capabilities/abs") : NULL;
    return (UfMouseNode){
        .rank = uf_motion_rank(rel, abs_axes,
            !g_strcmp0(udev_device_get_property_value(dev, "ID_INPUT_MOUSE"), "1"),
            !g_strcmp0(udev_device_get_property_value(dev, "ID_INPUT_KEYBOARD"), "1")),
        .usb = usb ? udev_device_get_syspath(usb) : NULL,
        .uniq = input ? udev_device_get_sysattr_value(input, "uniq") : NULL,
        .node = udev_device_get_devnode(dev),
        .path = udev_device_get_property_value(dev, "ID_PATH"),
    };
}

// libinput groups can span several ports on a hub. A receiver can also
// expose distinct mice with their own input identifiers.
static gboolean uf_same_mouse(UfMouseNode a, UfMouseNode b)
{
    if (g_strcmp0(a.usb, b.usb)) return FALSE;
    if (a.uniq && *a.uniq && b.uniq && *b.uniq) return g_str_equal(a.uniq, b.uniq);
    return TRUE;
}

static gboolean uf_prefer_mouse(UfMouseNode candidate, UfMouseNode best)
{
    if (candidate.rank != best.rank) return candidate.rank > best.rank;
    // Use a stable interface path before falling back to event numbering.
    int order = g_strcmp0(candidate.path, best.path);
    return order < 0 || (!order && g_strcmp0(candidate.node, best.node) < 0);
}
