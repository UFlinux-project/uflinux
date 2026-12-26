// SPDX-License-Identifier: GPL-3.0-only
// Private ext-session-lock-v1 server for the installed login client and its
// recovery client. The opaque stage cover outlives every client resource.
#pragma once
#include "clutter/clutter-mutter.h"
#include "meta/compositor.h"
#include "backends/meta-monitor-private.h"
#include "backends/meta-logical-monitor-private.h"
#include "wayland/meta-wayland-private.h"
#include "wayland/meta-wayland-actor-surface.h"
#include "wayland/meta-wayland-outputs.h"
#include "wayland/meta-wayland-input.h"
#include "ext-session-lock-v1-server-protocol.h"

typedef struct {
    MetaWaylandActorSurface parent;
    struct wl_resource *resource;
    MetaWaylandOutput *output;
    MtkRectangle bounds;
    uint32_t serial;
    gboolean acked;
} LockSurface;
typedef MetaWaylandActorSurfaceClass LockSurfaceClass;
GType lock_surface_get_type(void);
G_DEFINE_TYPE(LockSurface, lock_surface, META_TYPE_WAYLAND_ACTOR_SURFACE)

static struct {
    UfPlugin *plugin;
    MetaWaylandCompositor *wayland;
    MetaCompositor *compositor;
    MetaBackend *backend;
    struct wl_resource *owner;
    ClutterActor *cover;
    MetaWaylandEventHandler *handler;
    GList *surfaces;
    GHashTable *waiting;
    gboolean confirmed;
} screen_lock;

static ClutterActor *lock_actor(LockSurface *lock_role)
{
    return CLUTTER_ACTOR(meta_wayland_actor_surface_get_actor(META_WAYLAND_ACTOR_SURFACE(lock_role)));
}

static MetaLogicalMonitor *lock_monitor(MetaWaylandSurfaceRole *lock_role)
{
    LockSurface *lock = (LockSurface *)lock_role;
    MetaMonitor *output = lock->output ? meta_wayland_output_get_monitor(lock->output) : NULL;
    return output ? meta_monitor_get_logical_monitor(output) : NULL;
}

static int lock_scale(MetaWaylandActorSurface *actor)
{
    return 1;
}

static void lock_keyboard(MetaWaylandSurface *surface)
{
    MetaWaylandCompositor *wayland = screen_lock.wayland;
    g_object_set_data(G_OBJECT(wayland), "uf-lock-focus", surface);
    meta_wayland_seat_set_input_focus(wayland->seat, surface);
}

static void lock_apply(MetaWaylandSurfaceRole *lock_role, MetaWaylandSurfaceState *pending)
{
    LockSurface *lock = (LockSurface *)lock_role;
    MetaWaylandSurface *surface = meta_wayland_surface_role_get_surface(lock_role);
    if (!lock->resource || !screen_lock.owner) return;
    if (!lock->acked) {
        wl_resource_post_error(lock->resource, EXT_SESSION_LOCK_SURFACE_V1_ERROR_COMMIT_BEFORE_FIRST_ACK,
                               "Lock surface needs a configure acknowledgement");
        return;
    }
    if (!meta_wayland_surface_get_buffer(surface)) {
        wl_resource_post_error(lock->resource, EXT_SESSION_LOCK_SURFACE_V1_ERROR_NULL_BUFFER,
                               "Missing lock buffer");
        return;
    }
    META_WAYLAND_SURFACE_ROLE_CLASS(lock_surface_parent_class)->apply_state(lock_role, pending);
    ClutterActor *actor = lock_actor(lock);
    if (!clutter_actor_get_parent(actor)) {
        clutter_actor_add_child(screen_lock.cover, actor);
        clutter_actor_set_reactive(actor, TRUE);
        clutter_actor_set_position(actor, lock->bounds.x, lock->bounds.y);
        clutter_actor_show(actor);
        if (!g_object_get_data(G_OBJECT(screen_lock.wayland), "uf-lock-focus"))
            lock_keyboard(surface);
    }
}

