use super::*;
use std::cell::{Cell, RefCell};
#[cfg(uflinux_adwaita)]
fn overview(app: &Rc<App>, parent: &gtk::Box) {
    let source = group(parent, NO_TEXT);
    source.set_widget_name("Battery");
    let last = std::cell::RefCell::new(None);
    let target = source.downgrade();
    let rows = std::cell::RefCell::new(Vec::new());
    app.bind_for(Surface::Full, &source, move |s| {
        let Some(source) = target.upgrade() else {
            return;
        };
        let power = &s.power;
        let mut batteries = power.batteries.clone();
        for d in s.bluetooth.devices.iter().filter(|d| d.connected) {
            let Some(name) = d.display_name() else {
                continue;
            };
            for part in d.batteries() {
                let name = if part.id == "device" {
                    name.into()
                } else {
                    format!("{name} · {}", tr(&part.label))
                };
                if batteries.iter().any(|b| b.name == name) {
                    continue;
                }
                batteries.push(Battery {
                    name,
                    percent: Some(part.percent),
                    status: if part.charging == Some(true) {
                        "Charging"
                    } else {
                        "Bluetooth"
                    }
                    .into(),
                    energy_full: None,
                });
            }
        }
        let key = (power.on_battery, batteries.clone());
        if last.borrow().as_ref() == Some(&key) {
            return;
        }
        last.replace(Some(key));
        let mut rows = rows.borrow_mut();
        for row in rows.drain(..) {
            source.remove(&row);
        }
        if power.batteries.is_empty() {
            let row = info(
                if power.on_battery {
                    "On battery"
                } else {
                    "External power"
                },
                "",
                "ac-adapter-symbolic",
            );
            source.add(&row);
            rows.push(row);
        }
        for (index, battery) in batteries.iter().enumerate() {
            let row = info(&battery.name, &battery.status, "battery-symbolic");
            row.add_css_class("device-row");
            let connected_accessory = index >= power.batteries.len();
            highlight_icon(&row, connected_accessory || battery.status == "Charging");
            if let Some(percent) = battery.percent {
                let meter = gtk::LevelBar::builder()
                    .min_value(0.)
                    .max_value(100.)
                    .value(percent.into())
                    .width_request(110)
                    .valign(gtk::Align::Center)
                    .build();
                meter.add_offset_value("low", 20.);
                meter.add_offset_value("high", 90.);
                meter.update_property(&[gtk::accessible::Property::Label(&battery.name)]);
                row.add_suffix(&meter);
                let value = gtk::Label::builder()
                    .label(format!("{percent}%"))
                    .width_chars(5)
                    .xalign(1.)
                    .css_classes(["numeric"])
                    .build();
                if percent <= 10 {
                    value.add_css_class("error");
                } else if percent < 20 {
                    value.add_css_class("warning");
                }
                row.add_suffix(&value);
            }
            source.add(&row);
            rows.push(row);
        }
    });
    let profiles = group(parent, "Power mode");
    let mut options = Vec::new();
    for (profile, subtitle, symbol) in [
        (
            PowerProfile::PowerSaver,
            flyout::mark("Reduce energy use and extend battery life."),
            "power-profile-power-saver-symbolic",
        ),
        (
            PowerProfile::Balanced,
            flyout::mark("Balance energy use and responsiveness."),
            "power-profile-balanced-symbolic",
        ),
        (
            PowerProfile::Performance,
            flyout::mark("Favor speed at the cost of higher power use."),
            "power-profile-performance-symbolic",
        ),
    ] {
        let row = info(profile.label(), subtitle, symbol);
        let option = gtk::CheckButton::new();
        if let Some((_, first)) = options.first() {
            option.set_group(Some(first));
        }
        row.add_suffix(&option);
        row.set_activatable_widget(Some(&option));
        profiles.add(&row);
        let target = row.downgrade();
        option.connect_toggled(move |check| {
            if let Some(row) = target.upgrade() {
                highlight_icon(&row, check.is_active());
            }
        });
        options.push((profile, option));
    }
    let targets: Vec<_> = options
        .iter()
        .map(|(profile, option)| (*profile, option.downgrade()))
        .collect();
    let selection = ProfileSelection::new(move |selected| {
        for (profile, option) in &targets {
            if let Some(option) = option.upgrade() {
                option.set_active(selected == Some(*profile));
            }
        }
    });
    for (profile, option) in options {
        let target = Rc::downgrade(&selection);
        let weak = Rc::downgrade(app);
        option.connect_toggled(move |option| {
            if option.is_active()
                && let (Some(selection), Some(app)) = (target.upgrade(), weak.upgrade())
            {
                selection.choose(&app, profile);
            }
        });
    }
    let target = profiles.downgrade();
    app.bind_for(Surface::Full, &profiles, move |s| {
        if let Some(group) = target.upgrade() {
            group.set_sensitive(s.power.available);
            let unavailable = (!s.power.available).then(|| tr("Power profiles are unavailable."));
            group.set_description(unavailable.as_deref());
            selection.sync(s.power.profile);
        }
    });
}

