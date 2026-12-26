use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

mod battery;
mod detail;
mod list;
mod options;
use detail::bind_detail;
pub use detail::show_detail;
use list::{DeviceRow, Navigation};
use settings_core::{TRANSFER_INCOMING, haptics::Device as HapticDevice};

fn name(d: &BluetoothDevice) -> &str {
    d.display_name().unwrap_or(&d.address)
}

// Only the identified worker session supplies a model. A Bluetooth name or
// alias on its own is never evidence that a device supports haptic controls.
fn verified<'a>(s: &'a Snapshot, d: &BluetoothDevice) -> Option<&'a HapticDevice> {
    s.haptics
        .devices
        .iter()
        .find(|h| d.connected && !d.path.is_empty() && h.path == d.path && !h.name.is_empty())
}

pub(super) fn haptic_name(s: &Snapshot, device: &HapticDevice) -> String {
    let peers = || {
        s.haptics
            .devices
            .iter()
            .filter(|h| h.name == device.name && h.path != device.path)
    };
    if peers().next().is_none() {
        return device.name.clone();
    }
    let suffix = |h: &HapticDevice| {
        s.bluetooth
            .devices
            .iter()
            .find(|d| d.path == h.path)?
            .name
            .strip_prefix("LVS-")
            .filter(|text| {
                (1..=10).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
            })
    };
    if let Some(tag) = suffix(device)
        && !peers().any(|other| suffix(other) == Some(tag))
    {
        return format!("{} · {tag}", device.name);
    }
    // Keep an identical pair distinct without disclosing Bluetooth addresses.
    let index = 1 + peers().filter(|other| other.path < device.path).count();
    format!("{} · {index}", device.name)
}

fn display_name(s: &Snapshot, d: &BluetoothDevice) -> String {
    verified(s, d).map_or_else(|| name(d).to_owned(), |h| haptic_name(s, h))
}

fn listed(s: &Snapshot, d: &BluetoothDevice) -> bool {
    d.display_name().is_some() || verified(s, d).is_some()
}

fn connection(d: &BluetoothDevice) -> Action {
    let device = d.path.clone();
    if d.connected {
        Action::BluetoothDisconnect { device }
    } else if d.paired {
        Action::BluetoothConnect { device }
    } else {
        Action::BluetoothPair { device }
    }
}

