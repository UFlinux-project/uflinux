// SPDX-License-Identifier: GPL-3.0-only
// KDE associates DBusMenu exports with wl_surfaces, often before the
// first commit creates a MetaWindow. Keep the address with the surface.
#pragma once
#include "appmenu-server-protocol.h"
#include "x11/window-x11.h"

typedef struct {
    MetaWaylandSurface *surface;
    char *service, *path;
    UfPlugin *plugin;
} UfAppMenu;

static void menu_changed(UfPlugin *self, MetaWindow *window)
{
    if (!window || window != meta_display_get_focus_window(meta_plugin_get_display(META_PLUGIN(self))))
        return;
    self->menu_dirty = TRUE;
    changed(self);
}

static void menu_notify(MetaWindow *window, GParamSpec *spec, UfPlugin *self)
{
    menu_changed(self, window);
}

static void menu_address(struct wl_client *client, struct wl_resource *resource,
                         const char *service, const char *path)
{
    UfAppMenu *menu = wl_resource_get_user_data(resource);
    if (!menu->surface || !menu->plugin) return;
    if (!g_dbus_is_name(service) || !g_variant_is_object_path(path) || strlen(path) > 4096)
        service = path = "";
    g_set_str(&menu->service, service);
    g_set_str(&menu->path, path);
    g_object_set_data(G_OBJECT(menu->surface), "uf-menu", menu);
    menu_changed(menu->plugin, meta_wayland_surface_get_window(menu->surface));
}

static void menu_destroy(struct wl_resource *resource)
{
    UfAppMenu *menu = wl_resource_get_user_data(resource);
    if (menu->surface) {
        if (g_object_get_data(G_OBJECT(menu->surface), "uf-menu") == menu) {
            g_object_set_data(G_OBJECT(menu->surface), "uf-menu", NULL);
            if (menu->plugin) menu_changed(menu->plugin, meta_wayland_surface_get_window(menu->surface));
        }
        g_object_remove_weak_pointer(G_OBJECT(menu->surface), (gpointer *)&menu->surface);
    }
    if (menu->plugin)
        g_object_remove_weak_pointer(G_OBJECT(menu->plugin), (gpointer *)&menu->plugin);
    g_free(menu->service);
    g_free(menu->path);
    g_free(menu);
}

static void menu_release(struct wl_client *client, struct wl_resource *resource)
{
    wl_resource_destroy(resource);
}

static void menu_create(struct wl_client *client, struct wl_resource *manager,
                        uint32_t id, struct wl_resource *surface)
{
    static const struct org_kde_kwin_appmenu_interface impl = { menu_address, menu_release };
    struct wl_resource *resource = wl_resource_create(client, &org_kde_kwin_appmenu_interface,
                                                       wl_resource_get_version(manager), id);
    if (!resource) { wl_client_post_no_memory(client); return; }
    UfAppMenu *menu = g_new0(UfAppMenu, 1);
    menu->surface = wl_resource_get_user_data(surface);
    menu->plugin = wl_resource_get_user_data(manager);
    g_object_add_weak_pointer(G_OBJECT(menu->surface), (gpointer *)&menu->surface);
    g_object_add_weak_pointer(G_OBJECT(menu->plugin), (gpointer *)&menu->plugin);
    wl_resource_set_implementation(resource, &impl, menu, menu_destroy);
}

static void menu_bind(struct wl_client *client, void *data, uint32_t version, uint32_t id)
{
    static const struct org_kde_kwin_appmenu_manager_interface impl = { menu_create, menu_release };
    struct wl_resource *resource = wl_resource_create(client, &org_kde_kwin_appmenu_manager_interface,
                                                       version, id);
    if (!resource) { wl_client_post_no_memory(client); return; }
    wl_resource_set_implementation(resource, &impl, data, NULL);
}

static void menu_info(UfPlugin *self, MetaDisplay *display, GVariant *params, GDBusMethodInvocation *call)
{
    guint64 id;
    g_variant_get(params, "(t)", &id);
    MetaWindow *win = meta_display_get_focus_window(display);
    if (!win || meta_window_get_id(win) != id || meta_window_is_skip_taskbar(win)) {
        g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_NOT_FOUND, "Focus changed");
        return;
    }
    MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
    const char *output = "";
    int monitor = meta_window_get_monitor(win);
    for (GList *l = meta_monitor_manager_get_monitors(manager); l; l = l->next) {
        const char *name = meta_monitor_get_connector(l->data);
        if (monitor == meta_monitor_manager_get_monitor_for_connector(manager, name)) {
            output = name;
            break;
        }
    }
    guint32 xid = 0;
    UfAppMenu *menu = NULL;
    if (meta_window_get_client_type(win) == META_WINDOW_CLIENT_TYPE_X11)
        xid = meta_window_x11_get_xwindow(win);
    else {
        MetaWaylandSurface *surface = meta_window_get_wayland_surface(win);
        if (surface) menu = g_object_get_data(G_OBJECT(surface), "uf-menu");
    }
    g_dbus_method_invocation_return_value(call, g_variant_new("((sssss)ssuus)",
        meta_window_get_gtk_unique_bus_name(win) ?: "",
        meta_window_get_gtk_application_object_path(win) ?: "",
        meta_window_get_gtk_window_object_path(win) ?: "",
        meta_window_get_gtk_app_menu_object_path(win) ?: "",
        meta_window_get_gtk_menubar_object_path(win) ?: "",
        menu ? menu->service : "", menu ? menu->path : "", xid,
        (guint32)MAX(0, meta_window_get_pid(win)), output));
}

// Advertise GTK capabilities only while our desktop owns the registrar.
// The bus removes both names even on an unclean shell exit.
void uf_gtk_menus(MetaWaylandCompositor *compositor, gboolean enabled);
static void menu_owner(GDBusConnection *bus, const char *name, const char *owner, gpointer data)
{
    UfPlugin *self = data;
    g_set_str(&self->menu_owners[g_str_equal(name, "org.uflinux.Desktop") ? 0 : 1], owner);
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    uf_gtk_menus(meta_context_get_wayland_compositor(meta_display_get_context(display)),
                 self->menu_owners[0] && g_strcmp0(self->menu_owners[0], self->menu_owners[1]) == 0);
}

static void menu_vanished(GDBusConnection *bus, const char *name, gpointer data)
{
    menu_owner(bus, name, NULL, data);
}

static void init_appmenu(UfPlugin *self, MetaDisplay *display)
{
    if (!self->bus) return;
    MetaWaylandCompositor *wayland = meta_context_get_wayland_compositor(meta_display_get_context(display));
    wl_global_create(wayland->wayland_display, &org_kde_kwin_appmenu_manager_interface, 2, self, menu_bind);
    const char *names[] = { "org.uflinux.Desktop", "com.canonical.AppMenu.Registrar" };
    for (int i = 0; i < 2; i++)
        self->menu_watches[i] = g_bus_watch_name_on_connection(self->bus, names[i],
            G_BUS_NAME_WATCHER_FLAGS_NONE, menu_owner, menu_vanished, self, NULL);
}
