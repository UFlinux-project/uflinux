// SPDX-License-Identifier: GPL-3.0-only
#include "config.h"
#include <sys/stat.h>
#include <sys/mman.h>
#include <errno.h>
#include <fcntl.h>
#include <glib-unix.h>
#include <locale.h>
#include <signal.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>
#include "meta/display.h"
#include "meta/prefs.h"
#include "backends/meta-backend-private.h"
#include "meta/meta-backend.h"
#include "meta/meta-context.h"
#include "meta/meta-keymap-description.h"
#include "meta/meta-monitor-manager.h"
#include "meta/meta-plugin.h"
#include "meta/meta-workspace-manager.h"
#include "meta/window.h"
#include "core/workspace-private.h"
#include "core/window-private.h"
#include "backends/meta-virtual-monitor.h"
#include "backends/meta-crtc-mode.h"
#include "core/meta-workspace-manager-private.h"
#include "priority.h"
#include "trust.h"
#include "../clutter/clutter/pacing.h"

static const char *const scheduler_names[] = {"adaptive", "mutter", "immediate"};
static gboolean scheduler_override;
#include "backends/native/meta-seat-native.h"
#include "backends/native/meta-input-thread.h"
#include "pointing.h"

static void theme_color(CoglColor *color, guint rgb, float alpha)
{
    cogl_color_init_from_4f(color, (rgb >> 16) / 255.f, ((rgb >> 8) & 255) / 255.f,
                            (rgb & 255) / 255.f, alpha);
}

#define BUS "org.uflinux.Compositor1"
#define PATH "/org/uflinux/Compositor1"
#define INTROSPECT "org.gnome.Shell.Introspect"
#define INTROSPECT_PATH "/org/gnome/Shell/Introspect"

typedef struct {
    MetaPlugin parent;
    MetaBackend *backend;
    UfPriority priority;
    ClutterActor *overview, *active_preview;
    GArray *snap_cells;
    gboolean workspace_dirty, pref_listener;
    ClutterGrab *grab;
    gboolean switching, previews, prioritize, hot, indicator, preview, snap_key;
    MetaWindow *activities;
    gboolean super_overview;
    guint threshold, duration[7];
    ClutterActor *edge_preview;
    MtkRectangle edge_rect;
    int edge_x, edge_y;
    MetaWindow *drag_window, *grab_window;
    GSList *resizes;
    guint batch;
    gboolean collecting, layout_change, snapping;
    guint reflow, dock_check;
    gboolean dock_rebuild;
    GSList *smart_docks;
    gboolean themed;
    guint overview_transparency, material;
    guint surface, card_color, foreground, accent, link;
    guint64 moving;
    MtkRectangle drag_origin;
    MetaVirtualMonitor *test_output;
    ClutterVirtualInputDevice *test_keyboard;
    ClutterActor *highlight, *indicator_actor;
    gboolean drag_grid;
    int grid_monitor, grid_width, grid_height;
    gint selected;
    guint corner, corner_delay, corner_timer, gaps;
    GVariant *layouts, *rules, *bindings;
    GDBusConnection *bus;
    char *portal_owner;
    guint portal_watch, menu_watches[2];
    char *menu_owners[2];
    gboolean menu_dirty, menu_locked;
    GHashTable *portal_keys;
    guint bus_id, registration, pending, portal_id, portal_registration;
    int key_fd;
    guint key_watch;
    gboolean changing;
    MetaKeymapDescription *keymap;
} UfPlugin;
typedef MetaPluginClass UfPluginClass;
GType uf_plugin_get_type(void);
G_DEFINE_TYPE(UfPlugin, uf_plugin, META_TYPE_PLUGIN)

static const char *role = "desktop";
static gboolean kiosk;
static int child_fd = -1;
static int parent_fd = -1;
static GPid primary;
static gboolean painted;
static gchar **command;

static const char xml[] =
 "<node><interface name='" BUS "'>"
 "<method name='OverviewScene'><arg type='u' direction='out'/><arg type='aa(tssiiii)' direction='out'/></method>"
 "<signal name='OverviewSwipe'><arg type='d'/><arg type='d'/><arg type='u'/><arg type='s'/></signal>"
 "<method name='OverviewState'><arg type='u' direction='out'/><arg type='aa(ts)' direction='out'/></method>"
 "<method name='PreviewWindows'><arg type='a(tiiii)' direction='in'/></method>"
 "<method name='SlideScene'><arg type='a(tiiii)' direction='in'/><arg type='u' direction='in'/>"
 "<arg type='i' direction='in'/><arg type='u' direction='in'/><arg type='i' direction='in'/><arg type='i' direction='in'/></method>"
 "<method name='PreviewScene'><arg type='a(tiiii)' direction='in'/><arg type='u' direction='in'/></method>"
 "<method name='WorkspaceAction'><arg type='t' direction='in'/><arg type='u' direction='in'/></method>"
 "<method name='WindowBounds'><arg type='t' direction='in'/><arg type='(iiii)' direction='out'/></method>"
 "<method name='MenuInfo'><arg type='t' direction='in'/><arg type='(sssss)' direction='out'/>"
 "<arg type='s' direction='out'/><arg type='s' direction='out'/><arg type='u' direction='out'/>"
 "<arg type='u' direction='out'/><arg type='s' direction='out'/></method>"
 "<signal name='WindowMenuChanged'/>"
 "<method name='WindowMenu'><arg type='t' direction='in'/><arg type='(sssss)' direction='out'/></method>"
 "<method name='ListWindows'><arg type='a(tssbbbb)' direction='out'/></method>"
 "<method name='WindowAction'><arg type='t' direction='in'/><arg type='s' direction='in'/></method>"
 "<method name='TestState'><arg type='a(sbiiiiiiii)' direction='out'/><arg type='aat' direction='out'/>"
 "<arg type='a(iiii)' direction='out'/><arg type='i' direction='out'/><arg type='b' direction='out'/>"
 "<arg type='b' direction='out'/><arg type='b' direction='out'/><arg type='(iiii)' direction='out'/></method>"
 "<method name='TestOutput'><arg type='u' direction='in'/><arg type='u' direction='in'/></method>"
 "<method name='TestGeometry'><arg type='a(tiiiiiiii)' direction='out'/></method>"
 "<method name='TestKey'><arg type='u' direction='in'/><arg type='b' direction='in'/></method>"
 "<method name='ResizeVirtual'><arg type='u' direction='in'/><arg type='u' direction='in'/></method>"
 "<method name='Power'><arg type='b' direction='in'/></method>"
 "<method name='Wallpaper'><arg type='s' direction='in'/><arg type='s' direction='in'/>"
 "<arg type='i' direction='in'/><arg type='i' direction='in'/><arg type='h' direction='in'/></method>"
 "<method name='ClearWallpaper'><arg type='s' direction='in'/><arg type='s' direction='in'/></method>"
 "<method name='BindShortcut'><arg type='s' direction='in'/><arg type='u' direction='out'/></method>"
 "<method name='UnbindShortcut'><arg type='u' direction='in'/></method>"
 "<signal name='Shortcut'><arg type='u'/><arg type='b'/><arg type='t'/></signal>"
 "<method name='WindowRules'><arg type='a(sssuu)' direction='in'/></method>"
 "<method name='Bindings'><arg type='a{ss}' direction='in'/></method>"
 "<method name='GetFrameScheduler'><arg type='s' direction='out'/></method>"
 "<method name='Configure'><arg type='a{su}' direction='in'/></method>"
 "<method name='Preferences'><arg type='b' direction='in'/><arg type='b' direction='in'/>"
 "<arg type='u' direction='in'/><arg type='u' direction='in'/><arg type='u' direction='in'/>"
 "<arg type='aa(iiii)' direction='in'/></method>"
 "<method name='InputProfiles'><arg type='a{sa{sd}}' direction='in'/></method>"
 "<method name='ListPointing'><arg type='a(ssss)' direction='out'/></method>"
 "<signal name='DevicesChanged'/>"
 "<signal name='DockOverlap'><arg type='s'/><arg type='b'/></signal>"
 "<method name='Quit'/>"
 "<signal name='WindowsChanged'/>"
 "</interface>"
 "<interface name='" INTROSPECT "'>"
 "<method name='GetWindows'><arg type='a{ta{sv}}' direction='out'/></method>"
 "<signal name='WindowsChanged'/>"
 "</interface></node>";

static void devices_changed(UfPlugin *self)
{
    if (self->bus)
        g_dbus_connection_emit_signal(self->bus, NULL, PATH, BUS, "DevicesChanged", NULL, NULL);
}