pub fn page(app: &Rc<App>, parent: &gtk::Box) {
    #[cfg(uflinux_adwaita)]
    overview(app, parent);
    #[cfg(not(uflinux_adwaita))]
    profile(app, parent, Surface::Full);
    #[cfg(uflinux_adwaita)]
    super::power_limits::page(app, parent);
    let controls = group_box("Power button");
    parent.append(&controls);
    // Marked, not translated here: both backends translate an option's label when
    // they build the list. A `const` array is how this page can name the strings
    // for the catalogue, since they are never an argument of a keyword.
    const SUSPEND_CHOICES: [(&str, &str); 3] = [
        ("poweroff", super::flyout::mark("Shut down")),
        ("suspend", super::flyout::mark("Suspend")),
        ("nothing", super::flyout::mark("Do nothing")),
    ];
    const NO_SUSPEND_CHOICES: [(&str, &str); 2] = [
        ("poweroff", super::flyout::mark("Shut down")),
        ("nothing", super::flyout::mark("Do nothing")),
    ];
    let key = |action| match action {
        PowerButtonAction::Poweroff => "poweroff",
        PowerButtonAction::Suspend => "suspend",
        PowerButtonAction::Nothing => "nothing",
    };
    let policy = app.state.borrow().power.policy.clone();
    // Both lists are built now and the binding below hands the rows whichever one
    // the hardware can honour. Whether a machine can suspend is something the
    // service can still be learning when the page opens, and a list chosen once
    // here would keep a machine that gains suspend from offering it until the page
    // was reopened. `current` is the list the rows show, so the button reads the
    // answer back against the list the user was actually offered.
    let lists = [
        (choice_model(&SUSPEND_CHOICES), SUSPEND_CHOICES.as_slice()),
        (
            choice_model(&NO_SUSPEND_CHOICES),
            NO_SUSPEND_CHOICES.as_slice(),
        ),
    ];
    let choices: &'static [(&'static str, &'static str)] = if app.state.borrow().power.can_suspend {
        lists[0].1
    } else {
        lists[1].1
    };
    let current: Rc<RefCell<&'static [(&'static str, &'static str)]>> =
        Rc::new(RefCell::new(choices));
    let ac = choose(&controls, "When plugged in", choices, key(policy.on_ac));
    let battery = choose(
        &controls,
        "When on battery",
        choices,
        key(policy.on_battery),
    );
    {
        let ac = ac.downgrade();
        let battery = battery.downgrade();
        let current = current.clone();
        app.bind_for(Surface::Full, &controls, move |s| {
            let (Some(ac), Some(battery)) = (ac.upgrade(), battery.upgrade()) else {
                return;
            };
            let (model, offered) = if s.power.can_suspend {
                (&lists[0].0, lists[0].1)
            } else {
                (&lists[1].0, lists[1].1)
            };
            if std::ptr::eq(*current.borrow(), offered) {
                return;
            }
            *current.borrow_mut() = offered;
            for (row, saved) in [
                (&ac, s.power.policy.on_ac),
                (&battery, s.power.policy.on_battery),
            ] {
                row.set_model(Some(model));
                // The saved answer is kept when the shorter list still offers it.
                // When it does not, the row is left with no answer at all rather
                // than the row that happens to be first: writing a choice the user
                // never made would be a change behind their back.
                row.set_selected(
                    offered
                        .iter()
                        .position(|(id, _)| *id == key(saved))
                        .map_or(gtk::INVALID_LIST_POSITION, |row| row as u32),
                );
            }
        });
    }
    let target = ac.downgrade();
    let second = battery.downgrade();
    // The same list, for the button's own check of whether the form has changed.
    #[cfg(uflinux_adwaita)]
    let offered = current.clone();
    let button = gtk::Button::with_label(&crate::widgets::tr("Apply power button settings"));
    let weak = Rc::downgrade(app);
    button.connect_clicked(move |button| {
        if let (Some(app), Some(ac), Some(battery)) =
            (weak.upgrade(), target.upgrade(), second.upgrade())
        {
            let action = |n: u32| match current.borrow().get(n as usize)?.0 {
                "poweroff" => Some(PowerButtonAction::Poweroff),
                "suspend" => Some(PowerButtonAction::Suspend),
                _ => Some(PowerButtonAction::Nothing),
            };
            let (Some(on_ac), Some(on_battery)) =
                (action(ac.selected()), action(battery.selected()))
            else {
                // One of the two rows has no answer because the action saved for it
                // is one this machine cannot do. Saying so is the whole point: a
                // click that does nothing reads as a control that has stopped.
                app.error(mark(
                    "Choose what the power button does for each power source.",
                ));
                return;
            };
            app.execute(
                Action::System {
                    operation: SystemAction::SetPowerButtons { on_ac, on_battery },
                },
                Some(button.clone().upcast()),
            );
        }
    });
    #[cfg(not(uflinux_adwaita))]
    parent.append(&button);
    let note = description(NO_TEXT);
    parent.append(&note);
    let target = note.downgrade();
    app.bind_for(Surface::Full, &note, move |s| {
        if let Some(note) = target.upgrade() {
            let message = match (s.power.can_suspend, s.power.button_handler_running) {
                (false, false) => tr("Suspend is unavailable on this hardware. Power-button handling is also unavailable."),
                (false, true) => tr("Suspend is unavailable on this hardware. Choose Shut down or Do nothing for each power source."),
                (true, false) => tr("Power-button handling is not running or this device has no supported input event."),
                (true, true) => tr("System sleep and shutdown inhibitors are respected. Changes require administrator authorization."),
            };
            note.set_text(&message);
        }
    });

    #[cfg(uflinux_adwaita)]
    {
        button.set_label(&tr("Apply"));
        button.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
            "Apply power button settings",
        ))]);
        controls.set_header_suffix(Some(&button));
        let target = button.downgrade();
        let state = Rc::downgrade(app);
        let a = ac.downgrade();
        let b = battery.downgrade();
        let update = move || {
            if let (Some(app), Some(ac), Some(battery), Some(button)) =
                (state.upgrade(), a.upgrade(), b.upgrade(), target.upgrade())
            {
                let policy = app.state.borrow().power.policy.clone();
                // Read against the list the rows are showing now, which is not
                // necessarily the one they were built with.
                let list = *offered.borrow();
                let selected = list
                    .get(ac.selected() as usize)
                    .zip(list.get(battery.selected() as usize));
                button.set_sensitive(selected.is_some_and(|(a, b)| {
                    a.0 != key(policy.on_ac) || b.0 != key(policy.on_battery)
                }));
            }
        };
        let update_ac = update.clone();
        let update_battery = update.clone();
        ac.connect_selected_notify(move |_| update_ac());
        battery.connect_selected_notify(move |_| update_battery());
        app.bind_for(Surface::Full, &button, move |_| update());
        let more = group(parent, NO_TEXT);
        subpage(
            app,
            &more,
            "Inactivity",
            flyout::mark("Dim, turn off displays or suspend"),
            "preferences-system-time-symbolic",
            inactivity,
        );
    }
    #[cfg(not(uflinux_adwaita))]
    inactivity(app, parent);
}

