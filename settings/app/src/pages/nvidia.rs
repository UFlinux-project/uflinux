use super::*;
use settings_core::{NvidiaDriver, NvidiaDriverSelection, NvidiaUnlockStatus};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// UFLinux ships the NVIDIA open kernel module as an opt-in package
/// that also pulls in the kernel flavour carrying it, so the page has to say
/// three separate things — whether the card exists, whether the open module can
/// drive it at all, and whether the installed package matches the running
/// kernel. Every control sends the NVIDIA `Action` that owns the field it
/// edits, and the page is redrawn from the published `Nvidia` block, so the
/// daemon stays the single writer and never has to guess whether apk worked.
pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    let (_, headline) = summary(
        app,
        parent,
        "Graphics driver",
        "applications-graphics-symbolic",
        |s| {
            s.nvidia.modules_loaded
                || s.nvidia
                    .driver_selection
                    .as_ref()
                    .is_some_and(|driver| driver.running == Some(NvidiaDriver::Nvdriver))
        },
    );
    let (status_group, body) = status(app, &headline);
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
        body.set_visible(shown || nvidia.driver_selection.is_some());
        // Removal ignores `relevant`: a machine that has the package must always
        // be able to get rid of it, even after the card was pulled or detection
        // failed, or the driver and its kernel flavour would be stranded.
        removal_widget.set_visible(nvidia.installed && nvidia.driver_selection.is_none());
    });
}

/// Headline, the last helper error, the install switch and why it may be off.
fn status(app: &Rc<App>, headline_label: &gtk::Label) -> (Group, gtk::Box) {
    let group = group_box(NO_TEXT);
    let problem = note("");
    problem.set_visible(false);
    group.append(&problem);
    // Stays outside the body: on a machine with no NVIDIA card, including one
    // that is not 64-bit x86, this is the whole answer.
    let no_card = description(NO_CARD_NOTE);
    no_card.set_visible(false);
    no_card.set_justify(gtk::Justification::Center);
    no_card.set_xalign(0.5);
    group.append(&no_card);
    let target = headline_label.downgrade();
    let trouble = problem.downgrade();
    let no_card_target = no_card.downgrade();
    app.bind_for(Surface::Full, &group, move |state| {
        let nvidia = &state.nvidia;
        if let Some(label) = target.upgrade() {
            label.set_text(
                &nvidia
                    .driver_selection
                    .as_ref()
                    .map_or_else(|| headline(nvidia), selection_headline),
            );
        }
        if let Some(label) = trouble.upgrade() {
            label.set_text(&nvidia.error.clone().unwrap_or_default());
            label.set_visible(nvidia.error.is_some());
        }
        if let Some(label) = no_card_target.upgrade() {
            label.set_visible(
                !nvidia.available && nvidia.gpus.is_empty() && nvidia.driver_selection.is_none(),
            );
        }
    });

    let body = column();
    body.set_visible(false);
    group.append(&body);

    body.append(&selector(app));

    // The switch lives in a box of its own: GTK4 inherits insensitivity down
    // the tree, so dimming the box dims the row and its label together.
    let switch_box = column();
    body.append(&switch_box);
    toggle(
        app,
        Surface::Full,
        &switch_box,
        mark("Install the NVIDIA driver"),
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
            box_row.set_visible(state.nvidia.driver_selection.is_none());
            box_row.set_sensitive(install_sensitive(&state.nvidia));
        }
    });

    body.append(&gpu_unlock_control(app));

    let reason = note(INSTALL_BLOCKED_NOTE);
    reason.set_visible(false);
    body.append(&reason);
    let reason_target = reason.downgrade();
    app.bind_for(Surface::Full, &reason, move |state| {
        if let Some(label) = reason_target.upgrade() {
            label.set_visible(
                state.nvidia.driver_selection.is_none() && !state.nvidia.open_compatible,
            );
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
            label.set_visible(
                state
                    .nvidia
                    .driver_selection
                    .as_ref()
                    .map_or(state.nvidia.reboot_required, |selection| {
                        selection.reboot_required
                    }),
            );
        }
    });
    (group, body)
}

const DRIVERS: [NvidiaDriver; 3] = [
    NvidiaDriver::Nouveau,
    NvidiaDriver::Nvidia,
    NvidiaDriver::Nvdriver,
];

