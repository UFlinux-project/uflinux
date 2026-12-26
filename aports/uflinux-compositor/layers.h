// SPDX-License-Identifier: GPL-3.0-only
// Layer-shell surfaces use Mutter's normal Wayland window and frame machinery.
#pragma once
#include "layer-shell-server-protocol.h"
#include "wayland/meta-wayland-filter-manager.h"
#include "wayland/meta-wayland-shell-surface.h"
#include "wayland/meta-wayland-window-configuration.h"
#include "wayland/meta-window-wayland.h"
#include "core/meta-window-config-private.h"

gboolean uf_layer_popup(struct wl_resource *resource, MetaWaylandSurface *parent);

typedef struct {
    guint width, height, anchor, keyboard, level, edge;
    int margin[4], zone;
} LayerState;

typedef struct {
    MetaWaylandShellSurface parent;
    UfPlugin *plugin;
    struct wl_resource *resource;
    MetaWaylandOutput *output;
    LayerState pending, state;
    int monitor;
    gboolean ready, sent, closed;
    uint32_t last_serial;
    int overlap;
    GHashTable *members;
    guint overlaps;
    MtkRectangle bounds;
} UfLayer;
typedef MetaWaylandShellSurfaceClass UfLayerClass;
GType uf_layer_get_type(void);
G_DEFINE_TYPE(UfLayer, uf_layer, META_TYPE_WAYLAND_SHELL_SURFACE)

static MetaWaylandSurface *layer_surface(UfLayer *layer)
{
    return meta_wayland_surface_role_get_surface(META_WAYLAND_SURFACE_ROLE(layer));
}

// Membership is rebuilt on workspace, visibility and layout changes. A
// moving window only needs one rectangle test per smart dock.
static gboolean dock_intersects(UfLayer *dock, MetaWindow *win)
{
    if (win->minimized || !win->mapped || meta_window_is_skip_taskbar(win)) return FALSE;
    MtkRectangle frame;
    meta_window_get_frame_rect(win, &frame);
    return mtk_rectangle_overlap(&dock->bounds, &frame);
}

static gboolean update_docks(gpointer data)
{
    UfPlugin *self = data;
    self->dock_check = 0;
    if (!self->bus || !self->smart_docks || locked()) return G_SOURCE_REMOVE;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWorkspace *space = meta_workspace_manager_get_active_workspace(
        meta_display_get_workspace_manager(display));
    gboolean rebuild = self->dock_rebuild;
    self->dock_rebuild = FALSE;
    g_autoptr(GList) windows = rebuild && !space->showing_desktop ?
        meta_display_get_tab_list(display, META_TAB_LIST_NORMAL, space) : NULL;
    for (GSList *d = self->smart_docks; d; d = d->next) {
        UfLayer *dock = d->data;
        if (!dock->ready || dock->closed || !dock->output) continue;
        MetaMonitor *output = meta_wayland_output_get_monitor(dock->output);
        if (!output) continue;
        if (rebuild) {
            g_hash_table_remove_all(dock->members);
            dock->overlaps = 0;
            for (GList *l = windows; l; l = l->next) {
                gboolean hit = dock_intersects(dock, l->data);
                // Borrowed keys are only compared, never dereferenced.
                g_hash_table_insert(dock->members, l->data, GINT_TO_POINTER(hit));
                if (hit) dock->overlaps++;
            }
        }
        gboolean overlap = dock->overlaps > 0;
        if (dock->overlap == overlap) continue;
        dock->overlap = overlap;
        g_dbus_connection_emit_signal(self->bus, NULL, PATH, BUS, "DockOverlap",
            g_variant_new("(sb)", meta_monitor_get_connector(output), overlap), NULL);
    }
    return G_SOURCE_REMOVE;
}

static void queue_docks(UfPlugin *self)
{
    if (!self->dock_check)
        self->dock_check = g_idle_add_full(G_PRIORITY_DEFAULT_IDLE, update_docks,
                                           g_object_ref(self), g_object_unref);
}

