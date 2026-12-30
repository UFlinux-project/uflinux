mod assistant;
mod picker;
use ratatui::crossterm::event::{
    self, Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::{Frame, layout::*, prelude::*, widgets::*};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal},
    os::unix::process::CommandExt,
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use uflinux_installer_core::*;

enum Update {
    Connections(Result<Network, String>),
    Disks(Result<Discovery, String>),
    Phase(Event),
    Network(Software),
    Sizes(Sizes),
    Finished(Result<(), String>),
    Time(String, String),
    Ready,
    Restarted(Result<(), String>),
}
enum Field {
    Picker(Kind, String),
    Choice(String, Vec<(String, String)>, String),
    Input(String, String, bool),
    Action(String),
    Suite(&'static str, String),
    Drives,
    Review,
}

struct App {
    claim: Option<std::fs::File>,
    network: Network,
    client: Option<NetworkSender>,
    answers: Vec<String>,
    wizard: Wizard,
    focus: usize,
    picker: Option<picker::Picker>,
    drive_cursor: usize,
    drive_columns: usize,
    setup_ai: bool,
    open_shell: bool,
    scroll: Option<usize>,
    editing: bool,
    query: String,
    time: String,
    loading: bool,
    error: String,
    phase: String,
    network_busy: bool,
    sizing: bool,
    retry: Option<String>,
    skipped: Vec<String>,
    network_transfer_failed: bool,
    reply: Option<mpsc::Sender<bool>>,
    progress: Progress,
    logs: Arc<Mutex<VecDeque<String>>>,
    new_logs: Arc<AtomicUsize>,
    log_scroll: usize,
    log_column: u16,
    restarting: bool,
    restart_accepted: bool,
    running: bool,
    done: bool,
    sender: mpsc::Sender<Update>,
}

impl App {
    fn new(sender: mpsc::Sender<Update>) -> Self {
        Self {
            claim: None,
            network: Network::default(),
            client: None,
            answers: vec![],
            wizard: Wizard::default(),
            focus: 0,
            picker: None,
            drive_cursor: 0,
            drive_columns: 1,
            setup_ai: false,
            open_shell: false,
            scroll: None,
            editing: false,
            query: String::new(),
            time: String::new(),
            loading: false,
            error: String::new(),
            phase: String::new(),
            network_busy: false,
            sizing: false,
            retry: None,
            skipped: Vec::new(),
            network_transfer_failed: false,
            reply: None,
            progress: Progress::default(),
            logs: Default::default(),
            new_logs: Default::default(),
            log_scroll: 0,
            log_column: 0,
            restarting: false,
            restart_accepted: false,
            running: false,
            done: false,
            sender,
        }
    }

    fn tr(&self, key: &str) -> String {
        translate(key, self.wizard.language)
    }

    fn fields(&self) -> Vec<Field> {
        let w = &self.wizard;
        let choices = |name, options: &[(&str, &str)], current: &str| {
            Field::Choice(
                self.tr(name),
                options
                    .iter()
                    .map(|(id, name)| (id.to_string(), self.tr(name)))
                    .collect(),
                current.into(),
            )
        };
        let input =
            |name, value: &String, secret| Field::Input(self.tr(name), value.clone(), secret);
        let mut fields = match w.step {
            0 if w.mode == Mode::FirstBoot => vec![
                Field::Picker(
                    Kind::Display,
                    format!(
                        "{} · {}",
                        self.tr(mark("Display language")),
                        w.language.native()
                    ),
                ),
                Field::Action(self.tr(CONTINUE)),
            ],
            0 => vec![
                Field::Picker(Kind::Display, w.language.native()),
                Field::Action(self.tr(install_msg("Open Live Shell"))),
                Field::Action(self.tr(install_msg("Install UFlinux"))),
                Field::Action(self.tr(OEM)),
                Field::Action(self.tr(CHECK)),
            ],
            1 => {
                let p = w.preferences();
                let region = if p.region == "auto" {
                    self.tr(mark("Follow display language"))
                } else {
                    uflinux_locale::name(&p.region, w.language.locale)
                };
                vec![
                    Field::Picker(
                        Kind::Region,
                        format!("{}  ‹ {region} ›", self.tr(mark("Regional formats"))),
                    ),
                    Field::Picker(
                        Kind::Keyboard,
                        format!(
                            "{}  ‹ {} ›",
                            self.tr(mark("Keyboard layout")),
                            uflinux_locale::keyboard_name(&p.keyboard_id(), w.language.locale)
                        ),
                    ),
                ]
            }
            2 => vec![
                input(mark("Find a city or time zone"), &self.query, false),
                Field::Choice(
                    self.tr(mark("Time zone")),
                    zones::search(&self.query)
                        .map(|zone| (zone.id.clone(), zone.id.replace('_', " ")))
                        .collect(),
                    w.timezone.clone(),
                ),
            ],
            3 if w.mode == Mode::FirstBoot => {
                let mut rows = vec![];
                if let Some(auth) = &self.network.authentication {
                    for (field, answer) in auth.fields.iter().zip(&self.answers) {
                        rows.push(input(&field.name, answer, field.secret));
                    }
                    rows.push(Field::Action(self.tr(setup_msg("Connect"))));
                    rows.push(Field::Action(self.tr(setup_msg("Cancel"))));
                } else {
                    rows.push(Field::Action(self.tr(setup_msg("Turn on Wi-Fi"))));
                    rows.push(Field::Action(self.tr(setup_msg("Scan for networks"))));
                    for service in &self.network.services {
                        let name = if service.kind == "ethernet" {
                            self.tr(setup_msg("Ethernet"))
                        } else {
                            service.name.clone()
                        };
                        let status = self.tr(service_state_label(&service.state));
                        rows.push(Field::Action(format!("{name} · {status}")));
                    }
                }
                rows
            }
            3 => {
                let mut fields = vec![Field::Drives];
                fields.push(Field::Action(self.tr(if self.loading {
                    install_msg("Looking for disks…")
                } else {
                    install_msg("Refresh drives")
                })));
                fields
            }
            4 => vec![
                input(mark("Your name"), &w.account.name, false),
                input(mark("Username"), &w.account.user, false),
                input(mark("Computer name"), &w.account.hostname, false),
                input(mark("Password"), &w.account.password, true),
                input(mark("Repeat password"), &w.repeat, true),
                Field::Choice(
                    self.tr(mark("Desktop layout")),
                    DesktopLayout::ALL
                        .iter()
                        .map(|l| (l.name().into(), l.name().into()))
                        .collect(),
                    w.personalization.layout.name().into(),
                ),
                Field::Choice(
                    self.tr(mark("Theme")),
                    THEMES.iter().map(|&s| (s.into(), s.into())).collect(),
                    THEMES[w.personalization.theme as usize].into(),
                ),
                choices(
                    mark("Color mode"),
                    &[("dark", mark("Dark")), ("light", mark("Light"))],
                    if w.personalization.light {
                        "light"
                    } else {
                        "dark"
                    },
                ),
            ],
            5 => {
                let mut fields = suites(&w.discovery.arch)
                    .map(|s| {
                        let check = if w.suites.contains(s.id) {
                            "x"
                        } else if w.software.connected {
                            " "
                        } else {
                            "-"
                        };
                        let size = w
                            .suite_download_bytes(s.id)
                            .map(|bytes| format!(" · ≈ {} MiB", bytes.div_ceil(1 << 20)))
                            .unwrap_or_default();
                        Field::Suite(
                            s.id,
                            format!(
                                "[{check}] {}{size}\n    {}",
                                self.tr(s.name),
                                self.tr(s.description(&w.discovery.arch))
                            ),
                        )
                    })
                    .collect::<Vec<_>>();
                fields.push(Field::Action(self.tr(CHECK)));
                if SHOW_AI_SETUP && w.mode != Mode::Oem {
                    fields.push(Field::Action(format!(
                        "UFlinux AI · {}",
                        w.ai.config.active().map_or(
                            if w.ai.config.enabled {
                                "Set up"
                            } else {
                                "Disabled"
                            },
                            |p| &p.provider
                        )
                    )));
                }
                fields
            }
            6 if w.mode == Mode::FirstBoot => vec![Field::Review],
            6 => vec![
                Field::Review,
                choices(
                    install_msg("I understand the listed disk changes"),
                    &[("no", install_msg("No")), ("yes", install_msg("Yes"))],
                    if w.acknowledgement { "yes" } else { "no" },
                ),
            ],
            7 if self.done && w.mode == Mode::FirstBoot => vec![Field::Action(self.tr(START))],
            7 if self.done && w.mode == Mode::Oem => vec![
                Field::Action(self.tr(SHUTDOWN)),
                Field::Action(self.tr(install_msg("Restart now"))),
            ],
            7 if self.done => vec![
                Field::Action(self.tr(install_msg("Restart now"))),
                Field::Action(self.tr(install_msg("Continue live session"))),
            ],
            7 => Vec::new(),
            _ => Vec::new(),
        };
        if (1..=6).contains(&w.step) {
            fields.push(Field::Action(self.tr(mark("Back"))));
            fields.push(Field::Action(self.tr(
                if w.mode == Mode::FirstBoot && w.step == 6 {
                    APPLY
                } else if w.mode == Mode::FirstBoot && w.step == 3 && !w.software.connected {
                    setup_msg("Continue offline")
                } else if w.step == 6 {
                    install_msg("Install")
                } else {
                    mark("Next")
                },
            )));
        }
        fields
    }