fn selection_headline(selection: &NvidiaDriverSelection) -> String {
    let running = match selection.running {
        Some(NvidiaDriver::Nouveau) => "Nouveau",
        Some(NvidiaDriver::Nvidia) => "NVIDIA",
        Some(NvidiaDriver::Nvdriver) => "NVDRIVER",
        None => return tr("No graphics driver is bound to the detected NVIDIA cards.").into(),
    };
    tr("{driver} is in use.").replace("{driver}", running)
}

fn selector(app: &Rc<App>) -> gtk::Box {
    let row = column();
    row.set_visible(false);
    let picker = combo_row(
        &row,
        "Driver for the next boot",
        &["Nouveau", "NVIDIA", "NVDRIVER"],
        0,
    );
    let choice = picker.clone();
    let apply = button(app, "Apply driver selection", move || {
        Action::NvidiaSystem {
            operation: NvidiaSystemAction::SelectDriver {
                driver: DRIVERS[choice.selected() as usize],
            },
        }
    });
    apply.set_halign(gtk::Align::Start);
    row.append(&apply);
    let detail = muted("");
    row.append(&detail);
    let current = Cell::new(None);
    let row_ref = row.downgrade();
    let picker_ref = picker.downgrade();
    let apply_ref = apply.downgrade();
    let detail_ref = detail.downgrade();
    app.bind_for(Surface::Full, &row, move |state| {
        let (Some(row), Some(picker), Some(apply), Some(detail)) = (
            row_ref.upgrade(),
            picker_ref.upgrade(),
            apply_ref.upgrade(),
            detail_ref.upgrade(),
        ) else {
            return;
        };
        let selection = state.nvidia.driver_selection.as_ref();
        row.set_visible(selection.is_some());
        if let Some(selection) = selection {
            if current.replace(Some(selection.selected)) != Some(selection.selected) {
                let index = DRIVERS
                    .iter()
                    .position(|driver| *driver == selection.selected)
                    .unwrap_or_default();
                picker.set_selected(index as u32);
            }
            update_selector(&state.nvidia, &picker, &apply, &detail);
        }
    });
    let app_ref = Rc::downgrade(app);
    let apply_ref = apply.downgrade();
    let detail_ref = detail.downgrade();
    picker.connect_selected_notify(move |picker| {
        if let (Some(app), Some(apply), Some(detail)) =
            (app_ref.upgrade(), apply_ref.upgrade(), detail_ref.upgrade())
        {
            update_selector(&app.state.borrow().nvidia, picker, &apply, &detail);
        }
    });
    row
}

fn update_selector(nvidia: &Nvidia, picker: &Combo, apply: &gtk::Button, detail: &gtk::Label) {
    let Some(selection) = nvidia.driver_selection.as_ref() else {
        return;
    };
    let Some(&wanted) = DRIVERS.get(picker.selected() as usize) else {
        apply.set_sensitive(false);
        return;
    };
    let (available, message) = match wanted {
        NvidiaDriver::Nvidia if !nvidia.open_compatible || nvidia.gpus.is_empty() =>
            (false, tr("NVIDIA does not support every detected NVIDIA graphics card.").into()),
        NvidiaDriver::Nvdriver if !selection.nvdriver_compatible =>
            (false, tr("NVDRIVER has not been qualified for every detected NVIDIA graphics card.").into()),
        NvidiaDriver::Nvdriver if selection.nvdriver_available == Some(false) =>
            (false, tr("NVDRIVER is temporarily unavailable from the package repository.").into()),
        NvidiaDriver::Nvdriver => (true, selection.nvdriver_version.as_ref().map_or_else(
            || tr("NVDRIVER is experimental. The stock kernel is available in Advanced options.").into(),
            |version| tr("NVDRIVER version {version}").replace("{version}", version))),
        _ => (true, String::new()),
    };
    let cleanup = wanted == NvidiaDriver::Nouveau
        && (nvidia.installed || selection.nvdriver_version.is_some());
    apply.set_sensitive(available && (wanted != selection.selected || cleanup));
    detail.set_text(&message);
    detail.set_visible(!message.is_empty());
}