fn inactivity(app: &Rc<App>, parent: &gtk::Box) {
    parent.append(&description(
        "Minutes until each action. Set zero to disable. The live session skips automatic suspend.",
    ));
    let policy = app.state.borrow().idle.clone();
    let mut fields = Vec::new();
    // Translated here rather than at `group_box`: a literal that reaches a keyword call
    // through a variable is invisible to `xgettext`, and this heading had no `msgid`.
    for (name, battery) in [(tr("Plugged in"), false), (tr("Battery"), true)] {
        let controls = group_box(&name);
        parent.append(&controls);
        for (label, minutes) in [
            flyout::mark("Dim backlight"),
            flyout::mark("Turn off displays"),
            flyout::mark("Suspend"),
        ]
        .into_iter()
        .zip(policy.timers(battery))
        {
            #[cfg(uflinux_adwaita)]
            let input = adw::SpinRow::with_range(0., 1440., 1.);
            #[cfg(not(uflinux_adwaita))]
            let input = gtk::SpinButton::with_range(0., 1440., 1.);
            input.set_value(f64::from(minutes));
            #[cfg(uflinux_adwaita)]
            {
                input.set_title(&tr(label));
                input.set_subtitle(&tr("Minutes"));
                controls.add(&input);
            }
            #[cfg(not(uflinux_adwaita))]
            controls.append(&row(label, &input));
            if label == "Suspend" && !app.state.borrow().power.can_suspend {
                input.set_sensitive(false);
                input.set_tooltip_text(Some(&crate::widgets::tr(
                    "Suspend is unavailable on this system.",
                )));
            }
            fields.push(input);
        }
    }
    let apply = gtk::Button::with_label(&crate::widgets::tr("Apply inactivity settings"));
    #[cfg(uflinux_adwaita)]
    {
        apply.set_label(&tr("Apply"));
        apply.update_property(&[gtk::accessible::Property::Label(&crate::widgets::tr(
            "Apply inactivity settings",
        ))]);
        let rows = fields.iter().map(|r| r.downgrade()).collect::<Vec<_>>();
        let target = apply.downgrade();
        let weak = Rc::downgrade(app);
        let update = Rc::new(move || {
            if let (Some(app), Some(button)) = (weak.upgrade(), target.upgrade()) {
                let state = app.state.borrow();
                button.set_sensitive(
                    rows.iter()
                        .zip(
                            state
                                .idle
                                .timers(false)
                                .into_iter()
                                .chain(state.idle.timers(true)),
                        )
                        .any(|(row, n)| {
                            row.upgrade().is_some_and(|r| r.value().round() as u16 != n)
                        }),
                );
            }
        });
        for field in &fields {
            let update = update.clone();
            field.connect_value_notify(move |_| update());
        }
        app.bind_for(Surface::Full, &apply, move |_| update());
    }
    let weak = Rc::downgrade(app);
    apply.connect_clicked(move |button| {
        if let Some(app) = weak.upgrade() {
            let times = |offset: usize| {
                let minutes = |i: usize| fields[offset + i].value().round() as u16;
                [minutes(0), 0, minutes(1), minutes(2)]
            };
            let policy = settings_core::power::IdlePolicy {
                ac: times(0),
                battery: times(3),
            };
            app.execute(Action::SetIdle { policy }, Some(button.clone().upcast()));
        }
    });
    parent.append(&apply);
    #[cfg(uflinux_adwaita)]
    primary(&apply);
}

