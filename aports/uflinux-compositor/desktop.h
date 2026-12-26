// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "meta/keybindings.h"

static void select_preview(UfPlugin *self, gboolean reverse)
{
    ClutterActor *grid = self->overview;
    if (!grid) return;
    int count = clutter_actor_get_n_children(grid);
    if (!count) return;
    self->selected = (self->selected + (reverse ? count-1 : 1)) % count;
    ClutterActor *next = clutter_actor_get_child_at_index(grid, self->selected);
    if (next == self->active_preview) return;
    if (self->active_preview) {
        clutter_actor_set_opacity(self->active_preview, 118);
        clutter_actor_set_opacity(next, 255);
    } else {
        for (ClutterActor *part = clutter_actor_get_first_child(grid); part;
             part = clutter_actor_get_next_sibling(part))
            if (part != next) clutter_actor_set_opacity(part, 118);
    }
    self->active_preview = next;
}

static gboolean switch_key(ClutterActor *grid, const ClutterEvent *event, UfPlugin *self)
{
    guint key = clutter_event_get_key_symbol(event);
    if (clutter_event_type(event) == CLUTTER_KEY_RELEASE) {
        if (key == CLUTTER_KEY_Alt_L || key == CLUTTER_KEY_Alt_R) {
            if (self->selected < clutter_actor_get_n_children(grid))
                return pick_window(clutter_actor_get_child_at_index(grid, self->selected), event, self);
            close_overview(self);
        }
    } else if (key == CLUTTER_KEY_Tab || key == CLUTTER_KEY_ISO_Left_Tab) {
        select_preview(self, clutter_event_get_state(event) & CLUTTER_SHIFT_MASK);
    }
    return CLUTTER_EVENT_STOP;
}

static void switch_window(MetaDisplay *display, MetaWindow *window, const ClutterEvent *event,
                          MetaKeyBinding *binding, gpointer data)
{
    UfPlugin *self = data;
    if (screen_lock.cover) return;
    gboolean reverse = meta_key_binding_is_reversed(binding);
    if (!self->previews || !(clutter_event_get_state(event) & CLUTTER_MOD1_MASK)) {
        MetaWorkspace *workspace = meta_workspace_manager_get_active_workspace(
            meta_display_get_workspace_manager(display));
        MetaWindow *next = meta_display_get_tab_next(display, META_TAB_LIST_NORMAL, workspace, NULL, reverse);
        if (next) meta_window_activate(next, clutter_event_get_time(event));
        return;
    }
    if (!self->switching) {
        close_overview(self);
        overview(self);
        if (!self->overview) return;
        self->switching = TRUE;
        self->selected = 0;
        g_signal_connect_object(self->overview, "key-press-event", G_CALLBACK(switch_key), self, 0);
        g_signal_connect_object(self->overview, "key-release-event", G_CALLBACK(switch_key), self, 0);
    }
    select_preview(self, reverse);
}

static gboolean corner_timeout(gpointer data)
{
    UfPlugin *self = data;
    self->corner_timer = 0;
    if (!screen_lock.cover && !self->overview && !self->activities) activities(self);
    return G_SOURCE_REMOVE;
}


static gboolean motion(ClutterActor *stage, const ClutterEvent *event, UfPlugin *self)
{
    if (clutter_event_type(event) != CLUTTER_MOTION) return CLUTTER_EVENT_PROPAGATE;
    float x, y;
    clutter_event_get_coords(event, &x, &y);
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MtkRectangle bounds;
    int monitor = meta_display_get_current_monitor(display);
    if (monitor < 0) return CLUTTER_EVENT_PROPAGATE;
    meta_display_get_monitor_geometry(display, monitor, &bounds);
    gboolean inside = self->hot && !self->moving && !screen_lock.cover && !self->overview &&
        (int)x == bounds.x + (self->corner & 1 ? bounds.width - 1 : 0) &&
        (int)y == bounds.y + (self->corner & 2 ? bounds.height - 1 : 0);
    if (!inside) g_clear_handle_id(&self->corner_timer, g_source_remove);
    else if (!self->corner_timer)
        self->corner_timer = g_timeout_add(self->corner_delay, corner_timeout, self);
    return CLUTTER_EVENT_PROPAGATE;
}