static void list_pointing(UfPlugin *self, GDBusMethodInvocation *call)
{
    ClutterSeat *seat = meta_backend_get_default_seat(self->backend);
    g_autoptr(GList) devices = clutter_seat_list_devices(seat);
    GVariantBuilder list;
    g_variant_builder_init(&list, G_VARIANT_TYPE("a(ssss)"));
    for (GList *l = devices; l; l = l->next) {
        const char *kind = uf_device_kind(l->data);
        if (!kind) continue;
        if (g_str_equal(kind, "mouse") && uf_mouse_primary(l->data, devices) != l->data)
            continue;
        const char *node = clutter_input_device_get_device_node(l->data);
        g_autofree char *id = g_str_equal(kind, "mouse") ? uf_profile_id(l->data) : NULL;
        g_variant_builder_add(&list, "(ssss)", kind, clutter_input_device_get_device_name(l->data),
                              node ? node : "", id ?: "");
    }
    g_dbus_method_invocation_return_value(call, g_variant_new("(a(ssss))", &list));
}

static gboolean input_task(gpointer data)
{
    GTask *task = G_TASK(data);
    MetaSeatImpl *impl = g_task_get_source_object(task);
    MetaInputSettings *settings = meta_seat_impl_get_input_settings(impl);
    if (settings) uf_input_configure(settings, g_task_get_task_data(task));
    g_task_return_boolean(task, TRUE);
    return G_SOURCE_REMOVE;
}

// Keep one free workspace after the last occupied or active one. Never
// collapse a workspace in the middle of the user's layout.
static void sync_workspaces(UfPlugin *self)
{
    if (!meta_prefs_get_dynamic_workspaces()) return;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWorkspaceManager *manager = meta_display_get_workspace_manager(display);
    int last = meta_workspace_manager_get_n_workspaces(manager) - 1;
    int keep = meta_workspace_manager_get_active_workspace_index(manager);
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    for (GList *l = windows; l; l = l->next) {
        MetaWindow *window = l->data;
        if (meta_window_is_on_all_workspaces(window) || meta_window_is_override_redirect(window)) continue;
        MetaWorkspace *workspace = meta_window_get_workspace(window);
        if (workspace) keep = MAX(keep, meta_workspace_index(workspace) + 1);
    }
    if (last == keep) return;
    guint32 time = meta_display_get_current_time_roundtrip(display);
    if (last < keep)
        meta_workspace_manager_append_new_workspace(manager, FALSE, time);
    for (; last > keep; last--)
        meta_workspace_manager_remove_workspace(manager,
            meta_workspace_manager_get_workspace_by_index(manager, last), time);
}

static void check_docks(UfPlugin *self);

static gboolean locked(void);
static void close_overview(UfPlugin *self);
static void cancel_resize(MetaWindow *win);
static void cancel_resizes(UfPlugin *self);
static gboolean publish(gpointer data)
{
    UfPlugin *self = data;
    self->pending = 0;
    if (self->menu_dirty || self->menu_locked != locked()) {
        self->menu_dirty = FALSE;
        self->menu_locked = locked();
        g_dbus_connection_emit_signal(self->bus, NULL, PATH, BUS, "WindowMenuChanged", NULL, NULL);
    }
    check_docks(self);
    if (self->workspace_dirty) {
        self->workspace_dirty = FALSE;
        sync_workspaces(self);
    }
    if (self->portal_registration)
        g_dbus_connection_emit_signal(self->bus, NULL, INTROSPECT_PATH, INTROSPECT,
                                      "WindowsChanged", NULL, NULL);
    if (self->bus)
        g_dbus_connection_emit_signal(self->bus, NULL, PATH, BUS, "WindowsChanged", NULL, NULL);
    return G_SOURCE_REMOVE;
}

static void changed(UfPlugin *self)
{
    if (!self->pending && self->bus)
        self->pending = g_idle_add(publish, self);
}

static void workspaces_changed(UfPlugin *self)
{
    self->workspace_dirty = TRUE;
    changed(self);
}

static void workspace_pref_changed(MetaPreference pref, gpointer data)
{
    if (pref == META_PREF_DYNAMIC_WORKSPACES || pref == META_PREF_WORKSPACES_ONLY_ON_PRIMARY)
        workspaces_changed(data);
}


static gboolean update_priority(gpointer data)
{
    UfPlugin *self = data;
    UfPriority *p = &self->priority;
    p->timer = 0;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWindow *window = meta_display_get_focus_window(display);
    if (!window || !self->prioritize || locked()) return G_SOURCE_REMOVE;
    g_autofree char *group = uf_application(p, meta_window_get_pid(window),
        meta_window_get_client_type(window) == META_WINDOW_CLIENT_TYPE_WAYLAND);
    if (!group) return G_SOURCE_REMOVE;
    if (g_strcmp0(group, p->boosted)) {
        uf_reset_priority(p);
        p->boosted = g_steal_pointer(&group);
        uf_put(p->boosted, "cpu.weight", "400");
    }
    p->window = window;
    gboolean fullscreen = meta_window_is_fullscreen(window);
    if (fullscreen != p->fullscreen) {
        uf_vram(p->boosted, fullscreen);
        p->fullscreen = fullscreen;
    }
    return G_SOURCE_REMOVE;
}

static void focus_changed(UfPlugin *self)
{
    changed(self);
    UfPriority *p = &self->priority;
    if (!p->session) return;
    MetaWindow *window = meta_display_get_focus_window(meta_plugin_get_display(META_PLUGIN(self)));
    gboolean minimized = FALSE;
    if (window) g_object_get(window, "minimized", &minimized, NULL);
    if (!self->prioritize || locked() || !window || minimized || meta_window_is_skip_taskbar(window)) {
        uf_reset_priority(p);
        return;
    }
    // Drop old protection immediately. Debounce only acquisition.
    if (p->window != window) uf_reset_priority(p);
    if (p->fullscreen && !meta_window_is_fullscreen(window)) {
        uf_vram(p->boosted, FALSE);
        p->fullscreen = FALSE;
    }
    if (!p->timer && (!p->boosted || p->fullscreen != meta_window_is_fullscreen(window)))
        p->timer = g_timeout_add(150, update_priority, self);
}

static gboolean reflow_panels(gpointer data);

static void reserve_panels(UfPlugin *self)
{
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWorkspaceManager *manager = meta_display_get_workspace_manager(display);
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    GSList *struts = NULL;
    for (GList *w = windows; w; w = w->next) {
        MetaStrut *strut = g_object_get_data(w->data, "uf-panel-strut");
        if (strut) struts = g_slist_prepend(struts, strut);
    }
    for (GList *l = meta_workspace_manager_get_workspaces(manager); l; l = l->next)
        meta_workspace_set_builtin_struts(l->data, struts);
    g_slist_free(struts);
    if (!self->reflow) self->reflow = g_idle_add(reflow_panels, self);
}

static void removed(MetaWindow *window, UfPlugin *self)
{
    cancel_resize(window);
    if (self->grab_window == window) self->grab_window = NULL;
    if (self->drag_window == window) {
        if (self->drag_grid) close_overview(self);
        self->moving = 0;
        self->drag_window = NULL;
        self->edge_rect = (MtkRectangle){0};
        self->edge_x = 0;
        g_clear_pointer(&self->edge_preview, clutter_actor_destroy);
        g_clear_pointer(&self->indicator_actor, clutter_actor_destroy);
    }
    if (self->activities == window) {
        self->activities = NULL;
        g_object_set_data(G_OBJECT(window), "uf-previews", NULL);
    }
    if (g_object_get_data(G_OBJECT(window), "uf-panel-strut")) {
        g_object_set_data(G_OBJECT(window), "uf-panel-strut", NULL);
        reserve_panels(self);
    }
    if (self->priority.window == window) uf_reset_priority(&self->priority);
    workspaces_changed(self);
}

// GTK sends the connector in the title on the private desktop fallback.
// Accept these roles only from the installed Wayland shell process.
static void shell_role(MetaWindow *window, GParamSpec *spec, UfPlugin *self)
{
    const char *title = meta_window_get_title(window);
    if (!meta_window_is_ready(window) || !title || !g_str_has_prefix(title, "uflinux:") ||
        meta_window_get_client_type(window) != META_WINDOW_CLIENT_TYPE_WAYLAND) return;
    if (!uf_process_is(meta_window_get_pid(window), "/usr/bin/uflinux-desktop")) return;
    g_auto(GStrv) fields = g_strsplit(title, ":", 3);
    if (!fields[2]) return;
    gboolean panel = g_str_has_prefix(fields[1], "panel");
    gboolean wallpaper = g_str_equal(fields[1], "wallpaper");
    gboolean banner = g_str_equal(fields[1], "banner");
    gboolean osd = g_str_equal(fields[1], "osd");
    gboolean status = g_str_equal(fields[1], "status");
    gboolean menu = status || g_str_equal(fields[1], "menu");
    if (!panel && !wallpaper && !banner && !osd && !menu) return;
    MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
    int index = meta_monitor_manager_get_monitor_for_connector(manager, fields[2]);
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    if (index < 0 && !wallpaper && !panel) index = meta_display_get_current_monitor(display);
    if (index < 0) return;
    MtkRectangle r;
    meta_display_get_monitor_geometry(display, index, &r);
    if (wallpaper) g_object_set_data_full(G_OBJECT(window), "uf-output", g_strdup(fields[2]), g_free);
    meta_window_set_type(window, wallpaper ? META_WINDOW_DESKTOP : META_WINDOW_DOCK);
    meta_window_hide_from_window_list(window);
    meta_window_stick(window);
    if (menu) g_object_set_data(G_OBJECT(window), "uf-panel-popup", GINT_TO_POINTER(1));
    if (banner || osd || menu) {
        MtkRectangle bounds;
        meta_window_get_frame_rect(window, &bounds);
        int x = r.x + (banner || status ? r.width - bounds.width - 12 : menu ? 8 : (r.width - bounds.width) / 2);
        int y = r.y + MAX(0, r.height - bounds.height - 52);
        meta_window_move_frame(window, FALSE, x, y);
        return;
    }
    if (panel) {
        g_object_set_data(G_OBJECT(window), "uf-panel", GINT_TO_POINTER(1));
        char edge = fields[1][5];
        gboolean vertical = edge == '1' || edge == '2';
        if (edge == '2') r.x += r.width - 56;
        if (vertical) r.width = 56;
        else {
            if (edge != '3') r.y += r.height - 40;
            r.height=40;
        }
        MetaStrut strut = { .rect = r, .side = edge == '1' ? META_SIDE_LEFT :
            edge == '2' ? META_SIDE_RIGHT : edge == '3' ? META_SIDE_TOP : META_SIDE_BOTTOM };
        g_object_set_data_full(G_OBJECT(window), "uf-panel-strut",
                               g_memdup2(&strut, sizeof(strut)), g_free);
        reserve_panels(self);
    }
    meta_window_move_resize_frame(window, FALSE, r.x, r.y, r.width, r.height);
}

