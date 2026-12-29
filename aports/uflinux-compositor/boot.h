// SPDX-License-Identifier: GPL-3.0-only
#pragma once

// One overlay per boot compositor. A frame is a native-endian, premultiplied
// ARGB32 theme image in physical pixels, created by Plymouth before deactivation.
static ClutterActor *boot_cover;
static guint boot_timeout;
static gboolean boot_fading;
static gboolean boot_crossfaded;
static GHashTable *boot_views;

static ClutterContent *boot_texture(ClutterActor *stage, int width, int height)
{
    if (width < 1 || height < 1 || width > 8192 || height > 8192) return NULL;
    size_t size = (size_t)width * height * 4;
    if (size > 40 * 1024 * 1024) return NULL;
    g_autofree char *path = g_strdup_printf("/run/uflinux-handoff/frame-%dx%d", width, height);
    g_autofd int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    struct stat st;
    if (fd < 0 || fstat(fd, &st) || !S_ISREG(st.st_mode) || st.st_uid ||
        (st.st_mode & 0022) || st.st_size != size) return NULL;
    void *bytes = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
    if (bytes == MAP_FAILED) return NULL;
    ClutterBackend *backend = clutter_context_get_backend(clutter_actor_get_context(stage));
    CoglTexture *texture = COGL_TEXTURE(cogl_texture_2d_new_from_data(
        clutter_backend_get_cogl_context(backend), width, height,
        COGL_PIXEL_FORMAT_BGRA_8888_PRE, width * 4, bytes, NULL));
    munmap(bytes, size);
    if (!texture) return NULL;
    ClutterContent *content = clutter_texture_content_new_from_texture(texture, NULL);
    g_object_unref(texture);
    return content;
}

static void boot_clear(void)
{
    g_clear_handle_id(&boot_timeout, g_source_remove);
    g_clear_pointer(&boot_views, g_hash_table_unref);
    if (boot_cover) {
        ClutterActor *actor = g_steal_pointer(&boot_cover);
        g_object_remove_weak_pointer(G_OBJECT(actor), (gpointer *)&boot_cover);
        clutter_actor_destroy(actor);
    }
}

static gboolean boot_expired(gpointer data)
{
    // The same deadline covers the two ways a handoff can fail to be seen: no frame
    // arriving at all, and a fade that the display pipeline never carried away.
    g_message(boot_fading ? "Splash handoff: the crossfade did not finish before the deadline"
                          : "Splash handoff: no presented frame before the deadline");
    boot_timeout = 0;
    boot_clear();
    return G_SOURCE_REMOVE;
}

// Match presentation events to the redraw that actually includes the client.
// A pending page flip from the empty stage is not a greeter frame.
static void boot_wait(ClutterStage *stage)
{
    boot_views = g_hash_table_new_full(NULL, NULL, NULL, g_free);
    for (GList *l = clutter_stage_peek_stage_views(stage); l; l = l->next) {
        gint64 *target = g_new(gint64, 1);
        *target = -1;
        g_hash_table_insert(boot_views, l->data, target);
    }
    clutter_actor_queue_redraw(CLUTTER_ACTOR(stage));
}

static void boot_painted(ClutterStage *stage, ClutterStageView *view, ClutterFrame *frame,
                         gpointer data)
{
    if (!boot_views) return;
    gint64 *target = g_hash_table_lookup(boot_views, view);
    if (target && *target < 0) *target = clutter_frame_get_count(frame);
}

static void boot_finished(ClutterActor *actor, const char *name, gboolean finished,
                          ClutterStage *stage)
{
    if (actor != boot_cover) return;
    boot_crossfaded = finished;
    boot_clear();
    boot_wait(stage);
}