static void check_docks(UfPlugin *self)
{
    if (!self->smart_docks) return;
    self->dock_rebuild = TRUE;
    queue_docks(self);
}

static void dock_geometry_changed(MetaWindow *win, UfPlugin *self)
{
    if (self->dock_rebuild || locked()) return;
    for (GSList *d = self->smart_docks; d; d = d->next) {
        UfLayer *dock = d->data;
        gpointer old;
        if (!g_hash_table_lookup_extended(dock->members, win, NULL, &old)) continue;
        gboolean hit = dock_intersects(dock, win);
        if (GPOINTER_TO_INT(old) == hit) continue;
        g_hash_table_insert(dock->members, win, GINT_TO_POINTER(hit));
        if (hit) dock->overlaps++;
        else dock->overlaps--;
        if (dock->overlap != (dock->overlaps > 0)) queue_docks(self);
    }
}

static void layer_close(MetaWaylandShellSurface *shell)
{
    UfLayer *layer = (UfLayer *)shell;
    if (layer->resource && !layer->closed) zwlr_layer_surface_v1_send_closed(layer->resource);
    layer->closed = TRUE;
}

static void layer_layout(UfLayer *layer, MetaWindow *window)
{
    if (!layer->resource || layer->closed) return;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(layer->plugin));
    MetaMonitor *output = layer->output ? meta_wayland_output_get_monitor(layer->output) : NULL;
    MetaMonitorManager *manager = meta_backend_get_monitor_manager(layer->plugin->backend);
    if (layer->output) {
        layer->monitor = output ? meta_monitor_manager_get_monitor_for_connector(manager,
                                               meta_monitor_get_connector(output)) : -1;
    }
    int index = layer->monitor;
    if (index < 0 || index >= meta_display_get_n_monitors(display)) {
        layer_close(META_WAYLAND_SHELL_SURFACE(layer));
        return;
    }
    LayerState s = layer->state;
    MtkRectangle area;
    meta_display_get_monitor_geometry(display, index, &area);
    if (s.zone == 0 && s.level != 0)
        meta_window_get_work_area_for_monitor(window, index, &area);
    gboolean top = !!(s.anchor & 1), bottom = !!(s.anchor & 2);
    gboolean left = !!(s.anchor & 4), right = !!(s.anchor & 8);
    int w = s.width ?: MAX(1, area.width-s.margin[1]-s.margin[3]);
    int h = s.height ?: MAX(1, area.height-s.margin[0]-s.margin[2]);
    int x = area.x + (left && !right ? s.margin[3] : right && !left ?
        area.width-w-s.margin[1] : (area.width-w+s.margin[3]-s.margin[1])/2);
    int y = area.y + (top && !bottom ? s.margin[0] : bottom && !top ?
        area.height-h-s.margin[2] : (area.height-h+s.margin[0]-s.margin[2])/2);
    layer->bounds = (MtkRectangle){x,y,w,h};
    check_docks(layer->plugin);
    if (output && s.level == 0)
        g_object_set_data_full(G_OBJECT(window), "uf-output", g_strdup(meta_monitor_get_connector(output)), g_free);
    g_object_set_data(G_OBJECT(window), "uf-no-keyboard", GINT_TO_POINTER(!s.keyboard));
    g_object_set_data(G_OBJECT(window), "uf-on-demand", GINT_TO_POINTER(s.keyboard == 2));
    // A dock can be raised on hover or click. Keep overlays above it even
    // when an already mapped menu extends its input region over the panel.
    gboolean overlay = s.level == ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY;
    if (overlay != !!g_object_get_data(G_OBJECT(window), "uf-overlay")) {
        g_object_set_data(G_OBJECT(window), "uf-overlay", GINT_TO_POINTER(overlay));
        if (meta_window_is_in_stack(window)) meta_window_update_layer(window);
    }
    meta_window_set_type(window, s.level < 2 ? META_WINDOW_DESKTOP : META_WINDOW_DOCK);
    meta_window_hide_from_window_list(window);
    meta_window_stick(window);
    guint edge = s.edge ?: ((top != bottom && left == right) ? (top ? 1 : 2) :
        (left != right && top == bottom) ? (left ? 4 : 8) : 0);
    if (s.zone > 0 && edge) {
        MetaStrut strut = { .rect = area };
        if (edge < 4) {
            strut.side = edge == 1 ? META_SIDE_TOP : META_SIDE_BOTTOM;
            strut.rect.height = CLAMP(s.zone+s.margin[edge == 1 ? 0 : 2], 0, area.height);
            if (edge == 2) strut.rect.y += area.height-strut.rect.height;
        } else {
            strut.side = edge == 4 ? META_SIDE_LEFT : META_SIDE_RIGHT;
            strut.rect.width = CLAMP(s.zone+s.margin[edge == 4 ? 3 : 1], 0, area.width);
            if (edge == 8) strut.rect.x += area.width-strut.rect.width;
        }
        // Raising the panel for Overview must not invalidate every work area.
        const MetaStrut *old = g_object_get_data(G_OBJECT(window), "uf-panel-strut");
        if (!old || old->side != strut.side || !mtk_rectangle_equal(&old->rect, &strut.rect)) {
            g_object_set_data_full(G_OBJECT(window), "uf-panel-strut", g_memdup2(&strut, sizeof(strut)), g_free);
            reserve_panels(layer->plugin);
        }
    } else if (g_object_get_data(G_OBJECT(window), "uf-panel-strut")) {
        g_object_set_data(G_OBJECT(window), "uf-panel-strut", NULL);
        reserve_panels(layer->plugin);
    }
    if (layer->ready) meta_window_move_resize_frame(window, FALSE, x, y, w, h);
}