static void desktop_action(UfPlugin *self, const char *action)
{
    if (!self->bus) return;
    GVariantBuilder args;
    g_variant_builder_init(&args, G_VARIANT_TYPE("av"));
    if (!strcmp(action,"overview") || !strcmp(action,"applications")) {
        MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
        MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
        int n = meta_display_get_current_monitor(display);
        const char *output = "";
        for (GList *l = meta_monitor_manager_get_monitors(manager); l; l=l->next) {
            const char *connector=meta_monitor_get_connector(l->data);
            if (n == meta_monitor_manager_get_monitor_for_connector(manager,connector)) output=connector;
        }
        g_variant_builder_add(&args,"v",g_variant_new_string(output));
    }
    g_dbus_connection_call(self->bus,"org.uflinux.Desktop","/org/uflinux/Desktop",
        "org.gtk.Actions","Activate",g_variant_new("(sava{sv})",action,&args,NULL),
        NULL,G_DBUS_CALL_FLAGS_NO_AUTO_START,1000,NULL,NULL,NULL);
}

static void close_overview(UfPlugin *self)
{
    if (self->activities) {
        g_object_set_data(G_OBJECT(self->activities),"uf-previews",NULL);
        desktop_action(self,"hide");
    }
    self->switching = FALSE;
    g_clear_pointer(&self->snap_cells, g_array_unref);
    self->active_preview = NULL;
    self->highlight = NULL;
    self->drag_grid = FALSE;
    if (!self->overview) return;
    if (self->grab) {
        clutter_grab_dismiss(self->grab);
        g_clear_object(&self->grab);
    }
    clutter_actor_destroy(g_steal_pointer(&self->overview));
}

#include "lock.h"
#include "idle.h"
static gboolean locked(void) { return screen_lock.cover != NULL; }

#include <clutter/clutter-pango.h>
#include "effects.h"
#include "layers.h"
#include "appmenu.h"

static gboolean dismiss_overview(ClutterActor *actor, const ClutterEvent *event, UfPlugin *self)
{
    if (clutter_event_type(event) == CLUTTER_KEY_PRESS &&
        clutter_event_get_key_symbol(event) != CLUTTER_KEY_Escape)
        return CLUTTER_EVENT_PROPAGATE;
    close_overview(self);
    return CLUTTER_EVENT_STOP;
}

static gboolean pick_window(ClutterActor *actor, const ClutterEvent *event, UfPlugin *self)
{
    guint64 *target = g_object_get_data(G_OBJECT(actor), "window-id");
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    for (GList *w = windows; w; w = w->next) {
        if (meta_window_get_id(w->data) == *target) {
            meta_window_activate(w->data, clutter_event_get_time(event));
            break;
        }
    }
    close_overview(self);
    return CLUTTER_EVENT_STOP;
}

static void select_preview(UfPlugin *self, gboolean reverse);

static gboolean overview_key(ClutterActor *grid, const ClutterEvent *event, UfPlugin *self)
{
    guint key = clutter_event_get_key_symbol(event);
    if (key == CLUTTER_KEY_Escape) return dismiss_overview(grid, event, self);
    if (self->switching) return CLUTTER_EVENT_PROPAGATE;
    int count = clutter_actor_get_n_children(grid);
    if (!count) return CLUTTER_EVENT_STOP;
    switch (key) {
    case CLUTTER_KEY_Return: case CLUTTER_KEY_KP_Enter: case CLUTTER_KEY_space:
        return pick_window(clutter_actor_get_child_at_index(grid, self->selected), event, self);
    case CLUTTER_KEY_Tab: case CLUTTER_KEY_ISO_Left_Tab:
        select_preview(self, clutter_event_get_state(event) & CLUTTER_SHIFT_MASK);
        break;
    case CLUTTER_KEY_Left: case CLUTTER_KEY_Right:
        select_preview(self, key == CLUTTER_KEY_Left);
        break;
    case CLUTTER_KEY_Up: case CLUTTER_KEY_Down: {
        int step = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(grid), "columns"));
        self->selected = (self->selected + count + (key == CLUTTER_KEY_Up ? -step : step) - 1 + count) % count;
        select_preview(self, FALSE);
        break;
    }
    }
    return CLUTTER_EVENT_STOP;
}

// Scene graph clones share the window textures and only live while visible.
static void overview(UfPlugin *self)
{
    if (self->overview) {
        close_overview(self);
        return;
    }
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWorkspace *workspace = meta_workspace_manager_get_active_workspace(
        meta_display_get_workspace_manager(display));
    g_autoptr(GList) windows = meta_display_get_tab_list(display, META_TAB_LIST_NORMAL, workspace);
    int index = meta_display_get_current_monitor(display);
    if (!windows || index < 0) return;
    MtkRectangle bounds;
    meta_display_get_monitor_geometry(display, index, &bounds);
    ClutterActor *stage = meta_backend_get_stage(self->backend);
    ClutterActor *grid = self->overview = clutter_actor_new();
    CoglColor shade;
    if (self->themed) theme_color(&shade, self->surface, 1.f - self->overview_transparency / 100.f);
    else cogl_color_init_from_4f(&shade, .075f, .08f, .10f, 1.f - self->overview_transparency / 100.f);
    clutter_actor_set_background_color(grid, &shade);
    clutter_actor_set_position(grid, bounds.x, bounds.y);
    clutter_actor_set_size(grid, bounds.width, bounds.height);
    clutter_actor_set_reactive(grid, TRUE);
    clutter_actor_add_child(stage, grid);
    int count = g_list_length(windows), cols = 1;
    while (cols * cols < count) cols++;
    self->selected = 0;
    g_object_set_data(G_OBJECT(grid), "columns", GINT_TO_POINTER(cols));
    float width = (float)bounds.width / cols;
    float height = (float)bounds.height / ((count + cols - 1) / cols);
    int i = 0;
    for (GList *w = windows; w; w = w->next, i++) {
        GObject *source = meta_window_get_compositor_private(w->data);
        if (!source) continue;
        float sw, sh;
        clutter_actor_get_size(CLUTTER_ACTOR(source), &sw, &sh);
        if (sw <= 0 || sh <= 0) continue;
        float caption = height > 100 ? 36 : 0;
        float scale = MIN(1.f, .9f * MIN(width/sw, (height-caption)/sh));
        float wpx = sw*scale, hpx = sh*scale;
        float row_offset = i/cols == (count-1)/cols ? (cols - (count-1)%cols - 1)*width/2 : 0;
        ClutterActor *preview = clutter_actor_new();
        clutter_actor_set_size(preview, width, hpx + caption);
        clutter_actor_set_position(preview, i%cols*width + row_offset,
                                   (i/cols+.5f)*height - (hpx + caption)/2);
        ClutterActor *clone = clutter_clone_new(CLUTTER_ACTOR(source));
        clutter_actor_set_size(clone, wpx, hpx);
        clutter_actor_set_position(clone, (width - wpx)/2, 0);
        clutter_actor_add_child(preview, clone);
        if (caption > 0) {
            CoglColor ink;
            if (self->themed) theme_color(&ink, self->foreground, 1.f);
            else cogl_color_init_from_4f(&ink, .96f, .96f, .98f, 1.f);
            const char *title = meta_window_get_title(w->data);
            ClutterActor *label = clutter_text_new_full("Sans Semi-Bold 11", title ?: "", &ink);
            clutter_text_set_single_line_mode(CLUTTER_TEXT(label), TRUE);
            clutter_text_set_ellipsize(CLUTTER_TEXT(label), PANGO_ELLIPSIZE_END);
            clutter_text_set_line_alignment(CLUTTER_TEXT(label), PANGO_ALIGN_CENTER);
            clutter_actor_set_size(label, .9f * width, caption - 8);
            clutter_actor_set_position(label, .05f * width, hpx + 8);
            clutter_actor_add_child(preview, label);
        }
        clutter_actor_set_reactive(preview, TRUE);
        guint64 *id = g_new(guint64, 1);
        *id = meta_window_get_id(w->data);
        g_object_set_data_full(G_OBJECT(preview), "window-id", id, g_free);
        g_signal_connect_object(preview, "button-release-event", G_CALLBACK(pick_window), self, 0);
        clutter_actor_add_child(grid, preview);
    }
    fade_in(grid, self->duration[OVERVIEW]);
    g_signal_connect_object(grid, "key-press-event", G_CALLBACK(overview_key), self, 0);
    g_signal_connect_object(grid, "button-release-event", G_CALLBACK(dismiss_overview), self, 0);
    self->grab = clutter_stage_grab(CLUTTER_STAGE(stage), grid);
    clutter_actor_grab_key_focus(grid);
}