static gboolean boot_presented(ClutterStage *stage, ClutterStageView *view, ClutterFrameInfo *info)
{
    if (boot_views) {
        gint64 *target = g_hash_table_lookup(boot_views, view);
        if (!target || *target < 0 || info->view_frame_counter < *target) return FALSE;
        g_hash_table_remove(boot_views, view);
        if (g_hash_table_size(boot_views)) return FALSE;
        g_clear_pointer(&boot_views, g_hash_table_unref);
    }
    if (!boot_cover) return TRUE;
    if (boot_fading) return FALSE;
    boot_fading = TRUE;
    g_autoptr(GSettings) prefs = g_settings_new("org.gnome.desktop.interface");
    // The distribution disables toolkit animations by default. Honour a
    // reduced-motion choice made for the greeter, including a locked policy.
    g_autoptr(GVariant) explicit = g_settings_get_user_value(prefs, "enable-animations");
    if ((explicit || !g_settings_is_writable(prefs, "enable-animations")) &&
        !g_settings_get_boolean(prefs, "enable-animations")) {
        boot_clear();
        boot_wait(stage);
        return FALSE;
    }
    g_message("Splash handoff: fading the frozen frame away");
    // The deadline is a wait for a first frame, and there is one by now. A page flip
    // that takes its time must not retire a crossfade that is already on its way out,
    // so what is left of that wait is replaced by one that only guards against a
    // compositor that stops painting mid-fade. It stays short because a cover that
    // outlives its frame hides a sign-in the person is already looking at, and it
    // stays under the release service's own wait so the answer is still recorded.
    g_clear_handle_id(&boot_timeout, g_source_remove);
    boot_timeout = g_timeout_add_seconds(15, boot_expired, NULL);
    g_signal_connect(boot_cover, "transition-stopped::opacity", G_CALLBACK(boot_finished), stage);
    clutter_actor_save_easing_state(boot_cover);
    clutter_actor_set_easing_duration(boot_cover, 180);
    clutter_actor_set_easing_mode(boot_cover, CLUTTER_EASE_IN_OUT_QUAD);
    clutter_actor_set_opacity(boot_cover, 0);
    clutter_actor_restore_easing_state(boot_cover);
    return FALSE;
}

// The seconds the release service is willing to keep a handed-over frame, read from
// beside the frame itself. That number is chosen by the machine that booted: one that
// spent two minutes starting is a machine whose sign-in needs two minutes as well, and
// a machine that booted in seconds is still given the seconds a cold sign-in on a real
// disk needs, which is what this falls back to whenever the number is missing or says
// something impossible.
static int boot_budget(void)
{
    g_autofree char *text = NULL;
    if (!g_file_get_contents("/run/uflinux-handoff/wait", &text, NULL, NULL)) return 25;
    gchar *end;
    gint64 seconds = g_ascii_strtoll(g_strstrip(text), &end, 10);
    if (end == text || seconds < 25) return 25;
    return seconds > 300 ? 300 : (int) seconds;
}

static void boot_start(UfPlugin *self, ClutterActor *stage)
{
    if (strcmp(role, "greeter") && strcmp(role, "oobe")) return;
    if (access("/run/uflinux-first-frame", W_OK)) {
        g_message("Splash handoff: nothing to answer");
        return;
    }
    if (access("/run/uflinux-handoff", X_OK)) {
        g_message("Splash handoff: no frame was handed over");
        return;
    }
    for (GList *l = clutter_stage_peek_stage_views(CLUTTER_STAGE(stage)); l; l = l->next) {
        MtkRectangle bounds;
        clutter_stage_view_get_layout(l->data, &bounds);
        float scale = clutter_stage_view_get_scale(l->data);
        g_autoptr(ClutterContent) image = boot_texture(stage, lroundf(bounds.width * scale),
                                                     lroundf(bounds.height * scale));
        if (!image) continue;
        if (!boot_cover) {
            boot_cover = clutter_actor_new();
            g_object_add_weak_pointer(G_OBJECT(boot_cover), (gpointer *)&boot_cover);
            clutter_actor_set_size(boot_cover, clutter_actor_get_width(stage), clutter_actor_get_height(stage));
            clutter_actor_add_child(stage, boot_cover);
        }
        ClutterActor *output = clutter_actor_new();
        clutter_actor_set_position(output, bounds.x, bounds.y);
        clutter_actor_set_size(output, bounds.width, bounds.height);
        clutter_actor_set_content(output, image);
        clutter_actor_add_child(boot_cover, output);
    }
    if (!boot_cover) {
        g_message("Splash handoff: no frame for these outputs");
        return;
    }
    g_signal_connect_object(stage, "after-paint", G_CALLBACK(boot_painted), self, 0);
    g_signal_connect_object(meta_backend_get_monitor_manager(self->backend), "monitors-changed",
                            G_CALLBACK(boot_clear), self, G_CONNECT_SWAPPED);
    // A cold sign-in reads a theme, a font and an icon set before its first frame,
    // which is nearer twenty seconds than two on an installed machine, and the machine
    // itself says how much longer it may need. Giving the cover up early is a handoff
    // answered without a crossfade, so the deadline stays under the release service's
    // own wait, which is this same number plus the seconds of starting that precede it.
    boot_timeout = g_timeout_add_seconds(boot_budget(), boot_expired, NULL);
}
