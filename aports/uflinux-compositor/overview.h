// SPDX-License-Identifier: GPL-3.0-only
// Only the desktop layer owns preview actors. Their lifetime ends with its surface.
static void overview_state(MetaDisplay *display, GDBusMethodInvocation *call, gboolean scene)
{
    MetaWorkspaceManager *wm = meta_display_get_workspace_manager(display);
    GVariantBuilder spaces;
    g_variant_builder_init(&spaces, G_VARIANT_TYPE(scene ? "aa(tssiiii)" : "aa(ts)"));
    for (GList *l = meta_workspace_manager_get_workspaces(wm); l; l = l->next) {
        g_variant_builder_open(&spaces, G_VARIANT_TYPE(scene ? "a(tssiiii)" : "a(ts)"));
        g_autoptr(GList) list = meta_display_get_tab_list(display, META_TAB_LIST_NORMAL, l->data);
        for (GList *w = list; w; w = w->next) {
            MetaWindow *win = w->data;
            const char *title = meta_window_get_title(win) ?: "";
            if (!scene) {
                g_variant_builder_add(&spaces, "(ts)", meta_window_get_id(win), title);
                continue;
            }
            const char *app = meta_window_get_gtk_application_id(win);
            if (!app) app = meta_window_get_sandboxed_app_id(win);
            if (!app) app = meta_window_get_wm_class(win);
            MtkRectangle r;
            meta_window_get_frame_rect(win, &r);
            g_variant_builder_add(&spaces, "(tssiiii)", meta_window_get_id(win), title,
                                  app ?: "", r.x, r.y, r.width, r.height);
        }
        g_variant_builder_close(&spaces);
    }
    g_dbus_method_invocation_return_value(call, g_variant_new(scene ? "(uaa(tssiiii))" : "(uaa(ts))",
        meta_workspace_manager_get_active_workspace_index(wm), &spaces));
}

// Only move the spread. The workspace strip and the panel controls stay
// stationary, and the viewport keeps previews out of the search and dock.
static ClutterActor *spread_row(ClutterActor *group)
{
    return clutter_actor_get_first_child(clutter_actor_get_last_child(group));
}

static void slide_stopped(ClutterActor *row, const char *name, gboolean finished, gpointer data)
{
    if (!finished) return;
    if (g_object_steal_data(G_OBJECT(row), "uf-slide-out"))
        clutter_actor_destroy_all_children(row);
    clutter_actor_remove_clip(clutter_actor_get_parent(row));
}

static void slide_spread(ClutterActor *row, int offset, guint ms, int top, int bottom)
{
    clutter_actor_set_clip(clutter_actor_get_parent(row), 0, top,
                           clutter_actor_get_width(row), bottom - top);
    g_object_set_data(G_OBJECT(row), "uf-slide-out", GINT_TO_POINTER(offset < 0));
    if (offset > 0) clutter_actor_set_translation(row, 0, -offset, 0);
    clutter_actor_save_easing_state(row);
    clutter_actor_set_easing_duration(row, ms);
    clutter_actor_set_easing_mode(row, CLUTTER_EASE_OUT_CUBIC);
    clutter_actor_set_translation(row, 0, MIN(0, offset), 0);
    clutter_actor_restore_easing_state(row);
}