static void preferences(UfPlugin *self, GVariant *params)
{
    gboolean hot;
    GVariant *layouts;
    g_variant_get(params, "(bbuuu@aa(iiii))", &self->previews, &hot, &self->corner,
                  &self->corner_delay, &self->gaps, &layouts);
    g_clear_pointer(&self->layouts, g_variant_unref);
    self->layouts = layouts;
    if (self->highlight) close_overview(self);
    self->gaps = MIN(self->gaps, 128);
    self->corner_delay = MIN(self->corner_delay, 1000);
    ClutterActor *stage = meta_backend_get_stage(self->backend);
    g_clear_handle_id(&self->corner_timer, g_source_remove);
    g_signal_handlers_disconnect_by_func(stage, motion, self);
    self->hot = hot;
    if (hot) g_signal_connect_object(stage, "captured-event", G_CALLBACK(motion), self, 0);
}

typedef struct {
    guint64 id;
    MtkRectangle rect;
    int left, top, right, bottom;
} Snap;

// The grid owns the actors. Only enabled cells take part in navigation and hit testing.
typedef struct {
    ClutterActor *actor;
    MtkRectangle bounds;
    Snap target;
} SnapCell;

static SnapCell *snap_cell(UfPlugin *self, guint index)
{
    return &g_array_index(self->snap_cells, SnapCell, index);
}

typedef struct {
    MtkRectangle floating;
    Snap target;
} SavedSnap;

static gboolean snap_bounds(MetaWindow *win, Snap *target, MtkRectangle area, int gap)
{
    // Round each shared boundary once, leaving a single gap between neighbors.
    int width = area.width - gap, height = area.height - gap;
    int x = width * target->left / 12000, y = height * target->top / 12000;
    target->rect = (MtkRectangle){
        area.x + x + gap, area.y + y + gap,
        width * target->right / 12000 - x - gap,
        height * target->bottom / 12000 - y - gap
    };
    return target->rect.width >= MAX(1, win->size_hints.min_width) &&
           target->rect.height >= MAX(1, win->size_hints.min_height);
}

static void apply_snap(UfPlugin *self, MetaWindow *win, Snap target, const MtkRectangle *original)
{
    SavedSnap *saved = g_object_get_data(G_OBJECT(win), "uf-snap");
    if (!saved) {
        saved = g_new0(SavedSnap, 1);
        if (original) saved->floating = *original;
        else meta_window_get_frame_rect(win, &saved->floating);
        g_object_set_data_full(G_OBJECT(win), "uf-snap", saved, g_free);
    }
    saved->target = target;
    move_to_snap(self, win, target.rect);
}

static void restore_snap(UfPlugin *self, MetaWindow *win)
{
    g_autofree SavedSnap *saved = g_object_steal_data(G_OBJECT(win), "uf-snap");
    if (!saved || meta_window_get_monitor(win) < 0) {
        meta_window_unmaximize(win);
        return;
    }
    MtkRectangle r = saved->floating, area;
    meta_window_get_work_area_current_monitor(win, &area);
    r.width = MIN(r.width, area.width);
    r.height = MIN(r.height, area.height);
    r.x = CLAMP(r.x, area.x, area.x + area.width - r.width);
    r.y = CLAMP(r.y, area.y, area.y + area.height - r.height);
    move_to_snap(self, win, r);
}

static void unmaximize_key(MetaDisplay *display, MetaWindow *win, const ClutterEvent *event,
                           MetaKeyBinding *binding, gpointer data)
{
    if (win && !locked()) restore_snap(data, win);
}

