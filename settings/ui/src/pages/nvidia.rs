use super::*;
use std::{cell::RefCell, rc::Rc};

/// The NVIDIA Graphics page owns one decision: whether this machine runs the
/// NVIDIA open kernel module. UFLinux ships the driver as an opt-in package
/// that also pulls in the kernel flavour carrying it, so the page has to say
/// three separate things — whether the card exists, whether the open module can
/// drive it at all, and whether the installed package matches the running
/// kernel. Every control sends the NVIDIA `Action` that owns the field it
/// edits, and the page is redrawn from the published `Nvidia` block, so the
/// daemon stays the single writer and never has to guess whether apk worked.
pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let (status_group, body) = status(app);
    let cards = card_section(app);
    let removal = removal_section(app);
    parent.append(&status_group);
    parent.append(&cards);
    parent.append(&removal);

    // The card list and the install switch are how a machine gets a driver in
    // the first place, so they stay up whenever there is a card the driver
    // could ever be for; the rest of the page only means something once the
    // package is installed.
    let cards_widget = cards.upcast::<gtk::Widget>();
    let removal_widget = removal.upcast::<gtk::Widget>();
    app.bind_for(Surface::Full, parent, move |state| {
        let nvidia = &state.nvidia;
        let shown = relevant(nvidia);
        cards_widget.set_visible(shown);
        body.set_visible(shown);
        // Removal ignores `relevant`: a machine that has the package must always
        // be able to get rid of it, even after the card was pulled or detection
        // failed, or the driver and its kernel flavour would be stranded.
        removal_widget.set_visible(nvidia.installed);
    });
}

/// Headline, the last helper error, the install switch and why it may be off.
fn status(app: &Rc<App>) -> (gtk::Box, gtk::Box) {
    let group = column();
    group.add_css_class("settings-group");
    section(&group, "Status");
    let headline_label = description("");
    group.append(&headline_label);
    let problem = note("");
    problem.set_visible(false);
    group.append(&problem);
    // Stays outside the body: on a machine with no NVIDIA card, including one
    // that is not 64-bit x86, this is the whole answer.
    let no_card = note(NO_CARD_NOTE);
    no_card.set_visible(false);
    group.append(&no_card);
    let target = headline_label.downgrade();
    let trouble = problem.downgrade();
    let no_card_target = no_card.downgrade();
    app.bind_for(Surface::Full, &group, move |state| {
        let nvidia = &state.nvidia;
        if let Some(label) = target.upgrade() {
            label.set_text(&headline(nvidia));
        }
        if let Some(label) = trouble.upgrade() {
            label.set_text(&nvidia.error.clone().unwrap_or_default());
            label.set_visible(nvidia.error.is_some());
        }
        if let Some(label) = no_card_target.upgrade() {
            label.set_visible(!nvidia.available && nvidia.gpus.is_empty());
        }
    });

    let body = column();
    body.set_visible(false);
    group.append(&body);

    // The switch lives in a box of its own: GTK4 inherits insensitivity down
    // the tree, so dimming the box dims the row and its label together.
    let switch_box = column();
    body.append(&switch_box);
    toggle(
        app,
        Surface::Full,
        &switch_box,
        "Install the NVIDIA driver",
        |s| s.nvidia.installed,
        |on| Action::NvidiaSystem {
            operation: if on {
                NvidiaSystemAction::Install {}
            } else {
                NvidiaSystemAction::Remove {}
            },
        },
    );
    let switch_target = switch_box.downgrade();
    app.bind_for(Surface::Full, &switch_box, move |state| {
        if let Some(box_row) = switch_target.upgrade() {
            box_row.set_sensitive(install_sensitive(&state.nvidia));
        }
    });

    let reason = note(INSTALL_BLOCKED_NOTE);
    reason.set_visible(false);
    body.append(&reason);
    let reason_target = reason.downgrade();
    app.bind_for(Surface::Full, &reason, move |state| {
        if let Some(label) = reason_target.upgrade() {
            label.set_visible(!state.nvidia.open_compatible);
        }
    });

    // No page-owned reboot verb exists in `Action`, so a pending restart is
    // reported rather than offered, the way Performance reports its own.
    let restart = note(RESTART_NOTE);
    restart.set_visible(false);
    body.append(&restart);
    let restart_target = restart.downgrade();
    app.bind_for(Surface::Full, &restart, move |state| {
        if let Some(label) = restart_target.upgrade() {
            label.set_visible(state.nvidia.reboot_required);
        }
    });
    (group, body)
}

