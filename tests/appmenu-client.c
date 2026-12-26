// SPDX-License-Identifier: GPL-3.0-only
// Bridge the test GTK surface to the native Wayland DBusMenu protocol.
#include <gtk/gtk.h>
#include <gdk/wayland/gdkwayland.h>
#include "appmenu-client.h"

static void global(void *data, struct wl_registry *registry, uint32_t name,
                   const char *interface, uint32_t version)
{
    if (!strcmp(interface, org_kde_kwin_appmenu_manager_interface.name))
        *(struct org_kde_kwin_appmenu_manager **)data =
            wl_registry_bind(registry, name, &org_kde_kwin_appmenu_manager_interface, 2);
}

static void removed(void *data, struct wl_registry *registry, uint32_t name) {}

void publish(GdkSurface *surface, const char *service)
{
    struct wl_display *display = gdk_wayland_display_get_wl_display(gdk_surface_get_display(surface));
    struct wl_registry *registry = wl_display_get_registry(display);
    static const struct wl_registry_listener listener = {global, removed};
    struct org_kde_kwin_appmenu_manager *manager = NULL;
    wl_registry_add_listener(registry, &listener, &manager);
    wl_display_roundtrip(display);
    g_assert_nonnull(manager);
    struct org_kde_kwin_appmenu *menu = org_kde_kwin_appmenu_manager_create(manager,
        gdk_wayland_surface_get_wl_surface(surface));
    org_kde_kwin_appmenu_set_address(menu, service, "/Menu");
    org_kde_kwin_appmenu_manager_release(manager);
    wl_registry_destroy(registry);
}