static void lock_forget(LockSurface *lock)
{
    if (!lock->resource) return;
    wl_resource_set_user_data(lock->resource, NULL);
    lock->resource = NULL;
    screen_lock.surfaces = g_list_remove(screen_lock.surfaces, lock);
    MetaWaylandSurface *surface = meta_wayland_surface_role_get_surface(META_WAYLAND_SURFACE_ROLE(lock));
    if (surface) {
        g_object_set_data(G_OBJECT(surface), "uf-lock-surface", NULL);
        if (g_object_get_data(G_OBJECT(screen_lock.wayland), "uf-lock-focus") == surface)
            lock_keyboard(NULL);
    }
    ClutterActor *actor = lock_actor(lock);
    if (actor && clutter_actor_get_parent(actor))
        clutter_actor_remove_child(screen_lock.cover, actor);
    g_clear_object(&lock->output);
}

static void lock_dispose(GObject *object)
{
    lock_forget((LockSurface *)object);
    G_OBJECT_CLASS(lock_surface_parent_class)->dispose(object);
}

static void lock_surface_class_init(LockSurfaceClass *klass)
{
    G_OBJECT_CLASS(klass)->dispose = lock_dispose;
    META_WAYLAND_ACTOR_SURFACE_CLASS(klass)->get_geometry_scale = lock_scale;
    META_WAYLAND_SURFACE_ROLE_CLASS(klass)->get_preferred_scale_monitor = lock_monitor;
    META_WAYLAND_SURFACE_ROLE_CLASS(klass)->apply_state = lock_apply;
}

static void lock_surface_init(LockSurface *lock) {}

static void lock_destroy(struct wl_client *client, struct wl_resource *resource)
{
    wl_resource_destroy(resource);
}

static void lock_ack(struct wl_client *client, struct wl_resource *resource, uint32_t serial)
{
    LockSurface *lock = wl_resource_get_user_data(resource);
    if (!lock) return;
    if (!lock->serial || serial != lock->serial) {
        wl_resource_post_error(resource, EXT_SESSION_LOCK_SURFACE_V1_ERROR_INVALID_SERIAL,
                               "Unknown lock configure serial");
        return;
    }
    lock->serial = 0;
    lock->acked = TRUE;
}

static void lock_configure(LockSurface *lock)
{
    MetaLogicalMonitor *monitor = lock_monitor(META_WAYLAND_SURFACE_ROLE(lock));
    if (!monitor) return;
    MtkRectangle r = meta_logical_monitor_get_layout(monitor);
    clutter_actor_set_position(lock_actor(lock), r.x, r.y);
    if (r.width != lock->bounds.width || r.height != lock->bounds.height) {
        lock->serial = wl_display_next_serial(screen_lock.wayland->wayland_display);
        ext_session_lock_surface_v1_send_configure(lock->resource, lock->serial, r.width, r.height);
    }
    lock->bounds = r;
}

static void surface_gone(struct wl_resource *resource)
{
    LockSurface *lock = wl_resource_get_user_data(resource);
    if (lock) lock_forget(lock);
}

static void lock_create_surface(struct wl_client *client, struct wl_resource *resource, uint32_t id,
                                struct wl_resource *surface_resource, struct wl_resource *output_resource)
{
    static const struct ext_session_lock_surface_v1_interface iface = {
        .destroy = lock_destroy, .ack_configure = lock_ack
    };
    MetaWaylandSurface *surface = wl_resource_get_user_data(surface_resource);
    MetaWaylandOutput *output = wl_resource_get_user_data(output_resource);
    if (screen_lock.owner != resource || !output || !surface) {
        wl_resource_post_error(resource, EXT_SESSION_LOCK_V1_ERROR_INVALID_UNLOCK, "Inactive lock or output");
        return;
    }
    for (GList *l = screen_lock.surfaces; l; l = l->next) {
        if (((LockSurface *)l->data)->output == output) {
            wl_resource_post_error(resource, EXT_SESSION_LOCK_V1_ERROR_DUPLICATE_OUTPUT, "Output already locked");
            return;
        }
    }
    if (surface->role || meta_wayland_surface_has_initial_commit(surface) ||
        !meta_wayland_surface_assign_role(surface, lock_surface_get_type(), NULL)) {
        wl_resource_post_error(resource, EXT_SESSION_LOCK_V1_ERROR_ROLE, "Expected unused surface");
        return;
    }
    LockSurface *lock = (LockSurface *)surface->role;
    lock->resource = wl_resource_create(client, &ext_session_lock_surface_v1_interface, 1, id);
    if (!lock->resource) { wl_client_post_no_memory(client); return; }
    lock->output = g_object_ref(output);
    wl_resource_set_implementation(lock->resource, &iface, lock, surface_gone);
    g_object_set_data(G_OBJECT(surface), "uf-lock-surface", lock);
    g_signal_connect_object(surface, "destroy", G_CALLBACK(lock_forget), lock, G_CONNECT_SWAPPED);
    screen_lock.surfaces = g_list_prepend(screen_lock.surfaces, lock);
    lock_configure(lock);
}