static void preview_windows(UfPlugin *self, GVariant *params, GList *windows)
{
    MetaWindow *panel = self->activities;
    if (!panel || g_object_get_data(G_OBJECT(panel), "uf-returning") || g_variant_get_size(params) > 65536) return;
    if (!meta_window_is_in_stack(panel) || !panel->mapped) {
        g_object_set_data_full(G_OBJECT(panel),"uf-pending",g_variant_ref(params),(GDestroyNotify)g_variant_unref);
        return;
    }
    MtkRectangle bounds;
    UfLayer *layer = g_object_get_data(G_OBJECT(panel),"uf-layer");
    if (!layer) return;
    bounds = layer->bounds;
    ClutterActor *overlay = CLUTTER_ACTOR(meta_window_get_compositor_private(panel));
    if (!overlay) return;
    // The wallpaper already lives on the GPU. Use that content behind the
    // translucent GTK layer without cloning desktop icons, panels or clients.
    if (!clutter_actor_get_content(overlay)) {
        CoglColor base;
        theme_color(&base, self->surface, 1.f);
        clutter_actor_set_background_color(overlay, &base);
        for (GList *l = windows; l; l = l->next) {
            MetaWindow *win = l->data;
            if (meta_window_get_monitor(win) != layer->monitor ||
                !g_object_get_data(G_OBJECT(win), "uf-output")) continue;
            ClutterActor *actor = CLUTTER_ACTOR(meta_window_get_compositor_private(win));
            if (actor && g_object_get_data(G_OBJECT(actor), "uf-wallpaper"))
                clutter_actor_set_content(overlay, clutter_actor_get_content(actor));
        }
    }
    ClutterActor *group = g_object_get_data(G_OBJECT(panel), "uf-previews");
    gboolean entering = !group;
    if (entering) {
        group = clutter_actor_new();
        clutter_actor_set_clip_to_allocation(group, TRUE);
        // Keep thumbnails and full-size previews in separate transform trees.
        clutter_actor_add_child(group, clutter_actor_new());
        ClutterActor *viewport = clutter_actor_new();
        ClutterActor *row = clutter_actor_new();
        clutter_actor_add_child(group, viewport);
        clutter_actor_add_child(viewport, row);
        g_signal_connect(row, "transition-stopped::translation-y", G_CALLBACK(slide_stopped), NULL);
        clutter_actor_add_child(meta_backend_get_stage(self->backend), group);
        g_object_set_data_full(G_OBJECT(panel), "uf-previews", group, (GDestroyNotify)clutter_actor_destroy);
    }
    clutter_actor_set_position(group, bounds.x, bounds.y);
    clutter_actor_set_size(group, bounds.width, bounds.height);
    ClutterActor *viewport = clutter_actor_get_last_child(group);
    clutter_actor_set_size(viewport, bounds.width, bounds.height);
    ClutterActor *rows[] = {clutter_actor_get_first_child(group), spread_row(group)};
    int offset = 0, top = 0, bottom = 0;
    guint ms = 0;
    if (g_variant_n_children(params) == 6 && self->duration[OVERVIEW]) {
        g_variant_get_child(params, 2, "i", &offset);
        g_variant_get_child(params, 3, "u", &ms);
        g_variant_get_child(params, 4, "i", &top);
        g_variant_get_child(params, 5, "i", &bottom);
        if (!ms || ms > 500 || offset < -bounds.height || offset > bounds.height ||
            top < 0 || bottom > bounds.height || bottom <= top) offset = 0;
    }
    clutter_actor_remove_transition(rows[1], "translation-y");
    g_object_set_data(G_OBJECT(rows[1]), "uf-slide-out", NULL);
    clutter_actor_remove_clip(viewport);
    clutter_actor_set_translation(rows[1], 0, 0, 0);
    ClutterActor *next[2];
    for (int i = 0; i < 2; i++) {
        clutter_actor_set_size(rows[i], bounds.width, bounds.height);
        next[i] = clutter_actor_get_first_child(rows[i]);
    }
    // PreviewScene sends the strip first. Legacy PreviewWindows has only a spread.
    guint thumbnails = 0;
    if (g_variant_n_children(params) > 1)
        g_variant_get_child(params, 1, "u", &thumbnails);
    g_autoptr(GVariant) rects = g_variant_get_child_value(params, 0);
    if (!g_variant_n_children(rects)) {
        clutter_actor_destroy_all_children(rows[0]);
        if (offset < 0 && next[1])
            slide_spread(rows[1], offset, ms, top, bottom);
        else
            clutter_actor_destroy_all_children(rows[1]);
        return;
    }
    g_autoptr(GHashTable) by_id = g_hash_table_new(g_direct_hash, g_direct_equal);
    for (GList *w = windows; w; w = w->next) {
        MetaWindow *win = w->data;
        if (!meta_window_is_skip_taskbar(win) && !meta_window_is_override_redirect(win))
            g_hash_table_insert(by_id, GSIZE_TO_POINTER(meta_window_get_id(win)), win);
    }
    GVariantIter iter;
    g_variant_iter_init(&iter, rects);
    guint64 id;
    int x,y,w,h;
    guint index = 0;
    while (g_variant_iter_next(&iter, "(tiiii)", &id,&x,&y,&w,&h)) {
        int row = index++ < thumbnails ? 0 : 1;
        MetaWindow *win = g_hash_table_lookup(by_id, GSIZE_TO_POINTER(id));
        if (!win || x < 0 || y < 0 || w < 1 || h < 1 || x > bounds.width-w || y > bounds.height-h) continue;
        ClutterActor *source = CLUTTER_ACTOR(meta_window_get_compositor_private(win));
        if (!source) continue;
        float sw,sh;
        clutter_actor_get_size(source,&sw,&sh);
        if (sw <= 0 || sh <= 0) continue;
        float scale = MIN(1.f, MIN(w/sw,h/sh));
        ClutterActor *clone = next[row];
        if (clone && clutter_clone_get_source(CLUTTER_CLONE(clone)) == source) {
            next[row] = clutter_actor_get_next_sibling(clone);
        } else {
            clone = clutter_clone_new(source);
            clutter_actor_insert_child_below(rows[row], clone, next[row]);
        }
        clutter_actor_set_size(clone,sw*scale,sh*scale);
        if (entering && !offset && row == 1 && w > 160 && self->duration[OVERVIEW] && !win->minimized) {
            MtkRectangle from;
            meta_window_get_buffer_rect(win, &from);
            clutter_actor_set_position(clone, from.x-bounds.x, from.y-bounds.y);
            clutter_actor_set_scale(clone, 1./scale, 1./scale);
            clutter_actor_save_easing_state(clone);
            clutter_actor_set_easing_duration(clone, self->duration[OVERVIEW]);
            clutter_actor_set_easing_mode(clone, CLUTTER_EASE_OUT_CUBIC);
            clutter_actor_set_scale(clone, 1, 1);
            clutter_actor_set_position(clone,x+(w-sw*scale)/2,y+(h-sh*scale)/2);
            clutter_actor_restore_easing_state(clone);
        } else clutter_actor_set_position(clone,x+(w-sw*scale)/2,y+(h-sh*scale)/2);
    }
    for (int i = 0; i < 2; i++) {
        while (next[i]) {
            ClutterActor *unused = next[i];
            next[i] = clutter_actor_get_next_sibling(unused);
            clutter_actor_destroy(unused);
        }
    }
    if (offset > 0 && clutter_actor_get_first_child(rows[1]))
        slide_spread(rows[1], offset, ms, top, bottom);
    // The full-size clones start at the real windows. Fading the entire
    // group here would show two copies of each moving window.
}