static void reflow_snap(UfPlugin *self, MetaWindow *win)
{
    SavedSnap *saved = g_object_get_data(G_OBJECT(win), "uf-snap");
    if (!saved || meta_window_get_monitor(win) < 0 || meta_window_is_fullscreen(win) ||
        meta_window_config_is_any_maximized(win->config)) return;
    MtkRectangle area;
    meta_window_get_work_area_current_monitor(win, &area);
    if (snap_bounds(win, &saved->target, area, self->gaps))
        apply_snap(self,win, saved->target, NULL);
    else restore_snap(self, win);
}

static gboolean snap_pick(ClutterActor *cell, const ClutterEvent *event, UfPlugin *self)
{
    guint index = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(cell), "snap-index"));
    if (!self->snap_cells || index >= self->snap_cells->len) return CLUTTER_EVENT_STOP;
    Snap target = snap_cell(self, index)->target;
    close_overview(self);
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    g_autoptr(GList) windows = meta_display_list_all_windows(display);
    for (GList *w = windows; w; w = w->next) {
        MetaWindow *win = w->data;
        if (meta_window_get_id(win) != target.id) continue;
        apply_snap(self,win, target, NULL);
        meta_window_activate(win, clutter_event_get_time(event));
        break;
    }
    return CLUTTER_EVENT_STOP;
}

// Small rounded surfaces are uploaded only while a picker is open.
static ClutterActor *card(GHashTable *styles, ClutterActor *parent,
                          float x, float y, int w, int h,
                          int radius, guint32 rgb, int opacity)
{
    ClutterActor *actor = clutter_actor_new();
    clutter_actor_add_child(parent, actor);
    clutter_actor_set_position(actor, x, y);
    clutter_actor_set_size(actor, w, h);
    clutter_actor_set_opacity(actor, opacity);
    // Geometry and opacity belong to the actor. Equal cards can share pixels.
    char key[64];
    if (styles) {
        g_snprintf(key, sizeof(key), "%d/%d/%d/%u", w, h, radius, rgb);
        ClutterContent *existing = g_hash_table_lookup(styles, key);
        if (existing) {
            clutter_actor_set_content(actor, existing);
            return actor;
        }
    }
    cairo_surface_t *surface = cairo_image_surface_create(CAIRO_FORMAT_ARGB32, w, h);
    cairo_t *cr = cairo_create(surface);
    int r = MIN(radius, MIN(w,h)/2);
    cairo_arc(cr, w-r, r, r, -G_PI_2, 0);
    cairo_arc(cr, w-r, h-r, r, 0, G_PI_2);
    cairo_arc(cr, r, h-r, r, G_PI_2, G_PI);
    cairo_arc(cr, r, r, r, G_PI, 3*G_PI_2);
    cairo_set_source_rgb(cr, (rgb >> 16)/255., ((rgb >> 8)&255)/255., (rgb&255)/255.);
    cairo_fill(cr);
    cairo_destroy(cr);
    cairo_surface_flush(surface);
    ClutterBackend *backend = clutter_context_get_backend(clutter_actor_get_context(actor));
    CoglTexture *tex = COGL_TEXTURE(cogl_texture_2d_new_from_data(
        clutter_backend_get_cogl_context(backend), w, h, COGL_PIXEL_FORMAT_BGRA_8888_PRE,
        cairo_image_surface_get_stride(surface), cairo_image_surface_get_data(surface), NULL));
    cairo_surface_destroy(surface);
    if (tex) {
        g_autoptr(ClutterContent) content = clutter_texture_content_new_from_texture(tex, NULL);
        clutter_actor_set_content(actor, content);
        if (styles)
            g_hash_table_insert(styles, g_strdup(key), g_object_ref(content));
        g_object_unref(tex);
    }
    return actor;
}