static MetaWaylandSurface *lock_focus(MetaWaylandEventHandler *handler, ClutterFocus *focus, gpointer data)
{
    if (CLUTTER_IS_KEY_FOCUS(focus))
        return g_object_get_data(G_OBJECT(screen_lock.wayland), "uf-lock-focus");
    MetaWaylandSurface *surface = meta_wayland_seat_get_current_surface(screen_lock.wayland->seat, focus);
    if (!surface || !g_object_get_data(G_OBJECT(surface), "uf-lock-surface")) return NULL;
    lock_keyboard(surface);
    return surface;
}

static void lock_set_focus(MetaWaylandEventHandler *handler, ClutterFocus *focus,
                           MetaWaylandSurface *surface, gpointer data)
{
    meta_wayland_event_handler_chain_up_focus(handler, focus, surface);
}

static void lock_painted(ClutterStage *stage, ClutterStageView *view, ClutterFrame *frame, gpointer data)
{
    if (!screen_lock.waiting) return;
    gint64 *target = g_hash_table_lookup(screen_lock.waiting, view);
    if (target && *target < 0) *target = clutter_frame_get_count(frame);
}

static void lock_presented(ClutterStage *stage, ClutterStageView *view, ClutterFrameInfo *info,
                           gpointer data)
{
    if (!screen_lock.waiting || !info->presentation_time) return;
    gint64 *target = g_hash_table_lookup(screen_lock.waiting, view);
    if (!target || *target < 0 || info->view_frame_counter < *target) return;
    g_hash_table_remove(screen_lock.waiting, view);
    if (!g_hash_table_size(screen_lock.waiting)) {
        g_clear_pointer(&screen_lock.waiting, g_hash_table_unref);
        screen_lock.confirmed = TRUE;
        ext_session_lock_v1_send_locked(screen_lock.owner);
    }
}

static void lock_layout(void)
{
    if (!screen_lock.cover) return;
    ClutterActor *stage = meta_backend_get_stage(screen_lock.backend);
    clutter_actor_set_size(screen_lock.cover, clutter_actor_get_width(stage), clutter_actor_get_height(stage));
    for (GList *l = screen_lock.surfaces; l; l = l->next) lock_configure(l->data);
    if (screen_lock.owner && !screen_lock.confirmed) {
        g_clear_pointer(&screen_lock.waiting, g_hash_table_unref);
        screen_lock.waiting = g_hash_table_new_full(NULL, NULL, NULL, g_free);
        for (GList *l = clutter_stage_peek_stage_views(CLUTTER_STAGE(stage)); l; l = l->next) {
            gint64 *target = g_new(gint64, 1);
            *target = -1;
            g_hash_table_insert(screen_lock.waiting, l->data, target);
        }
    }
    clutter_actor_queue_redraw(stage);
}

static void lock_owner_gone(struct wl_resource *resource)
{
    if (screen_lock.owner != resource) return;
    // A disconnected client can never unlock. Another locker may take over.
    screen_lock.owner = NULL;
    screen_lock.confirmed = FALSE;
    g_clear_pointer(&screen_lock.waiting, g_hash_table_unref);
    while (screen_lock.surfaces) lock_forget(screen_lock.surfaces->data);
}

static void lock_unlock(struct wl_client *client, struct wl_resource *resource)
{
    if (screen_lock.owner != resource || !screen_lock.confirmed) {
        wl_resource_post_error(resource, EXT_SESSION_LOCK_V1_ERROR_INVALID_UNLOCK, "No confirmed lock");
        return;
    }
    wl_resource_destroy(resource);
    MetaWaylandCompositor *wayland = screen_lock.wayland;
    g_object_set_data(G_OBJECT(wayland), "uf-locked", NULL);
    meta_wayland_input_detach_event_handler(wayland->seat->input_handler, screen_lock.handler);
    screen_lock.handler = NULL;
    clutter_actor_destroy(g_steal_pointer(&screen_lock.cover));
    meta_compositor_enable_unredirect(screen_lock.compositor);
    changed(screen_lock.plugin);
    MetaRemoteAccessController *remote = meta_backend_get_remote_access_controller(screen_lock.backend);
    if (remote) meta_remote_access_controller_uninhibit_remote_access(remote);
    MetaDisplay *display = meta_context_get_display(wayland->context);
    MetaWindow *window = meta_display_get_focus_window(display);
    if (window) {
        meta_window_focus(window, meta_display_get_current_time_roundtrip(display));
        meta_wayland_compositor_set_input_focus(wayland, window);
    }
}

