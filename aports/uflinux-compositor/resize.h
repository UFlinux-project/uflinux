// SPDX-License-Identifier: GPL-3.0-only
// Only the visual rectangle is interpolated. The client gets the normal
// constrained configure and Mutter remains responsible for applying it.
#pragma once
#include "wayland/meta-window-wayland.h"
#include "wayland/meta-wayland-window-configuration.h"
#include "core/display-private.h"
#include "meta/meta-shaped-texture.h"

typedef struct { double x, y, w, h; } VisualRect;
typedef struct {
    UfPlugin *plugin;
    MetaWindow *window;
    ClutterActor *actor;
    VisualRect from, visible, to;
    double rebase;
    ClutterTimeline *timeline;
    MetaShapedTexture *texture;
    guint timer, duration, serial, batch;
    int monitor;
    gboolean pending, interactive, released, started, finished;
} UfResize;

static VisualRect visual_rect(MtkRectangle r)
{
    return (VisualRect){r.x, r.y, r.width, r.height};
}

static UfResize *window_resize(MetaWindow *win)
{
    return g_object_get_data(G_OBJECT(win), "uf-resize");
}

static void cancel_resize(MetaWindow *win)
{
    UfResize *r = g_object_steal_data(G_OBJECT(win), "uf-resize");
    if (!r) return;
    r->plugin->resizes = g_slist_remove(r->plugin->resizes, r);
    g_clear_handle_id(&r->timer, g_source_remove);
    if (r->timeline) {
        g_signal_handlers_disconnect_by_data(r->timeline, r);
        clutter_timeline_stop(r->timeline);
        g_object_unref(r->timeline);
    }
    if (r->texture) {
        meta_shaped_texture_set_create_mipmaps(r->texture, TRUE);
        g_object_unref(r->texture);
    }
    g_signal_handlers_disconnect_by_data(win, r);
    g_signal_handlers_disconnect_by_data(r->actor, r);
    clutter_actor_set_translation(r->actor, 0, 0, 0);
    clutter_actor_set_scale(r->actor, 1, 1);
    g_free(r);
}

static void cancel_resizes(UfPlugin *self)
{
    while (self->resizes)
        cancel_resize(((UfResize *)self->resizes->data)->window);
}

static void resize_mapped(ClutterActor *actor, GParamSpec *spec, UfResize *r)
{
    if (!clutter_actor_is_mapped(actor)) cancel_resize(r->window);
}

// Keep the visible frame fixed across a buffer swap, even when decorations
// and shadow extents change on maximize.
static void resize_transform(UfResize *r)
{
    MtkRectangle frame, buffer;
    meta_window_get_frame_rect(r->window, &frame);
    meta_window_get_buffer_rect(r->window, &buffer);
    if (frame.width <= 0 || frame.height <= 0) return;
    double sx = r->visible.w / frame.width, sy = r->visible.h / frame.height;
    // A transient downscale can otherwise allocate a mipmap chain for a
    // single paint and stall the first maximize on software renderers.
    if (!r->texture && sx < .5 && sy < .5) {
        MetaShapedTexture *texture = meta_window_actor_get_texture(META_WINDOW_ACTOR(r->actor));
        if (texture) {
            r->texture = g_object_ref(texture);
            meta_shaped_texture_set_create_mipmaps(texture, FALSE);
        }
    }
    clutter_actor_set_translation(r->actor,
        (float)(r->visible.x - frame.x + (buffer.x - frame.x) * (sx - 1)),
        (float)(r->visible.y - frame.y + (buffer.y - frame.y) * (sy - 1)), 0);
    clutter_actor_set_scale(r->actor, sx, sy);
}

static void resize_tick(ClutterTimeline *timeline, int elapsed, UfResize *r)
{
    double p = clutter_timeline_get_progress(timeline);
    if (r->rebase > 0 && r->rebase < 1)
        p = CLAMP((p - r->rebase) / (1 - r->rebase), 0, 1);
    r->visible = (VisualRect){
        r->from.x + (r->to.x - r->from.x) * p,
        r->from.y + (r->to.y - r->from.y) * p,
        r->from.w + (r->to.w - r->from.w) * p,
        r->from.h + (r->to.h - r->from.h) * p
    };
    resize_transform(r);
}