pub const SESSION_ACTIONS: [(&str, &str, &str); 3] = [
    (
        flyout::mark("Suspend"),
        "system-suspend-symbolic",
        "Suspend",
    ),
    settings_core::power::SESSION_RESTART,
    settings_core::power::SESSION_SHUTDOWN,
];

pub fn check_session_action(button: &gtk::Button, label: &'static str, action: &'static str) {
    button.set_sensitive(false);
    button.set_tooltip_text(Some(&tr("Checking whether this action is available…")));
    let target = button.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let result = async {
            let connection = gio::bus_get_future(gio::BusType::System)
                .await
                .map_err(|e| e.to_string())?;
            let reply = connection
                .call_future(
                    Some("org.freedesktop.login1"),
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                    &format!("Can{action}"),
                    None,
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    5000,
                )
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(reply.get::<(String,)>().map(|v| v.0).unwrap_or_default())
        }
        .await;
        if let Some(button) = target.upgrade() {
            let allowed = matches!(result.as_deref(), Ok("yes" | "challenge"));
            button.set_sensitive(allowed);
            button.set_tooltip_text(Some(&match result {
                Ok(v) if allowed => {
                    if v == "challenge" {
                        format!("{} · {}", tr(label), tr("Authorization may be required"))
                    } else {
                        tr(label).to_string()
                    }
                }
                Ok(_) => tr("This action is unavailable on this system").to_string(),
                Err(e) => format!("{}: {e}", tr("Session manager unavailable")),
            }));
        }
    });
}