static void mark_cell(UfPlugin *self, int index)
{
    if (index == self->selected) return;
    if (self->selected >= 0)
        clutter_actor_set_opacity(snap_cell(self, self->selected)->actor, 152);
    self->selected = index;
    if (index < 0) {
        clutter_actor_hide(self->highlight);
        return;
    }
    SnapCell *cell = snap_cell(self, index);
    clutter_actor_set_opacity(cell->actor, 255);
    if (self->preview) {
        MtkRectangle r = cell->target.rect;
        clutter_actor_set_position(self->highlight, r.x - clutter_actor_get_x(self->overview),
                                   r.y - clutter_actor_get_y(self->overview));
        clutter_actor_set_size(self->highlight, r.width, r.height);
        clutter_actor_show(self->highlight);
    } else {
        clutter_actor_hide(self->highlight);
    }
}

static gboolean snap_hover(ClutterActor *cell, const ClutterEvent *event, UfPlugin *self)
{
    guint index = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(cell), "snap-index"));
    if (self->snap_cells && index < self->snap_cells->len) mark_cell(self, index);
    return CLUTTER_EVENT_PROPAGATE;
}

static gboolean snap_keyboard(ClutterActor *grid, const ClutterEvent *event, UfPlugin *self)
{
    guint key = clutter_event_get_key_symbol(event);
    int count = self->snap_cells->len;
    if (key == CLUTTER_KEY_Escape) return dismiss_overview(grid, event, self);
    if (key == CLUTTER_KEY_Return || key == CLUTTER_KEY_KP_Enter || key == CLUTTER_KEY_space) {
        if (self->selected >= 0)
            return snap_pick(snap_cell(self, self->selected)->actor, event, self);
        return CLUTTER_EVENT_STOP;
    }
    int step = key == CLUTTER_KEY_Left || key == CLUTTER_KEY_Up ||
        key == CLUTTER_KEY_ISO_Left_Tab ? -1 : 1;
    if (key != CLUTTER_KEY_Left && key != CLUTTER_KEY_Right && key != CLUTTER_KEY_Up &&
        key != CLUTTER_KEY_Down && key != CLUTTER_KEY_Tab && key != CLUTTER_KEY_ISO_Left_Tab)
        return CLUTTER_EVENT_STOP;
    if (count) mark_cell(self, (self->selected + count + step) % count);
    return CLUTTER_EVENT_STOP;
}