static void layer_configure(MetaWaylandShellSurface *shell, MetaWaylandWindowConfiguration *config)
{
    UfLayer *layer = (UfLayer *)shell;
    if (!layer->resource || layer->closed) return;
    layer->sent = TRUE;
    layer->last_serial = config->serial;
    zwlr_layer_surface_v1_send_configure(layer->resource, config->serial,
        MAX(1, layer->bounds.width), MAX(1, layer->bounds.height));
}

static void layer_apply(MetaWaylandSurfaceRole *role_, MetaWaylandSurfaceState *pending)
{
    UfLayer *layer = (UfLayer *)role_;
    MetaWaylandSurface *surface = layer_surface(layer);
    MetaWindow *window = meta_wayland_surface_get_window(surface);
    if (!layer->resource || !window || layer->closed) {
        // Output removal can close the layer while a frame is in flight.
        // As for XDG surfaces without a window, Mutter still owns the callbacks.
        meta_wayland_actor_surface_queue_frame_callbacks(META_WAYLAND_ACTOR_SURFACE(role_), pending);
        return;
    }
    META_WAYLAND_SURFACE_ROLE_CLASS(uf_layer_parent_class)->apply_state(role_, pending);
    if (layer->ready && !memcmp(&layer->pending, &layer->state, sizeof(LayerState))) return;
    layer->state = layer->pending;
    layer_layout(layer, window);
    if (!layer->ready && !layer->closed) {
        layer->ready = TRUE;
        g_autoptr(MetaWindowConfig) config = meta_window_take_pending_config(window);
        if (!config) config = meta_window_config_new();
        meta_window_config_set_initial(config);
        meta_window_config_set_rect(config, layer->bounds);
        meta_window_emit_configure(window, config);
        meta_window_notify_ready(window);
        meta_window_process_config(window, config);
    }
}