fn session_actions(app: &Rc<App>, parent: &gtk::Box) {
    use settings_core::desktop::Layout;
    // Keep confirmation inside the layer surface, which owns pointer input
    // over the desktop even when a separate dialog has keyboard focus.
    let stack = gtk::Stack::new();
    let row = flyout::line();
    row.set_homogeneous(true);
    stack.add_named(&row, Some("actions"));
    stack.connect_unmap(|stack| stack.set_visible_child_name("actions"));
    let target = stack.downgrade();
    app.bind_for(Surface::Quick, &stack, move |s| {
        if let Some(stack) = target.upgrade() {
            stack.set_visible(matches!(
                s.appearance.desktop.layout,
                Layout::Gnome | Layout::Ubuntu
            ));
        }
    });
    for (label, icon, method) in SESSION_ACTIONS {
        let button = gtk::Button::new();
        let tile = gtk::Box::new(gtk::Orientation::Vertical, 4);
        tile.append(&gtk::Image::from_icon_name(&format!("uflinux-menu-{icon}")));
        let caption = gtk::Label::new(Some(&tr(label)));
        caption.set_ellipsize(gtk::pango::EllipsizeMode::End);
        tile.append(&caption);
        button.set_child(Some(&tile));
        flyout::named(&button, &tr(label));
        let target = button.downgrade();
        stack.connect_map(move |_| {
            if let Some(button) = target.upgrade() {
                check_session_action(&button, label, method);
            }
        });
        row.append(&button);
        let activate = if method == "Suspend" {
            button
        } else {
            let prompt = gtk::Grid::builder()
                .column_homogeneous(true)
                .column_spacing(8)
                .build();
            let cancel = gtk::Button::with_label(&tr("Cancel"));
            let confirm = gtk::Button::with_label(&tr(label));
            confirm.add_css_class("destructive-action");
            // Keep the destructive target clear of both original buttons:
            // a second click at the same position can only cancel.
            prompt.attach(&confirm, 0, 0, 1, 1);
            prompt.attach(&cancel, 1, 0, 2, 1);
            stack.add_named(&prompt, Some(method));
            let target = stack.downgrade();
            let focus = button.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(stack) = target.upgrade() {
                    stack.set_visible_child_name("actions");
                    if let Some(button) = focus.upgrade() {
                        button.grab_focus();
                    }
                }
            });
            let target = stack.downgrade();
            button.connect_clicked(move |_| {
                if let Some(stack) = target.upgrade() {
                    stack.set_visible_child_name(method);
                    cancel.grab_focus();
                }
            });
            confirm
        };
        let weak = Rc::downgrade(app);
        let target = stack.downgrade();
        activate.connect_clicked(move |_| {
            let Some(stack) = target.upgrade() else {
                return;
            };
            if !stack.is_mapped() || !stack.is_sensitive() {
                return;
            }
            stack.set_sensitive(false);
            let target = stack.downgrade();
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let result = settings_core::power::session_action(method).await;
                let Some(stack) = target.upgrade() else {
                    return;
                };
                stack.set_sensitive(true);
                if stack.is_mapped()
                    && let Some(app) = weak.upgrade()
                {
                    match result {
                        Ok(()) => app.hide_quick(),
                        Err(error) => {
                            stack.set_visible_child_name("actions");
                            app.error(&error);
                        }
                    }
                }
            });
        });
    }
    parent.append(&stack);
}