static void activities(UfPlugin *self)
{
    if (self->overview) close_overview(self);
    else if (!locked()) desktop_action(self,"overview");
}
#include "desktop.h"
#include "overview.h"

// Coalesce removal and recreation of the desktop layers when switching layouts.
static gboolean reflow_panels(gpointer data)
{
    UfPlugin *self = data;
    self->reflow = 0;
    self->collecting = TRUE;
    if (!++self->batch) self->batch++;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    for (GList *w = windows; w; w = w->next)
        if (w->data != self->grab_window) reflow_snap(self, w->data);
    self->collecting = FALSE;
    for (GSList *l = self->resizes; l; l = l->next) {
        UfResize *r = l->data;
        if (r->batch == self->batch) release_resizes(r, FALSE);
    }
    return G_SOURCE_REMOVE;
}

static void toggle_desktop(MetaDisplay *display)
{
    MetaWorkspaceManager *manager = meta_display_get_workspace_manager(display);
    MetaWorkspace *workspace = meta_workspace_manager_get_active_workspace(manager);
    guint32 time = meta_display_get_current_time_roundtrip(display);
    if (workspace->showing_desktop) {
        meta_workspace_manager_unshow_desktop(manager);
        meta_workspace_focus_default_window(workspace, NULL, time);
    } else {
        meta_workspace_manager_show_desktop(manager, time);
    }
}

typedef struct {
    const char *key, *command;
    guint action;
    gboolean app;
} Binding;

static Binding bindings[] = {
    {"<Super>l", "/usr/libexec/uflinux-lock"},
    {"XF86ScreenSaver", "/usr/libexec/uflinux-lock"},
    {"<Super>r", "uflinux-desktop --start-menu"},
    {"<Super>space", "uflinux-desktop --start-menu"},
    {"<Super>s", "uflinux-desktop --search"},
    {"XF86Search", "uflinux-desktop --search"},
    {"<Super>Return", "ptyxis --new-window", .app = TRUE},
    {"<Super>e", "uflinux-files", .app = TRUE},
    {"<Super>i", "uflinux-settings", .app = TRUE},
    {"<Super>p", "uflinux-settings --page displays", .app = TRUE},
    {"XF86Display", "uflinux-settings --page displays", .app = TRUE},
    {"XF86WLAN", "uflinux-settings --page network", .app = TRUE},
    {"<Super>d", "show-desktop"},
    {"<Super>Tab", "overview"},
    {"<Super>a", "applications"},
    {"<Super>m", "minimize"},
    {"<Super>z", "snap"},
    {"<Super><Control>Left", "previous"},
    {"<Super><Control>Right", "next"},
    {"<Super><Control><Shift>Left", "move-previous"},
    {"<Super><Control><Shift>Right", "move-next"},
    {"Print", "uflinux-screencapture", .app = TRUE},
    {"<Shift>Print", "uflinux-screencapture --record", .app = TRUE},
    {"<Control>Print", "uflinux-screencapture --record", .app = TRUE},
    {"XF86AudioRaiseVolume", "uflinux-settingsctl volume 5 --osd"},
    {"XF86AudioLowerVolume", "uflinux-settingsctl volume -5 --osd"},
    {"XF86AudioMute", "uflinux-settingsctl mute --osd"},
    {"XF86AudioMicMute", "uflinux-settingsctl mic-mute --osd"},
    {"XF86AudioPlay", "playerctl --no-messages play-pause"},
    {"XF86AudioPause", "playerctl --no-messages pause"},
    {"XF86AudioPrev", "playerctl --no-messages previous"},
    {"XF86AudioNext", "playerctl --no-messages next"},
    {"XF86AudioStop", "playerctl --no-messages stop"},
    {"XF86MonBrightnessUp", "uflinux-settingsctl brightness 5 --osd"},
    {"XF86MonBrightnessDown", "uflinux-settingsctl brightness -5 --osd"},
};

#include "rules.h"
#include "portal.h"

static void overlay_key(MetaDisplay *display, UfPlugin *self)
{
    if (screen_lock.cover) return;
    if (self->super_overview || self->activities) { activities(self); return; }
    close_overview(self);
    g_spawn_command_line_async("uflinux-desktop --start-menu", NULL);
}

static void shortcut(MetaDisplay *display, guint action, ClutterInputDevice *device,
                     guint time, UfPlugin *self)
{
    for (guint i = 0; i < G_N_ELEMENTS(bindings); i++) {
        if (!action || bindings[i].action != action) continue;
        const char *cmd = bindings[i].command;
        if (locked() && !media_key(&bindings[i])) return;
        if (g_str_has_suffix(bindings[i].key, "Mute")) return;
        if (g_str_equal(cmd, "next") || g_str_equal(cmd, "previous") || g_str_has_prefix(cmd, "move-"))
            navigate_workspace(display, cmd, time);
        else if (g_str_equal(cmd, "overview")) activities(self);
        else if (g_str_equal(cmd, "applications")) desktop_action(self, "applications");
        else if (g_str_equal(cmd, "snap")) snap_layouts(self);
        else if (g_str_equal(cmd, "show-desktop")) toggle_desktop(display);
        else if (g_str_equal(cmd, "minimize")) {
            MetaWindow *window = meta_display_get_focus_window(display);
            if (window && !meta_window_is_skip_taskbar(window)) meta_window_minimize(window);
        } else if (bindings[i].app && self->priority.session) {
            g_autofree char *launch = g_strconcat("/usr/libexec/uflinux-workload app ", cmd, NULL);
            g_spawn_command_line_async(launch, NULL);
        } else g_spawn_command_line_async(cmd, NULL);
        return;
    }
    portal_event(self, action, time, TRUE);
}

static void layout_changed(UfPlugin *self)
{
    cancel_resizes(self);
    self->layout_change = TRUE;
    close_overview(self);
    lock_layout();
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    for (GList *w = windows; w; w = w->next) {
        UfLayer *layer = g_object_get_data(w->data, "uf-layer");
        if (layer) layer_layout(layer, w->data);
        else shell_role(w->data, NULL, self);
        reflow_snap(self, w->data);
    }
    self->layout_change = FALSE;
}

static void watch_window(MetaDisplay *display, MetaWindow *window, UfPlugin *self)
{
    if (meta_window_is_override_redirect(window)) return;
    if (kiosk) {
        if (meta_window_get_window_type(window) == META_WINDOW_NORMAL)
            meta_window_make_fullscreen(window);
        return;
    }
    const char *menu_props[] = { "notify::main-monitor", "notify::gtk-unique-bus-name",
        "notify::gtk-application-object-path", "notify::gtk-window-object-path",
        "notify::gtk-app-menu-object-path", "notify::gtk-menubar-object-path" };
    for (guint i = 0; i < G_N_ELEMENTS(menu_props); i++)
        g_signal_connect_object(window, menu_props[i], G_CALLBACK(menu_notify), self, 0);
    g_signal_connect_object(window, "notify::title", G_CALLBACK(shell_role), self, 0);
    g_signal_connect_object(window, "unmanaged", G_CALLBACK(removed), self, 0);
    g_signal_connect_object(window, "notify::fullscreen", G_CALLBACK(focus_changed), self, G_CONNECT_SWAPPED);
    g_signal_connect_object(window, "notify::title", G_CALLBACK(changed), self, G_CONNECT_SWAPPED);
    g_signal_connect_object(window, "position-changed", G_CALLBACK(dock_geometry_changed), self, 0);
    g_signal_connect_object(window, "size-changed", G_CALLBACK(dock_geometry_changed), self, 0);
    g_signal_connect_object(window, "notify::skip-taskbar", G_CALLBACK(check_docks), self, G_CONNECT_SWAPPED);
    g_signal_connect_object(window, "notify::on-all-workspaces", G_CALLBACK(check_docks), self, G_CONNECT_SWAPPED);
    g_signal_connect_object(window, "notify::minimized", G_CALLBACK(focus_changed), self, G_CONNECT_SWAPPED);
    if (meta_window_get_client_type(window) == META_WINDOW_CLIENT_TYPE_WAYLAND)
        g_signal_connect_object(window, "notify::mapped", G_CALLBACK(changed), self, G_CONNECT_SWAPPED);
    g_signal_connect_object(window, "workspace-changed", G_CALLBACK(workspaces_changed), self, G_CONNECT_SWAPPED);
    workspaces_changed(self);
}