// Hand the live preview transforms to the real actors in one stage frame.
// Read the current interpolation, including clicks during the entrance.
static void return_from_overview(UfPlugin *self, MetaWindow *selected)
{
    MetaWindow *panel = self->activities;
    if (!panel || locked()) return;
    g_object_set_data(G_OBJECT(panel), "uf-returning", GINT_TO_POINTER(1));
    ClutterActor *group = g_object_get_data(G_OBJECT(panel), "uf-previews");
    ClutterActor *overlay = CLUTTER_ACTOR(meta_window_get_compositor_private(panel));
    guint ms = self->duration[OVERVIEW] * 4 / 5;
    if (!group || !overlay || !ms) return;
    ClutterActor *row = spread_row(group);
    if (!clutter_actor_get_first_child(row)) return;
    for (ClutterActor *clone = clutter_actor_get_first_child(row); clone;
         clone = clutter_actor_get_next_sibling(clone)) {
        ClutterActor *actor = clutter_clone_get_source(CLUTTER_CLONE(clone));
        if (!actor || !META_IS_WINDOW_ACTOR(actor)) continue;
        MetaWindow *win = meta_window_actor_get_meta_window(META_WINDOW_ACTOR(actor));
        if (!win || (win != selected && (win->minimized || !clutter_actor_is_mapped(actor)))) continue;
        float x, y, w, h, aw, ah;
        clutter_actor_get_transformed_position(clone, &x, &y);
        clutter_actor_get_transformed_size(clone, &w, &h);
        clutter_actor_get_size(actor, &aw, &ah);
        if (aw <= 0 || ah <= 0 || w <= 0 || h <= 0) continue;
        MtkRectangle target;
        meta_window_get_buffer_rect(win, &target);
        clutter_actor_set_translation(actor, x - target.x, y - target.y, 0);
        clutter_actor_set_scale(actor, w / aw, h / ah);
        clutter_actor_save_easing_state(actor);
        clutter_actor_set_easing_duration(actor, ms);
        clutter_actor_set_easing_mode(actor, CLUTTER_EASE_OUT_CUBIC);
        clutter_actor_set_translation(actor, 0, 0, 0);
        clutter_actor_set_scale(actor, 1, 1);
        clutter_actor_restore_easing_state(actor);
    }
    clutter_actor_hide(group);
    clutter_actor_set_opacity(overlay, 0);
}

