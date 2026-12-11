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
    Disks(Result<Discovery, String>),
    Phase(String),
    Finished(Result<(), String>),
    Time(String, String),
    Ready,
    Restarted(Result<(), String>),
}
enum Field {
    Choice(String, Vec<(String, String)>, String),
    Input(String, String, bool),
    Action(String),
    Drives,
    Review,
}

struct App {
    wizard: Wizard,
    focus: usize,
    drive_cursor: usize,
    drive_columns: usize,
    open_shell: bool,
    scroll: Option<usize>,
    editing: bool,
    query: String,
    time: String,
    loading: bool,
    error: String,
    phase: String,
    logs: Arc<Mutex<VecDeque<String>>>,
    new_logs: Arc<AtomicUsize>,
    log_scroll: usize,
    restarting: bool,
    restart_accepted: bool,
    running: bool,
    done: bool,
    sender: mpsc::Sender<Update>,
}

impl App {
    fn new(sender: mpsc::Sender<Update>) -> Self {
        Self {
            wizard: Wizard::default(),
            focus: 0,
            drive_cursor: 0,
            drive_columns: 1,
            open_shell: false,
            scroll: None,
            editing: false,
            query: String::new(),
            time: String::new(),
            loading: false,
            error: String::new(),
            phase: String::new(),
            logs: Default::default(),
            new_logs: Default::default(),
            log_scroll: 0,
            restarting: false,
            restart_accepted: false,
            running: false,
            done: false,
            sender,
        }
    }