#include "wallpaper.h"

static void method(GDBusConnection *bus, const char *sender, const char *path,
                   const char *interface, const char *name, GVariant *params,
                   GDBusMethodInvocation *call, gpointer data)
{
    if (g_str_equal(name, "Wallpaper") || g_str_equal(name, "ClearWallpaper")) {
        if (wallpaper_request(data, params, call, g_str_equal(name, "ClearWallpaper")))
            g_dbus_method_invocation_return_value(call, NULL);
        else
            g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                                                         "Wallpaper upload declined");
        return;
    }
    if (g_str_equal(name, "BindShortcut") || g_str_equal(name, "UnbindShortcut")) {
        portal_bind(data, sender, params, call, g_str_equal(name, "UnbindShortcut"));
        return;
    }
    if (g_str_equal(name, "WindowRules")) {
        UfPlugin *self = data;
        g_clear_pointer(&self->rules, g_variant_unref);
        if (g_variant_get_size(params) <= 65536) self->rules = g_variant_get_child_value(params, 0);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "Bindings")) {
        g_autoptr(GVariant) keys = g_variant_get_child_value(params, 0);
        if (!locked() && g_variant_get_size(params) <= 4096 && rebind(data, keys))
            g_dbus_method_invocation_return_value(call, NULL);
        else
            g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_BUSY,
                                                          "Shortcut unavailable");
        return;
    }
    if (g_str_equal(name, "GetFrameScheduler")) {
        g_dbus_method_invocation_return_value(call, g_variant_new("(s)", scheduler_names[uf_scheduler]));
        return;
    }
    if (g_str_equal(name, "Configure")) {
        configure(data, params);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "Preferences")) {
        preferences(data, params);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "InputProfiles")) {
        ClutterSeat *seat = meta_backend_get_default_seat(((UfPlugin *)data)->backend);
        if (META_IS_SEAT_NATIVE(seat) && g_variant_get_size(params) <= 262144)
            meta_seat_native_run_impl_task(META_SEAT_NATIVE(seat), input_task,
                g_variant_get_child_value(params, 0), (GDestroyNotify)g_variant_unref);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "ListPointing")) {
        list_pointing(data, call);
        return;
    }
    if (g_str_equal(name, "Power")) {
        gboolean enabled;
        g_variant_get(params, "(b)", &enabled);
        UfPlugin *self = data;
        meta_monitor_manager_set_power_save_mode(meta_backend_get_monitor_manager(self->backend),
            enabled ? META_POWER_SAVE_ON : META_POWER_SAVE_OFF);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (screen_lock.cover && !(g_str_equal(role, "test") && g_str_equal(name, "TestKey"))) {
        g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_PERMISSION_DENIED, "Session locked");
        return;
    }
    MetaDisplay *display = meta_plugin_get_display(data);
    MetaWorkspace *active = meta_workspace_manager_get_active_workspace(
        meta_display_get_workspace_manager(display));
    if (g_str_equal(name, "MenuInfo")) {
        menu_info(data, display, params, call);
        return;
    }
    if (g_str_equal(name,"OverviewState") || g_str_equal(name,"OverviewScene")) {
        overview_state(display, call, g_str_equal(name,"OverviewScene"));
        return;
    }
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    if (g_str_equal(name,"PreviewWindows") || g_str_equal(name,"PreviewScene") || g_str_equal(name,"SlideScene") || g_str_equal(name,"WorkspaceAction")) {
        if (g_str_equal(name,"WorkspaceAction")) workspace_action(data,params,windows);
        else preview_windows(data,params,windows);
        g_dbus_method_invocation_return_value(call,NULL);
        return;
    }
    if (g_str_equal(name, "WindowMenu")) {
        guint64 id;
        g_variant_get(params, "(t)", &id);
        MetaWindow *win = meta_display_get_focus_window(display);
        if (!win || meta_window_get_id(win) != id || meta_window_is_skip_taskbar(win)) {
            g_dbus_method_invocation_return_value(call, g_variant_new("((sssss))", "", "", "", "", ""));
            return;
        }
        g_dbus_method_invocation_return_value(call, g_variant_new("((sssss))",
            meta_window_get_gtk_unique_bus_name(win) ?: "",
            meta_window_get_gtk_application_object_path(win) ?: "",
            meta_window_get_gtk_window_object_path(win) ?: "",
            meta_window_get_gtk_app_menu_object_path(win) ?: "",
            meta_window_get_gtk_menubar_object_path(win) ?: ""));
        return;
    }
    if (g_str_equal(name, "WindowBounds")) {
        guint64 id;
        g_variant_get(params, "(t)", &id);
        MtkRectangle bounds = {0};
        for (GList *l = windows; l; l = l->next) {
            MetaWindow *win = l->data;
            if (meta_window_get_id(win) == id && !meta_window_is_skip_taskbar(win) &&
                !meta_window_is_override_redirect(win) && meta_window_showing_on_its_workspace(win) &&
                meta_window_located_on_workspace(win, active)) {
                meta_window_get_frame_rect(win, &bounds);
                break;
            }
        }
        g_dbus_method_invocation_return_value(call, g_variant_new("((iiii))",
            bounds.x, bounds.y, bounds.width, bounds.height));
        return;
    }
    // The GNOME portal handles consent and creates a Mutter ScreenCast session.
    // Its chooser uses the same opaque IDs that RecordWindow accepts.
    gboolean portal = g_str_equal(name, "GetWindows");
    if (portal || g_str_equal(name, "ListWindows")) {
        GVariantBuilder list;
        g_variant_builder_init(&list, G_VARIANT_TYPE(portal ? "a{ta{sv}}" : "a(tssbbbb)"));
        for (GList *l = windows; l; l = l->next) {
            MetaWindow *win = l->data;
            if (meta_window_is_skip_taskbar(win) || meta_window_is_override_redirect(win)) continue;
            // Before the first Wayland buffer a window snapshot would allocate
            // a monitor-sized stream. notify::mapped publishes the ready window.
            if (!portal && meta_window_get_client_type(win) == META_WINDOW_CLIENT_TYPE_WAYLAND &&
                !win->mapped) continue;
            const char *app = meta_window_get_gtk_application_id(win);
            if (!app) app = meta_window_get_sandboxed_app_id(win);
            if (!app) app = meta_window_get_wm_class(win);
            if (portal) {
                GVariantBuilder props;
                g_variant_builder_init(&props, G_VARIANT_TYPE_VARDICT);
                g_variant_builder_add(&props, "{sv}", "app-id", g_variant_new_string(app ?: ""));
                g_variant_builder_add(&props, "{sv}", "title", g_variant_new_string(meta_window_get_title(win) ?: ""));
                g_variant_builder_add(&props, "{sv}", "time-since-user-time",
                    g_variant_new_uint32(meta_display_get_current_time(display) - meta_window_get_user_time(win)));
                g_variant_builder_add(&list, "{ta{sv}}", meta_window_get_id(win), &props);
                continue;
            }
            gboolean minimized = FALSE;
            g_object_get(win, "minimized", &minimized, NULL);
            g_variant_builder_add(&list, "(tssbbbb)", meta_window_get_id(win), app ?: "",
                meta_window_get_title(win) ?: "", win == meta_display_get_focus_window(display),
                minimized, meta_window_located_on_workspace(win, active), meta_window_is_fullscreen(win));
        }
        g_dbus_method_invocation_return_value(call, g_variant_new(portal ? "(a{ta{sv}})" : "(a(tssbbbb))", &list));
        return;
    }
    if (g_str_equal(name, "TestState") || g_str_equal(name, "TestOutput") ||
        g_str_equal(name, "TestGeometry") || g_str_equal(name, "TestKey")) {
        UfPlugin *self = data;
        MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
        if (!g_str_equal(role, "test") || !meta_monitor_manager_get_virtual_monitors(manager)) {
            g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_NOT_SUPPORTED,
                                                         "Requires a virtual test session");
            return;
        }
        if (g_str_equal(name, "TestKey")) {
            guint keysym;
            gboolean pressed;
            g_variant_get(params, "(ub)", &keysym, &pressed);
            if (!self->test_keyboard) {
                ClutterSeat *seat = meta_backend_get_default_seat(self->backend);
                self->test_keyboard = clutter_seat_create_virtual_device(seat, CLUTTER_KEYBOARD_DEVICE);
            }
            // Exercise the local seat even when a session lock revokes remote input.
            clutter_virtual_input_device_notify_keyval(self->test_keyboard, g_get_monotonic_time(),
                keysym, pressed ? CLUTTER_KEY_STATE_PRESSED : CLUTTER_KEY_STATE_RELEASED);
            g_dbus_method_invocation_return_value(call, NULL);
            return;
        }
        if (g_str_equal(name, "TestState")) {
            GVariantBuilder outputs, workspaces, cells;
            g_variant_builder_init(&outputs, G_VARIANT_TYPE("a(sbiiiiiiii)"));
            g_variant_builder_init(&workspaces, G_VARIANT_TYPE("aat"));
            g_variant_builder_init(&cells, G_VARIANT_TYPE("a(iiii)"));
            for (GList *l = meta_monitor_manager_get_monitors(manager); l; l = l->next) {
                const char *connector = meta_monitor_get_connector(l->data);
                int n = meta_monitor_manager_get_monitor_for_connector(manager, connector);
                if (n < 0) continue;
                MtkRectangle bounds, area;
                meta_display_get_monitor_geometry(display, n, &bounds);
                meta_workspace_get_work_area_for_monitor(active, n, &area);
                g_variant_builder_add(&outputs, "(sbiiiiiiii)", connector,
                    n == meta_display_get_current_monitor(display),
                    bounds.x, bounds.y, bounds.width, bounds.height,
                    area.x, area.y, area.width, area.height);
            }
            MetaWorkspaceManager *wm = meta_display_get_workspace_manager(display);
            for (GList *l = meta_workspace_manager_get_workspaces(wm); l; l = l->next) {
                g_variant_builder_open(&workspaces, G_VARIANT_TYPE("at"));
                g_autoptr(GList) list = meta_display_get_tab_list(display, META_TAB_LIST_NORMAL, l->data);
                for (GList *w = list; w; w = w->next)
                    g_variant_builder_add(&workspaces, "t", meta_window_get_id(w->data));
                g_variant_builder_close(&workspaces);
            }
            int selected = -1;
            MtkRectangle preview = {0};
            if (self->preview && self->edge_preview) preview=self->edge_rect;
            if (self->snap_cells) {
                selected = self->selected;
                if (selected >= 0 && self->preview)
                    preview = snap_cell(self, selected)->target.rect;
                for (guint i = 0; i < self->snap_cells->len; i++) {
                    MtkRectangle r = snap_cell(self, i)->bounds;
                    g_variant_builder_add(&cells, "(iiii)", r.x, r.y, r.width, r.height);
                }
            }
            g_dbus_method_invocation_return_value(call,
                g_variant_new("(a(sbiiiiiiii)aata(iiii)ibbb(iiii))", &outputs, &workspaces,
                    &cells, selected, !!self->overview || !!self->activities, self->drag_grid, !!self->moving,
                    preview.x, preview.y, preview.width, preview.height));
            return;
        }
        if (g_str_equal(name, "TestGeometry")) {
            GVariantBuilder list;
            g_variant_builder_init(&list, G_VARIANT_TYPE("a(tiiiiiiii)"));
            for (GList *l = windows; l; l = l->next) {
                MetaWindow *win = l->data;
                if (meta_window_is_skip_taskbar(win) || meta_window_get_monitor(win) < 0) continue;
                MtkRectangle r;
                meta_window_get_frame_rect(win, &r);
                SavedSnap *saved = g_object_get_data(G_OBJECT(win), "uf-snap");
                Snap snap = saved ? saved->target : (Snap){0};
                g_variant_builder_add(&list, "(tiiiiiiii)", meta_window_get_id(win),
                    r.x, r.y, r.width, r.height, snap.left, snap.top, snap.right, snap.bottom);
            }
            g_dbus_method_invocation_return_value(call, g_variant_new("(a(tiiiiiiii))", &list));
            return;
        }
        guint width, height;
        g_variant_get(params, "(uu)", &width, &height);
        if (!width && !height) g_clear_object(&self->test_output);
        else if (!self->test_output && width >= 320 && height >= 240 && width <= 4096 && height <= 4096) {
            g_autoptr(MetaVirtualMonitorInfo) info =
                meta_virtual_monitor_info_new_simple(width, height, 60.f, "UFlinux", "Test", "01");
            g_autoptr(GError) error = NULL;
            self->test_output = meta_monitor_manager_create_virtual_monitor(manager, info, &error);
            if (!self->test_output) {
                g_dbus_method_invocation_return_gerror(call, error);
                return;
            }
        } else {
            g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                                                         "Invalid test monitor or already connected");
            return;
        }
        meta_monitor_manager_reload(manager);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "ResizeVirtual")) {
        guint32 width, height;
        g_variant_get(params, "(uu)", &width, &height);
        UfPlugin *self = data;
        MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
        GList *monitors = meta_monitor_manager_get_virtual_monitors(manager);
        if ((!g_str_equal(role, "rds") && !g_str_equal(role, "test")) || !monitors || monitors->next ||
            !width || !height || width > 8192 || height > 8192 || width * height > 33554432) {
            g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                                                         "Invalid remote monitor or size");
            return;
        }
        MetaVirtualMonitor *monitor = monitors->data;
        const MetaCrtcModeInfo *mode = meta_crtc_mode_get_info(meta_virtual_monitor_get_crtc_mode(monitor));
        g_autolist(MetaVirtualModeInfo) modes = NULL;
        modes = g_list_prepend(modes, meta_virtual_mode_info_new(width, height, mode->refresh_rate));
        meta_virtual_monitor_set_modes(monitor, modes);
        meta_monitor_manager_reload(manager);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    if (g_str_equal(name, "Quit")) {
        g_dbus_method_invocation_return_value(call, NULL);
        meta_context_terminate(meta_display_get_context(display));
        return;
    }
    guint64 id;
    const char *action;
    g_variant_get(params, "(t&s)", &id, &action);
    if (!id && (g_str_equal(action, "show-desktop") || g_str_equal(action, "overview") || g_str_equal(action, "snap"))) {
        if (g_str_equal(action, "overview")) activities(data);
        else if (g_str_equal(action, "snap")) snap_layouts(data);
        else toggle_desktop(display);
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    for (GList *l = windows; l; l = l->next) {
        MetaWindow *win = l->data;
        if (meta_window_get_id(win) != id || meta_window_is_override_redirect(win)) continue;
        guint32 time = meta_display_get_current_time_roundtrip(display);
        if (g_str_equal(action, "overview-focus")) {
            meta_window_activate(win, time);
            return_from_overview(data, win);
        } else if (g_str_equal(action, "focus")) meta_window_activate(win, time);
        else if (g_str_equal(action, "minimize")) meta_window_minimize(win);
        else if (g_str_equal(action, "maximize")) meta_window_maximize(win);
        else if (g_str_equal(action, "restore")) {
            restore_snap(data, win);
            meta_window_unminimize(win);
        } else if (g_str_equal(action, "close")) meta_window_delete(win, time);
        else break;
        g_dbus_method_invocation_return_value(call, NULL);
        return;
    }
    g_dbus_method_invocation_return_error_literal(call, G_IO_ERROR, G_IO_ERROR_INVALID_ARGUMENT,
                                                  "Unknown window or action");
}