static void resize_done(ClutterTimeline *timeline, UfResize *r)
{
    r->finished = TRUE;
    // A delayed client may still owe us a buffer. Hold the final transform
    // without advancing a clock or issuing any more damage.
    if (!r->pending) cancel_resize(r->window);
}

static void start_resize(UfResize *r)
{
    g_clear_handle_id(&r->timer, g_source_remove);
    r->started = TRUE;
    if (r->interactive) {
        r->visible = r->to;
        resize_transform(r);
        return;
    }
    resize_transform(r);
    r->timeline = clutter_timeline_new_for_actor(r->actor, r->duration);
    clutter_timeline_set_progress_mode(r->timeline, CLUTTER_EASE_OUT_CUBIC);
    g_signal_connect(r->timeline, "new-frame", G_CALLBACK(resize_tick), r);
    g_signal_connect(r->timeline, "completed", G_CALLBACK(resize_done), r);
    clutter_timeline_start(r->timeline);
}

// Panel layout changes can reflow several tiles. Only wait for participants
// in the same reflow on the same monitor, up to the first deadline.
static void release_resizes(UfResize *r, gboolean deadline)
{
    if (r->started) return;
    if (!r->batch) {
        start_resize(r);
        return;
    }
    if (r->plugin->collecting) return;
    GSList *list = r->plugin->resizes;
    if (!deadline)
        for (GSList *l = list; l; l = l->next) {
            UfResize *other = l->data;
            if (r->batch == other->batch && r->monitor == other->monitor && other->pending)
                return;
        }
    for (GSList *l = list; l; l = l->next) {
        UfResize *other = l->data;
        if (r->batch == other->batch && r->monitor == other->monitor && !other->started)
            start_resize(other);
    }
}

static gboolean resize_timeout(gpointer data)
{
    UfResize *r = data;
    r->timer = 0;
    if (!r->pending && !r->started) {
        // No configure was issued, e.g. a redundant maximize.
        MtkRectangle actual;
        meta_window_get_frame_rect(r->window, &actual);
        r->to = visual_rect(actual);
        if (r->from.x == actual.x && r->from.y == actual.y &&
            r->from.w == actual.width && r->from.h == actual.height) {
            cancel_resize(r->window);
            return G_SOURCE_REMOVE;
        }
    }
    release_resizes(r, TRUE);
    return G_SOURCE_REMOVE;
}

static void arm_resize(UfResize *r)
{
    if (r->timer || r->started) return;
    ClutterFrameClock *clock = clutter_actor_pick_frame_clock(r->actor, NULL);
    float hz = clock ? clutter_frame_clock_get_refresh_rate(clock) : 60;
    gint64 wait = CLAMP((gint64)(1000000. / MAX(hz, 1.f)), 4000, 16000);
    GSource *timeout = g_timeout_source_new(0);
    g_source_set_ready_time(timeout, g_get_monotonic_time() + wait);
    g_source_set_callback(timeout, resize_timeout, r, NULL);
    r->timer = g_source_attach(timeout, NULL);
    g_source_unref(timeout);
}

static void accept_resize(UfResize *r)
{
    MtkRectangle actual;
    meta_window_get_frame_rect(r->window, &actual);
    r->pending = FALSE;
    if (r->interactive) {
        if (r->released) {
            cancel_resize(r->window);
            return;
        }
        g_clear_handle_id(&r->timer, g_source_remove);
        r->started = FALSE;
        r->visible = r->to = visual_rect(actual);
        resize_transform(r);
        return;
    }
    if (r->finished || (!r->started && r->from.x == actual.x && r->from.y == actual.y &&
                        r->from.w == actual.width && r->from.h == actual.height)) {
        cancel_resize(r->window);
        return;
    }
    // A client may honor size increments or margins that were unknown at
    // the deadline. Cover only the remaining distance on the existing clock.
    if (r->timeline && (r->to.x != actual.x || r->to.y != actual.y ||
                        r->to.w != actual.width || r->to.h != actual.height)) {
        r->from = r->visible;
        r->rebase = clutter_timeline_get_progress(r->timeline);
    }
    r->to = visual_rect(actual);
    resize_transform(r);
    release_resizes(r, FALSE);
}