static void open_grid(UfPlugin *self, MetaWindow *win, int monitor, gboolean drag)
{
    if (!win || !meta_window_allows_resize(win) || !self->layouts || monitor < 0 ||
        meta_window_is_skip_taskbar(win) || meta_window_is_fullscreen(win) || locked()) return;
    int count = MIN(g_variant_n_children(self->layouts), 24);
    if (!count) return;
    MtkRectangle r;
    meta_window_get_work_area_for_monitor(win, monitor, &r);
    if (r.width < 160 || r.height < 100) return;
    ClutterActor *stage = meta_backend_get_stage(self->backend);
    ClutterActor *grid = self->overview = clutter_actor_new();
    self->drag_grid = drag;
    if (drag && g_str_equal(role, "test") && g_getenv("UFLINUX_MOTION_TRACE"))
        g_printerr("DRAG_PICKER\n");
    self->selected = -1;
    clutter_actor_set_position(grid, r.x, r.y);
    clutter_actor_set_size(grid, r.width, r.height);
    clutter_actor_set_reactive(grid, !drag);
    CoglColor shade;
    cogl_color_init_from_4f(&shade, .04f, .05f, .08f, drag ? 0 : .35f);
    clutter_actor_set_background_color(grid, &shade);
    clutter_actor_add_child(stage, grid);
    // Discard the lookup table on return. Actors own the remaining references.
    g_autoptr(GHashTable) styles = g_hash_table_new_full(g_str_hash, g_str_equal,
                                                         g_free, g_object_unref);
    self->highlight = card(styles, grid, 0, 0, 128, 128, 4, self->accent, 82);
    clutter_actor_hide(self->highlight);
    ClutterActor *cards = grid;
    if (drag) {
        cards = clutter_actor_new();
        clutter_actor_add_child(grid, cards);
    }
    int cols = MIN(4, MIN(count, MAX(1, (r.width-24)/112)));
    int rows = (count + cols - 1) / cols;
    int width = MIN(142, (r.width-24) / cols), height = MIN(90, (r.height-32)/rows);
    if (height < 26) { close_overview(self); return; }
    int left = (r.width-cols*width)/2, top = drag ? 14 : (r.height-rows*height)/2;
    self->grid_monitor = monitor;
    self->grid_width = width * cols + 12;
    self->grid_height = height * rows + 12;
    g_autoptr(GSettings) theme = g_settings_new("org.gnome.desktop.interface");
    g_autofree char *scheme = g_settings_get_string(theme, "color-scheme");
    gboolean dark = g_str_equal(scheme, "prefer-dark");
    guint alpha = (100 - self->overview_transparency) * 255 / 100;
    int radius = self->material == 7 ? 0 : self->material == 8 ? 8 : 18;
    card(styles, cards, left-7, top-7, self->grid_width+2, self->grid_height+2, radius + 1, 0x101018, alpha * 55 / 255);
    card(styles, cards, left-6, top-6, self->grid_width, self->grid_height, radius,
         self->themed ? self->surface : dark ? 0x26262a : 0xfafafa, alpha);
    self->snap_cells = g_array_sized_new(FALSE, FALSE, sizeof(SnapCell), count * 3);
    for (int i = 0; i < count; i++) {
        g_autoptr(GVariant) layout = g_variant_get_child_value(self->layouts, i);
        int x = left + i%cols * width, y = top + i/cols * height;
        card(styles, cards, x+3, y+3, width-6, height-6, MIN(radius, 10), self->themed ? self->card_color : dark ? 0x39393f : 0xe2e5eb, alpha);
        for (gsize j = 0; j < MIN(12, g_variant_n_children(layout)); j++) {
            int l,t,b,right;
            g_variant_get_child(layout, j, "(iiii)", &l,&t,&right,&b);
            if (l < 0 || t < 0 || right > 12000 || b > 12000 || l >= right || t >= b) continue;
            Snap target = {meta_window_get_id(win), {0}, l, t, right, b};
            gboolean valid = snap_bounds(win, &target, r, self->gaps);
            MtkRectangle bounds = {
                x+10+(width-17)*l/12000, y+10+(height-17)*t/12000,
                MAX(1,(width-17)*(right-l)/12000-3), MAX(1,(height-17)*(b-t)/12000-3)
            };
            ClutterActor *cell = card(styles, cards, bounds.x, bounds.y, bounds.width, bounds.height,
                5, valid ? (self->themed || self->accent != 0x3584e4 ? self->link : dark ? 0x61a7ff : 0x2271d5) : 0x929298, valid ? 152 : 56);
            if (!valid) continue;
            // Pointer events are in stage coordinates, independent of the entrance animation.
            bounds.x += r.x;
            bounds.y += r.y;
            SnapCell entry = {cell, bounds, target};
            g_array_append_val(self->snap_cells, entry);
            if (drag) continue;
            clutter_actor_set_reactive(cell, TRUE);
            g_object_set_data(G_OBJECT(cell), "snap-index", GUINT_TO_POINTER(self->snap_cells->len - 1));
            g_signal_connect_object(cell, "enter-event", G_CALLBACK(snap_hover), self, 0);
            g_signal_connect_object(cell, "button-release-event", G_CALLBACK(snap_pick), self, 0);
        }
    }
    if (drag) {
        guint ms = self->duration[POPUP];
        if (ms) {
            // Keep the placement preview and hit rectangles in stage space.
            clutter_actor_set_translation(cards, 0, -22, 0);
            clutter_actor_save_easing_state(cards);
            clutter_actor_set_easing_duration(cards, ms);
            clutter_actor_set_easing_mode(cards, CLUTTER_EASE_OUT_CUBIC);
            clutter_actor_set_translation(cards, 0, 0, 0);
            clutter_actor_restore_easing_state(cards);
            fade_in(cards, ms);
        }
        return;
    }
    if (self->snap_cells->len) mark_cell(self, 0);
    fade_in(grid, self->duration[POPUP]);
    g_signal_connect_object(grid, "key-press-event", G_CALLBACK(snap_keyboard), self, 0);
    g_signal_connect_object(grid, "button-release-event", G_CALLBACK(dismiss_overview), self, 0);
    self->grab = clutter_stage_grab(CLUTTER_STAGE(stage), grid);
    clutter_actor_grab_key_focus(grid);
}