    fn tr(&self, key: &str) -> String {
        translate(key, self.wizard.czech)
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
            0 => vec![
                choices(
                    "Language / Jazyk",
                    &[("en", "English"), ("cs", "Čeština")],
                    if w.czech { "cs" } else { "en" },
                ),
                Field::Action(self.tr("Open Live Shell")),
                Field::Action(self.tr("Install UFLinux")),
            ],
            1 => vec![Field::Choice(
                self.tr("Keyboard layout"),
                keyboard_choices(),
                w.keyboard.clone(),
            )],
            2 => vec![choices(
                "Installation source",
                &[
                    ("media", "Signed installation media"),
                    ("online", "Media and Alpine mirrors"),
                ],
                if w.online { "online" } else { "media" },
            )],
            3 => vec![
                input("Find a city or time zone", &self.query, false),
                Field::Choice(
                    self.tr("Time zone"),
                    zones::search(&self.query)
                        .map(|zone| (zone.id.clone(), zone.id.replace('_', " ")))
                        .collect(),
                    w.timezone.clone(),
                ),
            ],
            4 => {
                let mut fields = vec![
                    Field::Drives,
                    choices(
                        "Installation method",
                        &[
                            ("erase", "Erase disk and install UFLinux"),
                            ("prepared", "Use prepared partitions"),
                        ],
                        if w.prepared { "prepared" } else { "erase" },
                    ),
                ];
                if w.prepared {
                    for (root, title, value) in [
                        (true, "Root partition", &w.root),
                        (false, "Boot partition", &w.boot),
                    ] {
                        let partitions = w
                            .selected_disk()
                            .map(|d| w.discovery.partitions(d, root))
                            .unwrap_or_default();
                        fields.push(Field::Choice(
                            self.tr(title),
                            partitions
                                .into_iter()
                                .map(|p| {
                                    (
                                        p.path.clone(),
                                        format!(
                                            "{} · {} · {:.1} GiB",
                                            p.path,
                                            p.fstype.as_deref().unwrap_or(""),
                                            p.size as f64 / 1024_f64.powi(3)
                                        ),
                                    )
                                })
                                .collect(),
                            value.clone(),
                        ));
                    }
                } else {
                    fields.push(choices(
                        "Root filesystem",
                        &[("xfs", "XFS"), ("f2fs", "F2FS")],
                        w.filesystem.name(),
                    ));
                }
                fields.push(Field::Action(self.tr(if self.loading {
                    "Looking for disks…"
                } else {
                    "Refresh drives"
                })));
                fields
            }
            5 => vec![
                input("Your name", &w.account.name, false),
                input("Username", &w.account.user, false),
                input("Computer name", &w.account.hostname, false),
                input("Password", &w.account.password, true),
                input("Repeat password", &w.repeat, true),
            ],
            6 => vec![
                Field::Review,
                choices(
                    "I understand the listed disk changes",
                    &[("no", "No"), ("yes", "Yes")],
                    if w.acknowledgement { "yes" } else { "no" },
                ),
            ],
            7 if self.done => vec![
                Field::Action(self.tr("Restart now")),
                Field::Action(self.tr("Continue live session")),
            ],
            7 => Vec::new(),
            _ => Vec::new(),
        };
        if (1..=6).contains(&w.step) {
            fields.push(Field::Action(self.tr("Back")));
            fields.push(Field::Action(self.tr(if w.step == 6 {
                "Install"
            } else {
                "Next"
            })));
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

    fn page_changed(&mut self) {
        self.focus = 0;
        self.editing = false;
        self.scroll = None;
        self.error.clear();
        if self.wizard.step == 3 {
            self.refresh_time();
        }
    }

    fn next(&mut self) {
        if self.wizard.step < 6 {
            match self.wizard.next_step() {
                Ok(()) => self.page_changed(),
                Err(e) => self.error = self.tr(&e),
            }
        } else if self.wizard.step == 6 {
            match self.wizard.request() {
                Ok(request) => {
                    self.wizard.account.password.clear();
                    self.wizard.repeat.clear();
                    self.wizard.step = 7;
                    self.page_changed();
                    self.running = true;
                    self.phase = self.tr("Preparing storage");
                    let sender = self.sender.clone();
                    let logs = self.logs.clone();
                    let new_logs = self.new_logs.clone();
                    std::thread::spawn(move || {
                        let status = install(request, |event| {
                            if event.event == "log" {
                                let mut logs = logs.lock().expect("log buffer");
                                if logs.len() >= 500 {
                                    logs.pop_front();
                                }
                                logs.push_back(event.message);
                                new_logs.fetch_add(1, Ordering::Release);
                            } else {
                                let _ = sender.send(Update::Phase(event.message));
                            }
                        });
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
            (0, 0) => w.czech = value == "cs",
            (1, 0) => w.keyboard = value.into(),
            (2, 0) => w.online = value == "online",
            (3, 1) => {
                w.timezone = value.into();
                self.time.clear();
                self.refresh_time();
            }
            (4, 1) => w.prepared = value == "prepared",
            (4, 2) if w.prepared => w.root = value.into(),
            (4, 3) if w.prepared => w.boot = value.into(),
            (4, 2) => {
                w.filesystem = if value == "f2fs" {
                    Filesystem::F2fs
                } else {
                    Filesystem::Xfs
                }
            }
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
            self.wizard.step -= 1;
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
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if self.running || self.restarting {
                self.error = self.tr("Keep your computer powered on until installation finishes.");
            }
            return !(self.running || self.restarting);
        }
        if key.modifiers.contains(KeyModifiers::ALT) && self.wizard.step < 7 {
            if let KeyCode::Char(number) = key.code {
                if let Some(step) = number.to_digit(10).and_then(|n| n.checked_sub(1)) {
                    if step as usize <= self.wizard.reached {
                        self.wizard.step = step as usize;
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
                (3, 0) => &mut self.query,
                (5, 0) => &mut w.account.name,
                (5, 1) => &mut w.account.user,
                (5, 2) => &mut w.account.hostname,
                (5, 3) => &mut w.account.password,
                (5, 4) => &mut w.repeat,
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
                    if w.step == 5 {
                        w.edit(5);
                    }
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && value.chars().count() < 1024 =>
                {
                    value.push(ch);
                    if w.step == 5 {
                        w.edit(5);
                    }
                }
                KeyCode::Backspace => {
                    value.pop();
                    if w.step == 5 {
                        w.edit(5);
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
                    Some(Field::Drives) => self.drive_key(key.code),
                    Some(Field::Input(..)) if activate => self.editing = true,
                    Some(Field::Action(_)) if activate => match (self.wizard.step, self.focus) {
                        (0, 1) => {
                            self.open_shell = true;
                            return true;
                        }
                        (0, 2) => self.next(),
                        (1..=6, i) if i == fields.len() - 2 => self.back(),
                        (1..=6, i) if i == fields.len() - 1 => self.next(),
                        (4, _) => self.refresh(),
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
            Update::Phase(message) => self.phase = self.tr(&message),
            Update::Finished(result) => {
                self.running = false;
                match result {
                    Ok(()) => {
                        self.done = true;
                        self.phase = self.tr("Installation complete");
                    }
                    Err(e) => {
                        self.error = self.tr(&e);
                        self.phase = self.tr("Installation failed. The target may be incomplete.");
                    }
                }
            }
            Update::Time(zone, time) if self.wizard.timezone == zone => self.time = time,
            Update::Time(..) | Update::Ready => {}
            Update::Restarted(result) => {
                self.restarting = false;
                match result {
                    Ok(()) => self.restart_accepted = true,
                    Err(error) => self.error = format!("{} {error}", self.tr("Restart failed.")),
                }
            }
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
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
            let items = STEPS.iter().enumerate().map(|(i, label)| {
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
        let chunks = Layout::vertical([
            Constraint::Length(if area.height < 18 { 1 } else { 2 }),
            Constraint::Min(1),
        ])
        .horizontal_margin(1)
        .vertical_margin(u16::from(area.height >= 18))
        .split(content);
        frame.render_widget(
            Paragraph::new(self.tr(if self.wizard.step == 0 {
                "Welcome to UFLinux"
            } else {
                STEPS[self.wizard.step]
            }))
            .bold()
            .fg(accent),
            chunks[0],
        );
        let mut form = chunks[1];
        if self.wizard.step == 0 {
            self.draw_welcome(frame, form);
            self.draw_footer(frame, rows[2]);
            return;
        }
        if self.wizard.step == 4 {
            let controls = if self.wizard.prepared { 7 } else { 5 };
            let controls = controls.min(form.height / 2);
            let section =
                Layout::vertical([Constraint::Min(1), Constraint::Length(controls)]).split(form);
            self.draw_drives(frame, section[0]);
            form = section[1];
        }
        let mut lines = Vec::new();
        if self.wizard.step == 6 {
            lines.push(Line::from(if self.focus == 0 {
                self.tr("› Review disk changes · ←→ Scroll")
                    .fg(accent)
                    .bold()
            } else {
                self.tr("  Review disk changes").into()
            }));
            if let Ok(rows) = self.wizard.review() {
                lines.extend(
                    rows.into_iter()
                        .map(|(key, value)| ratatui::text::Line::from(format!("{key}  {value}"))),
                );
            }
            lines.push(
                self.tr(if self.wizard.prepared {
                    "Boot files and bootloader sectors may be replaced."
                } else {
                    "All data on the selected disk will be erased."
                })
                .fg(Color::Yellow)
                .into(),
            );
        }
        if self.wizard.step == 7 {
            self.draw_progress(frame, form);
            self.draw_footer(frame, rows[2]);
            return;
        }
        if self.wizard.step == 3 && !self.time.is_empty() {
            lines.push(self.time.clone().into());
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
                        if self.wizard.step == 3 {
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
                    if self.wizard.step == 3 && values.is_empty() {
                        line.push_str(&format!("\n    {}", self.tr("No matching time zones")));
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
                lines.push(if i == self.focus {
                    line.fg(accent).bold().into()
                } else {
                    line.into()
                });
            }
        }
        let offset = self
            .scroll
            .unwrap_or_else(|| focus_row.saturating_sub(form.height.saturating_sub(2) as usize))
            .min(lines.len().saturating_sub(form.height as usize));
        frame.render_widget(
            Paragraph::new(lines).scroll((offset.min(u16::MAX as usize) as u16, 0)),
            form,
        );
        self.draw_footer(frame, rows[2]);
    }

    fn draw_welcome(&self, frame: &mut Frame, area: Rect) {
        let language = if self.wizard.czech {
            "Čeština"
        } else {
            "English"
        };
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
            Paragraph::new(format!("{}  < {language} >", self.tr("Language / Jazyk")))
                .style(language_style),
            choices[0],
        );
        let mut action_area = choices[1];
        action_area.height = action_area.height.min(11);
        let cards = Layout::vertical([Constraint::Fill(1), Constraint::Fill(1)])
            .spacing(u16::from(action_area.height >= 9))
            .split(action_area);
        for (i, (title, description, glyph)) in [
            (
                "Open Live Shell",
                "Use the live system from the command line.",
                "[>_]",
            ),
            (
                "Install UFLinux",
                "Choose how to install UFLinux on this computer.",
                "[==]",
            ),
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
                    "Looking for disks…"
                } else {
                    "No available disks found."
                }))
                .wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        self.drive_columns = if area.width >= 71 { 2 } else { 1 };
        let row_height = if area.height >= 10 {
            5
        } else if area.height >= 8 {
            4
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
                        "{:.1} GiB  {}{}",
                        device.size as f64 / 1024_f64.powi(3),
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
        let sections = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(if self.done { 2 } else { 0 }),
        ])
        .split(area);
        let phase = if self.restarting {
            self.tr("Restarting…")
        } else {
            self.phase.clone()
        };
        frame.render_widget(Paragraph::new(phase).bold(), sections[0]);
        let logs = self.logs.lock().expect("log buffer");
        let height = usize::from(sections[1].height);
        self.log_scroll = self.log_scroll.min(logs.len().saturating_sub(height));
        let end = logs.len().saturating_sub(self.log_scroll);
        let lines: Vec<Line> = logs
            .iter()
            .skip(end.saturating_sub(height))
            .take(height.min(end))
            .map(|line| Line::from(line.as_str()))
            .collect();
        frame.render_widget(Paragraph::new(lines), sections[1]);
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
            frame.render_widget(Paragraph::new(lines), sections[2]);
        }
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let hint = if self.wizard.step == 7 && !self.done {
            self.tr("↑↓ Scroll log")
        } else if self.wizard.step == 7 {
            self.tr("↑↓ Move · Enter/Space Activate · PgUp/PgDn Log")
        } else if self.editing {
            self.tr("Enter Finish editing · ↑↓ Move")
        } else {
            self.tr("↑↓ Move · ←→ Change · Enter/Space Activate")
        };
        let mut lines = vec![Line::from(hint)];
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
        return Err("The live session is required".into());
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

fn main() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "uflinux-installer-tui requires an interactive terminal",
        ));
    }
    ensure_window_size();
    let boot_console = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [arg] if arg == "--boot-console" && Path::new("/run/uflinux-live").is_file() => true,
        _ => return Err(io::Error::other("Usage: uflinux-installer-tui")),
    };
    let (sender, receiver) = mpsc::channel();
    let mut app = App::new(sender);
    ratatui::run(|terminal| -> io::Result<()> {
        terminal.draw(|frame| app.draw(frame))?;
        app.refresh();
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
            if app.restart_accepted {
                break;
            }
            if event::poll(if app.running || app.loading || app.wizard.step == 3 {
                Duration::from_millis(32)
            } else {
                Duration::from_millis(100)
            })? {
                match event::read()? {
                    Input::Key(key) => {
                        if app.key(key) {
                            break;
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
        App::new(sender)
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
    fn welcome_choices_have_distinct_outcomes() {
        let mut install = app();
        key(&mut install, KeyCode::Right);
        assert!(install.wizard.czech);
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
        app.wizard.step = 4;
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
        app.wizard.step = 4;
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
        assert_eq!((app.wizard.step, app.error.as_str()), (5, ""));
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
        shows(&mut app, "Signed installation media");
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
        shows(&mut app, "I understand the listed disk changes");
        key(&mut app, KeyCode::Tab);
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
        app.wizard.step = 5;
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
        key(&mut app, KeyCode::Right);
        assert!(app.wizard.online);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Char(' '));
        assert_eq!(app.wizard.step, 3);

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
    fn progress_renders_logs_without_an_action_and_keeps_completion_actions_visible() {
        let mut app = app();
        app.wizard.step = 7;
        app.running = true;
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
        assert!(!screen(&terminal).contains("Installation details"));
        app.update(Update::Finished(Ok(())));
        terminal.draw(|frame| app.draw(frame)).unwrap();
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
    fn cards_adapt_and_keep_the_focused_drive_visible() {
        let mut app = app();
        app.wizard.step = 4;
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