pub fn build(app: &Rc<App>, root: &gtk::Box, surface: Surface) {
    let quick = matches!(surface, Surface::Quick);
    let list = column();
    let nav = quick.then(|| Navigation::new(app, root, &list));
    if !quick {
        root.append(&list);
    }
    let parent = &list;
    let toolbar = flyout::line();
    let power = flyout::switch(
        app,
        surface,
        &tr("Bluetooth"),
        |s| s.bluetooth.enabled && !s.bluetooth.blocked,
        |enabled| Action::BluetoothPower { enabled },
    );
    power.set_widget_name("bluetooth-power");
    let status = if quick {
        let slot = flyout::header(app, parent, "bluetooth");
        slot.append(&power);
        let status = flyout::label("");
        status.add_css_class("dim-label");
        toolbar.append(&status);
        parent.append(&toolbar);
        status
    } else {
        #[cfg(uflinux_adwaita)]
        let (header, status) =
            summary(app, parent, "Bluetooth", "bluetooth-active-symbolic", |s| {
                s.bluetooth.powered
            });
        #[cfg(not(uflinux_adwaita))]
        let (header, status) = {
            let header = flyout::line();
            let status = description(NO_TEXT);
            header.append(&status);
            parent.append(&header);
            (header, status)
        };
        header.append(&power);
        status
    };
    if !quick {
        super::haptics::discovery(app, parent, false);
    }
    let controls = column();
    parent.append(&controls);
    let add = gtk::Button::with_label(&crate::widgets::tr("Search for Devices…"));
    add.set_widget_name("bluetooth-scan");
    add.add_css_class("suggested-action");
    let weak = Rc::downgrade(app);
    add.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            if app.state.borrow().bluetooth.discovering {
                app.execute(Action::BluetoothStopScan {}, None)
            } else {
                app.execute(Action::BluetoothScan {}, None)
            }
        }
    });
    let receive = gtk::Button::new();
    receive.set_widget_name("bluetooth-receive");
    let weak = Rc::downgrade(app);
    receive.connect_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            let enabled = !app.state.borrow().bluetooth.receiving;
            app.execute(Action::BluetoothReceive { enabled }, None);
        }
    });
    toolbar.append(&add);
    let contents = column();
    let mut list_scroll = None;
    let show = (!quick).then(|| gtk::CheckButton::with_label(&tr("Show unnamed devices")));
    let more = if quick {
        let menu = flyout::more(app, &[&receive]);
        toolbar.append(&menu);
        let scroll = flyout::scroll(&contents);
        controls.append(&scroll);
        list_scroll = Some(scroll.downgrade());
        Some(menu)
    } else {
        toolbar.append(&receive);
        controls.append(&toolbar);
        if let Some(show) = &show {
            controls.append(show);
        }
        controls.append(&contents);
        None
    };
    let prompts = column();
    let transfers = column();
    let rows = column();
    rows.set_spacing(0);
    let native = quick.then(|| flyout::compound_list(&rows));
    if !quick {
        rows.add_css_class("bt-list");
        rows.add_css_class("card");
    }
    contents.append(&prompts);
    contents.append(&transfers);
    contents.append(&rows);
    let empty = (!quick).then(|| {
        let label = description("No devices to show");
        label.set_halign(gtk::Align::Center);
        label.set_margin_top(18);
        contents.append(&label);
        label
    });
    let cache = Rc::new(RefCell::new(HashMap::<String, DeviceRow>::new()));
    let refresh = {
        let rows = rows.downgrade();
        let weak = Rc::downgrade(app);
        let nav = nav.clone();
        let cache = cache.clone();
        Rc::new(move |s: &Snapshot, unnamed: bool| {
            let b = &s.bluetooth;
            let (Some(app), Some(rows)) = (weak.upgrade(), rows.upgrade()) else {
                return;
            };
            let mut cache = cache.borrow_mut();
            cache.retain(|p, w| {
                let keep = b
                    .devices
                    .iter()
                    .any(|d| &d.path == p && (unnamed || listed(s, d)));
                if !keep {
                    if let Some(list) = &native {
                        list.remove(&w.root);
                    } else {
                        rows.remove(&w.root);
                    }
                }
                keep
            });
            let mut prev = None;
            for (index, d) in b
                .devices
                .iter()
                .filter(|d| unnamed || listed(s, d))
                .enumerate()
            {
                let r = cache.entry(d.path.clone()).or_insert_with(|| {
                    let r = DeviceRow::new(&app, &d.path, nav.as_ref());
                    if native.is_none() {
                        rows.append(&r.root);
                    }
                    r
                });
                r.update(s, d);
                if let Some(list) = &native {
                    let row = r.root.downcast_ref::<gtk::ListBoxRow>().unwrap();
                    if row.index() != index as i32 {
                        if row.parent().is_some() {
                            list.remove(row);
                        }
                        list.insert(row, index as i32);
                    }
                } else {
                    if r.root.prev_sibling() != prev {
                        rows.reorder_child_after(&r.root, prev.as_ref());
                    }
                    prev = Some(r.root.clone());
                }
            }
            rows.set_visible(!cache.is_empty());
            if let Some(empty) = &empty {
                empty.set_visible(cache.is_empty() && b.pairing.is_none());
                empty.set_text(&if b.discovering {
                    tr("Looking for nearby devices…")
                } else {
                    tr("No devices to show")
                });
            }
        })
    };
    if let Some(show) = &show {
        let weak = Rc::downgrade(app);
        let update = refresh.clone();
        show.connect_toggled(move |w| {
            if let Some(app) = weak.upgrade() {
                update(&app.state.borrow(), w.is_active())
            }
        });
    }
    let weak = Rc::downgrade(app);
    let last = RefCell::new(None::<Bluetooth>);
    let models = RefCell::new(Vec::new());
    let target = parent.downgrade();
    app.bind_for(surface, parent, move |s| {
        let (Some(app), Some(_)) = (weak.upgrade(), target.upgrade()) else {
            return;
        };
        let b = &s.bluetooth;
        let mut last = last.borrow_mut();
        // Identification and detachment can leave the BlueZ snapshot unchanged.
        let current = s
            .haptics
            .devices
            .iter()
            .map(|d| (d.path.clone(), d.name.clone(), d.battery))
            .collect::<Vec<_>>();
        if last.as_ref() == Some(b) && *models.borrow() == current {
            return;
        }
        models.replace(current);
        let old = last.get_or_insert_default();
        power.set_visible(b.available);
        power.set_sensitive(b.available && !b.blocked);
        let has_devices = !quick || b.devices.iter().any(|d| listed(s, d));
        controls.set_visible(
            b.powered
                && (has_devices || b.pairing.is_some() || !b.transfers.is_empty() || b.receiving),
        );
        let count = b.devices.iter().filter(|d| d.connected).count();
        if let Some(menu) = &more {
            add.set_visible(b.powered);
            menu.set_visible(b.powered);
        }
        let text = if !b.available {
            tr("No Bluetooth adapter found").to_string()
        } else if b.blocked {
            tr("Use the hardware switch to unblock Bluetooth").to_string()
        } else if !b.enabled {
            tr("Turn on Bluetooth to connect your devices").to_string()
        } else if !b.running {
            tr("Waiting for Bluetooth service…").to_string()
        } else if !b.powered {
            tr("Radio off · check airplane mode").to_string()
        } else if b.discovering {
            tr("Looking for nearby devices…").to_string()
        } else if !has_devices {
            tr("No devices to show").to_string()
        } else if count == 0 {
            tr("No devices connected").to_string()
        } else if quick {
            tr("Connected · {count}")
                .replace("{count}", &uflinux_locale::format::number(count as f64, 0))
        } else {
            glib::dngettext(
                Some("uflinux-settings"),
                "{count} device connected",
                "{count} devices connected",
                libc::c_ulong::try_from(count).unwrap_or(libc::c_ulong::MAX),
            )
            .replace("{count}", &uflinux_locale::format::number(count as f64, 0))
        };
        status.set_text(&text);
        // The button starts and stops a scan, which is all it can do: a device is
        // added by picking it out of the list the scan fills, so a label promising
        // a sheet left people waiting for one that never opened.
        add.set_label(&if b.discovering {
            tr("Stop Scanning")
        } else {
            tr("Search for Devices…")
        });
        add.set_sensitive(b.pairing.is_none());
        receive.set_label(&if b.receiving {
            tr("Stop Receiving")
        } else {
            tr("Receive Files")
        });
        let incoming = b.transfers.iter().any(|t| {
            t.status == TRANSFER_INCOMING
                && !old
                    .transfers
                    .iter()
                    .any(|o| o.id == t.id && o.status == TRANSFER_INCOMING)
        });
        if let Some(n) = &nav
            && (!b.powered || b.pairing.is_some() || incoming)
        {
            n.back();
        }
        if (incoming
            || (b.pairing.is_some() && (old.pairing != b.pairing || old.prompt != b.prompt)))
            && let Some(w) = list_scroll.as_ref().and_then(|w| w.upgrade())
        {
            w.vadjustment().set_value(0.);
        }
        prompts.set_visible(b.pairing.is_some());
        transfers.set_visible(b.receiving || !b.transfers.is_empty());
        if old.prompt != b.prompt || old.pairing != b.pairing {
            clear(&prompts);
            if let Some(path) = &b.pairing {
                let target = b
                    .devices
                    .iter()
                    .find(|d| &d.path == path)
                    .map(name)
                    .unwrap_or("device");
                let text = tr("Pairing with {device}").replace("{device}", target);
                let actions = if quick {
                    let heading = flyout::label(&text);
                    heading.add_css_class("heading");
                    prompts.append(&heading);
                    let actions = flyout::line();
                    actions.set_homogeneous(true);
                    actions
                } else {
                    prompts.clone()
                };
                if !quick {
                    prompts.append(&title(&text));
                }
                if let Some(p) = &b.prompt {
                    prompts.append(&description(&p.message));
                    let id = p.id;
                    let field = gtk::Entry::new();
                    if p.input {
                        field.set_visibility(false);
                        field.set_max_length(16);
                        prompts.append(&field);
                    }
                    if !p.display {
                        let confirm = button(&app, "Confirm", move || Action::BluetoothReply {
                            id,
                            answer: Some(field.text().to_string()),
                        });
                        if quick {
                            confirm.add_css_class("suggested-action");
                        }
                        actions.append(&confirm);
                    }
                }
                actions.append(&button(&app, "Cancel", || Action::BluetoothCancelPair {}));
                if quick {
                    prompts.append(&actions);
                }
            }
        }
        if old.transfers != b.transfers || old.receiving != b.receiving {
            clear(&transfers);
            if b.receiving {
                transfers.append(&description(
                    "Accepting requests from paired devices for 10 minutes.",
                ));
            }
            for t in &b.transfers {
                let text = format!("{} · {}", t.name, tr(&t.status));
                if quick {
                    transfers.append(&flyout::label(&text));
                } else {
                    transfers.append(&description(&text));
                }
                if let Some(n) = t.percent {
                    transfers.append(
                        &gtk::ProgressBar::builder()
                            .fraction(n as f64 / 100.)
                            .build(),
                    );
                }
                let actions = if quick {
                    let line = flyout::line();
                    transfers.append(&line);
                    line
                } else {
                    transfers.clone()
                };
                if t.status == TRANSFER_INCOMING {
                    let id = t.id.clone();
                    actions.append(&button(&app, "Save to Downloads", move || {
                        Action::BluetoothTransfer {
                            id: id.clone(),
                            accept: true,
                        }
                    }));
                }
                let id = t.id.clone();
                actions.append(&button(&app, "Cancel", move || Action::BluetoothTransfer {
                    id: id.clone(),
                    accept: false,
                }));
            }
        }
        refresh(s, show.as_ref().is_some_and(|show| show.is_active()));
        *old = b.clone();
    });
}