static void workspace_action(UfPlugin *self, GVariant *params, GList *windows)
{
    guint index;
    guint64 id;
    g_variant_get(params, "(tu)", &id, &index);
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWorkspaceManager *wm = meta_display_get_workspace_manager(display);
    if (!self->activities || index >= meta_workspace_manager_get_n_workspaces(wm)) return;
    MetaWorkspace *dest = meta_workspace_manager_get_workspace_by_index(wm,index);
    if (!id) meta_workspace_activate(dest, meta_display_get_current_time_roundtrip(display));
    else for (GList *w = windows; w; w=w->next) {
        MetaWindow *win=w->data;
        if (meta_window_get_id(win)==id && !meta_window_is_skip_taskbar(win) &&
            !meta_window_is_on_all_workspaces(win)) meta_window_change_workspace(win,dest);
    }
    workspaces_changed(self);
}

// Exactly three fingers belong to the shell. Two-finger scrolling stays with
// the focused client, including the paginated launcher.
static void navigate_workspace(MetaDisplay *display, const char *action, guint32 time);
static UfPlugin *swipe_shell;
static gboolean overview_swipe(const ClutterEvent *event, ClutterActor *actor, gpointer data)
{
    static double x, y;
    static gboolean tracking;
    static int axis;
    UfPlugin *self = swipe_shell;
    if (!self || !self->bus || clutter_event_type(event) != CLUTTER_TOUCHPAD_SWIPE)
        return CLUTTER_EVENT_PROPAGATE;
    ClutterTouchpadGesturePhase phase = clutter_event_get_gesture_phase(event);
    if (phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_BEGIN) {
        tracking = !locked() && !self->moving && !self->overview &&
            clutter_event_get_touchpad_gesture_finger_count(event) == 3;
        axis = 0;
        x = y = 0;
    }
    if (!tracking) return CLUTTER_EVENT_PROPAGATE;
    if (locked()) { tracking = FALSE; return CLUTTER_EVENT_STOP; }
    if (phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_UPDATE) {
        double dx, dy;
        clutter_event_get_gesture_motion_delta(event, &dx, &dy);
        x += dx;
        y += dy;
        if (!axis && MAX(fabs(x), fabs(y)) > 9.) axis = fabs(x) > fabs(y) ? 1 : 2;
    }
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    if (phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_END && axis == 1 && fabs(x) > 88.4)
        navigate_workspace(display, x < 0 ? "next" : "previous", clutter_event_get_time(event));
    if (self->activities && self->duration[OVERVIEW]) {
        ClutterActor *group = g_object_get_data(G_OBJECT(self->activities), "uf-previews");
        gboolean moving = phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_UPDATE;
        if (group)
            clutter_actor_set_translation(spread_row(group),
                moving && axis == 1 ? (float)CLAMP(x / 260., -1., 1.) * 120.f : 0,
                moving && axis == 2 ? (float)CLAMP(y / 190., -1., 1.) * 100.f : 0, 0);
    }
    int index = meta_display_get_current_monitor(display);
    MetaMonitorManager *manager = meta_backend_get_monitor_manager(self->backend);
    const char *output = "";
    for (GList *l = meta_monitor_manager_get_monitors(manager); l; l = l->next) {
        const char *id = meta_monitor_get_connector(l->data);
        if (index == meta_monitor_manager_get_monitor_for_connector(manager, id)) output = id;
    }
    g_dbus_connection_emit_signal(self->bus, NULL, PATH, BUS, "OverviewSwipe",
                                 g_variant_new("(ddus)", x, y, (guint)phase, output), NULL);
    if (phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_END ||
        phase == CLUTTER_TOUCHPAD_GESTURE_PHASE_CANCEL) tracking = FALSE;
    return CLUTTER_EVENT_STOP;
}