static void snap_layouts(UfPlugin *self)
{
    if (self->overview) { close_overview(self); return; }
    MetaDisplay *display = meta_plugin_get_display(META_PLUGIN(self));
    MetaWindow *win = meta_display_get_focus_window(display);
    if (win && self->snap_key) open_grid(self, win, meta_window_get_monitor(win), FALSE);
}

static void drag_begin(MetaDisplay *display, MetaWindow *win, MetaGrabOp op,
                       ClutterSprite *sprite, UfPlugin *self)
{
    self->grab_window = win;
    cancel_resize(win);
    if (meta_grab_op_is_resizing(op) && META_IS_WINDOW_WAYLAND(win))
        begin_resize(self, win, TRUE);
    if ((op != META_GRAB_OP_MOVING && op != META_GRAB_OP_MOVING_UNCONSTRAINED) ||
        !self->layouts || !g_variant_n_children(self->layouts) ||
        self->overview || locked() || !meta_window_allows_resize(win) ||
        meta_window_is_fullscreen(win) || meta_window_is_skip_taskbar(win)) return;
    g_object_set_data(G_OBJECT(win), "uf-snap-radius", GINT_TO_POINTER(112));
    meta_window_get_frame_rect(win, &self->drag_origin);
    self->moving = meta_window_get_id(win);
    self->drag_window = win;
    if (self->indicator) {
        MtkRectangle r;
        meta_window_get_work_area_current_monitor(win, &r);
        self->indicator_actor = card(NULL, meta_backend_get_stage(self->backend),
            r.x+r.width/2-48, r.y+10, 96, 6, 3, self->link, 225);
    }
}

// Resolve edge placement against the target work area on the same frame as the drag.
static void edge_motion(UfPlugin *self, int monitor, MtkRectangle bounds, int x, int y)
{
    MetaWindow *win = self->drag_window;
    MtkRectangle area;
    meta_window_get_work_area_for_monitor(win, monitor, &area);
    int h = self->threshold;
    int side = x <= area.x+12 ? -1 : x >= area.x+area.width-13 ? 1 : 0;
    int row = y < area.y+h ? -1 : y >= area.y+area.height-h ? 1 : 0;
    if (row && (y <= bounds.y+10 || y >= bounds.y+bounds.height-11))
        side = x < area.x+h ? -1 : x >= area.x+area.width-h ? 1 : side;
    if (self->drag_grid) side = 0;
    g_object_set_data(G_OBJECT(win), "uf-edge-target", GINT_TO_POINTER(side));
    Snap target = { .id=self->moving, .left=side>0?6000:0, .right=side<0?6000:12000,
                    .top=row>0?6000:0, .bottom=row<0?6000:12000 };
    self->edge_x = 0;
    if (side && snap_bounds(win,&target,area,self->gaps)) {
        self->edge_x = side;
        self->edge_y = row;
    } else if (!side && !self->drag_grid && y <= area.y && meta_window_can_maximize(win)
               && ABS(x-bounds.x-bounds.width/2)>112) {
        target.rect = area;
    } else target.rect = (MtkRectangle){0};
    MtkRectangle r = target.rect;
    if (!r.width || !self->preview) {
        if (self->edge_preview) clutter_actor_hide(self->edge_preview);
    } else if (!self->edge_preview || !mtk_rectangle_equal(&r,&self->edge_rect)) {
        if (!self->edge_preview) self->edge_preview = card(NULL,meta_backend_get_stage(self->backend),
            0,0,128,128,3,self->accent,84);
        ClutterActor *a=self->edge_preview;
        clutter_actor_set_position(a,r.x,r.y);
        clutter_actor_set_size(a,r.width,r.height);
        clutter_actor_show(a);
        clutter_actor_set_opacity(a,0);
        clutter_actor_save_easing_state(a);
        clutter_actor_set_easing_duration(a,self->duration[POPUP]);
        clutter_actor_set_opacity(a,84);
        clutter_actor_restore_easing_state(a);
    }
    self->edge_rect=r;
}