    fn refresh(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Update::Disks(discover()));
        });
    }

    fn refresh_time(&mut self) {
        let zone = self.wizard.timezone.clone();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let time = zones::local_time(&zone);
            let _ = sender.send(Update::Time(zone, time));
        });
    }

    /// The drive the grid should start on: the first one a person can actually
    /// choose. A machine booted from USB lists the media itself, first in the
    /// list and never as a destination, and a page that opens with its cell
    /// highlighted makes the obvious key press do nothing but complain.
    fn first_selectable_drive(&self) -> usize {
        self.wizard
            .discovery
            .disks
            .iter()
            .position(|disk| disk.unavailable.is_none())
            .unwrap_or(0)
    }

    fn probe(&mut self) {
        if self.network_busy {
            return;
        }
        self.network_busy = true;
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Update::Network(software_status()));
        });
    }

    fn page_changed(&mut self) {
        if self.wizard.mode == Mode::FirstBoot {
            if self.wizard.step == 0 {
                self.claim = None;
                self.wizard = Wizard::first_boot();
                if self.client.is_some() {
                    // getty respawns a fresh wizard without the old ConnMan agent.
                    self.restart_accepted = true;
                }
            }
            if self.wizard.step == 3 && self.client.is_none() {
                let tx = self.sender.clone();
                self.client = Some(network_client(true, move |n| {
                    let _ = tx.send(Update::Connections(n));
                }));
            }
            if self.wizard.step != 3 {
                if let (Some(client), Some(auth)) = (&self.client, &self.network.authentication) {
                    let _ = client.try_send(NetAction::AuthCancel { id: auth.id });
                }
                self.answers.clear();
            }
        }
        if matches!(self.wizard.step, 0 | 5 | 6)
            || (self.wizard.mode == Mode::FirstBoot && self.wizard.step == 3)
        {
            self.probe();
        }
        self.focus = 0;
        self.editing = false;
        self.scroll = None;
        self.error.clear();
        if self.wizard.step == 2 {
            self.refresh_time();
        }
    }

    fn next(&mut self) {
        if self.wizard.step == 0 && self.wizard.mode == Mode::FirstBoot {
            match claim() {
                Ok(file) => self.claim = Some(file),
                Err(e) => {
                    self.error = self.tr(&e);
                    return;
                }
            }
        }
        if self.wizard.step < 6 {
            match self.wizard.next_step() {
                Ok(()) => self.page_changed(),
                Err(e) => self.error = self.tr(&e),
            }
        } else if self.wizard.step == 6 {
            if self.network_busy {
                self.error = self.tr(CHECKING);
                return;
            }
            match self.wizard.submission() {
                Ok(request) => {
                    self.wizard.account.password.clear();
                    self.wizard.repeat.clear();
                    self.wizard.step = 7;
                    self.page_changed();
                    self.running = true;
                    self.network_transfer_failed = false;
                    self.phase = self.tr(if self.wizard.mode == Mode::FirstBoot {
                        setup_msg("Getting ready")
                    } else {
                        install_msg("Preparing storage")
                    });
                    let sender = self.sender.clone();
                    let (reply, replies) = mpsc::channel();
                    self.reply = Some(reply);
                    let logs = self.logs.clone();
                    let new_logs = self.new_logs.clone();
                    let language = self.wizard.language;
                    std::thread::spawn(move || {
                        let status = install(
                            request,
                            |event| {
                                if event.event == "log" {
                                    let mut logs = logs.lock().expect("log buffer");
                                    if logs.len() >= 500 {
                                        logs.pop_front();
                                    }
                                    logs.push_back(translate(&event.message, language));
                                    new_logs.fetch_add(1, Ordering::Release);
                                } else {
                                    let _ = sender.send(Update::Phase(event));
                                }
                            },
                            replies,
                        );
                        let _ = sender.send(Update::Finished(status));
                    });
                }
                Err(e) => self.error = self.tr(&e),
            }
        }
    }

    fn choose(&mut self, value: &str) {
        let w = &mut self.wizard;
        match (w.step, self.focus) {
            (2, 1) => {
                w.timezone = value.into();
                self.time.clear();
                self.refresh_time();
            }
            (4, 5) => {
                w.personalization.layout = DesktopLayout::ALL
                    .into_iter()
                    .find(|l| l.name() == value)
                    .unwrap_or_default()
            }
            (4, 6) => {
                w.personalization.theme =
                    THEMES.iter().position(|&s| s == value).unwrap_or_default() as u8
            }
            (4, 7) => w.personalization.light = value == "light",
            (6, 1) => {
                w.acknowledgement = value == "yes";
                return;
            }
            _ => return,
        }
        let step = self.wizard.step;
        self.wizard.edit(step);
    }

    fn back(&mut self) {
        if (1..=6).contains(&self.wizard.step) {
            self.wizard.previous();
            self.page_changed();
        }
    }

    fn restart(&mut self) {
        if self.restarting {
            return;
        }
        self.restarting = true;
        self.error.clear();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = restart_live_session(Path::new("/run/uflinux-live"), "doas");
            let _ = sender.send(Update::Restarted(result));
        });
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if let Some(picker) = self.picker.as_mut() {
            match key.code {
                KeyCode::Esc => self.picker = None,
                KeyCode::Enter => {
                    if let Some(id) = picker.selected() {
                        self.wizard.select(picker.kind, id);
                        self.wizard.edit(self.wizard.step);
                        self.picker = None;
                    }
                }
                code => picker.key(code),
            }
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if self.running || self.restarting {
                self.error = self.tr(if setup_process() {
                    setup_msg("Keep your computer powered on until setup finishes.")
                } else {
                    install_msg("Keep your computer powered on until installation finishes.")
                });
            }
            return !(self.running || self.restarting);
        }
        if key.modifiers.contains(KeyModifiers::ALT) && self.wizard.step < 7 {
            if let KeyCode::Char(number) = key.code {
                if let Some(step) = number.to_digit(10).and_then(|n| n.checked_sub(1)) {
                    if let Some(&step) = self.wizard.steps().get(step as usize)
                        && step <= self.wizard.reached
                    {
                        self.wizard.step = step;
                        self.page_changed();
                    }
                }
            }
            return false;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && !self.editing {
            match key.code {
                KeyCode::Char('n') => {
                    self.next();
                    return false;
                }
                KeyCode::Char('p') if (1..=6).contains(&self.wizard.step) => {
                    self.back();
                    return false;
                }
                _ => {}
            }
        }
        if self.editing {
            let w = &mut self.wizard;
            let value = match (w.step, self.focus) {
                (2, 0) => &mut self.query,
                (3, index) if index < self.answers.len() => &mut self.answers[index],
                (4, 0) => &mut w.account.name,
                (4, 1) => &mut w.account.user,
                (4, 2) => &mut w.account.hostname,
                (4, 3) => {
                    if !w.ai.sealed.is_empty()
                        && matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace)
                    {
                        w.ai = Default::default();
                    }
                    &mut w.account.password
                }
                (4, 4) => &mut w.repeat,
                _ => {
                    self.editing = false;
                    return false;
                }
            };
            match key.code {
                // The computer name opens with a suggested value, and what you type
                // lands after it, so clearing is one key rather than a backspace for
                // every character of the suggestion.
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    value.clear();
                    if w.step == 4 {
                        w.edit(4);
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && value.chars().count() < 1024 =>
                {
                    value.push(ch);
                    if w.step == 4 {
                        w.edit(4);
                    }
                }
                KeyCode::Backspace => {
                    value.pop();
                    if w.step == 4 {
                        w.edit(4);
                    }
                }
                KeyCode::Enter | KeyCode::Esc => self.editing = false,
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                    self.editing = false;
                    return self.key(key);
                }
                _ => {}
            }
            return false;
        }
        if self.restarting {
            return false;
        }
        if self.wizard.step == 7 {
            if self.retry.is_some() {
                if let KeyCode::Char(c @ ('r' | 's' | 'R' | 'S')) = key.code {
                    if let Some(reply) = &self.reply {
                        let _ = reply.send(c.eq_ignore_ascii_case(&'r'));
                    }
                    self.retry = None;
                }
                return false;
            }
            // The serial console can be just 80 columns wide. GRUB and
            // storage errors often put the cause at the end of the line.
            match key.code {
                KeyCode::Right => self.log_column = self.log_column.saturating_add(8),
                KeyCode::Left => self.log_column = self.log_column.saturating_sub(8),
                KeyCode::Home => self.log_column = 0,
                _ => {}
            }
            let delta = match key.code {
                KeyCode::PageUp => 8,
                KeyCode::PageDown => -8,
                KeyCode::Up if !self.done => 1,
                KeyCode::Down if !self.done => -1,
                _ => 0,
            };
            if delta != 0 {
                let max = self
                    .logs
                    .lock()
                    .expect("log buffer")
                    .len()
                    .saturating_sub(1);
                self.log_scroll = self.log_scroll.saturating_add_signed(delta).min(max);
                return false;
            }
        }
        if self.wizard.step < 7 {
            self.error.clear();
        }
        if self.wizard.step == 6
            && self.focus == 0
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            let from = self.scroll.unwrap_or_default();
            self.scroll = Some(if key.code == KeyCode::Left {
                from.saturating_sub(1)
            } else {
                (from + 1).min(self.wizard.review().map_or(0, |rows| rows.len()))
            });
            return false;
        }
        if key.code == KeyCode::PageUp || key.code == KeyCode::PageDown {
            let from = self
                .scroll
                .unwrap_or(if key.code == KeyCode::PageUp { 8 } else { 0 });
            self.scroll = Some(if key.code == KeyCode::PageUp {
                from.saturating_sub(8)
            } else {
                from + 8
            });
            return false;
        }
        self.scroll = None;
        match key.code {
            KeyCode::F(2) => self.next(),
            KeyCode::F(3) => self.back(),
            KeyCode::Esc if self.wizard.step == 0 => return true,
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab => {
                let count = self.fields().len();
                if count > 0 {
                    self.focus = match key.code {
                        KeyCode::Tab => (self.focus + 1) % count,
                        KeyCode::BackTab => (self.focus + count - 1) % count,
                        KeyCode::Up => self.focus.saturating_sub(1),
                        _ => (self.focus + 1).min(count - 1),
                    };
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right => {
                let activate = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
                let fields = self.fields();
                match fields.get(self.focus) {
                    Some(Field::Choice(_, choices, selected))
                        if !choices.is_empty() && (!activate || self.wizard.step == 6) =>
                    {
                        let backwards = key.code == KeyCode::Left;
                        let next = choices.iter().position(|(id, _)| id == selected).map_or(
                            if backwards { choices.len() - 1 } else { 0 },
                            |index| {
                                if backwards {
                                    (index + choices.len() - 1) % choices.len()
                                } else {
                                    (index + 1) % choices.len()
                                }
                            },
                        );
                        self.choose(&choices[next].0);
                    }
                    Some(Field::Picker(kind, _)) => {
                        self.picker = Some(picker::Picker::new(*kind, self))
                    }
                    Some(Field::Drives) => self.drive_key(key.code),
                    Some(Field::Input(..)) if activate => self.editing = true,
                    Some(Field::Suite(id, _)) if activate => {
                        let w = &mut self.wizard;
                        if !w.suites.remove(*id) {
                            if !w.software.connected {
                                self.error = self.tr(OFFLINE);
                                return false;
                            }
                            w.suites.insert((*id).into());
                        }
                        w.edit(5);
                    }
                    Some(Field::Action(_)) if activate => match (self.wizard.step, self.focus) {
                        (0, 1) if self.wizard.mode == Mode::FirstBoot => self.next(),
                        (0, 1) => {
                            self.open_shell = true;
                            return true;
                        }
                        (0, i @ (2 | 3)) => {
                            self.wizard.choose_install(if i == 3 {
                                Mode::Oem
                            } else {
                                Mode::Standard
                            });
                            self.next();
                        }
                        (0, 4) => self.probe(),
                        (1..=6, i) if i == fields.len() - 2 => self.back(),
                        (1..=6, i) if i == fields.len() - 1 => self.next(),
                        (3, i) if self.wizard.mode == Mode::FirstBoot => {
                            if let Some(client) = &self.client {
                                let action = if let Some(auth) = &self.network.authentication {
                                    if i == auth.fields.len() {
                                        let values = auth
                                            .fields
                                            .iter()
                                            .zip(self.answers.drain(..))
                                            .filter(|(_, v)| !v.is_empty())
                                            .map(|(f, v)| (f.name.clone(), v))
                                            .collect();
                                        NetAction::AuthReply {
                                            id: auth.id,
                                            values,
                                        }
                                    } else {
                                        NetAction::AuthCancel { id: auth.id }
                                    }
                                } else {
                                    match i {
                                        0 => NetAction::Wifi { enabled: true },
                                        1 => NetAction::Scan {},
                                        _ => NetAction::Connect {
                                            service: self.network.services[i - 2].path.clone(),
                                        },
                                    }
                                };
                                let _ = client.try_send(action);
                            }
                        }
                        (3, _) => self.refresh(),
                        (5, i)
                            if SHOW_AI_SETUP
                                && i == suites(&self.wizard.discovery.arch).count() + 1
                                && self.wizard.mode != Mode::Oem =>
                        {
                            self.setup_ai = true
                        }
                        (5, _) => self.probe(),
                        (7, _) if self.done && self.wizard.mode == Mode::FirstBoot => return true,
                        (7, 0) if self.done && self.wizard.mode == Mode::Oem => {
                            if let Err(e) =
                                Command::new("doas").args(["-n", "/sbin/poweroff"]).spawn()
                            {
                                self.error = e.to_string();
                            }
                        }
                        (7, 0 | 1) if self.done && self.wizard.mode == Mode::Oem => self.restart(),
                        (7, 0) if self.done => self.restart(),
                        (7, _) if self.done => return true,
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
        false
    }

    fn drive_key(&mut self, key: KeyCode) {
        let disks = &self.wizard.discovery.disks;
        if disks.is_empty() {
            return;
        }
        let count = disks.len();
        self.drive_cursor = match key {
            KeyCode::Left => self.drive_cursor.saturating_sub(1),
            KeyCode::Right => (self.drive_cursor + 1).min(count - 1),
            KeyCode::Enter | KeyCode::Char(' ') => {
                let disk = &disks[self.drive_cursor];
                if let Some(reason) = &disk.unavailable {
                    self.error = self.tr(reason);
                } else {
                    self.wizard
                        .select_disk(disk.device.path.clone(), disk.fingerprint.clone());
                }
                return;
            }
            _ => return,
        };
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Connections(Ok(network)) => {
                if network.authentication.as_ref().map(|a| a.id)
                    != self.network.authentication.as_ref().map(|a| a.id)
                {
                    self.answers = vec![
                        String::new();
                        network
                            .authentication
                            .as_ref()
                            .map_or(0, |a| a.fields.len())
                    ];
                    if self.wizard.step == 3 {
                        self.editing = false;
                        self.focus = 0;
                    }
                }
                if network.state != self.network.state && self.wizard.step == 3 {
                    self.probe();
                }
                self.network = network;
                if self.wizard.step == 3 {
                    self.focus = self.focus.min(self.fields().len() - 1);
                }
            }
            Update::Connections(Err(e)) => {
                if self.wizard.step == 3 {
                    self.error = self.tr(&e);
                }
            }
            Update::Disks(result) => {
                self.loading = false;
                if self.wizard.step == 7 {
                    return;
                }
                match result {
                    Ok(d) => {
                        let previous = self.wizard.step;
                        let focused = self
                            .wizard
                            .discovery
                            .disks
                            .get(self.drive_cursor)
                            .map(|disk| disk.device.path.clone());
                        self.wizard.update_disks(d);
                        let fallback = self.first_selectable_drive();
                        self.drive_cursor = focused
                            .and_then(|path| {
                                self.wizard
                                    .discovery
                                    .disks
                                    .iter()
                                    .position(|disk| disk.device.path == path)
                            })
                            .unwrap_or(fallback);
                        if previous != self.wizard.step {
                            self.page_changed();
                        }
                    }
                    Err(e) => {
                        self.wizard.update_disks(Discovery::default());
                        self.drive_cursor = 0;
                        self.error = self.tr(&e);
                    }
                }
            }
            Update::Network(status) => {
                self.network_busy = false;
                self.error.clear();
                if self.wizard.step == 7 {
                    return;
                }
                self.wizard.update_software(status);
                if self.wizard.step == 5
                    && self.wizard.software.connected
                    && !self.sizing
                    && self.wizard.sizes.is_empty()
                {
                    self.sizing = true;
                    let sender = self.sender.clone();
                    std::thread::spawn(move || {
                        let _ = sender.send(Update::Sizes(suite_sizes()));
                    });
                }
            }
            Update::Sizes(sizes) => {
                self.sizing = false;
                self.wizard.sizes = sizes;
            }
            Update::Phase(event) => match event.event.as_str() {
                "retry" => self.retry = Some(software_name(&event.message, self.wizard.language)),
                "skipped" => self
                    .skipped
                    .push(software_name(&event.message, self.wizard.language)),
                "network-transfer-failed" => self.network_transfer_failed = true,
                "progress" => {
                    if let Some(progress) = event.progress {
                        self.phase = self.tr(stage_title(progress.stage));
                        self.progress = progress;
                    }
                }
                _ => self.phase = self.tr(&event.message),
            },
            Update::Finished(result) => {
                self.running = false;
                match result {
                    Ok(()) => {
                        self.done = true;
                        self.progress.percent = 100;
                        self.phase = self.tr(if self.wizard.mode == Mode::FirstBoot {
                            setup_msg("Setup complete")
                        } else {
                            install_msg("Installation complete")
                        });
                    }
                    Err(e) if self.wizard.mode == Mode::FirstBoot => {
                        self.wizard.step = 4;
                        self.page_changed();
                        self.error = self
                            .logs
                            .lock()
                            .unwrap()
                            .back()
                            .cloned()
                            .unwrap_or_else(|| self.tr(&e));
                    }
                    Err(e) => {
                        self.error = self.tr(&e);
                        self.phase = self.tr(install_msg(
                            "Installation failed. The target may be incomplete.",
                        ));
                    }
                }
            }
            Update::Time(zone, time) if self.wizard.timezone == zone => self.time = time,
            Update::Time(..) | Update::Ready => {}
            Update::Restarted(result) => {
                self.restarting = false;
                match result {
                    Ok(()) => self.restart_accepted = true,
                    Err(error) => {
                        self.error = format!(
                            "{} {}",
                            self.tr(install_msg("Restart failed.")),
                            self.tr(&error)
                        );
                    }
                }
            }
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        if let Some(picker) = &self.picker {
            return picker.draw(self, frame);
        }
        let area = frame.area();
        let rows = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(3),
        ])
        .split(area);
        let wide = area.width >= 76;
        let accent = Color::LightCyan;
        frame.render_widget(
            Paragraph::new("UFlinux")
                .bold()
                .fg(accent)
                .block(Block::default().borders(Borders::BOTTOM)),
            rows[0],
        );
        let content = if wide {
            let split =
                Layout::horizontal([Constraint::Length(25), Constraint::Min(1)]).split(rows[1]);
            let items = self.wizard.steps().iter().map(|&i| {
                let label = self.wizard.title(i);
                let style = if i == self.wizard.step {
                    Style::new().fg(accent).bold()
                } else {
                    Style::default()
                };
                ListItem::new(format!(
                    " {} {}",
                    if i < self.wizard.step {
                        "✓"
                    } else if i == self.wizard.step {
                        "›"
                    } else {
                        " "
                    },
                    self.tr(label)
                ))
                .style(style)
            });
            frame.render_widget(
                List::new(items).block(Block::default().borders(Borders::RIGHT)),
                split[0],
            );
            split[1]
        } else {
            rows[1]
        };
        // Leave room for all six suites on an 80×24 console.
        let compact = area.height < 18 || (self.wizard.step == 5 && area.height < 28);
        let chunks = Layout::vertical([
            Constraint::Length(if compact { 1 } else { 2 }),
            Constraint::Min(1),
        ])
        .horizontal_margin(1)
        .vertical_margin(u16::from(!compact))
        .split(content);
        frame.render_widget(
            Paragraph::new(self.tr(if self.wizard.step == 0 {
                mark("Welcome to UFlinux")
            } else {
                self.wizard.title(self.wizard.step)
            }))
            .bold()
            .fg(accent),
            chunks[0],
        );
        let mut form = chunks[1];
        if self.wizard.step == 0 && self.wizard.mode != Mode::FirstBoot {
            self.draw_welcome(frame, form);
            self.draw_footer(frame, rows[2]);
            return;
        }
        if self.wizard.step == 3 && self.wizard.mode != Mode::FirstBoot {
            let controls = 3;
            let controls = controls.min(form.height / 2);
            let section =
                Layout::vertical([Constraint::Min(1), Constraint::Length(controls)]).split(form);
            self.draw_drives(frame, section[0]);
            form = section[1];
        }
        let mut lines = Vec::new();
        if self.wizard.step == 5 {
            if !self.wizard.software.connected {
                let notice = self.tr(if self.network_busy { CHECKING } else { OFFLINE });
                lines.extend(
                    wrap_words(&notice, form.width, "")
                        .into_iter()
                        .map(|line| Line::from(line).fg(Color::Yellow)),
                );
            }
            lines.extend(
                wrap_words(&self.wizard.software_summary(), form.width, "")
                    .into_iter()
                    .map(Line::from),
            );
        }
        if self.wizard.step == 6 {
            if self.wizard.mode == Mode::Standard {
                lines.extend(
                    wrap_words(&self.tr(NETWORK_TRANSFER), form.width, "")
                        .into_iter()
                        .map(Line::from),
                );
            }
            lines.push(Line::from(if self.wizard.mode == Mode::FirstBoot {
                self.tr(mark("Review your choices")).into()
            } else if self.focus == 0 {
                self.tr(install_msg("› Review disk changes · ←→ Scroll"))
                    .fg(accent)
                    .bold()
            } else {
                self.tr(install_msg("  Review disk changes")).into()
            }));
            if let Ok(rows) = self.wizard.review() {
                for (key, value) in rows {
                    let row = format!("{key}  {value}");
                    lines.extend(
                        wrap_words(&row, form.width, "  ")
                            .into_iter()
                            .map(Line::from),
                    );
                }
            }
            if self.wizard.mode != Mode::FirstBoot {
                lines.push(
                    self.tr(install_msg("All data on the selected disk will be erased."))
                        .fg(Color::Yellow)
                        .into(),
                );
            }
        }
        if self.wizard.step == 7 {
            self.draw_progress(frame, form);
            self.draw_footer(frame, rows[2]);
            return;
        }
        if self.wizard.step == 2 && !self.time.is_empty() {
            lines.push(self.time.clone().into());
        }
        if self.wizard.step == 1 {
            let [number, date, long, time] =
                uflinux_locale::preview(self.wizard.preferences().formats());
            lines.push(Line::from(format!("{number} · {date} · {time}")));
            lines.push(Line::from(long));
            lines.push(Line::from(""));
        }
        let mut focus_row = lines.len();
        for (i, field) in self.fields().into_iter().enumerate() {
            if i == self.focus && !matches!(&field, Field::Review) {
                focus_row = lines.len();
            }
            let value = match field {
                Field::Choice(title, values, active) => {
                    let current = values.iter().position(|(id, _)| *id == active);
                    let selected = current.map(|p| values[p].1.as_str()).unwrap_or_else(|| {
                        if self.wizard.step == 2 {
                            &active
                        } else {
                            "—"
                        }
                    });
                    let inline = format!("{title}  ‹ {selected} ›");
                    let mut line = if inline.chars().count() + 2 > usize::from(form.width) {
                        format!("{title}\n   ‹ {selected} ›")
                    } else {
                        inline
                    };
                    if self.wizard.step == 2 && values.is_empty() {
                        line.push_str(&format!(
                            "\n    {}",
                            self.tr(mark("No matching time zones"))
                        ));
                    }
                    if i == self.focus && values.len() > 2 {
                        let start = current.map_or(0, |p| p.saturating_sub(1));
                        for (id, name) in values.iter().skip(start).take(4) {
                            line.push_str(&format!(
                                "\n    {} {name}",
                                if *id == active { "●" } else { "○" }
                            ));
                        }
                    }
                    line
                }
                Field::Input(title, value, secret) => format!(
                    "{title}  {}{}",
                    if secret {
                        "•".repeat(value.chars().count())
                    } else {
                        value
                    },
                    if i == self.focus && self.editing {
                        "▏"
                    } else {
                        ""
                    }
                ),
                Field::Picker(_, value) => value,
                Field::Suite(_, title) => title,
                Field::Action(title) => format!("[ {title} ]"),
                Field::Drives | Field::Review => continue,
            };
            for (j, row) in value.lines().enumerate() {
                let prefix = if i == self.focus && j == 0 {
                    "› "
                } else {
                    "  "
                };
                let line = format!("{prefix}{row}");
                let style = if i == self.focus {
                    Style::new().fg(accent).bold()
                } else {
                    Style::default()
                };
                if self.wizard.step == 5 {
                    lines.extend(
                        wrap_words(&line, form.width, "      ")
                            .into_iter()
                            .map(|line| Line::styled(line, style)),
                    );
                } else {
                    lines.push(Line::styled(line, style));
                }
            }
            if self.wizard.step == 5 && i == self.focus {
                focus_row = lines.len().saturating_sub(1);
            }
        }
        let offset = self
            .scroll
            .unwrap_or_else(|| {
                if self.focus == 0 {
                    0
                } else {
                    focus_row.saturating_sub(form.height.saturating_sub(2) as usize)
                }
            })
            .min(lines.len().saturating_sub(form.height as usize));
        frame.render_widget(
            Paragraph::new(lines).scroll((offset.min(u16::MAX as usize) as u16, 0)),
            form,
        );
        self.draw_footer(frame, rows[2]);
    }

    fn draw_welcome(&self, frame: &mut Frame, area: Rect) {
        let language = self.wizard.language.native();
        let choices = Layout::vertical([
            Constraint::Length(if area.height >= 11 { 3 } else { 1 }),
            Constraint::Min(0),
        ])
        .split(area);
        let language_style = if self.focus == 0 {
            Style::new().fg(Color::LightCyan).bold()
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{}  < {language} >",
                self.tr(mark("Display language"))
            ))
            .style(language_style),
            choices[0],
        );
        let split = Layout::vertical([
            Constraint::Min(2),
            Constraint::Length(choices[1].height.saturating_sub(2).min(6)),
        ])
        .split(choices[1]);
        let mut notice = vec![Line::from(self.tr(NETWORK_NOTE))];
        if self.network_busy {
            notice.push(self.tr(CHECKING).into());
        } else if !self.wizard.software.connected {
            notice.push(self.tr(OFFLINE).fg(Color::Yellow).into());
        }
        let mut check = format!("[ {} ]", self.tr(CHECK)).into();
        if self.focus == 4 {
            check = Line::from(format!("> [ {} ]", self.tr(CHECK)))
                .fg(Color::LightCyan)
                .bold();
        }
        notice.insert(0, check);
        frame.render_widget(Paragraph::new(notice).wrap(Wrap { trim: true }), split[1]);
        let mut action_area = split[0];
        action_area.height = action_area.height.min(15);
        let cards = Layout::vertical([Constraint::Fill(1); 3])
            .spacing(u16::from(action_area.height >= 9))
            .split(action_area);
        for (i, (title, description, glyph)) in [
            (
                install_msg("Open Live Shell"),
                install_msg("Use the live system from the command line."),
                "[>_]",
            ),
            (
                install_msg("Install UFlinux"),
                install_msg("Choose how to install UFlinux on this computer."),
                "[==]",
            ),
            (OEM, OEM_NOTE, "[+]"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.focus == i + 1;
            let style = if active {
                Style::new().fg(Color::LightCyan).bold()
            } else {
                Style::default()
            };
            let heading = format!(
                "{} {glyph} {}",
                if active { ">" } else { " " },
                self.tr(title)
            );
            let mut lines = vec![ratatui::text::Line::styled(heading, style)];
            if cards[i].height >= 4 {
                lines.push(ratatui::text::Line::from(self.tr(description)));
            }
            let mut card = Paragraph::new(lines).wrap(Wrap { trim: true });
            if cards[i].height >= 3 {
                card = card.block(ascii_box(style));
            }
            frame.render_widget(card, cards[i]);
        }
    }

    fn draw_drives(&mut self, frame: &mut Frame, area: Rect) {
        let disks = &self.wizard.discovery.disks;
        if disks.is_empty() {
            frame.render_widget(
                Paragraph::new(self.tr(if self.loading {
                    install_msg("Looking for disks…")
                } else {
                    install_msg("No available disks found.")
                }))
                .wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        self.drive_columns = if area.width >= 71 { 2 } else { 1 };
        let row_height = if area.height >= 10 {
            4
        } else if area.height >= 8 {
            3
        } else {
            area.height.min(5)
        };
        let rows = usize::from(area.height.checked_div(row_height).unwrap_or(1)).max(1);
        let first = (self.drive_cursor / self.drive_columns).saturating_sub(rows - 1);
        for row in 0..rows {
            let band = Rect::new(
                area.x,
                area.y + row as u16 * row_height,
                area.width,
                row_height,
            );
            let columns =
                Layout::horizontal(std::iter::repeat_n(Constraint::Fill(1), self.drive_columns))
                    .spacing(1)
                    .split(band);
            for (col, &card) in columns.iter().enumerate() {
                let index = (first + row) * self.drive_columns + col;
                let Some(disk) = disks.get(index) else {
                    continue;
                };
                let device = &disk.device;
                let selected = self
                    .wizard
                    .selected_disk()
                    .is_some_and(|s| s.device.path == device.path);
                let focused = self.focus == 0 && self.drive_cursor == index;
                let style = if focused || selected {
                    Style::new().fg(Color::LightCyan).bold()
                } else if disk.unavailable.is_some() {
                    Style::new().fg(Color::Gray)
                } else {
                    Style::default()
                };
                let status = if disk.unavailable.is_some() {
                    "[-]"
                } else if selected {
                    "[x]"
                } else {
                    "[ ]"
                };
                let cursor = if focused { '>' } else { ' ' };
                let heading = format!(
                    "{cursor} {status} [=] {}",
                    device
                        .model
                        .as_deref()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .unwrap_or("Drive")
                );
                let mut lines = vec![ratatui::text::Line::styled(heading, style)];
                if card.height >= 2 {
                    let info = format!(
                        "{} GiB  {}{}",
                        gib(device.size, self.wizard.preferences().formats()),
                        device.path,
                        device
                            .tran
                            .as_ref()
                            .map(|t| format!("  {t}"))
                            .unwrap_or_default()
                    );
                    if let Some(reason) = &disk.unavailable {
                        if card.height >= 5 {
                            lines.push(ratatui::text::Line::from(info));
                        }
                        lines.push(ratatui::text::Line::from(self.tr(reason)).fg(Color::Yellow));
                    } else {
                        lines.push(ratatui::text::Line::from(info));
                    }
                }
                let mut widget = Paragraph::new(lines).wrap(Wrap { trim: true });
                if (card.height >= 4 && disk.unavailable.is_none())
                    || (card.height >= 5 && card.width >= 55)
                {
                    widget = widget.block(ascii_box(style));
                }
                frame.render_widget(widget, card);
            }
        }
        if disks.len() > rows * self.drive_columns && area.height > 0 {
            let indicator = format!(" {}/{} ", self.drive_cursor + 1, disks.len());
            let width = indicator.len() as u16;
            if width <= area.width {
                frame.render_widget(
                    Paragraph::new(indicator).fg(Color::Gray),
                    Rect::new(area.right() - width, area.bottom() - 1, width, 1),
                );
            }
        }
    }

    fn draw_progress(&mut self, frame: &mut Frame, area: Rect) {
        let mut status = if let Some(name) = &self.retry {
            format!(
                "{} · {name}  [R] {}  [S] {}",
                self.tr(FAILED),
                self.tr(RETRY),
                self.tr(SKIP)
            )
        } else if !self.skipped.is_empty() {
            format!("{} · {}", self.tr(SKIPPED), self.skipped.join(", "))
        } else {
            self.progress.detail(self.wizard.language)
        };
        let status_height = if self.network_transfer_failed {
            let warning = self.tr(NETWORK_TRANSFER_FAILED);
            status = format!("{warning}\n{status}");
            4
        } else if status.is_empty() {
            0
        } else {
            2
        };
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(1),
        ])
        .split(area);
        // Keep the percentage on the terminal background even as the bar fills.
        let bar = Layout::horizontal([Constraint::Min(0), Constraint::Length(5)]).split(rows[1]);
        frame.render_widget(
            Gauge::default()
                .label("")
                .gauge_style(Style::new().fg(Color::LightCyan))
                .percent(self.progress.percent.into()),
            bar[0],
        );
        frame.render_widget(
            Paragraph::new(format!("{:>4}%", self.progress.percent)).bold(),
            bar[1],
        );
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: true }), rows[2]);
        let sections = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(if self.done { 2 } else { 0 }),
        ])
        .split(rows[3]);
        let phase = if self.restarting {
            self.tr(install_msg("Restarting…"))
        } else {
            self.phase.clone()
        };
        frame.render_widget(Paragraph::new(phase).bold(), rows[0]);
        let logs = self.logs.lock().expect("log buffer");
        let height = usize::from(sections[0].height);
        self.log_scroll = self.log_scroll.min(logs.len().saturating_sub(height));
        let end = logs.len().saturating_sub(self.log_scroll);
        let lines: Vec<Line> = logs
            .iter()
            .skip(end.saturating_sub(height))
            .take(height.min(end))
            .map(|line| Line::from(line.as_str()))
            .collect();
        let width = lines.iter().map(Line::width).max().unwrap_or_default();
        let limit = u16::try_from(width)
            .unwrap_or(u16::MAX)
            .saturating_sub(sections[0].width);
        self.log_column = self.log_column.min(limit);
        frame.render_widget(
            Paragraph::new(lines).scroll((0, self.log_column)),
            sections[0],
        );
        if self.done {
            let lines: Vec<Line> = self
                .fields()
                .into_iter()
                .enumerate()
                .filter_map(|(i, field)| {
                    let Field::Action(label) = field else {
                        return None;
                    };
                    let line = format!("{} [ {label} ]", if self.focus == i { "›" } else { " " });
                    Some(if self.focus == i {
                        line.fg(Color::LightCyan).bold().into()
                    } else {
                        line.into()
                    })
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), sections[1]);
        }
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let hint = if self.wizard.step == 7 && !self.done {
            format!("←→ {}", self.tr(mark("↑↓ Scroll log")))
        } else if self.wizard.step == 7 {
            self.tr(mark("↑↓ Move · Enter/Space Activate · PgUp/PgDn Log"))
        } else if self.editing {
            self.tr(mark("Enter Finish editing · ↑↓ Move"))
        } else {
            self.tr(mark("↑↓ Move · ←→ Change · Enter/Space Activate"))
        };
        let mut lines = vec![Line::from(hint)];
        if self.wizard.step == 0 && self.wizard.language.fallback(catalog_domain()) {
            lines.insert(
                0,
                Line::from(self.tr(if setup_process() {
                    setup_msg("Setup will continue in English. Your desktop will use the selected language.")
                } else {
                    install_msg("English installer · selected language will be installed")
                })),
            );
        }
        if !self.error.is_empty() {
            lines.insert(0, Line::from(self.error.clone().fg(Color::Yellow)));
        }
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: true })
                .block(Block::default().borders(Borders::TOP)),
            area,
        );
    }
}