pub fn quick(app: &Rc<App>, parent: &gtk::Box) {
    let slot = flyout::header(app, parent, "power");
    let status = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    status.add_css_class("dim-label");
    slot.append(&status);
    session_actions(app, parent);
    let batteries = flyout::compound_list(parent);
    let target = batteries.downgrade();
    let last = std::cell::RefCell::new(None);
    app.bind_for(Surface::Quick, &batteries, move |s| {
        let Some(group) = target.upgrade() else {
            return;
        };
        let power = &s.power;
        status.set_text(&if power.on_battery {
            tr("On battery")
        } else {
            tr("External power")
        });
        if last.borrow().as_ref() == Some(&power.batteries) {
            return;
        }
        last.replace(Some(power.batteries.clone()));
        group.set_visible(!power.batteries.is_empty());
        group.remove_all();
        for battery in &power.batteries {
            let state = match battery.status.as_str() {
                "Charging" => tr("Charging"),
                "Discharging" => tr("Discharging"),
                "Full" => tr("Full"),
                "Not charging" => tr("Not charging"),
                other => tr(other),
            };
            let row = adw::ActionRow::builder()
                .title(&battery.name)
                .subtitle(state)
                .use_markup(false)
                .build();
            if let Some(percent) = battery.percent {
                let meter = gtk::ProgressBar::builder()
                    .fraction(f64::from(percent) / 100.)
                    .width_request(80)
                    .valign(gtk::Align::Center)
                    .build();
                meter.update_property(&[gtk::accessible::Property::Label(&battery.name)]);
                if percent <= 15 {
                    meter.add_css_class("bt-low");
                }
                row.add_suffix(&meter);
                row.add_suffix(&gtk::Label::new(Some(&format!("{percent}%"))));
            } else {
                row.add_suffix(&gtk::Label::new(Some(&tr("Unknown charge"))));
            }
            group.append(&row);
        }
    });
    displays::brightness(app, parent, Surface::Quick);
    super::power_limits::quick(app, parent);
    profile(app, parent, Surface::Quick);
}

struct ProfileSelection {
    display: Box<dyn Fn(Option<PowerProfile>)>,
    selected: Cell<Option<PowerProfile>>,
    reported: Cell<Option<PowerProfile>>,
    writing: Cell<bool>,
    settle: Cell<Option<glib::SourceId>>,
}

impl ProfileSelection {
    fn new(display: impl Fn(Option<PowerProfile>) + 'static) -> Rc<Self> {
        Rc::new(Self {
            display: Box::new(display),
            selected: Cell::new(None),
            reported: Cell::new(None),
            writing: Cell::new(false),
            settle: Cell::new(None),
        })
    }

    fn show(&self, mode: Option<PowerProfile>) {
        if self.selected.replace(mode) != mode {
            (self.display)(mode);
        }
    }

    fn choose(self: &Rc<Self>, app: &Rc<App>, profile: PowerProfile) {
        let previous = self.selected.get();
        if previous == Some(profile) {
            return;
        }
        self.show(Some(profile));
        if !self.writing.replace(true) {
            if let Some(timer) = self.settle.take() {
                timer.remove();
            }
            self.save(app, profile, previous);
        }
    }