fn gpu_unlock_control(app: &Rc<App>) -> gtk::Box {
    let body = column();
    body.set_visible(false);
    let switch = adw::SwitchRow::builder().title(tr("GPU unlock")).build();
    body.append_row(&switch);
    let restart = note(mark(
        "Restart into NVIDIA Standard to apply the GPU unlock setting.",
    ));
    body.append(&restart);

    let weak_app = Rc::downgrade(app);
    switch.connect_active_notify(move |switch| {
        let Some(app) = weak_app.upgrade() else {
            return;
        };
        let enabled = switch.is_active();
        let changed = app
            .state
            .borrow()
            .nvidia
            .gpu_unlock
            .as_ref()
            .is_some_and(|policy| policy.enabled != enabled);
        if !changed {
            return;
        }
        let target = switch.downgrade();
        app.execute_with_completion(
            Action::NvidiaSystem {
                operation: NvidiaSystemAction::SetGpuUnlock { enabled },
            },
            Some(switch.clone().upcast()),
            move |app, success| {
                if !success {
                    if let Some(switch) = target.upgrade() {
                        let saved = app
                            .state
                            .borrow()
                            .nvidia
                            .gpu_unlock
                            .as_ref()
                            .is_some_and(|policy| policy.enabled);
                        switch.set_active(saved);
                    }
                }
            },
        );
    });

    let target = body.downgrade();
    let switch_target = switch.downgrade();
    let restart_target = restart.downgrade();
    app.bind_for(Surface::Full, &body, move |state| {
        let policy = state.nvidia.gpu_unlock.as_ref().filter(|_| {
            state
                .nvidia
                .driver_selection
                .as_ref()
                .is_none_or(|selection| selection.selected == NvidiaDriver::Nvidia)
        });
        if let Some(body) = target.upgrade() {
            body.set_visible(policy.is_some());
        }
        if let Some(switch) = switch_target.upgrade() {
            switch.set_active(policy.is_some_and(|policy| policy.enabled));
        }
        if let Some(restart) = restart_target.upgrade() {
            restart.set_visible(policy.is_some_and(|policy| policy.reboot_required));
        }
    });
    body
}

/// The detected cards, read-only. A card is listed even when the open module
/// cannot drive it, because the reason it cannot is the page's main answer.
fn card_section(app: &Rc<App>) -> Group {
    let group = group_box("NVIDIA graphics cards");
    let list = column();
    group.append(&list);
    let last = Rc::new(RefCell::new(None));
    let target = list.downgrade();
    app.bind_for(Surface::Full, &list, move |state| {
        let gpus = &state.nvidia.gpus;
        if last.borrow().as_ref() == Some(gpus) {
            return;
        }
        last.replace(Some(gpus.clone()));
        let Some(list) = target.upgrade() else {
            return;
        };
        clear(&list);
        if state.nvidia.gpus.is_empty() {
            list.append(&empty("No NVIDIA graphics card was detected."));
        }
        for gpu in &state.nvidia.gpus {
            list.append_row(&gpu_row(gpu));
        }
    });
    group
}

/// One card: its PCI id, its name when something could supply one, and which
/// driver it should be running.
fn gpu_row(gpu: &NvidiaGpu) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(
            gpu.name
                .as_deref()
                .filter(|n| !n.is_empty())
                .unwrap_or(&tr("NVIDIA graphics card")),
        )
        .subtitle(
            tr(if gpu.open_compatible {
                mark("Supports the NVIDIA open kernel module")
            } else {
                mark("Legacy NVIDIA graphics")
            })
            .as_str(),
        )
        .build();
    row.add_css_class("device-row");
    row.add_prefix(&device_icon("video-display-symbolic", false));
    if let Some(status) = &gpu.unlock {
        let (icon, class, title, detail) = match status {
            NvidiaUnlockStatus::Working => (
                "emblem-ok-symbolic",
                "success",
                mark("GPU unlock working"),
                None,
            ),
            NvidiaUnlockStatus::Disabled => (
                "dialog-warning-symbolic",
                "warning",
                mark("GPU unlock disabled for this boot"),
                None,
            ),
            NvidiaUnlockStatus::Error { reason } => (
                "dialog-error-symbolic",
                "error",
                mark("GPU unlock failed or could not be verified"),
                Some(reason.as_str()),
            ),
        };
        let badge = gtk::Image::from_icon_name(icon);
        badge.add_css_class("gpu-unlock-status");
        badge.add_css_class(class);
        badge.set_tooltip_text(Some(&tr(title)));
        row.add_suffix(&badge);
        row.add_row(&info(title, detail.unwrap_or_default(), ""));
    }
    row.add_row(&info("Technical details", &gpu_detail(gpu), ""));
    row
}

