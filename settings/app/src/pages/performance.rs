use super::*;

/// The Performance page owns the two decisions the boot entries carry: whether
/// the kernel applies its runtime workarounds for CPU vulnerabilities, and
/// whether those entries are drawn at all. Each switch shows what the system was
/// configured to do, and the status line compares that with the command line of
/// the kernel that is running now, since the boot entries are read by the
/// firmware before anything is running. The menu has no running-kernel half: its
/// entries are the whole of it, so its note says what the next restart will do.
pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    parent.append(&description("UFLinux starts with the processor's runtime workarounds for CPU vulnerabilities switched off, which keeps the full speed of the machine. Enable them if this system runs code from untrusted sources directly on it, such as a shared login server or a browser opened on unknown websites."));
    let status = description("");
    parent.append(&status);
    let target = status.downgrade();
    app.bind_for(Surface::Full, &status, move |state| {
        if let Some(label) = target.upgrade() {
            label.set_text(&status_text(state));
        }
    });
    toggle(
        app,
        Surface::Full,
        parent,
        "Workarounds for CPU vulnerabilities",
        |s| s.boot.configured == Mitigations::Auto,
        |enabled| Action::System {
            operation: SystemAction::SetMitigations { enabled },
        },
    );
    section(parent, "What this costs");
    parent.append(&description("With the workarounds off, speculative execution is unthrottled: file, network and compression work typically runs at full speed. With them on, the same work can take longer, from a few percent up to a third on older processors, depending on the workload and the CPU generation. The kernel chooses the cheapest workaround it believes it needs, so the exact cost is not reported here."));
    let note = description("");
    parent.append(&note);
    let target = note.downgrade();
    app.bind_for(Surface::Full, &note, move |state| {
        if let Some(label) = target.upgrade() {
            label.set_text(if state.boot.available {
                "The setting is stored in /etc/uflinux/boot.conf and written into the boot entries when you change it. Changes require administrator authorization."
            } else {
                "Read the boot entries to change this setting."
            });
        }
    });
    section(parent, "Startup menu");
    parent.append(&description("An installed UFLinux goes from the firmware straight to the startup animation, with no boot menu drawn at all: the machine does not stop, and the screen does not change on the way. Show the menu again to choose an entry at boot, such as the verbose startup, a text-only start when the graphics driver misbehaves, or the firmware's own setup screen. The installation media always shows its menu, because a machine that has not been installed yet is the one worth choosing on."));
    toggle(
        app,
        Surface::Full,
        parent,
        "Show the boot menu",
        |s| s.boot.menu.configured == BootMenu::Menu,
        |visible| Action::System {
            operation: SystemAction::SetBootMenu { visible },
        },
    );
    let menu_note = description("");
    parent.append(&menu_note);
    let target = menu_note.downgrade();
    app.bind_for(Surface::Full, &menu_note, move |state| {
        if let Some(label) = target.upgrade() {
            label.set_text(if state.boot.menu.available {
                "The choice is recorded in /etc/uflinux/boot.conf and written into the boot entries at once, so the next restart shows the menu."
            } else {
                state.boot.menu.reason.as_str()
            });
        }
    });
}

fn status_text(state: &Snapshot) -> String {
    let wanted = state.boot.configured.label();
    if !state.boot.available {
        return format!(
            "Configured: {wanted}. {}",
            if state.boot.reason.is_empty() {
                "The boot entries could not be read."
            } else {
                &state.boot.reason
            }
        );
    }
    match state.boot.applied {
        Some(applied) if state.boot.reboot_required => format!(
            "Configured: {wanted}. The system is still running with the workarounds {}; restart to apply the change.",
            match applied {
                Mitigations::Off => "off",
                Mitigations::Auto => "on",
            }
        ),
        Some(applied) => format!(
            "Configured: {wanted}. The system is running with the workarounds {}.",
            match applied {
                Mitigations::Off => "off",
                Mitigations::Auto => "on",
            }
        ),
        None => format!("Configured: {wanted}. {}", state.boot.reason),
    }
}