// Account for wrapped rows when scrolling to a control on a narrow console.
fn wrap_words(text: &str, width: u16, continuation: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut row = String::new();
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let n = Line::from(word).width();
        if !row.trim().is_empty()
            && used + n.saturating_sub(usize::from(word.ends_with(' '))) > usize::from(width)
        {
            result.push(row);
            row = continuation.to_owned();
            used = continuation.len();
        }
        row.push_str(word);
        used += n;
    }
    result.push(row);
    result
}

fn ascii_box(style: Style) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(style)
        .border_set(ratatui::symbols::border::Set {
            top_left: "+",
            top_right: "+",
            bottom_left: "+",
            bottom_right: "+",
            vertical_left: "|",
            vertical_right: "|",
            horizontal_top: "-",
            horizontal_bottom: "-",
        })
}

fn restart_live_session(marker: &Path, doas: impl AsRef<std::ffi::OsStr>) -> Result<(), String> {
    if !marker.is_file() {
        return Err(install_msg("The live session is required").into());
    }
    let output = Command::new(doas)
        .args(["-n", "/sbin/reboot"])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message: String = stderr
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(200)
        .collect();
    Err(if message.is_empty() {
        output.status.to_string()
    } else {
        message
    })
}

/// A serial console has no window size until somebody sets one, and a terminal
/// that reports no rows makes the whole interface invisible, because every block
/// is drawn into an area of nothing. The kernel console and a terminal emulator
/// already report a size; a raw serial line does not, so give it one here rather
/// than showing a screen that looks like a hang.
fn ensure_window_size() {
    use std::os::unix::io::AsRawFd;
    let fd = io::stdout().as_raw_fd();
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // Safety: the request reads into and writes from a winsize on the stack.
    let usable = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) } == 0
        && size.ws_row >= 2
        && size.ws_col >= 20;
    if usable {
        return;
    }
    size.ws_row = 24;
    size.ws_col = 80;
    size.ws_xpixel = 0;
    size.ws_ypixel = 0;
    unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) };
}