static void drag_motion(MetaDisplay *display, int x, int y, UfPlugin *self)
{
    if (!self->moving || locked()) return;
    MtkRectangle point = {x, y, 1, 1};
    int monitor = meta_display_get_monitor_index_for_rect(display, &point);
    if (monitor < 0) return;
    MtkRectangle r;
    meta_display_get_monitor_geometry(display, monitor, &r);
    float dy = y-r.y;
    float dx = ABS(x - r.x - r.width / 2);
    gboolean trigger = dy >= 0 && dy <= self->threshold && dx <= 112;
    if (self->drag_grid && (monitor != self->grid_monitor || dy < 0 ||
            dy > self->grid_height + 28 || (!trigger && dx > self->grid_width / 2 + 20) ||
            (dy <= 3 && !trigger)))
        close_overview(self);
    if (!self->overview && trigger && self->drag_window)
        open_grid(self, self->drag_window, monitor, TRUE);
    if (self->indicator_actor) {
        clutter_actor_set_position(self->indicator_actor, r.x+r.width/2-48, r.y+10);
        clutter_actor_set_opacity(self->indicator_actor, self->drag_grid || dy <= 3 ? 0 : 225);
    }
    edge_motion(self, monitor, r, x, y);
    if (!self->drag_grid) return;
    int selected = -1;
    for (guint i = 0; i < self->snap_cells->len; i++) {
        MtkRectangle bounds = snap_cell(self, i)->bounds;
        if (x >= bounds.x && x < bounds.x + bounds.width &&
            y >= bounds.y && y < bounds.y + bounds.height)
            selected = i;
    }
    mark_cell(self, selected);
}

static void drag_end(MetaDisplay *display, MetaWindow *win, MetaGrabOp op, UfPlugin *self)
{
    self->grab_window = NULL;
    UfResize *resize = window_resize(win);
    if (resize && resize->interactive) {
        if (resize->pending) resize->released = TRUE;
        else cancel_resize(win);
    }
    if (self->indicator_actor) clutter_actor_destroy(g_steal_pointer(&self->indicator_actor));
    g_object_set_data(G_OBJECT(win), "uf-snap-radius", NULL);
    gboolean accept = self->moving == meta_window_get_id(win) && !locked() &&
        g_object_get_data(G_OBJECT(win), "uf-snap-released");
    if (self->edge_preview) clutter_actor_destroy(g_steal_pointer(&self->edge_preview));
    g_object_set_data(G_OBJECT(win), "uf-edge-target", NULL);
    if (accept && self->edge_x && !self->drag_grid) {
        int col=self->edge_x, row=self->edge_y;
        Snap target = { self->moving, self->edge_rect, col>0?6000:0, row>0?6000:0,
                        col<0?6000:12000, row<0?6000:12000 };
        apply_snap(self,win,target,&self->drag_origin);
        accept=FALSE;
    }
    self->edge_rect=(MtkRectangle){0};
    self->edge_x=0;
    self->drag_window=NULL;
    self->moving = 0;
    if (!self->drag_grid) {
        if (accept) g_object_set_data(G_OBJECT(win), "uf-snap", NULL);
        return;
    }
    if (accept && self->selected >= 0)
        apply_snap(self,win, snap_cell(self, self->selected)->target, &self->drag_origin);
    close_overview(self);
}