// Updates arrive after the configure is queued and after the matching state
// is applied. An acknowledgement alone does not make the new buffer usable.
static void resize_update(MetaWindow *win, MetaWaylandWindowConfiguration *config,
                          gboolean applied, UfResize *r)
{
    if (applied) {
        if (r->pending && config &&
            (config->serial == r->serial ||
             !meta_window_wayland_peek_configuration(META_WINDOW_WAYLAND(win), r->serial)))
            accept_resize(r);
        else
            resize_transform(r); // intermediate commit from a superseded request
        return;
    }
    if (!config->has_size || !config->is_resizing || r->released || r->finished ||
        (r->started && !r->interactive)) return;
    MtkRectangle target;
    meta_window_get_frame_rect(win, &target);
    if (config->has_position) {
        target.x = config->x;
        target.y = config->y;
    }
    target.width = config->width;
    target.height = config->height;
    r->to = visual_rect(target);
    r->serial = config->serial;
    r->pending = TRUE;
    if (r->interactive && r->started) {
        r->visible = r->to;
        resize_transform(r);
    } else arm_resize(r);
}

static void begin_resize(UfPlugin *self, MetaWindow *win, gboolean interactive)
{
    UfResize *old = window_resize(win);
    MtkRectangle frame;
    meta_window_get_frame_rect(win, &frame);
    VisualRect from = old ? old->visible : visual_rect(frame);
    cancel_resize(win);
    guint ms = self->duration[RESIZE];
    if (!ms || kiosk || locked() || self->activities || self->layout_change ||
        meta_window_is_override_redirect(win) || meta_window_is_fullscreen(win) ||
        meta_window_is_skip_taskbar(win) ||
        frame.width <= 0 || frame.height <= 0) return;
    ClutterActor *actor = CLUTTER_ACTOR(meta_window_get_compositor_private(win));
    if (!actor || !clutter_actor_is_mapped(actor)) return;
    UfResize *r = g_new0(UfResize, 1);
    r->window = win;
    r->actor = actor;
    r->plugin = self;
    r->duration = ms;
    r->from = r->visible = r->to = from;
    r->interactive = interactive;
    r->monitor = meta_window_get_monitor(win);
    r->batch = self->collecting ? self->batch : 0;
    self->resizes = g_slist_prepend(self->resizes, r);
    g_object_set_data(G_OBJECT(win), "uf-resize", r);
    g_signal_connect(actor, "notify::mapped", G_CALLBACK(resize_mapped), r);
    if (META_IS_WINDOW_WAYLAND(win))
        g_signal_connect(win, "uf-resize-update", G_CALLBACK(resize_update), r);
    if (!interactive) {
        resize_transform(r);
        arm_resize(r);
    }
}

static void resize_changed(MetaPlugin *plugin, MetaWindowActor *actor)
{
    MetaWindow *win = meta_window_actor_get_meta_window(actor);
    UfResize *r = window_resize(win);
    if (r && !META_IS_WINDOW_WAYLAND(win) && !r->interactive)
        accept_resize(r);
}

static void resize_window(MetaPlugin *plugin, MetaWindowActor *actor, MetaSizeChange change,
                          MtkRectangle *old_frame, MtkRectangle *old_buffer)
{
    UfPlugin *self = (UfPlugin *)plugin;
    MetaWindow *win = meta_window_actor_get_meta_window(actor);
    if (!self->snapping) {
        // An edge drop maximizes just before grab-end. Unmaximizing while
        // pulling a window away from the top must follow the pointer.
        if (change == META_SIZE_CHANGE_MAXIMIZE ||
            (change == META_SIZE_CHANGE_UNMAXIMIZE && self->grab_window != win))
            begin_resize(self, win, FALSE);
        else
            cancel_resize(win);
    }
    meta_plugin_size_change_completed(plugin, actor);
}

static void move_to_snap(UfPlugin *self, MetaWindow *win, MtkRectangle target)
{
    // Panel updates can repeat a request while the client is still drawing
    // it. Keep the existing serial, deadline and animation in that case.
    UfResize *r = window_resize(win);
    if (r && !r->interactive && r->to.x == target.x && r->to.y == target.y &&
        r->to.w == target.width && r->to.h == target.height &&
        !meta_window_config_is_any_maximized(win->config)) return;
    begin_resize(self, win, FALSE);
    self->snapping = TRUE;
    meta_window_unmaximize(win);
    meta_window_move_resize_frame(win, TRUE, target.x, target.y, target.width, target.height);
    self->snapping = FALSE;
    r = window_resize(win);
    if (!r) return;
    if (!r->pending && !r->started) accept_resize(r); // synchronous or position-only
    else resize_transform(r);
}