/// The detected cards, read-only. A card is listed even when the open module
/// cannot drive it, because the reason it cannot is the page's main answer.
fn card_section(app: &Rc<App>) -> gtk::Box {
    let group = column();
    group.add_css_class("settings-group");
    section(&group, "NVIDIA graphics cards");
    group.append(&description(
        "Every NVIDIA PCI function in the machine, with the driver UFLinux recommends for it.",
    ));
    let list = column();
    group.append(&list);
    let last = Rc::new(RefCell::new(String::new()));
    let target = list.downgrade();
    app.bind_for(Surface::Full, &list, move |state| {
        let signature = state
            .nvidia
            .gpus
            .iter()
            .map(|gpu| {
                format!(
                    "{}\u{1}{}\u{1}{}",
                    gpu.device_id,
                    gpu.name.clone().unwrap_or_default(),
                    gpu.open_compatible
                )
            })
            .collect::<Vec<_>>()
            .join("\u{2}");
        if *last.borrow() == signature {
            return;
        }
        last.replace(signature);
        let Some(list) = target.upgrade() else {
            return;
        };
        clear(&list);
        if state.nvidia.gpus.is_empty() {
            list.append(&description("No NVIDIA graphics card was detected."));
        }
        for gpu in &state.nvidia.gpus {
            list.append(&gpu_row(gpu));
        }
    });
    group
}

/// One card: its PCI id, its name when something could supply one, and which
/// driver it should be running.
fn gpu_row(gpu: &NvidiaGpu) -> gtk::Box {
    let box_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    box_row.add_css_class("settings-row");
    let summary = column();
    summary.set_hexpand(true);
    summary.append(&description(
        gpu.name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or("NVIDIA graphics card"),
    ));
    summary.append(&muted(&gpu_detail(gpu)));
    box_row.append(&summary);
    box_row
}

/// Removal, which is also the way back to the stock kernel. It is a button
/// rather than only the switch's off position because it does more than the
/// switch implies: it drops the kernel flavour the machine may be running.
fn removal_section(app: &Rc<App>) -> gtk::Box {
    let group = column();
    group.add_css_class("settings-group");
    section(&group, "Removal");
    group.append(&description(
        "Removing the driver also removes the kernel flavour that carries it, which is the kernel the computer boots after an install.",
    ));
    let remove = button(app, "Remove driver and return to the stock kernel", || {
        Action::NvidiaSystem {
            operation: NvidiaSystemAction::Remove {},
        }
    });
    remove.set_halign(gtk::Align::Start);
    let target = remove.downgrade();
    app.bind_for(Surface::Full, &remove, move |state| {
        if let Some(button) = target.upgrade() {
            button.set_sensitive(state.nvidia.installed);
        }
    });
    group.append(&remove);
    group.append(&note(REMOVAL_NOTE));
    group
}

/// True while this machine has a card the driver could ever be for. A platform
/// the driver is not published for reports no card at all, which is what hides
/// every control on aarch64 and riscv64.
fn relevant(nvidia: &Nvidia) -> bool {
    nvidia.available || !nvidia.gpus.is_empty()
}