// A layer can commit its only frame before Mutter puts it in the stack.
// Give exclusive layers focus when they become visible, even without a repaint.
static void preview_windows(UfPlugin *self, GVariant *params, GList *windows);

static void layer_focus(MetaWindow *window, UfLayer *layer)
{
    if (g_object_get_data(G_OBJECT(window), "uf-returning")) return;
    if (layer->plugin->activities == window && window->mapped && !locked()) {
        g_autoptr(GVariant) rects = g_object_steal_data(G_OBJECT(window), "uf-pending");
        if (rects) {
            g_autoptr(GList) windows = meta_display_list_all_windows(window->display);
            preview_windows(layer->plugin,rects,windows);
        }
    }
    if (layer->resource && !layer->closed && layer->state.keyboard == 1 && !locked()
        && meta_window_is_in_stack(window) && window != meta_display_get_focus_window(window->display))
        meta_window_focus(window, meta_display_get_current_time_roundtrip(window->display));
}

static void layer_post_apply(MetaWaylandSurfaceRole *role_, MetaWaylandSurfaceState *pending)
{
    UfLayer *layer = (UfLayer *)role_;
    MetaWaylandSurface *surface = layer_surface(layer);
    MetaWindow *window = meta_wayland_surface_get_window(surface);
    if (!window || !layer->resource || !surface->buffer || layer->closed) return;
    if (pending->derived.surface_size_changed || pending->has_acked_configure_serial) {
        MtkRectangle geometry;
        meta_wayland_shell_surface_calculate_geometry(META_WAYLAND_SHELL_SURFACE(layer), &geometry);
        meta_window_wayland_finish_move_resize(window, geometry, pending);
        meta_window_move_frame(window, FALSE, layer->bounds.x, layer->bounds.y);
    }
    layer_focus(window, layer);
}

static void layer_forget(UfLayer *layer)
{
    if (!layer->resource) return;
    wl_resource_set_user_data(layer->resource, NULL);
    layer->resource = NULL;
    layer->plugin->smart_docks = g_slist_remove(layer->plugin->smart_docks, layer);
    g_clear_pointer(&layer->members, g_hash_table_unref);
    g_clear_object(&layer->output);
    MetaWindow *window = meta_wayland_surface_get_window(layer_surface(layer));
    if (window && layer->plugin->activities == window) {
        layer->plugin->activities = NULL;
        g_object_set_data(G_OBJECT(window),"uf-previews",NULL);
    }
    if (window) g_object_set_data(G_OBJECT(window), "uf-layer", NULL);
    meta_wayland_shell_surface_destroy_window(META_WAYLAND_SHELL_SURFACE(layer));
}

static void layer_dispose(GObject *object)
{
    layer_forget((UfLayer *)object);
    G_OBJECT_CLASS(uf_layer_parent_class)->dispose(object);
}

static void layer_managed(MetaWaylandShellSurface *shell, MetaWindow *window) {}
static void layer_ping(MetaWaylandShellSurface *shell, uint32_t serial) {}

static void uf_layer_class_init(UfLayerClass *klass)
{
    G_OBJECT_CLASS(klass)->dispose = layer_dispose;
    META_WAYLAND_SURFACE_ROLE_CLASS(klass)->apply_state = layer_apply;
    META_WAYLAND_SURFACE_ROLE_CLASS(klass)->get_toplevel = meta_wayland_surface_role_get_surface;
    META_WAYLAND_SURFACE_ROLE_CLASS(klass)->post_apply_state = layer_post_apply;
    klass->configure = layer_configure;
    klass->managed = layer_managed;
    klass->ping = layer_ping;
    klass->close = layer_close;
}
static void uf_layer_init(UfLayer *layer) {}

static void layer_gone(struct wl_resource *resource)
{
    UfLayer *layer = wl_resource_get_user_data(resource);
    if (layer) layer_forget(layer);
}

