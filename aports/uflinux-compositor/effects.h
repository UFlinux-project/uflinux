// SPDX-License-Identifier: GPL-3.0-only
#pragma once

enum { MAP, DESTROY, MINIMIZE, WORKSPACE, OVERVIEW, POPUP, RESIZE };

static guint option(GVariant *dict, const char *name, guint fallback)
{
    guint value;
    return g_variant_lookup(dict, name, "u", &value) ? value : fallback;
}

static void configure(UfPlugin *self, GVariant *params)
{
    g_autoptr(GVariant) options = g_variant_get_child_value(params, 0);
    guint mode = option(options, "frame-scheduler", uf_scheduler);
    if (!scheduler_override && mode < G_N_ELEMENTS(scheduler_names) && mode != uf_scheduler) {
        uf_scheduler = mode;
        ClutterStage *stage = CLUTTER_STAGE(meta_backend_get_stage(self->backend));
        for (GList *l = clutter_stage_peek_stage_views(stage); l; l = l->next)
            uf_frame_clock_apply_scheduler(clutter_stage_view_get_frame_clock(l->data));
    }
    self->super_overview = option(options,"super-overview",0);
    self->themed = option(options, "themed", 0);
    self->overview_transparency = MIN(100u, option(options, "overview-transparency", 0));
    self->material = option(options, "material", 0);
    self->surface = option(options, "surface", 0x222226) & 0xffffff;
    self->card_color = option(options, "card", 0x353539) & 0xffffff;
    self->foreground = option(options, "foreground", 0xffffff) & 0xffffff;
    self->accent = option(options, "accent", 0x3584e4) & 0xffffff;
    self->link = option(options, "link", 0x61a7ff) & 0xffffff;
    const char *names[] = {"map", "destroy", "minimize", "workspace", "overview", "popups", "move-resize"};
    const guint duration[] = {120, 90, 120, 150, 250, 100, 145};
    const guint percent[] = {150, 100, 65};
    const guint thresholds[] = {24, 44, 68};
    guint scale = percent[MIN(2, option(options, "speed", 1))];
    for (guint i = 0; i < G_N_ELEMENTS(names); i++)
        self->duration[i] = option(options, "motion", 0) && option(options, names[i], 1)
            ? duration[i] * scale / 100 : 0;
    if (!self->duration[RESIZE]) cancel_resizes(self);
    self->indicator = option(options, "indicator", 1);
    self->threshold = thresholds[MIN(2, option(options, "sensitivity", 1))];
    self->preview = option(options, "preview", 1);
    self->snap_key = option(options, "shortcut", 1);
    self->prioritize = option(options, "priority", 1);
    focus_changed(self);
}

static void fade_in(ClutterActor *actor, guint ms)
{
    if (!ms) return;
    clutter_actor_set_opacity(actor, 0);
    clutter_actor_save_easing_state(actor);
    clutter_actor_set_easing_duration(actor, ms);
    clutter_actor_set_easing_mode(actor, CLUTTER_EASE_OUT_CUBIC);
    clutter_actor_set_opacity(actor, 255);
    clutter_actor_restore_easing_state(actor);
}

typedef void (*Complete)(MetaPlugin *, MetaWindowActor *);
typedef struct {
    MetaPlugin *plugin;
    Complete complete;
    gulong handler;
    guint8 opacity;
} Animation;

static void end_effect(MetaPlugin *plugin, MetaWindowActor *window)
{
    Animation *anim = g_object_steal_data(G_OBJECT(window), "uf-animation");
    if (!anim) return;
    ClutterActor *actor = CLUTTER_ACTOR(window);
    g_signal_handler_disconnect(actor, anim->handler);
    clutter_actor_remove_transition(actor, "opacity");
    clutter_actor_set_opacity(actor, anim->opacity);
    anim->complete(plugin, window);
    g_free(anim);
}

static void stopped(ClutterActor *actor, const char *name, gboolean finished, Animation *animation)
{
    end_effect(animation->plugin, META_WINDOW_ACTOR(actor));
}

static void animate_window(MetaPlugin *plugin, MetaWindowActor *window, int kind, Complete complete)
{
    UfPlugin *self = (UfPlugin *)plugin;
    MetaWindow *win = meta_window_actor_get_meta_window(window);
    ClutterActor *actor = CLUTTER_ACTOR(window);
    gboolean show = kind == MAP || complete == meta_plugin_unminimize_completed;
    end_effect(plugin, window);
    cancel_resize(win);
    if (show) clutter_actor_show(actor);
    MetaWindowType type = meta_window_get_window_type(win);
    guint ms = self->duration[kind];
    // Remember panel popovers before their transient parent detaches.
    gboolean popup = type == META_WINDOW_POPUP_MENU || type == META_WINDOW_DROPDOWN_MENU;
    MetaWindow *parent = show && popup ? meta_window_get_transient_for(win) : NULL;
    if (parent && g_object_get_data(G_OBJECT(parent), "uf-panel"))
        g_object_set_data(G_OBJECT(win), "uf-panel-popup", GINT_TO_POINTER(1));
    // Keep the full-size GTK buffer static while the stage animates the
    // wallpaper, shell and live window previews on the same frame clock.
    if (g_object_get_data(G_OBJECT(win), "uf-panel-popup"))
        ms = 0;
    else if (g_object_get_data(G_OBJECT(win), "uf-activities"))
        ms = self->duration[OVERVIEW] * (show ? 3 : 2) / 5;
    else if (popup)
        ms = self->duration[POPUP];
    else if (type != META_WINDOW_NORMAL && type != META_WINDOW_DIALOG && type != META_WINDOW_MODAL_DIALOG)
        ms = 0;
    guint8 opacity = clutter_actor_get_opacity(actor);
    if (!ms || !opacity || kiosk || locked() || meta_window_is_fullscreen(win)) {
        complete(plugin, window);
        return;
    }
    Animation *anim = g_new0(Animation, 1);
    anim->complete = complete;
    anim->plugin = plugin;
    anim->opacity = opacity;
    g_object_set_data_full(G_OBJECT(actor), "uf-animation", anim, g_free);
    if (show) clutter_actor_set_opacity(actor, 0);
    anim->handler = g_signal_connect(actor, "transition-stopped::opacity", G_CALLBACK(stopped), anim);
    clutter_actor_save_easing_state(actor);
    clutter_actor_set_easing_duration(actor, ms);
    clutter_actor_set_easing_mode(actor, CLUTTER_EASE_OUT_CUBIC);
    clutter_actor_set_opacity(actor, show ? opacity : 0);
    clutter_actor_restore_easing_state(actor);
    if (!clutter_actor_get_transition(actor, "opacity")) end_effect(plugin, window);
}

static void minimize_window(MetaPlugin *p, MetaWindowActor *a)
{
    animate_window(p, a, MINIMIZE, meta_plugin_minimize_completed);
}

static void restore_window(MetaPlugin *p, MetaWindowActor *a)
{
    animate_window(p, a, MINIMIZE, meta_plugin_unminimize_completed);
}

static void destroy_window(MetaPlugin *p, MetaWindowActor *a)
{
    animate_window(p, a, DESTROY, meta_plugin_destroy_completed);
}

#include "resize.h"