static void lock_request(struct wl_client *client, struct wl_resource *manager, uint32_t id)
{
    static const struct ext_session_lock_v1_interface iface = {
        .destroy = lock_destroy, .get_lock_surface = lock_create_surface, .unlock_and_destroy = lock_unlock
    };
    static const MetaWaylandEventInterface input = { .get_focus_surface = lock_focus, .focus = lock_set_focus };
    struct wl_resource *resource = wl_resource_create(client, &ext_session_lock_v1_interface, 1, id);
    if (!resource) { wl_client_post_no_memory(client); return; }
    wl_resource_set_implementation(resource, &iface, NULL, lock_owner_gone);
    pid_t pid;
    wl_client_get_credentials(client, &pid, NULL, NULL);
    g_autofree char *path = g_strdup_printf("/proc/%d/exe", pid);
    g_autofree char *exe = g_file_read_link(path, NULL);
    if (screen_lock.owner || (g_strcmp0(exe, "/usr/bin/uflinux-lockscreen") &&
                              g_strcmp0(exe, "/usr/bin/swaylock"))) {
        ext_session_lock_v1_send_finished(resource);
        return;
    }
    screen_lock.owner = resource;
    if (!screen_lock.cover) {
        cancel_resizes(screen_lock.plugin);
        close_overview(wl_resource_get_user_data(manager));
        ClutterActor *stage = meta_backend_get_stage(screen_lock.backend);
        MetaWaylandCompositor *wayland = screen_lock.wayland;
        MetaRemoteAccessController *remote = meta_backend_get_remote_access_controller(screen_lock.backend);
        if (remote) meta_remote_access_controller_inhibit_remote_access(remote);
        meta_compositor_disable_unredirect(screen_lock.compositor);
        screen_lock.cover = clutter_actor_new();
        CoglColor black;
        cogl_color_init_from_4f(&black, 0, 0, 0, 1);
        clutter_actor_set_background_color(screen_lock.cover, &black);
        clutter_actor_set_reactive(screen_lock.cover, TRUE);
        clutter_actor_add_constraint(screen_lock.cover, clutter_bind_constraint_new(stage, CLUTTER_BIND_SIZE, 0));
        clutter_actor_add_child(stage, screen_lock.cover);
        g_object_set_data(G_OBJECT(wayland), "uf-locked", GINT_TO_POINTER(1));
        changed(screen_lock.plugin);
        lock_keyboard(NULL);
        screen_lock.handler = meta_wayland_input_attach_event_handler(wayland->seat->input_handler,
                                                                     &input, TRUE, NULL);
    }
    lock_layout();
}

static void lock_bind(struct wl_client *client, void *data, uint32_t version, uint32_t id)
{
    static const struct ext_session_lock_manager_v1_interface iface = {
        .destroy = lock_destroy, .lock = lock_request
    };
    struct wl_resource *manager = wl_resource_create(client, &ext_session_lock_manager_v1_interface, 1, id);
    if (manager) wl_resource_set_implementation(manager, &iface, data, NULL);
    else wl_client_post_no_memory(client);
}

static void init_lock(UfPlugin *self, MetaDisplay *display, ClutterActor *stage)
{
    screen_lock.plugin = self;
    screen_lock.wayland = meta_context_get_wayland_compositor(meta_display_get_context(display));
    screen_lock.compositor = meta_display_get_compositor(display);
    screen_lock.backend = self->backend;
    wl_global_create(screen_lock.wayland->wayland_display, &ext_session_lock_manager_v1_interface,
                     1, self, lock_bind);
    g_signal_connect_object(stage, "after-paint", G_CALLBACK(lock_painted), self, 0);
    g_signal_connect_object(stage, "presented", G_CALLBACK(lock_presented), self, 0);
}