static gboolean key_request(gint fd, GIOCondition condition, gpointer data);

static void key_done(GObject *source, GAsyncResult *res, gpointer data)
{
    UfPlugin *self = data;
    gboolean ok = meta_backend_set_keymap_finish(self->backend, res, NULL);
    if (ok) {
        g_clear_pointer(&self->keymap, meta_keymap_description_unref);
        self->keymap = meta_keymap_description_ref(meta_backend_get_keymap_description(self->backend));
    }
    if (self->changing) {
        send(self->key_fd, ok ? "1" : "0", 1, MSG_NOSIGNAL);
        self->changing = FALSE;
    } else if (self->key_fd >= 0 && !self->key_watch) {
        self->key_watch = g_unix_fd_add(self->key_fd, G_IO_IN | G_IO_HUP, key_request, self);
    }
    g_object_unref(self);
}

static void apply_keys(UfPlugin *self, const char *layout, const char *variant)
{
    g_autoptr(MetaKeymapDescription) desc = meta_keymap_description_new_from_rules(
        g_getenv("XKB_DEFAULT_MODEL") ?: "", layout, variant,
        g_getenv("XKB_DEFAULT_OPTIONS") ?: "", NULL, NULL);
    meta_backend_set_keymap_async(self->backend, desc, 0, NULL, key_done, g_object_ref(self));
}

static gboolean key_request(gint fd, GIOCondition condition, gpointer data)
{
    UfPlugin *self = data;
    char buf[130];
    ssize_t n = recv(fd, buf, sizeof(buf)-1, MSG_TRUNC);
    if (n <= 0) {
        self->key_watch = 0;
        return G_SOURCE_REMOVE;
    }
    if (n < sizeof(buf) && !memchr(buf, 0, n) && !self->changing) {
        buf[n] = 0;
        if (g_regex_match_simple("\\A[a-zA-Z0-9_-]{1,64}:[a-zA-Z0-9_-]{0,64}\\z", buf, 0, 0)) {
            char *variant = strchr(buf, ':');
            *variant++ = 0;
            self->changing = TRUE;
            apply_keys(self, buf, variant);
            return G_SOURCE_CONTINUE;
        }
    }
    send(fd, "0", 1, MSG_NOSIGNAL);
    return G_SOURCE_CONTINUE;
}