/// The headline cascade. Ordered from "there is nothing here" to "the driver is
/// running", so the first match is always the most specific true statement.
fn headline(nvidia: &Nvidia) -> String {
    if !nvidia.available && nvidia.gpus.is_empty() {
        return "No NVIDIA graphics card was detected in this machine.".into();
    }
    if !nvidia.available {
        return if nvidia.installed {
            format!(
                "The NVIDIA driver{} is installed, but no NVIDIA driver is published for this computer.",
                version(nvidia)
            )
        } else {
            "An NVIDIA graphics card was detected, but no NVIDIA driver is published for this computer.".into()
        };
    }
    if !nvidia.installed && !nvidia.open_compatible {
        return format!(
            "Your NVIDIA graphics card predates the Turing generation, so the open kernel module does not support it. UFLinux recommends staying on the open-source nouveau driver.{}",
            pre_turing(nvidia)
        );
    }
    if !nvidia.installed {
        return "The NVIDIA open kernel module supports this graphics card. Installing it also installs the matching UFLinux kernel and switches the computer to it.".into();
    }
    if nvidia.reboot_required {
        return "The driver is installed. Restart to finish.".into();
    }
    if nvidia.modules_loaded {
        let cards = match nvidia.gpus.len() {
            0 => String::new(),
            1 => " on 1 graphics card".into(),
            count => format!(" on {count} graphics cards"),
        };
        return format!("The NVIDIA driver{} is in use{}.", version(nvidia), cards);
    }
    "The driver is installed but its kernel modules are not loaded.".into()
}

/// True when the switch can actually change anything: a card has to be present,
/// and the open module has to be able to drive it.
fn install_sensitive(nvidia: &Nvidia) -> bool {
    nvidia.available && nvidia.open_compatible
}

/// ` version 575.57.08`, or nothing when the package database could not be read.
fn version(nvidia: &Nvidia) -> String {
    match nvidia
        .driver_version
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        Some(text) => format!(" version {text}"),
        None => String::new(),
    }
}

/// The ids the user would have to look up to believe the pre-Turing answer.
fn pre_turing(nvidia: &Nvidia) -> String {
    let ids = nvidia
        .gpus
        .iter()
        .filter(|gpu| !gpu.open_compatible)
        .map(|gpu| gpu.device_id.as_str())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        String::new()
    } else {
        format!(" Cards that have to stay on nouveau: {}.", ids.join(", "))
    }
}

/// Secondary text inside a card row: the machine's own data, so not translated.
fn gpu_detail(gpu: &NvidiaGpu) -> String {
    format!(
        "PCI id {} · {}",
        gpu.device_id,
        if gpu.open_compatible {
            "open driver supported"
        } else {
            "nouveau recommended"
        }
    )
}

const NO_CARD_NOTE: &str = "The NVIDIA driver is only needed for NVIDIA hardware, and it is only published for 64-bit x86 PCs, so this computer stays on the open-source nouveau driver.";
const INSTALL_BLOCKED_NOTE: &str = "The open kernel module cannot drive every card in this machine, so the driver cannot be installed on it.";
const RESTART_NOTE: &str =
    "The installed driver and the running kernel disagree. Restart the computer to finish.";
const REMOVAL_NOTE: &str = "The stock UFLinux kernel stays installed, and the computer goes back to the open-source nouveau driver the next time it starts.";

/// Secondary text inside a row: same look as a description, but not translated,
/// because it is always data the machine produced.
fn muted(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_wrap(true);
    label.set_xalign(0.);
    label.add_css_class("description");
    label
}

