// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "meta/util.h"

static gboolean media_key(Binding *binding)
{
    return (g_str_has_prefix(binding->key, "XF86Audio") &&
            !g_str_equal(binding->key, "XF86AudioMicMute")) ||
           g_str_has_prefix(binding->key, "XF86MonBrightness");
}

static gboolean remappable(const char *action)
{
    return g_str_equal(action, "overview") || g_str_equal(action, "snap") ||
           g_str_equal(action, "show-desktop") || g_str_equal(action, "minimize") ||
           g_str_equal(action, "uflinux-files") || g_str_equal(action, "uflinux-settings");
}

static void unbind_custom(MetaDisplay *display)
{
    for (guint i = 0; i < G_N_ELEMENTS(bindings); i++) {
        Binding *b = &bindings[i];
        if (!remappable(b->command) || !b->action) continue;
        meta_display_ungrab_accelerator(display, b->action);
        b->action = 0;
    }
}

static gboolean bind_custom(MetaDisplay *display, GVariant *keys)
{
    gboolean ok = TRUE;
    for (guint i = 0; i < G_N_ELEMENTS(bindings); i++) {
        Binding *b = &bindings[i];
        if (!remappable(b->command)) continue;
        const char *key = b->key;
        if (keys && g_variant_lookup(keys, b->command, "&s", &key) &&
            (strlen(key) > 80 || key[0] != '<')) return FALSE;
        b->action = meta_display_grab_accelerator(display, key, META_KEY_BINDING_IGNORE_AUTOREPEAT);
        if (!b->action && strcmp(key, b->key)) ok = FALSE;
    }
    return ok;
}

static gboolean rebind(UfPlugin *self, GVariant *keys)
{
    if (self->bindings && g_variant_equal(self->bindings, keys)) return TRUE;
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    unbind_custom(display);
    if (!bind_custom(display, keys)) {
        unbind_custom(display);
        bind_custom(display, self->bindings);
        return FALSE;
    }
    g_clear_pointer(&self->bindings, g_variant_unref);
    self->bindings = g_variant_ref(keys);
    return TRUE;
}

static void navigate_workspace(MetaDisplay *display, const char *action, guint32 time)
{
    MetaWorkspaceManager *manager = meta_display_get_workspace_manager(display);
    int index = meta_workspace_manager_get_active_workspace_index(manager) +
                (g_str_has_suffix(action, "next") ? 1 : -1);
    if (index < 0 || index >= meta_workspace_manager_get_n_workspaces(manager)) return;
    MetaWorkspace *dest = meta_workspace_manager_get_workspace_by_index(manager, index);
    if (g_str_has_prefix(action, "move-")) {
        MetaWindow *win = meta_display_get_focus_window(display);
        if (!win || meta_window_is_skip_taskbar(win)) return;
        meta_window_change_workspace(win, dest);
        meta_workspace_activate_with_focus(dest, win, time);
    } else meta_workspace_activate(dest, time);
}

static void workspace_effect(MetaPlugin *plugin, int from, int to, MetaMotionDirection direction)
{
    UfPlugin *self = (UfPlugin *)plugin;
    cancel_resizes(self);
    guint ms = self->duration[WORKSPACE];
    meta_plugin_switch_workspace_completed(plugin);
    // Overview animates its own workspace. Moving the source actors as
    // well would also move their live copies in the stationary strip.
    if (kiosk || !ms || locked() || self->activities || from == to) return;
    MetaDisplay *display = meta_plugin_get_display(plugin);
    MetaWorkspace *space = meta_workspace_manager_get_active_workspace(meta_display_get_workspace_manager(display));
    g_autoptr(GList) windows = meta_display_get_tab_list(display, META_TAB_LIST_NORMAL, space);
    for (GList *w = windows; w; w = w->next) {
        MetaWindow *win = w->data;
        if (meta_window_is_on_all_workspaces(win) || meta_window_is_fullscreen(win)) continue;
        ClutterActor *a = CLUTTER_ACTOR(meta_window_get_compositor_private(win));
        if (!a || !clutter_actor_is_mapped(a)) continue;
        clutter_actor_set_translation(a, to > from ? 64 : -64, 0, 0);
        clutter_actor_save_easing_state(a);
        clutter_actor_set_easing_duration(a, ms);
        clutter_actor_set_easing_mode(a, CLUTTER_EASE_OUT_CUBIC);
        clutter_actor_set_translation(a, 0, 0, 0);
        clutter_actor_restore_easing_state(a);
    }
}

static void apply_rules(UfPlugin *self, MetaWindow *window)
{
    if (!self->rules || meta_window_get_window_type(window) != META_WINDOW_NORMAL ||
        meta_window_is_skip_taskbar(window) || g_object_get_data(G_OBJECT(window), "uf-placed")) return;
    g_object_set_data(G_OBJECT(window), "uf-placed", GINT_TO_POINTER(1));
    const char *id = meta_window_get_gtk_application_id(window);
    if (!id) id = meta_window_get_sandboxed_app_id(window);
    if (!id) id = meta_window_get_wm_class(window);
    if (!id) return;
    for (gsize i = 0; i < MIN(64, g_variant_n_children(self->rules)); i++) {
        const char *app, *title, *output;
        guint workspace, state;
        g_variant_get_child(self->rules, i, "(&s&s&suu)", &app, &title, &output, &workspace, &state);
        if (strcmp(app, id) || (*title && !strstr(meta_window_get_title(window) ?: "", title))) continue;
        if (*output) {
            MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
            int monitor = meta_monitor_manager_get_monitor_for_connector(manager, output);
            if (monitor >= 0) meta_window_move_to_monitor(window, monitor);
        }
        if (workspace && workspace <= 32 && meta_prefs_get_dynamic_workspaces()) {
            MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
            MetaWorkspaceManager *manager = meta_display_get_workspace_manager(display);
            while ((guint)meta_workspace_manager_get_n_workspaces(manager) < workspace) {
                if (!meta_workspace_manager_append_new_workspace(manager, FALSE,
                    meta_display_get_current_time_roundtrip(display))) break;
            }
            if (workspace <= meta_workspace_manager_get_n_workspaces(manager))
                meta_window_change_workspace_by_index(window, workspace-1, FALSE);
        }
        if (state == 1) {
            MtkRectangle bounds, frame;
            meta_window_get_work_area_current_monitor(window, &bounds);
            meta_window_get_frame_rect(window, &frame);
            meta_window_move_frame(window, FALSE, bounds.x + MAX(0, bounds.width-frame.width)/2,
                                  bounds.y + MAX(0, bounds.height-frame.height)/2);
        } else if (state == 2) meta_window_maximize(window);
        else if (state == 3) meta_window_make_fullscreen(window);
        else if (state == 4) meta_window_make_above(window);
        return;
    }
}
