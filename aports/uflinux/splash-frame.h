// SPDX-License-Identifier: GPL-2.0-or-later
// Included by the private two-step plugin after draw_background().
#include <fcntl.h>
#include <unistd.h>

static bool
freeze_boot_frame (view_t *view)
{
        ply_boot_splash_plugin_t *plugin = view->plugin;
        static size_t remaining = 40 * 1024 * 1024;
        if (plugin->mode != PLY_BOOT_SPLASH_MODE_BOOT_UP ||
            plugin->state != PLY_BOOT_SPLASH_DISPLAY_NORMAL ||
            plugin->should_show_console_messages || !view->throbber ||
            ply_throbber_is_stopped (view->throbber) ||
            access ("/run/uflinux-splash/export", F_OK) != 0)
                return false;

        int width = ply_pixel_display_get_width (view->display);
        int height = ply_pixel_display_get_height (view->display);
        int scale = ply_pixel_display_get_device_scale (view->display);
        if (width <= 0 || height <= 0 || width > 8192 || height > 8192 ||
            scale <= 0 || scale > 8192 / width || scale > 8192 / height)
                return false;

        int w = width * scale, h = height * scale;
        size_t bytes = (size_t) w * h * 4;
        char path[96];
        snprintf (path, sizeof path, "/run/uflinux-splash/frame-%dx%d", w, h);
        if (access (path, F_OK) == 0)
                return true; /* mirrored outputs */
        if (bytes > remaining)
                return false;
        int fd = open (path, O_WRONLY | O_CLOEXEC | O_NOFOLLOW | O_CREAT | O_EXCL, 0600);
        if (fd < 0)
                return false;

        // Only redraw public theme assets. Never copy a framebuffer containing
        // a password prompt, a console message, or output of a previous client.
        ply_pixel_buffer_t *frame = ply_pixel_buffer_new (w, h);
        ply_pixel_buffer_set_device_scale (frame, scale);
        draw_background (view, frame, 0, 0, width, height);
        ply_throbber_draw_area (view->throbber, frame, 0, 0, width, height);
        ssize_t written = write (fd, ply_pixel_buffer_get_argb32_data (frame), bytes);
        ply_pixel_buffer_free (frame);
        if (close (fd) != 0 || written != (ssize_t) bytes) {
                unlink (path);
                return false;
        }
        remaining -= bytes;
        return true;
}