    fn save(self: &Rc<Self>, app: &Rc<App>, profile: PowerProfile, previous: Option<PowerProfile>) {
        let selection = self.clone();
        app.execute_with_completion(Action::SetPowerProfile { profile }, None, move |app, ok| {
            let confirmed = if ok { Some(profile) } else { previous };
            // Serialize writes. Later clicks already changed the UI, so only
            // the most recent choice needs to follow this request.
            if let Some(next) = selection.selected.get()
                && next != profile
                && Some(next) != confirmed
            {
                selection.save(app, next, confirmed);
                return;
            }
            selection.writing.set(false);
            selection.show(confirmed);
            let before = selection.reported.get();
            if before != confirmed {
                // Reports are batched separately from replies. Allow intermediate
                // reports to settle, but never undo a successful write just
                // because the service hasn't sent a new profile yet.
                let target = Rc::downgrade(&selection);
                selection.settle.set(Some(glib::timeout_add_local_once(
                    std::time::Duration::from_millis(250),
                    move || {
                        if let Some(selection) = target.upgrade() {
                            selection.settle.take();
                            let latest = selection.reported.get();
                            if latest != before {
                                selection.show(latest);
                            }
                        }
                    },
                )));
            }
        });
    }

    fn sync(&self, mode: Option<PowerProfile>) {
        if self.reported.replace(mode) == mode || self.writing.get() {
            return;
        }
        if let Some(timer) = self.settle.take() {
            if mode != self.selected.get() {
                self.settle.set(Some(timer));
                return;
            }
            timer.remove();
        }
        self.show(mode);
    }
}

fn profile(app: &Rc<App>, parent: &gtk::Box, surface: Surface) {
    let modes = [
        (
            PowerProfile::PowerSaver,
            "uflinux-power-saver-symbolic",
            "success",
        ),
        (
            PowerProfile::Balanced,
            "uflinux-balanced-symbolic",
            "accent",
        ),
        (
            PowerProfile::Performance,
            "uflinux-performance-symbolic",
            "error",
        ),
    ];
    let group = flyout::group();
    group.add_css_class("power-modes");
    group.set_spacing(6);
    parent.append(&group);
    let heading = flyout::line();
    let title = flyout::label(&tr("Power mode"));
    title.add_css_class("heading");
    heading.append(&title);
    let current = flyout::label("");
    current.set_xalign(1.);
    current.add_css_class("dim-label");
    heading.append(&current);
    group.append(&heading);
    let steps = adw::ToggleGroup::builder()
        .homogeneous(true)
        .css_classes(["round", "flat"])
        .build();
    steps.update_relation(&[gtk::accessible::Relation::LabelledBy(&[title.upcast_ref()])]);
    // Each half of the rail belongs to its neighbouring toggle, so the
    // entire width remains clickable and the group handles keyboard navigation.
    let rail = || {
        gtk::Separator::builder()
            .orientation(gtk::Orientation::Horizontal)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build()
    };
    for (mode, icon, color) in modes {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        if mode != PowerProfile::PowerSaver {
            row.append(&rail());
        }
        let symbol = gtk::Image::builder()
            .icon_name(icon)
            .pixel_size(18)
            .valign(gtk::Align::Center)
            .css_classes([color])
            .build();
        row.append(&symbol);
        if mode != PowerProfile::Performance {
            row.append(&rail());
        }
        let name = tr(mode.label());
        steps.add(
            adw::Toggle::builder()
                .name(mode.name())
                .label(name.as_str())
                .child(&row)
                .tooltip(name)
                .build(),
        );
    }
    steps.set_active_name(None);
    group.append(&steps);
    let modes = steps.downgrade();
    let label = current.downgrade();
    let selection = ProfileSelection::new(move |mode| {
        if let Some(modes) = modes.upgrade() {
            modes.set_active_name(mode.map(PowerProfile::name));
        }
        if let Some(label) = label.upgrade() {
            label.set_label(&tr(mode.map_or("", PowerProfile::label)));
        }
    });
    let target = Rc::downgrade(&selection);
    let weak = Rc::downgrade(app);
    steps.connect_active_name_notify(move |steps| {
        if let (Some(app), Some(selection), Some(profile)) = (
            weak.upgrade(),
            target.upgrade(),
            steps
                .active_name()
                .and_then(|name| PowerProfile::parse(&name).ok()),
        ) {
            selection.choose(&app, profile);
        }
    });

    let target = group.downgrade();
    app.bind_for(surface, &group, move |s| {
        let Some(group) = target.upgrade() else {
            return;
        };
        group.set_visible(s.power.available);
        selection.sync(s.power.profile);
    });
}