static MetaKeymapDescription *reset_keys(MetaBackend *backend, UfPlugin *self)
{
    return self->keymap ? meta_keymap_description_ref(self->keymap) : NULL;
}

#include "boot.h"

static void presented(ClutterStage *stage, ClutterStageView *view, ClutterFrameInfo *info,
                      UfPlugin *self)
{
    if (!painted || !info->presentation_time) return;
    if (!boot_presented(stage, view, info)) return;
    g_signal_handlers_disconnect_by_func(stage, presented, self);
    int fd = open("/run/uflinux-first-frame", O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd >= 0) {
        g_autofree char *ack = g_strconcat(role, boot_crossfaded ? " crossfade" : "", NULL);
        if (write(fd, ack, strlen(ack)) < 0)
            g_warning("Splash handoff failed");
        else
            g_message("Splash handoff: answered %s", ack);
        close(fd);
    }
}

static void first_frame(MetaWindowActor *actor, UfPlugin *self)
{
    if (!painted && clutter_actor_is_mapped(CLUTTER_ACTOR(actor))) {
        painted = TRUE;
        if (boot_cover && !boot_views) {
            g_message("Splash handoff: the greeter has a first frame");
            boot_wait(CLUTTER_STAGE(meta_backend_get_stage(self->backend)));
        }
        clutter_actor_queue_redraw(CLUTTER_ACTOR(actor));
    }
}

static void map_window(MetaPlugin *plugin, MetaWindowActor *actor)
{
    if (!kiosk) {
        MetaWindow *window = meta_window_actor_get_meta_window(actor);
        shell_role(window, NULL, (UfPlugin *)plugin);
        apply_rules((UfPlugin *)plugin, window);
    }
    if (kiosk && !painted &&
        (!boot_cover || meta_window_get_window_type(meta_window_actor_get_meta_window(actor)) == META_WINDOW_NORMAL))
        g_signal_connect_object(actor, "first-frame", G_CALLBACK(first_frame), plugin, 0);
    animate_window(plugin, actor, MAP, meta_plugin_map_completed);
}

// Paint-level regression tests need the rendered actor, not just the
// requested frame geometry. Never connect this handler in desktop sessions.
static void trace_paint(ClutterStage *stage, ClutterStageView *view, ClutterFrame *frame, UfPlugin *self)
{
    MetaWindow *win = meta_display_get_focus_window(meta_plugin_get_display(META_PLUGIN(self)));
    if (!win) return;
    ClutterActor *a = CLUTTER_ACTOR(meta_window_get_compositor_private(win));
    if (!a || !clutter_actor_is_mapped(a)) return;
    MtkRectangle r, b;
    float x, y, w, h;
    meta_window_get_frame_rect(win, &r);
    meta_window_get_buffer_rect(win, &b);
    clutter_actor_get_transformed_position(a, &x, &y);
    clutter_actor_get_transformed_size(a, &w, &h);
    g_printerr("PAINT %" G_GINT64_FORMAT " %d %d %d %d %d %d %d %d %.1f %.1f %.1f %.1f %d\n",
        g_get_monotonic_time(), r.x, r.y, r.width, r.height, b.x, b.y, b.width, b.height,
        x, y, w, h, clutter_actor_get_opacity(a));
}