fn note(text: &str) -> gtk::Label {
    let label = muted(text);
    label.remove_css_class("description");
    label.add_css_class("error");
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(device_id: &str, open_compatible: bool) -> NvidiaGpu {
        NvidiaGpu {
            device_id: device_id.into(),
            name: None,
            open_compatible,
        }
    }

    /// A Turing-or-newer card on a machine that can take the driver.
    fn card(open_compatible: bool) -> Nvidia {
        Nvidia {
            available: true,
            gpus: vec![gpu("2204", open_compatible)],
            open_compatible,
            ..Default::default()
        }
    }

    fn driver(open_compatible: bool) -> Nvidia {
        Nvidia {
            installed: true,
            driver_version: Some("575.57.08".into()),
            kernel_flavour: Some("nvidia".into()),
            ..card(open_compatible)
        }
    }

    #[test]
    fn a_machine_without_a_card_says_so_and_offers_nothing() {
        let nothing = Nvidia::default();
        assert_eq!(
            headline(&nothing),
            "No NVIDIA graphics card was detected in this machine."
        );
        assert!(!relevant(&nothing));
        assert!(!install_sensitive(&nothing));
    }

    #[test]
    fn a_card_on_a_platform_without_the_driver_still_offers_removal() {
        // A detected card but no published flavour: the package is reportable
        // and removable even though it can never be installed here.
        let orphan = Nvidia {
            installed: true,
            driver_version: Some("575.57.08".into()),
            gpus: vec![gpu("2204", true)],
            ..Default::default()
        };
        assert_eq!(
            headline(&orphan),
            "The NVIDIA driver version 575.57.08 is installed, but no NVIDIA driver is published for this computer."
        );
        assert!(relevant(&orphan));
        assert!(!install_sensitive(&orphan));
        let unreadable = Nvidia {
            installed: true,
            gpus: orphan.gpus.clone(),
            ..Default::default()
        };
        assert_eq!(
            headline(&unreadable),
            "The NVIDIA driver is installed, but no NVIDIA driver is published for this computer."
        );
        let without_package = Nvidia {
            gpus: orphan.gpus.clone(),
            ..Default::default()
        };
        assert_eq!(
            headline(&without_package),
            "An NVIDIA graphics card was detected, but no NVIDIA driver is published for this computer."
        );
    }

    #[test]
    fn a_pre_turing_card_is_left_on_nouveau() {
        let state = card(false);
        assert_eq!(
            headline(&state),
            "Your NVIDIA graphics card predates the Turing generation, so the open kernel module does not support it. UFLinux recommends staying on the open-source nouveau driver. Cards that have to stay on nouveau: 2204."
        );
        assert!(!install_sensitive(&state));
        assert!(install_sensitive(&card(true)));
        // A mixed machine names every card that holds the driver back.
        let mixed = Nvidia {
            available: true,
            open_compatible: false,
            gpus: vec![gpu("1b80", false), gpu("2204", true), gpu("17c2", false)],
            ..Default::default()
        };
        assert!(headline(&mixed).ends_with("Cards that have to stay on nouveau: 1b80, 17c2."));
    }

    #[test]
    fn an_open_ready_card_offers_the_install() {
        assert_eq!(
            headline(&card(true)),
            "The NVIDIA open kernel module supports this graphics card. Installing it also installs the matching UFLinux kernel and switches the computer to it."
        );
        assert!(install_sensitive(&card(true)));
    }

    #[test]
    fn a_fresh_install_and_a_kernel_switch_both_ask_for_a_restart() {
        let installed = Nvidia {
            reboot_required: true,
            modules_loaded: true,
            ..driver(true)
        };
        assert_eq!(
            headline(&installed),
            "The driver is installed. Restart to finish."
        );
        // A restart is owed even when the modules happen to be up already.
        assert!(
            headline(&Nvidia {
                modules_loaded: false,
                ..installed
            })
            .starts_with("The driver is installed. Restart")
        );
    }

    #[test]
    fn a_running_driver_counts_the_cards() {
        let state = Nvidia {
            modules_loaded: true,
            ..driver(true)
        };
        assert_eq!(
            headline(&state),
            "The NVIDIA driver version 575.57.08 is in use on 1 graphics card."
        );
        let two = Nvidia {
            gpus: vec![gpu("2204", true), gpu("2684", true)],
            ..state.clone()
        };
        assert_eq!(
            headline(&two),
            "The NVIDIA driver version 575.57.08 is in use on 2 graphics cards."
        );
        let unreadable = Nvidia {
            driver_version: None,
            ..two
        };
        assert_eq!(
            headline(&unreadable),
            "The NVIDIA driver is in use on 2 graphics cards."
        );
    }

    #[test]
    fn an_unloaded_driver_admits_it() {
        assert_eq!(
            headline(&driver(true)),
            "The driver is installed but its kernel modules are not loaded."
        );
    }

    #[test]
    fn a_card_row_names_the_recommended_driver() {
        assert_eq!(
            gpu_detail(&gpu("1b80", false)),
            "PCI id 1b80 · nouveau recommended"
        );
        assert_eq!(
            gpu_detail(&gpu("2204", true)),
            "PCI id 2204 · open driver supported"
        );
    }
}