#define LAYER_REQUEST(name, ...) static void name(struct wl_client *client, struct wl_resource *resource, __VA_ARGS__)
#define LAYER_GET UfLayer *layer = wl_resource_get_user_data(resource); if (!layer) return

LAYER_REQUEST(layer_size, uint32_t w, uint32_t h)
{
    LAYER_GET;
    layer->pending.width = MIN(32768, w);
    layer->pending.height = MIN(32768, h);
}
LAYER_REQUEST(layer_margin, int32_t t, int32_t r, int32_t b, int32_t l)
{
    LAYER_GET;
    int values[] = {t,r,b,l};
    for (int i = 0; i < 4; i++) layer->pending.margin[i] = CLAMP(values[i], -32768, 32768);
}
LAYER_REQUEST(layer_zone, int32_t v) { LAYER_GET; layer->pending.zone = CLAMP(v, -1, 32768); }
LAYER_REQUEST(layer_anchor, uint32_t v) { LAYER_GET; layer->pending.anchor = v & 15; }
LAYER_REQUEST(layer_edge, uint32_t v) { LAYER_GET; layer->pending.edge = v & 15; }
LAYER_REQUEST(layer_level, uint32_t v) { LAYER_GET; layer->pending.level = MIN(v, 3); }
LAYER_REQUEST(layer_keyboard, uint32_t v) { LAYER_GET; layer->pending.keyboard = MIN(v, 2); }
LAYER_REQUEST(layer_ack, uint32_t serial)
{
    LAYER_GET;
    if (!layer->sent || (int32_t)(serial - layer->last_serial) > 0) {
        wl_resource_post_error(resource, ZWLR_LAYER_SURFACE_V1_ERROR_INVALID_SURFACE_STATE,
                               "Unknown layer configure serial");
        return;
    }
    MetaWaylandSurfaceState *pending = meta_wayland_surface_get_pending_state(layer_surface(layer));
    if (!pending) return;
    pending->has_acked_configure_serial = TRUE;
    pending->acked_configure_serial = serial;
}
LAYER_REQUEST(layer_popup, struct wl_resource *popup)
{
    LAYER_GET;
    if (!uf_layer_popup(popup, layer_surface(layer))) wl_resource_post_error(resource, 0, "Invalid popup parent");
}
#undef LAYER_GET
#undef LAYER_REQUEST

static gboolean layer_can_assign(MetaWaylandSurface *surface)
{
    if (!surface->role) return !meta_wayland_surface_has_initial_commit(surface);

    // GTK keeps the wl_surface when hiding a menu. Mutter retains its role
    // and resets the actor on reassignment, so only reuse a detached layer.
    return G_OBJECT_TYPE(surface->role) == uf_layer_get_type() &&
           !((UfLayer *)surface->role)->resource && !surface->buffer;
}