static void start(MetaPlugin *plugin)
{
    UfPlugin *self = (UfPlugin *)plugin;
    MetaDisplay *display = meta_plugin_get_display(plugin);
    MetaBackend *backend = meta_context_get_backend(meta_display_get_context(display));
    self->backend = backend;
    ClutterActor *stage = meta_backend_get_stage(backend);
    g_signal_connect_object(display, "window-created", G_CALLBACK(watch_window), self, 0);
    g_signal_connect_object(backend, "reset-keymap-description", G_CALLBACK(reset_keys), self, 0);
    if (g_str_equal(role, "test") && g_getenv("UFLINUX_MOTION_TRACE"))
        g_signal_connect_object(stage, "after-paint", G_CALLBACK(trace_paint), self, 0);
    self->key_fd = parent_fd;
    apply_keys(self, g_getenv("XKB_DEFAULT_LAYOUT") ?: "us", g_getenv("XKB_DEFAULT_VARIANT") ?: "");
    if (kiosk) {
        boot_start(self, stage);
        g_signal_connect_object(stage, "presented", G_CALLBACK(presented), self, 0);
        MetaRemoteAccessController *remote = meta_backend_get_remote_access_controller(backend);
        if (remote) meta_remote_access_controller_inhibit_remote_access(remote);
    } else {
        static const GDBusInterfaceVTable vtable = {.method_call = method};
        g_autoptr(GDBusNodeInfo) node = g_dbus_node_info_new_for_xml(xml, NULL);
        self->bus = g_bus_get_sync(G_BUS_TYPE_SESSION, NULL, NULL);
        if (self->bus) {
            self->portal_watch = g_bus_watch_name_on_connection(self->bus,
                "org.freedesktop.impl.portal.desktop.uflinux", G_BUS_NAME_WATCHER_FLAGS_NONE,
                portal_ready, portal_lost, self, NULL);
            self->registration = g_dbus_connection_register_object(self->bus, PATH,
                node->interfaces[0], &vtable, self, NULL, NULL);
            self->portal_registration = g_dbus_connection_register_object(self->bus, INTROSPECT_PATH,
                node->interfaces[1], &vtable, self, NULL, NULL);
            self->portal_id = g_bus_own_name_on_connection(self->bus, INTROSPECT,
                G_BUS_NAME_OWNER_FLAGS_NONE, NULL, NULL, NULL, NULL);
            self->bus_id = g_bus_own_name_on_connection(self->bus, BUS, G_BUS_NAME_OWNER_FLAGS_NONE,
                                                         NULL, NULL, NULL, NULL);
        }
        swipe_shell = self;
        init_layers(self, display);
        init_appmenu(self, display);
        if (strcmp(role, "rds")) {
            init_lock(self, display, stage);
            wl_global_create(screen_lock.wayland->wayland_display, &ext_idle_notifier_v1_interface,
                             1, backend, idle_bind);
        }
        ClutterSeat *seat = meta_backend_get_default_seat(backend);
        g_signal_connect_object(seat, "device-added", G_CALLBACK(devices_changed), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(seat, "device-removed", G_CALLBACK(devices_changed), self, G_CONNECT_SWAPPED);
        self->prioritize = self->snap_key = self->preview = self->indicator = TRUE;
        self->threshold = 44;
        self->previews = TRUE;
        meta_keybindings_set_custom_handler("unmaximize", unmaximize_key, self, NULL);
        meta_keybindings_set_custom_handler("switch-applications", switch_window, self, NULL);
        meta_keybindings_set_custom_handler("switch-applications-backward", switch_window, self, NULL);
        uf_init_priority(&self->priority);
        if (!g_signal_lookup("uf-snap-motion", META_TYPE_DISPLAY))
            g_signal_new("uf-snap-motion", META_TYPE_DISPLAY, G_SIGNAL_RUN_LAST, 0,
                         NULL, NULL, NULL, G_TYPE_NONE, 2, G_TYPE_INT, G_TYPE_INT);
        g_signal_connect_object(display, "uf-snap-motion", G_CALLBACK(drag_motion), self, 0);
        g_signal_connect_object(display, "grab-op-begin", G_CALLBACK(drag_begin), self, 0);
        g_signal_connect_object(display, "grab-op-end", G_CALLBACK(drag_end), self, 0);
        g_signal_connect_object(display, "overlay-key", G_CALLBACK(overlay_key), self, 0);
        g_signal_connect_object(display, "accelerator-deactivated", G_CALLBACK(shortcut_released), self, 0);
        g_signal_connect_object(display, "accelerator-activated", G_CALLBACK(shortcut), self, 0);
        for (guint i = 0; i < G_N_ELEMENTS(bindings); i++)
            bindings[i].action = meta_display_grab_accelerator(display, bindings[i].key,
                g_str_has_suffix(bindings[i].command, "5 --osd") ?
                    META_KEY_BINDING_NONE : META_KEY_BINDING_IGNORE_AUTOREPEAT |
                    (g_str_has_suffix(bindings[i].key, "Mute") ? META_KEY_BINDING_TRIGGER_RELEASE : 0));
        g_signal_connect_object(meta_backend_get_monitor_manager(backend), "monitors-changed",
                                G_CALLBACK(layout_changed), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(meta_display_get_workspace_manager(display), "workspace-added",
                                G_CALLBACK(reserve_panels), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(meta_display_get_workspace_manager(display), "notify::n-workspaces",
                                G_CALLBACK(workspaces_changed), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(display, "notify::focus-window", G_CALLBACK(focus_changed), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(meta_display_get_workspace_manager(display), "active-workspace-changed",
                                G_CALLBACK(workspaces_changed), self, G_CONNECT_SWAPPED);
        g_signal_connect_object(meta_display_get_workspace_manager(display), "showing-desktop-changed",
                                G_CALLBACK(check_docks), self, G_CONNECT_SWAPPED);
        meta_prefs_add_listener(workspace_pref_changed, self);
        self->pref_listener = TRUE;
        workspaces_changed(self);
    }
    clutter_actor_show(stage);
}

static void dispose(GObject *object)
{
    UfPlugin *self = (UfPlugin *)object;
    boot_clear();
    cancel_resizes(self);
    if (swipe_shell == self) swipe_shell = NULL;
    g_clear_handle_id(&self->reflow, g_source_remove);
    g_clear_object(&self->test_keyboard);
    if (self->pref_listener) {
        meta_prefs_remove_listener(workspace_pref_changed, self);
        self->pref_listener = FALSE;
    }
    close_overview(self);
    g_clear_object(&self->test_output);
    uf_clear_priority(&self->priority);
    g_clear_handle_id(&self->corner_timer, g_source_remove);
    g_clear_pointer(&self->layouts, g_variant_unref);
    g_clear_pointer(&self->rules, g_variant_unref);
    g_clear_pointer(&self->bindings, g_variant_unref);
    g_clear_handle_id(&self->pending, g_source_remove);
    g_clear_handle_id(&self->key_watch, g_source_remove);
    g_clear_handle_id(&self->bus_id, g_bus_unown_name);
    g_clear_handle_id(&self->portal_id, g_bus_unown_name);
    if (self->portal_registration) {
        g_dbus_connection_unregister_object(self->bus, self->portal_registration);
        self->portal_registration = 0;
    }
    if (self->registration) {
        g_dbus_connection_unregister_object(self->bus, self->registration);
        self->registration = 0;
    }
    for (int i = 0; i < 2; i++) {
        g_clear_handle_id(&self->menu_watches[i], g_bus_unwatch_name);
        g_clear_pointer(&self->menu_owners[i], g_free);
    }
    g_clear_handle_id(&self->portal_watch, g_bus_unwatch_name);
    g_clear_pointer(&self->portal_owner, g_free);
    g_clear_pointer(&self->portal_keys, g_hash_table_unref);
    g_clear_object(&self->bus);
    g_clear_pointer(&self->keymap, meta_keymap_description_unref);
    G_OBJECT_CLASS(uf_plugin_parent_class)->dispose(object);
}

static gboolean filter_binding(MetaPlugin *plugin, MetaKeyBinding *binding)
{
    if (kiosk) return TRUE;
    if (!locked()) return FALSE;
    for (guint i = 0; i < G_N_ELEMENTS(bindings); i++) {
        if (!bindings[i].action || !media_key(&bindings[i])) continue;
        g_autofree char *name = meta_external_binding_name_for_action(bindings[i].action);
        if (g_str_equal(name, meta_key_binding_get_name(binding))) return FALSE;
    }
    return TRUE;
}

static void uf_plugin_class_init(UfPluginClass *klass)
{
    G_OBJECT_CLASS(klass)->dispose = dispose;
    klass->keybinding_filter = filter_binding;
    klass->start = start;
    klass->map = map_window;
    klass->size_change = resize_window;
    klass->size_changed = resize_changed;
    klass->switch_workspace = workspace_effect;
    klass->destroy = destroy_window;
    klass->minimize = minimize_window;
    klass->unminimize = restore_window;
    // Mutter calls this before every size_change. Preserve the current
    // visible rectangle until the next effect can take it over.
    klass->kill_window_effects = end_effect;
}

static void uf_plugin_init(UfPlugin *self)
{
    self->key_fd = -1;
    self->accent = 0x3584e4;
    self->link = 0x61a7ff;
}

static void exited(GPid pid, int status, gpointer context)
{
    primary = 0;
    if (status)
        meta_context_terminate_with_error(context, g_error_new_literal(G_IO_ERROR, G_IO_ERROR_FAILED,
                                                                       "Session program exited abnormally"));
    else
        meta_context_terminate(context);
}

static gboolean stop(gpointer context)
{
    meta_context_terminate(context);
    return G_SOURCE_REMOVE;
}

static void launch(MetaMonitorManager *manager, MetaContext *context)
{
    if (!meta_monitor_manager_get_logical_monitors(manager)) return;
    g_signal_handlers_disconnect_by_func(manager, launch, context);
    g_autoptr(GError) error = NULL;
    g_auto(GStrv) env = g_get_environ();
    ClutterBackend *backend = meta_backend_get_clutter_backend(meta_context_get_backend(context));
    CoglContext *cogl = clutter_backend_get_cogl_context(backend);
    gboolean accelerated = cogl_renderer_is_hardware_accelerated(cogl_context_get_renderer(cogl));
    // This Mutter build advertises ext_background_effect_manager_v1.
    env = g_environ_setenv(env, "UFLINUX_BACKGROUND_EFFECT", accelerated ? "1" : "0", TRUE);
    env = g_environ_setenv(env, "UFLINUX_RENDERER",
        accelerated ? "UFlinux / Mutter / GPU" : "UFlinux / Mutter / software", TRUE);
    env = g_environ_setenv(env, "UFLINUX_SOFTWARE_RENDERING", accelerated ? "false" : "true", TRUE);
    if (!accelerated)
        env = g_environ_setenv(env, "GSK_RENDERER", "cairo", FALSE);
    int target_fd = 3;
    if (child_fd >= 0)
        env = g_environ_setenv(env, "UFLINUX_SETUP_KEYMAP_FD", "3", TRUE);
    if (!g_spawn_async_with_pipes_and_fds(NULL, (const gchar *const *)command,
        (const gchar *const *)env, G_SPAWN_SEARCH_PATH | G_SPAWN_DO_NOT_REAP_CHILD,
        NULL, NULL, -1, -1, -1, &child_fd, &target_fd, child_fd >= 0 ? 1 : 0,
        &primary, NULL, NULL, NULL, &error)) {
        meta_context_terminate_with_error(context, g_steal_pointer(&error));
        return;
    }
    if (child_fd >= 0) { close(child_fd); child_fd = -1; }
    g_child_watch_add(primary, exited, context);
}

static gboolean launch_ready(gpointer data)
{
    MetaContext *context = data;
    MetaMonitorManager *manager = meta_backend_get_monitor_manager(meta_context_get_backend(context));
    g_signal_connect(manager, "monitors-changed", G_CALLBACK(launch), context);
    launch(manager, context);
    return G_SOURCE_REMOVE;
}

int main(int argc, char **argv)
{
    setlocale(LC_ALL, "");
    signal(SIGPIPE, SIG_IGN);
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--")) {
            command = argv + i + 1;
            argc = i;
            argv[i] = NULL;
            break;
        }
    }
    g_autoptr(MetaContext) context = meta_create_context("UFlinux");
    g_autoptr(GError) error = NULL;
    gboolean version = FALSE;
    GOptionEntry entries[] = {
        {"role", 0, 0, G_OPTION_ARG_STRING, &role, "Session role", "desktop|greeter|installer|oobe|rds|test"},
        {"version", 0, 0, G_OPTION_ARG_NONE, &version, "Show version", NULL},
        {NULL}
    };
    meta_context_add_option_entries(context, entries, NULL);
    if (!meta_context_configure(context, &argc, &argv, &error)) goto failed;
    if (version) { g_print("uflinux-compositor %s\n", VERSION); return 0; }
    gboolean setup = !strcmp(role, "installer") || !strcmp(role, "oobe");
    kiosk = setup || !strcmp(role, "greeter");
    if (argc != 1 || (command && !*command) || (kiosk && !command) ||
        (!kiosk && strcmp(role, "desktop") && strcmp(role, "test") && strcmp(role, "rds"))) return 2;
    if (setup) {
        int fds[2];
        if (socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, fds) < 0) return 1;
        parent_fd = fds[0];
        child_fd = fds[1];
    }
    g_setenv("UFLINUX_COMPOSITOR", "mutter", TRUE);
    const char *policy = g_getenv("UFLINUX_FRAME_SCHEDULER");
    for (guint i = 0; i < G_N_ELEMENTS(scheduler_names); i++) {
        if (g_strcmp0(policy, scheduler_names[i]) == 0) {
            uf_scheduler = i;
            scheduler_override = TRUE;
            break;
        }
    }
    char pid[32];
    g_snprintf(pid, sizeof(pid), "%d", (int)getpid());
    g_setenv("UFLINUX_COMPOSITOR_PID", pid, TRUE);
    meta_context_set_plugin_gtype(context, uf_plugin_get_type());
    gboolean ready = meta_context_setup(context, &error);
    // Register before MetaDisplay routes touchpad events to Wayland clients.
    if (ready && !kiosk) clutter_event_add_filter(NULL, overview_swipe, NULL, NULL);
    if (!ready || !meta_context_start(context, &error)) {
        g_printerr("Backend initialization failed: %s\n", error->message);
        return 75;
    }
    g_unix_signal_add(SIGTERM, stop, context);
    meta_context_notify_ready(context);
    if (command) g_idle_add(launch_ready, context);
    if (!meta_context_run_main_loop(context, &error)) goto failed;
    if (primary) kill(primary, SIGTERM);
    return 0;
failed:
    g_printerr("uflinux-compositor: %s\n", error->message);
    return 1;
}