/// Removal, which is also the way back to the stock kernel. It is a button
/// rather than only the switch's off position because it does more than the
/// switch implies: it drops the kernel flavour the machine may be running.
fn removal_section(app: &Rc<App>) -> Group {
    let group = group_box("Removal");
    group.append(&description(
        "Removing the driver also removes the kernel flavour that carries it, which is the kernel the computer boots after an install.",
    ));
    let remove = button(app, "Remove driver and return to the stock kernel", || {
        Action::NvidiaSystem {
            operation: NvidiaSystemAction::Remove {},
        }
    });
    remove.set_halign(gtk::Align::Start);
    remove.add_css_class("destructive-action");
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
        return tr("No NVIDIA graphics card was detected in this machine.").into();
    }
    if !nvidia.available {
        return if nvidia.installed {
            tr("The NVIDIA driver{version} is installed, but no NVIDIA driver is published for this computer.")
                .replace("{version}", &version(nvidia))
        } else {
            tr("An NVIDIA graphics card was detected, but no NVIDIA driver is published for this computer.").into()
        };
    }
    if !nvidia.installed && !nvidia.open_compatible {
        return tr("Your NVIDIA graphics card predates the Turing generation, so the open kernel module does not support it. UFlinux recommends staying on the open-source nouveau driver.{ids}")
            .replace("{ids}", &pre_turing(nvidia));
    }
    if !nvidia.installed {
        return tr("The NVIDIA open kernel module supports this graphics card. Installing it also installs the matching UFlinux kernel and switches the computer to it.").into();
    }
    if nvidia.reboot_required {
        return tr("The driver is installed. Restart to finish.").into();
    }
    if nvidia.modules_loaded {
        let cards = match nvidia.gpus.len() {
            0 => String::new(),
            1 => tr(" on {count} graphics card").replace("{count}", "1"),
            count => tr(" on {count} graphics cards").replace("{count}", &count.to_string()),
        };
        return tr("The NVIDIA driver{version} is in use{cards}.")
            .replace("{version}", &version(nvidia))
            .replace("{cards}", &cards);
    }
    tr("The driver is installed but its kernel modules are not loaded.").into()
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
        Some(text) => tr(" version {version}").replace("{version}", text),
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
        tr(" Cards that have to stay on nouveau: {ids}.").replace("{ids}", &ids.join(", "))
    }
}

/// Secondary text inside a card row, with the machine's PCI identifiers.
fn gpu_detail(gpu: &NvidiaGpu) -> String {
    if gpu.pci_address.is_empty() {
        tr("PCI ID {device}").replace("{device}", &gpu.device_id)
    } else {
        tr("PCI {address} · device ID {device}")
            .replace("{address}", &gpu.pci_address)
            .replace("{device}", &gpu.device_id)
    }
}

const NO_CARD_NOTE: &str = mark(
    "The NVIDIA driver is only needed for NVIDIA hardware, and it is only published for 64-bit x86 PCs, so this computer stays on the open-source nouveau driver.",
);
const INSTALL_BLOCKED_NOTE: &str = mark(
    "The open kernel module cannot drive every card in this machine, so the driver cannot be installed on it.",
);
const RESTART_NOTE: &str =
    mark("The installed driver and the running kernel disagree. Restart the computer to finish.");
const REMOVAL_NOTE: &str = mark(
    "The stock UFlinux kernel stays installed, and the computer goes back to the open-source nouveau driver the next time it starts.",
);

/// Secondary text inside a row: same look as a description, but not translated,
/// because it is always data the machine produced.
fn muted(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(&tr(text)));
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
            pci_address: String::new(),
            unlock: None,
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
            "Your NVIDIA graphics card predates the Turing generation, so the open kernel module does not support it. UFlinux recommends staying on the open-source nouveau driver. Cards that have to stay on nouveau: 2204."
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
            "The NVIDIA open kernel module supports this graphics card. Installing it also installs the matching UFlinux kernel and switches the computer to it."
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
        assert_eq!(gpu_detail(&gpu("1b80", false)), "PCI id 1b80");
        assert_eq!(gpu_detail(&gpu("2204", true)), "PCI id 2204");
    }
}
