// SPDX-License-Identifier: GPL-3.0-only
// Which process a Wayland client, or the owner of a window, actually is.
#pragma once

// An installed program is named by the executable link of its process. Where the
// architecture is emulated the kernel execs the interpreter instead, so that link
// names the interpreter and only the argument list still names the program the
// session was started with. A decision about the shell has to survive that: an
// emulated session is how this desktop is built and developed, and a shell the
// compositor cannot recognise quietly loses the interfaces only it is allowed and
// runs in the fallback meant for a foreign compositor.
static gboolean uf_process_is(pid_t pid, const char *path)
{
    g_autofree char *link = g_strdup_printf("/proc/%d/exe", pid);
    g_autofree char *exe = g_file_read_link(link, NULL);
    if (!g_strcmp0(exe, path)) return TRUE;
    g_autofree char *file = g_strdup_printf("/proc/%d/cmdline", pid);
    g_autofree char *line = NULL;
    gsize length = 0;
    if (!g_file_get_contents(file, &line, &length, NULL) || !length) return FALSE;
    g_autofree char *started = g_path_get_basename(line);
    if (!g_str_has_prefix(started, "qemu-")) return FALSE;
    // The interpreter names the program it was told to run as one of its own
    // arguments, and the list is one NUL-terminated string after another.
    for (char *argument = line; argument < line + length; argument += strlen(argument) + 1)
        if (!g_strcmp0(argument, path)) return TRUE;
    return FALSE;
}