// Values change much more often than control definitions. Keep interactive
// widgets (and their focus, popovers and slider debounce) across those reads.
type ControlUpdates = HashMap<String, Box<dyn Fn(&str)>>;

fn same_controls(old: &BluetoothDevice, new: &BluetoothDevice) -> bool {
    old.module == new.module
        && old.alerts == new.alerts
        && old.preferences.quick == new.preferences.quick
        && old.paired == new.paired
        && old.connected == new.connected
        && old.controls.len() == new.controls.len()
        && old.controls.iter().zip(&new.controls).all(|(a, b)| {
            if a == b {
                return true;
            }
            a.id == b.id
                && a.label == b.label
                && a.quick == b.quick
                && a.choices == b.choices
                && a.style == b.style
                && a.battery_part().is_some() == b.battery_part().is_some()
                && a.choices.contains(&a.value) == b.choices.contains(&b.value)
                && (!a.style.as_ref().is_some_and(|s| s.kind == "meter")
                    || a.value.parse::<i32>().is_ok() == b.value.parse::<i32>().is_ok())
        })
}

fn module_controls(
    app: &Rc<App>,
    d: &BluetoothDevice,
    quick: bool,
    updates: &mut ControlUpdates,
) -> gtk::Box {
    let card = column();
    let mut group = group_box(NO_TEXT);
    let mut current_group = "";
    let visible = d.preferences.quick.as_ref();
    let mut controls = d
        .controls
        .iter()
        .filter(|c| {
            !matches!(c.id.as_str(), "activity" | "sensors")
                && c.battery_part().is_none()
                && (!quick || (visible.map_or(c.quick, |ids| ids.contains(&c.id))))
        })
        .collect::<Vec<_>>();
    controls.sort_by_key(|c| {
        if quick {
            visible
                .and_then(|ids| ids.iter().position(|id| id == &c.id))
                .unwrap_or(100) as i32
        } else {
            c.style.as_ref().map_or(0, |s| s.order as i32)
        }
    });
    if controls.is_empty() {
        return card;
    }
    for (index, c) in controls.into_iter().enumerate() {
        let title = if quick {
            ""
        } else {
            c.style.as_ref().map_or("", |s| s.group.as_str())
        };
        if title != current_group {
            if index != 0 {
                card.append(&group);
            }
            group = group_box(title);
            current_group = title;
        }
        let dev = d.path.clone();
        let id = c.id.clone();
        if c.id == "auth" && d.module == "huami" {
            if d.paired {
                let weak = Rc::downgrade(app);
                let b = gtk::Button::with_label(&crate::widgets::tr("Unlock…"));
                b.connect_clicked(move |_| {
                    let Some(app) = weak.upgrade() else { return };
                    let (dialog, body) = dialog(&app, "Unlock Watch");
                    body.append(&description("Enter the existing 32-digit watch key, or leave blank to use a key saved in Secret Service."));
                    let field = gtk::PasswordEntry::new();
                    body.append(&field);
                    let save = gtk::CheckButton::with_label(&crate::widgets::tr("Save in Secret Service"));
                    body.append(&save);
                    let target = dialog.downgrade();
                    let device = dev.clone();
                    body.append(&button(&app, "Unlock", move || {
                        let key = field.text().to_string();
                        field.set_text("");
                        if let Some(w) = target.upgrade() { w.close(); }
                        Action::BluetoothUnlock { device: device.clone(), key, remember: save.is_active() }
                    }));
                    dialog.present();
                });
                group.add(&row("Watch key", &b));
            }
            continue;
        }
        if c.id == "alerts" {
            if d.paired {
                let weak = Rc::downgrade(app);
                let d = d.clone();
                let b = gtk::Button::with_label(&tr(if d.alerts.apps.is_empty() {
                    flyout::mark("Set Up…")
                } else {
                    flyout::mark("Manage…")
                }));
                b.connect_clicked(move |_| {
                    if let Some(app) = weak.upgrade() {
                        alerts(&app, &d)
                    }
                });
                group.add(&row("Watch notifications", &b));
            }
            continue;
        }
        if let Some([min, max, _]) = c
            .style
            .as_ref()
            .filter(|s| s.kind == "meter")
            .and_then(|s| s.range)
            && min < max
            && c.choices.is_empty()
            && let Ok(n) = c.value.parse::<i32>()
        {
            let meter = gtk::ProgressBar::builder()
                .text(&c.value)
                .show_text(true)
                .width_request(176)
                .build();
            meter.set_fraction(((n as f64 - min as f64) / (max as f64 - min as f64)).clamp(0., 1.));
            group.add(&row(&c.label, &meter));
            updates.insert(
                c.id.clone(),
                Box::new(move |value| {
                    if let Ok(n) = value.parse::<i32>() {
                        meter.set_text(Some(value));
                        meter.set_fraction(
                            ((n as f64 - min as f64) / (max as f64 - min as f64)).clamp(0., 1.),
                        );
                    }
                }),
            );
        } else if c.choices == ["Off", "On"] && c.choices.contains(&c.value) {
            let toggle = adw::SwitchRow::builder()
                .title(tr(&c.label))
                .use_markup(false)
                .active(c.value == "On")
                .build();
            let weak = Rc::downgrade(app);
            let handler = toggle.connect_active_notify(move |w| {
                if let Some(app) = weak.upgrade() {
                    app.execute(
                        Action::BluetoothControl {
                            device: dev.clone(),
                            id: id.clone(),
                            value: if w.is_active() { "On" } else { "Off" }.into(),
                        },
                        None,
                    );
                }
            });
            group.add(&toggle);
            updates.insert(
                c.id.clone(),
                Box::new(move |value| {
                    toggle.block_signal(&handler);
                    toggle.set_active(value == "On");
                    toggle.unblock_signal(&handler);
                }),
            );
        } else if c.style.as_ref().is_some_and(|s| s.kind == "slider")
            && c.choices.len() > 1
            && let Some(i) = c.choices.iter().position(|v| v == &c.value)
        {
            let scale = gtk::Scale::with_range(
                gtk::Orientation::Horizontal,
                0.,
                (c.choices.len() - 1) as f64,
                1.,
            );
            scale.set_width_request(145);
            scale.set_draw_value(true);
            scale.set_digits(0);
            let labels = c.choices.clone();
            let unit = c.style.as_ref().unwrap().unit.clone();
            scale.set_format_value_func(move |_, n| {
                // The choice names come from the devices service, which only ships English.
                format!("{}{}", tr(&labels[n.round() as usize]), unit)
            });
            scale.set_value(i as f64);
            let choices = c.choices.clone();
            let weak = Rc::downgrade(app);
            let pending = Rc::new(RefCell::new(None::<glib::SourceId>));
            let editing = pending.clone();
            let handler = scale.connect_value_changed(move |w| {
                if let Some(old) = pending.take() {
                    old.remove();
                }
                let (weak, device, id, choices, widget, slot) = (
                    weak.clone(),
                    dev.clone(),
                    id.clone(),
                    choices.clone(),
                    w.downgrade(),
                    pending.clone(),
                );
                pending.replace(Some(glib::timeout_add_local_once(
                    std::time::Duration::from_millis(220),
                    move || {
                        slot.take();
                        if let (Some(w), Some(app)) = (widget.upgrade(), weak.upgrade())
                            && w.is_mapped()
                        {
                            app.execute(
                                Action::BluetoothControl {
                                    device,
                                    id,
                                    value: choices[w.value().round() as usize].clone(),
                                },
                                None,
                            );
                        }
                    },
                )));
            });
            group.add(&row(&c.label, &scale));
            let labels = c.choices.clone();
            updates.insert(
                c.id.clone(),
                Box::new(move |value| {
                    if editing.borrow().is_none()
                        && let Some(i) = labels.iter().position(|v| v == value)
                    {
                        scale.block_signal(&handler);
                        scale.set_value(i as f64);
                        scale.unblock_signal(&handler);
                    }
                }),
            );
        } else if c.choices.is_empty() {
            let label = description(&c.value);
            group.add(&row(&c.label, &label));
            updates.insert(
                c.id.clone(),
                Box::new(move |value| label.set_text(&tr(value))),
            );
        } else if let [value] = c.choices.as_slice() {
            let value = value.clone();
            let action = button(app, &c.choices[0], move || Action::BluetoothControl {
                device: dev.clone(),
                id: id.clone(),
                value: value.clone(),
            });
            group.add(&row(&c.label, &action));
        } else if c.style.as_ref().is_some_and(|s| s.kind == "action") {
            let menu = gtk::MenuButton::builder()
                .label(crate::widgets::tr("Choose…"))
                .build();
            let popover = gtk::Popover::new();
            let items = column();
            items.set_spacing(2);
            for choice in &c.choices {
                let (device, id, value, target) =
                    (dev.clone(), id.clone(), choice.clone(), popover.downgrade());
                let b = button(app, choice, move || {
                    if let Some(p) = target.upgrade() {
                        p.popdown();
                    }
                    Action::BluetoothControl {
                        device: device.clone(),
                        id: id.clone(),
                        value: value.clone(),
                    }
                });
                b.add_css_class("flat");
                items.append(&b);
            }
            popover.set_child(Some(&items));
            menu.set_popover(Some(&popover));
            group.add(&row(&c.label, &menu));
        } else {
            choice_control(app, &group, c, dev, updates);
        }
    }
    card.append(&group);
    card
}

