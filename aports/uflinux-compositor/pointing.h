// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "mouse.h"
#include "backends/meta-input-settings-private.h"

static const char *uf_device_kind(ClutterInputDevice *device)
{
    ClutterInputCapabilities caps = clutter_input_device_get_capabilities(device);
    if (caps & CLUTTER_INPUT_CAPABILITY_TRACKBALL) return "trackball";
    if (caps & CLUTTER_INPUT_CAPABILITY_TRACKPOINT) return "trackpoint";
    switch (clutter_input_device_get_device_type(device)) {
    case CLUTTER_POINTER_DEVICE: return "mouse";
    case CLUTTER_TOUCHPAD_DEVICE: return "touchpad";
    case CLUTTER_TABLET_DEVICE: return "tablet";
    default: return NULL;
    }
}

// The seat and input thread enumerate independently. Select the same motion
// interface on both, even when the auxiliary interface was added last.
static ClutterInputDevice *uf_mouse_primary(ClutterInputDevice *device, GList *devices)
{
    const char *node = clutter_input_device_get_device_node(device);
    g_autoptr(UfEvent) dev = uf_event(node);
    if (!dev) return device;
    UfMouseNode current = uf_mouse_node(dev);
    ClutterInputDevice *best = current.rank ? device : NULL;
    UfMouseNode chosen = current;
    g_autoptr(UfEvent) owner = NULL;
    for (GList *l = devices; l; l = l->next) {
        ClutterInputDevice *other = l->data;
        if (other == device || g_strcmp0(uf_device_kind(other), "mouse") ||
            !clutter_input_device_is_grouped(device, other)) continue;
        const char *other_node = clutter_input_device_get_device_node(other);
        g_autoptr(UfEvent) peer = uf_event(other_node);
        if (!peer) continue;
        UfMouseNode candidate = uf_mouse_node(peer);
        if (!candidate.rank || !uf_same_mouse(current, candidate)) continue;
        if (uf_prefer_mouse(candidate, chosen)) {
            best = other;
            chosen = candidate;
            g_clear_pointer(&owner, udev_device_unref);
            owner = g_steal_pointer(&peer);
        }
    }
    return best;
}

static char *uf_profile_id(ClutterInputDevice *device)
{
    // Serial-less mice use their connection path. Do not silently link
    // identical devices together when neither identity is available.
    const char *node = clutter_input_device_get_device_node(device);
    g_autoptr(UfEvent) dev = uf_event(node);
    if (!dev) return NULL;
    const char *serial = udev_device_get_property_value(dev, "ID_SERIAL_SHORT");
    const char *path = udev_device_get_property_value(dev, "ID_PATH");
    const char *key = serial && *serial ? serial : path;
    char *result = NULL;
    if (key && *key) {
        g_autofree char *identity = g_strdup_printf("%04x:%04x:%s:%s:%s",
            clutter_input_device_get_vendor_id(device), clutter_input_device_get_product_id(device),
            clutter_input_device_get_device_name(device), key == serial ? "serial" : "port", key);
        result = g_compute_checksum_for_string(G_CHECKSUM_SHA256, identity, -1);
    }
    return result;
}

void uf_input_configure(MetaInputSettings *settings, GVariant *profiles);

#ifdef UF_INPUT_IMPLEMENTATION
// Called exclusively on Mutter's input thread, after the class-wide defaults
// have been applied. Reapply on hotplug and on class GSettings changes.
static void uf_input_override(MetaInputSettings *settings, ClutterInputDevice *device)
{
    MetaInputSettingsPrivate *priv = meta_input_settings_get_instance_private(settings);
    GVariant *profiles = g_object_get_data(G_OBJECT(settings), "uf-profiles");
    if (!profiles) return;
    if (!device) {
        for (GList *l = priv->devices; l; l = l->next) uf_input_override(settings, l->data);
        return;
    }
    const char *kind = uf_device_kind(device);
    if (!kind || g_str_equal(kind, "tablet")) return;
    gboolean mouse = g_str_equal(kind, "mouse");
    gboolean ball = g_str_equal(kind, "trackball");
    gboolean stick = g_str_equal(kind, "trackpoint");
    ClutterInputDevice *primary = mouse ? uf_mouse_primary(device, priv->devices) : device;
    if (!primary) return;
    g_autofree char *id = mouse ? uf_profile_id(primary) : NULL;
    g_autoptr(GVariant) params = id ? g_variant_lookup_value(profiles, id, G_VARIANT_TYPE("a{sd}")) : NULL;
    if (!params) params = g_variant_lookup_value(profiles, kind, G_VARIANT_TYPE("a{sd}"));
    g_object_set_data(G_OBJECT(device), "uf-scroll", NULL);
    if (!params) return;
    MetaInputSettingsClass *klass = META_INPUT_SETTINGS_GET_CLASS(settings);
    double v;
    if (g_variant_lookup(params, "scroll", "d", &v) && v >= .1 && v <= 10)
        g_object_set_data(G_OBJECT(device), "uf-scroll", GINT_TO_POINTER((int)(v*1000+.5)));
    if (g_variant_lookup(params, "speed", "d", &v) && v >= -1 && v <= 1)
        klass->set_speed(settings, device, v);
    if (g_variant_lookup(params, "natural", "d", &v))
        klass->set_invert_scroll(settings, device, v != 0);
    if (g_variant_lookup(params, "flat", "d", &v)) {
        GDesktopPointerAccelProfile mode = v != 0 ? G_DESKTOP_POINTER_ACCEL_PROFILE_FLAT :
                                              G_DESKTOP_POINTER_ACCEL_PROFILE_ADAPTIVE;
        if (mouse) klass->set_mouse_accel_profile(settings, device, mode, NULL);
        else if (ball) klass->set_trackball_accel_profile(settings, device, mode, NULL);
        else if (stick) klass->set_pointing_stick_accel_profile(settings, device, mode, NULL);
        else klass->set_touchpad_accel_profile(settings, device, mode, NULL);
    }
    if (!mouse && !ball) return;
    if (g_variant_lookup(params, "left", "d", &v)) klass->set_left_handed(settings, device, v != 0);
    if (g_variant_lookup(params, "middle", "d", &v)) {
        if (ball) klass->set_trackball_middle_click_emulation(settings, device, v != 0);
        else klass->set_mouse_middle_click_emulation(settings, device, v != 0);
    }
}

void uf_input_configure(MetaInputSettings *settings, GVariant *profiles)
{
    g_object_set_data_full(G_OBJECT(settings), "uf-profiles", g_variant_ref(profiles),
                           (GDestroyNotify)g_variant_unref);
    apply_device_settings(settings, NULL);
}
#endif