static void layer_create(struct wl_client *client, struct wl_resource *manager, uint32_t id,
                         struct wl_resource *target, struct wl_resource *output, uint32_t level,
                         const char *name)
{
    static const struct zwlr_layer_surface_v1_interface iface = {
        .set_size = layer_size, .set_anchor = layer_anchor, .set_exclusive_zone = layer_zone,
        .set_margin = layer_margin, .set_keyboard_interactivity = layer_keyboard,
        .get_popup = layer_popup, .ack_configure = layer_ack, .destroy = lock_destroy,
        .set_layer = layer_level, .set_exclusive_edge = layer_edge,
    };
    MetaWaylandSurface *surface = wl_resource_get_user_data(target);
    gboolean remap = surface && surface->role;
    if (!surface || !layer_can_assign(surface) ||
        !meta_wayland_surface_assign_role(surface, uf_layer_get_type(), NULL)) {
        wl_resource_post_error(manager, ZWLR_LAYER_SHELL_V1_ERROR_ROLE, "Layer requires an unused surface");
        return;
    }
    UfLayer *layer = (UfLayer *)surface->role;
    layer->resource = wl_resource_create(client, &zwlr_layer_surface_v1_interface,
                                          wl_resource_get_version(manager), id);
    if (!layer->resource) { wl_client_post_no_memory(client); return; }
    layer->plugin = wl_resource_get_user_data(manager);
    layer->pending = (LayerState){ .level = level };
    layer->state = (LayerState){0};
    layer->bounds = (MtkRectangle){0};
    layer->ready = layer->sent = layer->closed = FALSE;
    layer->last_serial = 0;
    if (output && wl_resource_get_user_data(output)) layer->output = g_object_ref(wl_resource_get_user_data(output));
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(layer->plugin));
    layer->monitor = meta_display_get_current_monitor(display);
    wl_resource_set_implementation(layer->resource, &iface, layer, layer_gone);
    if (!remap)
        g_signal_connect_object(surface, "destroy", G_CALLBACK(layer_forget), layer, G_CONNECT_SWAPPED);
    MetaWindow *window = meta_window_wayland_new(display, surface);
    meta_wayland_shell_surface_set_window(META_WAYLAND_SHELL_SURFACE(layer), window);
    g_object_set_data(G_OBJECT(window), "uf-layer", layer);
    if (!strcmp(name, "uflinux-desktop-panel"))
        g_object_set_data(G_OBJECT(window), "uf-panel", GINT_TO_POINTER(1));
    if (!strcmp(name, "uflinux-start-menu") || !strcmp(name, "uflinux-status-menu"))
        g_object_set_data(G_OBJECT(window), "uf-panel-popup", GINT_TO_POINTER(1));
    if (!strcmp(name, "uflinux-smart-dock")) {
        layer->overlap = -1;
        layer->members = g_hash_table_new(g_direct_hash, g_direct_equal);
        layer->plugin->smart_docks = g_slist_prepend(layer->plugin->smart_docks, layer);
    }
    if (!strcmp(name, "uflinux-activities")) {
        cancel_resizes(layer->plugin);
        layer->plugin->activities = window;
        // The role is detached before Mutter runs the destroy effect.
        g_object_set_data(G_OBJECT(window), "uf-activities", GINT_TO_POINTER(1));
    }
    g_signal_connect_object(window, "shown", G_CALLBACK(layer_focus), layer, 0);
}

static void layer_bind(struct wl_client *client, void *data, uint32_t version, uint32_t id)
{
    static const struct zwlr_layer_shell_v1_interface iface = {
        .get_layer_surface = layer_create, .destroy = lock_destroy
    };
    struct wl_resource *resource = wl_resource_create(client, &zwlr_layer_shell_v1_interface, version, id);
    if (resource) wl_resource_set_implementation(resource, &iface, data, NULL);
    else wl_client_post_no_memory(client);
}

static MetaWaylandAccess layer_access(const struct wl_client *client, const struct wl_global *global,
                                      gpointer data)
{
    pid_t pid;
    wl_client_get_credentials((struct wl_client *)client, &pid, NULL, NULL);
    g_autofree char *path = g_strdup_printf("/proc/%d/exe", pid);
    g_autofree char *exe = g_file_read_link(path, NULL);
    if (!g_strcmp0(exe, "/usr/bin/uflinux-desktop") || !g_strcmp0(exe, "/usr/bin/uflinux-screencapture"))
        return META_WAYLAND_ACCESS_ALLOWED;
    return META_WAYLAND_ACCESS_DENIED;
}

static void init_layers(UfPlugin *self, MetaDisplay *display)
{
    MetaWaylandCompositor *wayland = meta_context_get_wayland_compositor(meta_display_get_context(display));
    struct wl_global *global = wl_global_create(wayland->wayland_display, &zwlr_layer_shell_v1_interface,
                                                5, self, layer_bind);
    if (global) meta_wayland_filter_manager_add_global(meta_wayland_compositor_get_filter_manager(wayland),
                                                        global, layer_access, NULL);
}