fn choices_fit(group: &Group, labels: &[glib::GString]) -> bool {
    if labels.len() > 3 {
        return false;
    }
    let layout = group.create_pango_layout(None);
    let attributes = gtk::pango::AttrList::new();
    attributes.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    layout.set_attributes(Some(&attributes));
    // Reserve room for the rounded track and the padding around each label.
    let width: i32 = labels
        .iter()
        .map(|label| {
            layout.set_text(label);
            layout.pixel_size().0 + 24
        })
        .sum();
    width + 6 <= 180
}

fn choice_control(
    app: &Rc<App>,
    group: &Group,
    control: &BluetoothControl,
    device: String,
    updates: &mut ControlUpdates,
) {
    let choices = Rc::new(control.choices.clone());
    let labels: Vec<_> = choices.iter().map(|choice| tr(choice)).collect();
    let select = {
        let choices = choices.clone();
        let weak = Rc::downgrade(app);
        let id = control.id.clone();
        move |index: u32| {
            if let (Some(value), Some(app)) = (choices.get(index as usize), weak.upgrade()) {
                app.execute(
                    Action::BluetoothControl {
                        device: device.clone(),
                        id: id.clone(),
                        value: value.clone(),
                    },
                    None,
                );
            }
        }
    };
    let index = move |value: &str| {
        choices
            .iter()
            .position(|choice| choice == value)
            .map_or(gtk::INVALID_LIST_POSITION, |index| index as u32)
    };
    let selected = index(&control.value);
    if choices_fit(group, &labels) {
        let toggles = adw::ToggleGroup::builder()
            .can_shrink(true)
            .css_classes(["round"])
            .build();
        for label in labels {
            toggles.add(
                adw::Toggle::builder()
                    .label(label.as_str())
                    .tooltip(label)
                    .build(),
            );
        }
        toggles.set_active(selected);
        let label = tr(&control.label);
        toggles.update_property(&[gtk::accessible::Property::Label(&label)]);
        let handler = toggles.connect_active_notify(move |toggles| select(toggles.active()));
        group.add(&row(&control.label, &toggles));
        updates.insert(
            control.id.clone(),
            Box::new(move |value| {
                toggles.block_signal(&handler);
                toggles.set_active(index(value));
                toggles.unblock_signal(&handler);
            }),
        );
    } else {
        let model = gtk::StringList::new(
            &labels
                .iter()
                .map(|label| label.as_str())
                .collect::<Vec<_>>(),
        );
        let combo = adw::ComboRow::builder()
            .title(tr(&control.label))
            .use_markup(false)
            .model(&model)
            .selected(selected)
            .build();
        let handler = combo.connect_selected_notify(move |combo| select(combo.selected()));
        group.add(&combo);
        updates.insert(
            control.id.clone(),
            Box::new(move |value| {
                combo.block_signal(&handler);
                combo.set_selected(index(value));
                combo.unblock_signal(&handler);
            }),
        );
    }
}
fn alerts(app: &Rc<App>, d: &BluetoothDevice) {
    let (dialog, body) = dialog(app, "Watch Notifications");
    body.append(&description("Enter the desktop IDs of apps to forward, separated by commas. Leave blank to turn forwarding off. Notifications are paused while locked or in Do Not Disturb."));
    let group = group_box(NO_TEXT);
    let apps = entry(&group, "Apps", &d.alerts.apps.join(", "));
    let (app_name, app_title, preview) =
        (tr("App name"), tr("App and title"), tr("Title and preview"));
    let detail =
        gtk::DropDown::from_strings(&[app_name.as_str(), app_title.as_str(), preview.as_str()]);
    detail.set_selected(d.alerts.detail);
    group.append_row(&row("Show", &detail));
    body.append(&group);
    let path = d.path.clone();
    let target = dialog.downgrade();
    body.append(&button(app, "Save", move || {
        let apps = field_text(&apps)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if let Some(d) = target.upgrade() {
            d.close();
        }
        Action::BluetoothAlerts {
            device: path.clone(),
            alerts: WatchAlerts {
                apps,
                detail: detail.selected(),
            },
        }
    }));
    dialog.present();
}
fn manage(app: &Rc<App>, d: &BluetoothDevice) {
    let (dialog, body) = dialog(app, name(d));
    body.append(&description(&d.address));
    if !d.module.is_empty() {
        let module = tr("Device module · {module}").replace("{module}", &d.module);
        body.append(&description(&module));
    }
    let group = group_box(NO_TEXT);
    let field = entry(&group, "Name", name(d));
    body.append(&group);
    let target = dialog.downgrade();
    let path = d.path.clone();
    body.append(&button(app, "Rename", move || {
        if let Some(d) = target.upgrade() {
            d.close();
        }
        Action::BluetoothRename {
            device: path.clone(),
            alias: field_text(&field),
        }
    }));
    let path = d.path.clone();
    let trusted = d.trusted;
    let target = dialog.downgrade();
    body.append(&button(
        app,
        if trusted {
            flyout::mark("Remove Trust")
        } else {
            flyout::mark("Trust Device")
        },
        move || {
            if let Some(d) = target.upgrade() {
                d.close();
            }
            Action::BluetoothTrust {
                device: path.clone(),
                enabled: !trusted,
            }
        },
    ));
    let path = d.path.clone();
    let target = dialog.downgrade();
    let device_name = name(d).to_owned();
    let forget = gtk::Button::with_label(&crate::widgets::tr("Forget Device…"));
    let weak = Rc::downgrade(app);
    forget.connect_clicked(move |_| {
        let Some(app) = weak.upgrade() else { return };
        let body = format!(
            "{device_name}\n\n{}",
            tr("This removes pairing and saved preferences. You will need to pair again.")
        );
        let path = path.clone();
        let target = target.clone();
        confirm(
            &app,
            flyout::mark("Forget Device?"),
            &body,
            flyout::mark("Forget Device"),
            move |app| {
                if let Some(dialog) = target.upgrade() {
                    dialog.close();
                }
                app.execute(Action::BluetoothUnpair { device: path }, None);
            },
        );
    });
    forget.add_css_class("destructive-action");
    body.append(&forget);
    dialog.present();
}
pub fn send(app: &Rc<App>, files: Vec<String>) {
    let (dialog, body) = dialog(app, "Send via Bluetooth");
    body.append(&description(
        &tr("Choose a paired device for {count} file(s)")
            .replace("{count}", &files.len().to_string()),
    ));
    let list = column();
    body.append(&list);
    let target = list.downgrade();
    let close = Rc::new(dialog.downgrade());
    let weak = Rc::downgrade(app);
    app.bind_for(Surface::Full, &list, move |s| {
        let (Some(list), Some(app)) = (target.upgrade(), weak.upgrade()) else {
            return;
        };
        clear(&list);
        for d in s
            .bluetooth
            .devices
            .iter()
            .filter(|d| d.paired && d.display_name().is_some())
        {
            let path = d.path.clone();
            let files = files.clone();
            let close = close.clone();
            list.append(&button(&app, name(d), move || {
                if let Some(d) = close.upgrade() {
                    d.close();
                }
                Action::BluetoothSend {
                    device: path.clone(),
                    files: files.clone(),
                }
            }));
        }
        if list.first_child().is_none() {
            list.append(&description("Turn Bluetooth on and pair a device first."));
        }
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(path: &str, name: &str) -> BluetoothDevice {
        BluetoothDevice {
            connected: true,
            path: path.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    fn model(path: &str, name: &str) -> HapticDevice {
        HapticDevice {
            path: path.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn model_label_requires_a_live_matching_path() {
        let mut s = Snapshot::default();
        let mut device = peer("/org/bluez/hci0/dev_01", "LVS-B12");
        assert_eq!(display_name(&s, &device), "LVS-B12");
        s.haptics
            .devices
            .push(model(&device.path, "Lovense Solace Pro"));
        assert_eq!(display_name(&s, &device), "Lovense Solace Pro");
        let mut other = peer("/org/bluez/hci1/dev_01", "LVS-B12");
        other.alias = "Headphones".into();
        assert_eq!(display_name(&s, &other), "Headphones");
        device.connected = false;
        assert_eq!(display_name(&s, &device), "LVS-B12");
        device.connected = true;
        s.haptics.devices.clear();
        assert_eq!(display_name(&s, &device), "LVS-B12");
    }

    #[test]
    fn duplicate_models_use_short_advertised_tags_or_stable_numbers() {
        let mut s = Snapshot::default();
        s.bluetooth.devices = vec![peer("/a", "LVS-Z5X301"), peer("/b", "LVS-Z5X401")];
        s.haptics.devices = vec![model("/a", "Lovense Hush"), model("/b", "Lovense Hush")];
        let label = |s: &Snapshot, i: usize| display_name(s, &s.bluetooth.devices[i]);
        assert_eq!(label(&s, 0), "Lovense Hush · Z5X301");
        assert_eq!(label(&s, 1), "Lovense Hush · Z5X401");
        s.bluetooth.devices[1].name = "LVS-Z5X301".into();
        s.haptics.devices.reverse();
        assert_eq!(label(&s, 0), "Lovense Hush · 1");
        assert_eq!(label(&s, 1), "Lovense Hush · 2");
        s.haptics.devices.remove(0);
        assert_eq!(label(&s, 0), "Lovense Hush");
        assert_eq!(label(&s, 1), "LVS-Z5X301");
    }
}