pub fn run(first: bool) -> io::Result<()> {
    if first {
        use_setup_catalog();
    }
    let tr = |message| translate(message, Language::session());
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(tr(
            "uflinux-installer-tui requires an interactive terminal",
        )));
    }
    ensure_window_size();
    let boot_console = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] if !first || pending() => false,
        [arg] if !first && arg == "--boot-console" && Path::new("/run/uflinux-live").is_file() => {
            true
        }
        _ => return Err(io::Error::other(tr("Usage: uflinux-installer-tui"))),
    };
    let (sender, receiver) = mpsc::channel();
    let mut app = App::new(sender);
    if first {
        app.wizard = Wizard::first_boot();
    }
    ratatui::run(|terminal| -> io::Result<()> {
        terminal.draw(|frame| app.draw(frame))?;
        if !first {
            app.refresh();
            app.probe();
        }
        let sender = app.sender.clone();
        std::thread::spawn(move || {
            zones::all();
            let _ = sender.send(Update::Ready);
        });
        loop {
            let appended = app.new_logs.swap(0, Ordering::Acquire);
            if app.log_scroll > 0 {
                app.log_scroll = app.log_scroll.saturating_add(appended);
            }
            let mut dirty = appended != 0;
            for update in receiver.try_iter().take(128) {
                app.update(update);
                dirty = true;
            }
            if app.restart_accepted || (first && app.claim.is_none() && !pending()) {
                break;
            }
            if event::poll(if app.running || app.loading || app.wizard.step == 2 {
                Duration::from_millis(32)
            } else {
                Duration::from_millis(100)
            })? {
                match event::read()? {
                    Input::Key(key) => {
                        if app.key(key) {
                            break;
                        }
                        if std::mem::take(&mut app.setup_ai) {
                            if let Err(e) = assistant::configure(&mut app.wizard)
                                && e.kind() != io::ErrorKind::Interrupted
                            {
                                app.error = e.to_string();
                            }
                            terminal.clear()?;
                        }
                        dirty = true;
                    }
                    Input::Resize(..) => dirty = true,
                    _ => {}
                }
            }
            if dirty {
                terminal.draw(|frame| app.draw(frame))?;
            }
        }
        Ok(())
    })?;
    if app.open_shell && boot_console {
        return Err(Command::new("/bin/ash").arg("-l").exec());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn app() -> App {
        let (sender, _) = mpsc::channel();
        // English snapshots exercise layout independently of the test host.
        let mut app = App::new(sender);
        app.wizard.language = Language::from_code("en");
        app
    }

    fn key(app: &mut App, code: KeyCode) -> bool {
        app.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn drive(path: &str, fingerprint: &str, disabled: bool) -> Disk {
        Disk {
            device: Device {
                path: path.into(),
                model: Some(path.into()),
                size: 20 << 30,
                ..Device::default()
            },
            fingerprint: fingerprint.into(),
            unavailable: disabled.then(|| "Drive is in use".into()),
        }
    }

    #[test]
    fn software_step_has_no_ai_action() {
        let mut a = app();
        a.wizard.step = 5;
        for mode in [Mode::Standard, Mode::FirstBoot] {
            a.wizard.mode = mode;
            let actions = a
                .fields()
                .into_iter()
                .filter_map(|field| match field {
                    Field::Action(name) => Some(name),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(actions, [a.tr(CHECK), a.tr("Back"), a.tr("Next")]);
        }
    }

    #[test]
    fn picker_filters_and_preserves_choices() {
        let mut a = app();
        key(&mut a, KeyCode::Enter);
        for c in "zzz-unknown".chars() {
            key(&mut a, KeyCode::Char(c));
        }
        key(&mut a, KeyCode::Enter);
        assert!(a.picker.as_ref().unwrap().selected().is_none());
        assert!(!key(&mut a, KeyCode::Esc));
        assert_eq!(a.wizard.language.code, "en");
        a.wizard.step = 1;
        for (focus, query) in [(0, "de_de"), (1, "cz:qwerty")] {
            a.focus = focus;
            key(&mut a, KeyCode::Enter);
            for c in query.chars() {
                key(&mut a, KeyCode::Char(c));
            }
            key(&mut a, KeyCode::Enter);
        }
        a.wizard.select(Kind::Display, "fr_FR.UTF-8");
        assert_eq!(a.wizard.region, "de_DE.UTF-8");
        assert_eq!(a.wizard.keyboard_variant, "qwerty");
        assert_eq!(a.wizard.keyboard, "cz");
    }
    #[test]
    fn oem_and_first_boot_do_not_expose_each_others_pages() {
        let mut a = app();
        a.focus = 3;
        key(&mut a, KeyCode::Enter);
        assert_eq!(a.wizard.mode, Mode::Oem);
        assert_eq!(a.wizard.step, 3);
        a.back();
        assert_eq!(a.wizard.step, 0);
        a.wizard.mode = Mode::FirstBoot;
        assert!(
            a.fields()
                .iter()
                .all(|field| !matches!(field, Field::Action(label) if label=="Open Live Shell"))
        );
        a.wizard.step = 3;
        assert!(
            a.fields()
                .iter()
                .all(|field| !matches!(field, Field::Drives))
        );
        a.wizard.step = 6;
        assert!(
            a.fields()
                .iter()
                .all(|field| !matches!(field, Field::Choice(..)))
        );
    }

    #[test]
    fn welcome_choices_have_distinct_outcomes() {
        let mut install = app();
        key(&mut install, KeyCode::Enter);
        for c in "cs_cz".chars() {
            key(&mut install, KeyCode::Char(c));
        }
        key(&mut install, KeyCode::Enter);
        assert_eq!(install.wizard.language.code, "cs");
        key(&mut install, KeyCode::Down);
        key(&mut install, KeyCode::Down);
        assert!(!key(&mut install, KeyCode::Enter));
        assert_eq!(install.wizard.step, 1);
        assert!(!install.open_shell);

        let mut shell = app();
        key(&mut shell, KeyCode::Down);
        assert!(key(&mut shell, KeyCode::Enter));
        assert!(shell.open_shell);
        assert_eq!(shell.wizard.step, 0);

        let mut escape = app();
        assert!(key(&mut escape, KeyCode::Esc));
        assert!(!escape.open_shell);
    }

    #[test]
    fn drive_focus_is_separate_from_selection_and_refresh_checks_identity() {
        let mut app = app();
        app.wizard.step = 3;
        app.wizard.discovery.disks =
            vec![drive("/dev/vda", "a", false), drive("/dev/vdb", "b", true)];
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Right);
        assert_eq!(app.wizard.selected_disk().unwrap().device.path, "/dev/vda");
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.error, "Drive is in use");
        assert_eq!(app.wizard.selected_disk().unwrap().device.path, "/dev/vda");
        let mut discovery = app.wizard.discovery.clone();
        discovery.disks.remove(0);
        app.update(Update::Disks(Ok(discovery)));
        assert!(app.wizard.selected_disk().is_none());
        assert_eq!(app.drive_cursor, 0);
    }

    #[test]
    fn a_drive_page_opens_on_a_drive_that_can_be_chosen() {
        let mut app = app();
        app.wizard.step = 3;
        // How a machine reached from USB looks: the media itself is listed, first,
        // and it can never be the destination.
        let mut discovery = app.wizard.discovery.clone();
        discovery.arch = "x86_64".into();
        discovery.mode = "uefi".into();
        discovery.disks = vec![
            drive("/dev/sda", "media", true),
            drive("/dev/vda", "disk", false),
        ];
        app.update(Update::Disks(Ok(discovery)));
        assert_eq!(app.drive_cursor, 1);
        assert!(!key(&mut app, KeyCode::Enter));
        assert_eq!(app.wizard.selected_disk().unwrap().device.path, "/dev/vda");
        app.next();
        assert_eq!((app.wizard.step, app.error.as_str()), (4, ""));
    }

    #[test]
    fn the_keys_the_boot_test_presses_reach_the_screens_it_asks_for() {
        // The boot test drives a wizard it cannot see, so its waits ask for the page
        // a key opens rather than for a count of keys. That holds only while every
        // page says the word the test listens for, so the keystrokes and the words
        // are kept together here, in the order scripts/vm-test.py sends them.
        let mut app = app();
        let mut discovery = app.wizard.discovery.clone();
        discovery.arch = "x86_64".into();
        discovery.mode = "uefi".into();
        discovery.disks = vec![
            drive("/dev/sda", "media", true),
            drive("/dev/vda", "disk", false),
        ];
        app.update(Update::Disks(Ok(discovery)));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut shows = |app: &mut App, words: &str| {
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(screen.contains(words), "no {words:?} in:\n{screen}");
        };
        let advance =
            |app: &mut App| app.key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));

        shows(&mut app, "Open Live Shell");
        advance(&mut app);
        shows(&mut app, "Keyboard layout");
        advance(&mut app);
        shows(&mut app, "Find a city or time zone");
        advance(&mut app);
        shows(&mut app, "/dev/vda");
        key(&mut app, KeyCode::Enter);
        shows(&mut app, "[x]");
        advance(&mut app);
        shows(&mut app, "Your name");
        for value in [
            "Alice",
            "alice",
            "uflinux-text",
            "uflinux-test-password",
            "uflinux-test-password",
        ] {
            key(&mut app, KeyCode::Enter);
            // One key to clear, because the computer name opens with a suggestion and
            // what is typed would otherwise land after it.
            app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            for character in value.chars() {
                key(&mut app, KeyCode::Char(character));
            }
            key(&mut app, KeyCode::Tab);
        }
        assert_eq!(
            (
                app.wizard.account.name.as_str(),
                app.wizard.account.user.as_str(),
                app.wizard.account.hostname.as_str()
            ),
            ("Alice", "alice", "uflinux-text"),
            "Tab should move one field on, and Ctrl-U should replace a suggestion"
        );
        advance(&mut app);
        shows(&mut app, "Selected suites");
        shows(&mut app, "Photography & Design");
        shows(&mut app, "VectorCraft");
        assert!(app.wizard.suites.is_empty());
        app.wizard.software.connected = true;
        key(&mut app, KeyCode::Char(' '));
        assert!(app.wizard.suites.contains("photography-design"));
        key(&mut app, KeyCode::Enter);
        assert!(app.wizard.suites.is_empty());
        advance(&mut app);
        app.update(Update::Network(Software::default()));
        shows(&mut app, "Review disk changes");
        key(&mut app, KeyCode::Tab);
        shows(&mut app, "I understand the listed disk changes");
        key(&mut app, KeyCode::Char(' '));
        advance(&mut app);
        assert_eq!(
            (app.wizard.step, app.running, app.error.as_str()),
            (7, true, "")
        );
        assert_eq!(app.phase, "Preparing storage");
    }

    #[test]
    fn a_suggested_value_is_replaced_rather_than_extended() {
        // The wizard suggests a computer name. Typing lands after what is there, as it
        // does at a shell line, so the way to answer the suggestion with something else
        // has to be one key and not a backspace for every character of it.
        let mut app = app();
        app.wizard.step = 4;
        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Tab);
        assert_eq!(app.focus, 2);
        key(&mut app, KeyCode::Enter);
        assert!(app.editing);
        key(&mut app, KeyCode::Char('x'));
        assert_eq!(app.wizard.account.hostname, "uflinuxx");
        app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.wizard.account.hostname, "");
        for character in "desk".chars() {
            key(&mut app, KeyCode::Char(character));
        }
        assert_eq!(app.wizard.account.hostname, "desk");
    }

    #[test]
    fn arrow_navigation_changes_only_the_focused_control() {
        let mut app = app();
        app.wizard.step = 2;
        key(&mut app, KeyCode::Enter);
        for character in "New York".chars() {
            key(&mut app, KeyCode::Char(character));
        }
        key(&mut app, KeyCode::Down);
        assert!(!app.editing);
        assert_eq!(app.query, "New York");
        assert_eq!(app.focus, 1);
    }

    #[test]
    fn serial_console_can_read_the_end_of_a_long_bootloader_error() {
        let mut app = app();
        app.wizard.step = 7;
        app.logs
            .lock()
            .unwrap()
            .push_back(format!("grub-install: {}PReP is not empty", "x".repeat(90)));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut draw = |app: &mut App| {
            terminal.draw(|frame| app.draw(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        assert!(draw(&mut app).contains("grub-install:"));
        for _ in 0..15 {
            assert!(!key(&mut app, KeyCode::Right));
        }
        assert!(draw(&mut app).contains("PReP is not empty"));
        assert!(!key(&mut app, KeyCode::Home));
        assert!(draw(&mut app).contains("grub-install:"));
    }

    #[test]
    fn progress_renders_logs_without_an_action_and_keeps_completion_actions_visible() {
        let mut app = app();
        app.wizard.step = 7;
        app.running = true;
        app.update(Update::Phase(Event {
            version: VERSION,
            event: "progress".into(),
            message: String::new(),
            progress: Some(Progress {
                percent: 42,
                stage: 1,
                ..Default::default()
            }),
        }));
        app.logs
            .lock()
            .unwrap()
            .push_back("Writing boot files".into());
        let mut terminal = Terminal::new(TestBackend::new(54, 15)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen = |terminal: &Terminal<TestBackend>| {
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(screen(&terminal).contains("Writing boot files"));
        assert!(screen(&terminal).contains("42%"));
        assert!(!screen(&terminal).contains("Installation details"));
        app.update(Update::Finished(Ok(())));
        terminal.draw(|frame| app.draw(frame)).unwrap();
        assert!(screen(&terminal).contains("100%"));
        let percent = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .find(|cell| cell.symbol() == "%")
            .unwrap();
        assert_eq!(percent.bg, Color::Reset);
        assert!(screen(&terminal).contains("Restart now"));
        assert!(screen(&terminal).contains("Writing boot files"));
    }

    #[test]
    fn restart_requires_live_marker_and_checks_exit_status() {
        let marker = std::env::current_exe().unwrap();
        assert!(restart_live_session(&marker, "/bin/true").is_ok());
        assert!(restart_live_session(&marker, "/bin/false").is_err());
        assert!(restart_live_session(&marker.join("missing"), "/bin/true").is_err());

        let mut app = app();
        app.restarting = true;
        app.update(Update::Restarted(Err("command failed".into())));
        assert!(!app.restarting);
        assert!(!app.restart_accepted);
        assert!(app.error.contains("command failed"));
    }

    #[test]
    fn software_suites_are_reachable_in_a_narrow_terminal() {
        let mut app = app();
        app.wizard.step = 5;
        app.wizard.discovery.arch = "x86_64".into();
        let mut terminal = Terminal::new(TestBackend::new(44, 16)).unwrap();
        for (focus, words) in [
            (2, "OBS Studio"),
            (7, "Gaming · ≈ 1536 MiB"),
            (8, "Virtualization"),
        ] {
            while app.focus < focus {
                key(&mut app, KeyCode::Down);
            }
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(screen.contains(words), "{words:?} missing in:\n{screen}");
            assert!(!screen.contains("Flatpak"));
        }
    }

    #[test]
    fn czech_storage_and_disk_warning_fit_terminal_layouts() {
        let language = Language::from_code("cs");
        if language.catalog("uflinux-installer").is_none() {
            return;
        }
        let mut app = app();
        app.wizard.language = language;
        for width in [64, 80] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            for (step, text) in [
                (3, "Smazat disk a instalovat"),
                (6, "Všechna data na vybraném disku budou smazána."),
            ] {
                app.wizard.step = step;
                terminal.draw(|frame| app.draw(frame)).unwrap();
                let screen: String = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect();
                assert!(screen.contains(text), "{text:?} missing at width {width}");
                if step == 6 {
                    assert!(screen.contains("Kontrola voleb"));
                }
            }
        }
    }

    #[test]
    fn cards_adapt_and_keep_the_focused_drive_visible() {
        let mut app = app();
        app.wizard.step = 3;
        app.wizard.discovery.disks = vec![
            drive("/dev/vda", "a", false),
            drive("/dev/vdb", "b", false),
            drive("/dev/vdc", "c", true),
        ];
        for (width, height, columns) in [(80, 24, 1), (114, 34, 2), (36, 15, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            app.drive_cursor = 2;
            terminal.draw(|frame| app.draw(frame)).unwrap();
            assert_eq!(app.drive_columns, columns);
            let surface = terminal.backend().buffer();
            let text = surface
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(text.starts_with("UFlinux"));
            assert!(text.contains("[-] [=] /dev/vdc"));
        }
    }
}

const fn mark(s: &str) -> &str {
    s
}
