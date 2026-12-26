//! One worker per unlocked local desktop. No discovery, radio activation,
//! server listener or actuator restore on process startup.
mod controller;
mod gamepad;
mod motion;
mod server;
use haptics_hardware as hw;
use hw::{Event, Request as Req};
use motion::{Motion, Result, device_id};
use serde::{Deserialize, Serialize};
use settings_core::{files, haptics::*};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
fn hmark(text: &'static str) -> &'static str {
    text
}
const PHYSICAL: &str = "physical-gamepad";
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    groups: BTreeMap<String, Group>,
    profiles: BTreeMap<String, (String, Profile)>,
}
fn preferences() -> std::path::PathBuf {
    files::config_dir().join("haptics.json")
}
struct Engine {
    state: State,
    samples: Samples,
    saved: Preferences,
    candidates: BTreeMap<String, hw::Candidate>,
    // Retry only once-approved BLE peers, never ports that could now be
    // occupied by unrelated devices. A manual disconnect clears consent.
    retry: BTreeMap<String, (hw::Candidate, Instant)>,
    motion: Motion,
    commands: mpsc::UnboundedSender<Req>,
    pads: controller::Controllers,
    pad_events: mpsc::Sender<controller::Notice>,
    server: Option<server::Server>,
    network: mpsc::Sender<server::Event>,
    serial: u64,
    idle: Instant,
    scan_deadline: Option<Instant>,
}
fn label(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(80).collect()
}
fn device(info: hw::DeviceInfo) -> Device {
    let outputs = info
        .outputs
        .into_iter()
        .map(|f| Feature {
            index: f.feature_index,
            kind: f.kind,
            label: label(&f.description),
            min: f.min,
            max: f.max,
            duration: f.duration_ms,
        })
        .collect();
    let inputs = info
        .inputs
        .into_iter()
        .map(|f| Feature {
            index: f.feature_index,
            kind: f.kind,
            label: label(&f.description),
            min: f.min,
            max: f.max,
            duration: None,
        })
        .collect();
    Device {
        id: info.id.id,
        generation: info.id.generation,
        path: info.candidate.address,
        name: label(&info.name),
        outputs,
        inputs,
        ..Default::default()
    }
}
fn profile_valid(d: &Device, p: &Profile, groups: &BTreeMap<String, Group>) -> bool {
    p.group.as_ref().is_none_or(|g| groups.contains_key(g))
        && p.outputs
            .iter()
            .all(|(key, m)| m.valid() && d.outputs.iter().any(|f| f.key() == *key))
        && p.inputs
            .iter()
            .all(|(key, m)| m.valid() && d.inputs.iter().any(|f| f.sensor() && f.key() == *key))
}
impl Engine {
    fn new(
        commands: mpsc::UnboundedSender<Req>,
        pad_events: mpsc::Sender<controller::Notice>,
        network: mpsc::Sender<server::Event>,
        mut saved: Preferences,
    ) -> Self {
        saved.groups.retain(|name, g| valid_group(name, g));
        // Exports are session grants. Never restore evdev or a listener.
        for g in saved.groups.values_mut() {
            g.controller = false
        }
        for (_, profile) in saved.profiles.values_mut() {
            profile.controller = false
        }
        Self {
            state: State {
                groups: saved.groups.clone(),
                ..State::default()
            },
            saved,
            commands,
            network,
            pad_events,
            server: None,
            samples: Samples::default(),
            candidates: BTreeMap::new(),
            retry: BTreeMap::new(),
            motion: Motion::default(),
            pads: Default::default(),
            serial: 0,
            idle: Instant::now(),
            scan_deadline: None,
        }
    }
    fn save(&mut self) -> Result<()> {
        self.saved.groups = self.state.groups.clone();
        for d in &self.state.devices {
            self.saved
                .profiles
                .insert(d.id.clone(), (d.name.clone(), d.profile.clone()));
        }
        files::save_json(&preferences(), &self.saved, 0o600)
            .map_err(|_| hmark("Invalid device configuration").into())
    }
    fn send(&self, r: Req) {
        let _ = self.commands.send(r);
    }
    fn retire(&mut self, id: &str) {
        self.pads.remove(id);
        self.state.controllers.retain(|p| p != id);
    }
    fn reconcile(&mut self) {
        let mut active = BTreeMap::<String, Vec<Device>>::new();
        for d in &self.state.devices {
            if d.profile
                .group
                .as_ref()
                .and_then(|n| self.state.groups.get(n))
                .map_or(d.profile.controller, |g| g.controller)
            {
                active.entry(d.endpoint()).or_default().push(d.clone());
            }
        }
        let mut next = BTreeMap::<String, controller::Layout>::new();
        for (id, members) in active {
            let mut l = self
                .pads
                .get(&id)
                .map(|p| p.layout.clone())
                .unwrap_or_default();
            l.reconcile(&members);
            next.insert(id, l);
        }
        if let Some(link) = &self.state.link {
            next.insert(PHYSICAL.into(), controller::Layout::physical(link.clone()));
        }
        let old = self.pads.keys().cloned().collect::<Vec<_>>();
        for id in old {
            if next.get(&id) != self.pads.get(&id).map(|p| &p.layout) {
                self.retire(&id);
            }
        }
        for (id, layout) in next {
            if self.pads.contains_key(&id) {
                continue;
            }
            if !layout.supported() {
                self.state.error = Some(hmark("Unsupported controller layout").into());
                continue;
            }
            self.serial += 1;
            self.pads.insert(
                id.clone(),
                controller::Controller::open(id, layout, self.serial, self.pad_events.clone()),
            );
        }
    }
    fn refresh(&mut self) {
        if let Some(server) = &self.server {
            server.update(&self.state, &self.samples)
        }
        for (id, p) in &mut self.pads {
            if !p.sync(id, &self.state, &self.samples) {
                self.state.error = Some(hmark("Controller input queue full").into());
            }
        }
    }
    fn stop(&mut self, target: Option<&str>) {
        for d in &self.state.devices {
            if target.is_none_or(|id| id == d.id || id == d.endpoint()) {
                let cmd = self.motion.stop(d);
                let _ = self.commands.send(cmd);
            }
        }
    }
    fn clear_client(&mut self) {
        self.state.client = None;
        self.state.approved = false;
        self.state.token = 0;
    }
    fn close_server(&mut self) {
        self.server = None;
        self.state.server = false;
        self.clear_client();
    }
    fn disconnected(&mut self, id: &str) {
        self.state.pending.retain(|p| p != id);
        self.samples.remove(id);
        if let Some(i) = self.state.devices.iter().position(|d| d.id == id) {
            let d = self.state.devices.remove(i);
            self.motion.forget(&device_id(&d));
            if !self.state.visible() {
                self.close_server();
                self.state.link = None;
                self.state.pads.clear();
                self.idle = Instant::now();
            }
        }
        if let Some((_, next)) = self.retry.get_mut(id) {
            *next = Instant::now() + Duration::from_secs(5)
        }
        self.reconcile();
    }
    fn on_event(&mut self, event: Event) {
        match event {
            Event::Connected(info) => {
                let candidate = info.candidate.clone();
                let mut d = device(info);
                if !self.state.pending.contains(&d.id) {
                    self.send(Req::Disconnect(d.id));
                    return;
                }
                self.state.pending.retain(|p| p != &d.id);
                if let Some((name, p)) = self.saved.profiles.get(&d.id)
                    && name == &d.name
                    && profile_valid(&d, p, &self.state.groups)
                {
                    d.profile = p.clone();
                }
                if candidate.transport == hw::Transport::Ble {
                    self.retry.insert(d.id.clone(), (candidate, Instant::now()));
                }
                self.state.candidates.retain(|p| p.id != d.id);
                self.state.pads = gamepad::gamepads();
                self.state.devices.push(d);
                self.state.error = None;
                self.reconcile();
            }
            Event::Disconnected(id) => self.disconnected(&id),
            Event::Discovered(c) => {
                if self.state.devices.iter().any(|d| d.id == c.id) || self.candidates.len() >= 64 {
                    return;
                }
                if !self.candidates.contains_key(&c.id) {
                    self.state.candidates.push(Candidate {
                        id: c.id.clone(),
                        name: label(&c.name),
                        serial: c.transport == hw::Transport::Serial,
                    });
                }
                self.candidates.insert(c.id.clone(), c);
            }
            Event::Scanning(_, active) => {
                self.state.scanning = active;
                if !active {
                    self.scan_deadline = None;
                    self.idle = Instant::now();
                }
            }
            Event::Error { .. } => {
                self.state.error = Some(hmark("Device communication failed").into())
            }
            Event::Input {
                device,
                feature_index,
                kind,
                values,
            } => {
                let Some(d) = self
                    .state
                    .devices
                    .iter_mut()
                    .find(|d| device_id(d) == device)
                else {
                    return;
                };
                let Some(f) = d
                    .inputs
                    .iter()
                    .find(|f| f.index == feature_index && f.kind == kind)
                else {
                    return;
                };
                if let Some(&v) = values.first().filter(|v| f.min <= **v && **v <= f.max) {
                    if kind == "Battery" && (0..=100).contains(&v) {
                        d.battery = Some(v as u8)
                    }
                    let previous = self
                        .samples
                        .entry(d.id.clone())
                        .or_default()
                        .insert(f.key(), v);
                    // A change of a vendor mode is observable even when the
                    // physical button itself is not. Never infer a press from
                    // battery, connection state or a timer. Leave a live PC
                    // command in charge, including a running gamepad effect.
                    let press = kind == "Button" && v > 0 && previous.is_none_or(|old| old == 0);
                    if (kind == "TouchMode" || press)
                        && !self.motion.active(&device, Instant::now())
                    {
                        if d.inputs.iter().any(|f| f.kind == "TouchMode") {
                            let _ = self.commands.send(Req::SuppressPreset(device));
                        } else if press && d.outputs.iter().any(|o| o.kind == "Vibrate") {
                            let _ = self.commands.send(Req::Stop(device));
                        }
                    }
                }
            }
            Event::ShutdownComplete => {}
        }
    }
    fn request(&mut self, req: Command) -> Result<()> {
        use Command::*;
        let now = Instant::now();
        self.state.error = None;
        match req {
            Scan { transport } => {
                let t = match transport.as_str() {
                    "ble" => hw::Transport::Ble,
                    "usb" => hw::Transport::Usb,
                    "serial" => hw::Transport::Serial,
                    _ => return Err("Unknown transport".into()),
                };
                self.candidates.clear();
                self.state.candidates.clear();
                self.state.scanning = true;
                self.scan_deadline = Some(now + Duration::from_secs(30));
                self.send(Req::Scan(t));
            }
            Bluetooth { path, name } => {
                let c = hw::Candidate::ble(&path, &name).ok_or("Invalid Bluetooth path")?;
                self.connect(c);
            }
            Connect { id, protocol } => {
                let mut c = self
                    .candidates
                    .get(&id)
                    .ok_or(hmark("Device is no longer available"))?
                    .clone();
                if c.transport == hw::Transport::Serial {
                    if !protocol.as_deref().is_some_and(|p| SERIAL.contains(&p)) {
                        return Err("Choose a serial protocol".into());
                    }
                    c.protocol = protocol;
                }
                self.connect(c);
            }
            Disconnect { id } => self.detach(&id),
            Forget { id } => {
                self.detach(&id);
                self.saved.profiles.remove(&id);
                self.save()?;
            }
            Battery { id } => self.send(Req::ReadBattery(device_id(self.device(&id)?))),
            Group { name, config } => {
                if let Some(g) = config {
                    if !valid_group(&name, &g)
                        || (self.state.groups.len() >= 32 && !self.state.groups.contains_key(&name))
                    {
                        return Err(hmark("Invalid group").into());
                    }
                    self.stop(Some(&group_id(&name)));
                    self.state.groups.insert(name, g);
                } else {
                    self.stop(Some(&group_id(&name)));
                    self.state.groups.remove(&name);
                    for d in &mut self.state.devices {
                        if d.profile.group.as_ref() == Some(&name) {
                            d.profile.group = None;
                        }
                    }
                    for (_, p) in self.saved.profiles.values_mut() {
                        if p.group.as_ref() == Some(&name) {
                            p.group = None;
                        }
                    }
                    if self
                        .state
                        .link
                        .as_ref()
                        .is_some_and(|l| l.group.as_ref() == Some(&name))
                    {
                        self.state.link = None
                    }
                }
                self.reconcile();
                self.save()?;
            }
            Profile { id, profile } => {
                if !profile_valid(self.device(&id)?, &profile, &self.state.groups) {
                    return Err(hmark("Invalid device configuration").into());
                }
                self.stop(Some(&id));
                if let Some(d) = self.state.devices.iter_mut().find(|d| d.id == id) {
                    d.profile = profile;
                }
                self.reconcile();
                self.save()?;
            }
            Set {
                id,
                generation,
                feature,
                value,
                duration_ms,
            } => {
                let d = self.device(&id)?.clone();
                if d.generation != generation {
                    return Err(hmark("Connection has changed").into());
                }
                let f = d
                    .outputs
                    .iter()
                    .find(|f| f.key() == feature)
                    .ok_or("Unavailable output")?;
                let req = self
                    .motion
                    .output(&d, f, f64::from(value) / 100., duration_ms, now)?;
                self.send(req);
            }
            Signal { group, value } => {
                if value > 100 {
                    return Err("Invalid intensity".into());
                }
                let g = self.state.groups.get(&group).ok_or("Unknown group")?;
                for d in self
                    .state
                    .devices
                    .iter()
                    .filter(|d| d.profile.group.as_ref() == Some(&group))
                {
                    for r in self
                        .motion
                        .signal(d, g, f64::from(value) / 100., g.period_ms / 2, now)
                    {
                        let _ = self.commands.send(r);
                    }
                }
            }
            Stop { target } => self.stop(target.as_deref()),
            Gamepads {} => self.state.pads = gamepad::gamepads(),
            Link { config } => {
                if let Some(l) = &config
                    && (!l.valid()
                        || !self
                            .state
                            .pads
                            .iter()
                            .any(|p| p.input == l.input && (!l.mirror || p.rumble))
                        || l.group
                            .as_ref()
                            .is_some_and(|n| !self.state.groups.contains_key(n))
                        || !l.routes.iter().all(|r| {
                            self.state.devices.iter().any(|d| {
                                d.id == r.id
                                    && d.inputs.iter().any(|f| f.sensor() && f.key() == r.feature)
                            })
                        }))
                {
                    return Err(hmark("Invalid gamepad mapping").into());
                }
                if self.state.link.is_some() {
                    self.stop(None)
                }
                self.state.link = config;
                self.reconcile();
            }
            Server { enabled } => {
                if enabled {
                    if !self.state.visible() {
                        return Err(hmark("No haptic device connected").into());
                    }
                    if self.server.is_none() {
                        self.server = Some(
                            server::Server::bind(self.network.clone())
                                .map_err(|_| hmark("Local server unavailable"))?,
                        );
                    }
                    self.state.server = true;
                } else {
                    self.stop(None);
                    self.close_server();
                }
            }
            Approve { token, allow }
                if self.state.token == token && self.state.client.is_some() =>
            {
                if allow {
                    self.state.approved = true;
                } else {
                    // A pending browser has never been allowed to drive the
                    // hardware. Denying it must not cancel an unrelated effect.
                    if self.state.approved {
                        self.stop(None);
                    }
                    self.clear_client();
                }
            }
            _ => return Err("Request expired".into()),
        }
        Ok(())
    }
    fn device(&self, id: &str) -> Result<&Device> {
        self.state
            .devices
            .iter()
            .find(|d| d.id == id)
            .ok_or("Device not connected".into())
    }
    fn connect(&mut self, c: hw::Candidate) {
        if self.state.pending.contains(&c.id) || self.device(&c.id).is_ok() {
            return;
        }
        self.state.pending.push(c.id.clone());
        self.send(Req::Connect(c));
    }
    fn detach(&mut self, id: &str) {
        self.stop(Some(id));
        self.retry.remove(id);
        self.send(Req::Disconnect(id.into()));
        self.disconnected(id);
    }
    fn on_controller(&mut self, (id, token, event): controller::Notice) {
        if !self.pads.get(&id).is_some_and(|c| c.token == token) {
            return;
        }
        match event {
            controller::Event::Ready => self.state.controllers.push(id),
            controller::Event::Unavailable => {
                self.retire(&id);
                if id == PHYSICAL {
                    self.state.link = None;
                    self.stop(None)
                } else {
                    self.stop(Some(&id))
                }
                self.state.error = Some(hmark("Controller unavailable").into());
            }
            controller::Event::Rumble(value, deadline) => self.rumble(&id, value, deadline),
        }
    }
    fn rumble(&mut self, id: &str, value: u16, deadline: Instant) {
        let now = Instant::now();
        let value = if now < deadline { value } else { 0 };
        for d in &self.state.devices {
            let targeted = if id == PHYSICAL {
                self.state
                    .link
                    .as_ref()
                    .is_some_and(|l| l.mirror && (l.group.is_none() || l.group == d.profile.group))
            } else {
                d.endpoint() == id
            };
            if !targeted || !d.outputs.iter().any(|f| d.output_map(f).linked) {
                continue;
            }
            // A rumble envelope always represents intensity, never a seek.
            let mut group = d
                .profile
                .group
                .as_ref()
                .and_then(|g| self.state.groups.get(g))
                .cloned()
                .unwrap_or_default();
            group.position = false;
            for r in self.motion.signal(
                d,
                &group,
                f64::from(value) / 65535.,
                group.period_ms / 2,
                now,
            ) {
                let _ = self.commands.send(r);
            }
            // Bound the command even if the kernel's final zero is delayed.
            self.motion.limit(&device_id(d), deadline);
        }
    }
    fn remote(&mut self, event: server::Event) -> Result<()> {
        if !self.state.server {
            return Ok(());
        }
        match event {
            server::Event::Client { name, token } => {
                // The server has validated the display string. Its approval gate
                // compares the full origin and client label as well as the token.
                self.state.client = Some(name);
                self.state.approved = false;
                self.state.token = token;
            }
            server::Event::Lost { token } if token == self.state.token => {
                if self.state.approved {
                    self.stop(None)
                }
                self.clear_client();
            }
            server::Event::Command { token, request }
                if token == self.state.token
                    && self.state.approved
                    && matches!(
                        request,
                        Command::Set { .. }
                            | Command::Signal { .. }
                            | Command::Stop { .. }
                            | Command::Battery { .. }
                    ) =>
            {
                return self.request(request);
            }
            _ => {}
        }
        Ok(())
    }
    fn tick(&mut self, now: Instant) {
        for r in self.motion.tick(now) {
            self.send(r)
        }
        if self.scan_deadline.is_some_and(|deadline| now >= deadline) {
            self.scan_deadline = None;
            self.send(Req::StopScan);
        }
        let pending = self
            .retry
            .iter()
            .filter(|(id, (_, next))| {
                now >= *next && self.device(id).is_err() && !self.state.pending.contains(id)
            })
            .map(|(_, (c, _))| c.clone())
            .collect::<Vec<_>>();
        for c in pending {
            self.connect(c)
        }
    }
}
fn valid_group(name: &str, g: &Group) -> bool {
    name.trim() == name
        && !name.is_empty()
        && name.len() <= 64
        && !name.chars().any(char::is_control)
        && (400..=60_000).contains(&g.period_ms)
}
fn publish(update: &Update) -> bool {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, update).is_ok()
        && out.write_all(b"\n").is_ok()
        && out.flush().is_ok()
}
#[tokio::main(worker_threads = 2)]
async fn main() {
    // The parent owns the pipe. Close every endpoint if it goes away.
    let (writer, mut requests) = mpsc::channel::<Command>(32);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.len() > settings_core::MAX_REQUEST {
                break;
            }
            let Ok(cmd) = serde_json::from_str::<Command>(&line) else {
                break;
            };
            if writer.blocking_send(cmd).is_err() {
                break;
            }
        }
    });
    let (tx, mut hw) = hw::start();
    let (input, mut pads) = mpsc::channel(64);
    let (net, mut messages) = mpsc::channel(64);
    let mut engine = Engine::new(tx, input, net, files::read_json(&preferences()));
    let mut last = State::default();
    let mut last_samples = Instant::now();
    let mut last_retry = Instant::now();
    loop {
        let moving = engine.motion.running();
        let wait = if moving {
            Duration::from_millis(50)
        } else {
            Duration::from_secs(1)
        };
        let result = tokio::select! {
            cmd=requests.recv()=>match cmd{
                Some(Command::Shutdown{}) | None=>break,
                Some(cmd)=>engine.request(cmd),
            },
            event=hw.recv()=>match event{
                Some(Event::ShutdownComplete)|None=>break,
                Some(e)=>{engine.on_event(e);Ok(())}
            },
            event=pads.recv()=>{if let Some(e)=event{engine.on_controller(e);}Ok(())},
            event=messages.recv()=>{if let Some(e)=event{engine.remote(e)}else{Ok(())}},
            _=tokio::time::sleep(wait)=>Ok(()),
        };
        if let Err(message) = result {
            // Expose localized, stable descriptions rather than raw paths,
            // platform errors or stale transport details to a UI client.
            let error = match message.as_str() {
                "Invalid Bluetooth path" | "Device not connected" | "Request expired" => {
                    hmark("Device is no longer available")
                }
                "Invalid intensity"
                | "Choose a serial protocol"
                | "Invalid output range"
                | "Unknown transport"
                | "Unavailable output" => hmark("Invalid device configuration"),
                "Unknown group" => hmark("Invalid group"),
                _ => &message,
            };
            engine.state.error = Some(error.into())
        }
        let now = Instant::now();
        if last_retry.elapsed() >= wait {
            last_retry = now;
            engine.tick(now);
        }
        if !engine.state.visible()
            && !engine.state.scanning
            && engine.idle.elapsed() > Duration::from_secs(60)
        {
            break;
        }
        engine.refresh();
        if engine.state != last {
            last = engine.state.clone();
            if !publish(&Update::State(last.clone())) {
                break;
            }
        }
        // Throttle private display samples, never throttle the kernel path.
        if last_samples.elapsed() >= Duration::from_millis(100) && !engine.samples.is_empty() {
            last_samples = now;
            if !publish(&Update::Samples(engine.samples.clone())) {
                break;
            }
        }
    }
    engine.close_server();
    engine.pads.clear();
    engine.send(Req::StopAll);
    engine.send(Req::Shutdown);
    let _ = tokio::time::timeout(Duration::from_secs(8), async {
        while let Some(e) = hw.recv().await {
            if matches!(e, Event::ShutdownComplete) {
                break;
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Engine, mpsc::UnboundedReceiver<Req>) {
        let (sender, rx) = mpsc::unbounded_channel();
        let mut saved = Preferences::default();
        for name in ["one", "two"] {
            saved.groups.insert(
                name.into(),
                Group {
                    controller: true,
                    ..Default::default()
                },
            );
        }
        let mut engine = Engine::new(sender, mpsc::channel(8).0, mpsc::channel(8).0, saved);
        for (i, name) in ["one", "two"].into_iter().enumerate() {
            let device = Device {
                id: name.into(),
                generation: i as u64 + 1,
                name: name.into(),
                outputs: vec![Feature {
                    kind: "Vibrate".into(),
                    max: 20,
                    ..Default::default()
                }],
                profile: Profile {
                    group: Some(name.into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            engine.saved.profiles.insert(
                device.id.clone(),
                (device.name.clone(), device.profile.clone()),
            );
            engine.state.devices.push(device);
        }
        (engine, rx)
    }

    #[test]
    fn rumble_fans_out_or_targets_one_group_without_replaying() {
        let (mut e, mut rx) = fixture();
        assert!(!e.state.groups["one"].controller);
        e.rumble(PHYSICAL, 1234, Instant::now() + Duration::from_secs(5));
        assert!(rx.try_recv().is_err());
        let d = &mut e.state.devices[1];
        d.outputs.push(Feature {
            kind: "HwPositionWithDuration".into(),
            index: 1,
            max: 100,
            duration: Some((10, 1000)),
            ..Default::default()
        });
        e.state.link = Some(Link {
            mirror: true,
            ..Default::default()
        });
        e.rumble(PHYSICAL, 32768, Instant::now() + Duration::from_secs(5));
        for (name, kind) in [
            ("one", "Vibrate"),
            ("two", "Vibrate"),
            ("two", "HwPositionWithDuration"),
        ] {
            assert!(
                matches!(rx.try_recv(),Ok(Req::Output(t)) if t.device.id==name && t.kind==kind && (t.value-0.5).abs()<0.001)
            );
        }
        e.state.link.as_mut().unwrap().group = Some("one".into());
        e.rumble(PHYSICAL, 0, Instant::now() + Duration::from_secs(5));
        assert!(matches!(rx.try_recv(),Ok(Req::Stop(id)) if id.id=="one"));
        assert!(rx.try_recv().is_err());
        e.state.link = None;
        e.disconnected("two");
        e.tick(Instant::now() + Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn loss_of_last_peer_revokes_access_and_new_generation_starts_idle() {
        let (mut e, mut rx) = fixture();
        e.state.server = true;
        e.state.client = Some("fixture".into());
        e.state.approved = true;
        e.state.token = 7;
        e.state.devices[1].profile.group = Some("one".into());
        e.request(Command::Signal {
            group: "one".into(),
            value: 40,
        })
        .unwrap();
        assert_eq!(rx.len(), 2);
        while rx.try_recv().is_ok() {}
        e.disconnected("one");
        assert!(e.state.approved && e.state.server && e.state.visible());
        assert!(rx.try_recv().is_err());
        e.disconnected("two");
        assert!(!e.state.server && !e.state.approved && !e.state.visible());
        assert!(e.request(Command::Server { enabled: true }).is_err());
        let candidate = hw::Candidate {
            id: "one".into(),
            name: "one".into(),
            transport: hw::Transport::Ble,
            address: "fixture".into(),
            protocol: None,
        };
        e.state.pending.push(candidate.id.clone());
        e.on_event(Event::Connected(hw::DeviceInfo {
            candidate,
            id: hw::DeviceId {
                id: "one".into(),
                generation: 3,
            },
            name: "one".into(),
            inputs: vec![],
            outputs: vec![hw::OutputInfo {
                feature_index: 0,
                kind: "Vibrate".into(),
                min: 0,
                max: 20,
                duration_ms: None,
                description: "test".into(),
            }],
        }));
        assert!(e.state.visible() && !e.state.server);
        assert_eq!(e.state.devices[0].profile.group.as_deref(), Some("one"));
        assert!(
            e.request(Command::Set {
                id: "one".into(),
                generation: 1,
                feature: "0:Vibrate".into(),
                value: 45,
                duration_ms: 0
            })
            .is_err()
        );
        e.remote(server::Event::Command {
            token: 7,
            request: Command::Signal {
                group: "one".into(),
                value: 99,
            },
        })
        .unwrap();
        e.tick(Instant::now() + Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
        e.request(Command::Signal {
            group: "one".into(),
            value: 20,
        })
        .unwrap();
        assert!(matches!(rx.try_recv(),Ok(Req::Output(t)) if t.device.generation==3));
        e.detach("one");
        assert!(e.retry.is_empty());
    }
    #[test]
    fn pending_web_client_cannot_interrupt_local_output() {
        let (mut e, mut rx) = fixture();
        e.state.server = true;
        let name = format!("https://example.test · {}", "x".repeat(75));
        e.remote(server::Event::Client {
            name: name.clone(),
            token: 22,
        })
        .unwrap();
        assert_eq!(e.state.client.as_ref(), Some(&name));
        assert!(
            e.request(Command::Approve {
                token: 21,
                allow: true
            })
            .is_err()
        );
        assert!(!e.state.approved);
        e.request(Command::Approve {
            token: 22,
            allow: false,
        })
        .unwrap();
        assert!(rx.try_recv().is_err());
        assert!(e.state.client.is_none());
    }

    #[test]
    fn only_a_real_input_on_an_idle_generation_suppresses_a_preset() {
        let (mut e, mut rx) = fixture();
        e.state.devices[0].inputs = vec![
            Feature {
                index: 2,
                kind: "TouchMode".into(),
                max: 5,
                ..Default::default()
            },
            Feature {
                index: 1,
                kind: "Battery".into(),
                max: 100,
                ..Default::default()
            },
        ];
        let event = |kind: &str, generation, value| Event::Input {
            device: hw::DeviceId {
                id: "one".into(),
                generation,
            },
            feature_index: if kind == "Battery" { 1 } else { 2 },
            kind: kind.into(),
            values: vec![value],
        };
        e.on_event(event("Battery", 1, 77));
        e.on_event(event("TouchMode", 2, 3));
        e.on_event(event("TouchMode", 1, 6));
        assert!(rx.try_recv().is_err());
        e.on_event(event("TouchMode", 1, 1));
        assert!(matches!(rx.try_recv(),Ok(Req::SuppressPreset(id)) if id.id=="one"));
        e.tick(Instant::now() + Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
        e.request(Command::Signal {
            group: "one".into(),
            value: 40,
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Req::Output(_))));
        e.on_event(event("TouchMode", 1, 2));
        assert!(rx.try_recv().is_err());
        e.request(Command::Stop {
            target: Some("one".into()),
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Req::Stop(_))));
        e.on_event(event("TouchMode", 1, 2));
        assert!(matches!(rx.try_recv(), Ok(Req::SuppressPreset(_))));
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn rumble_expires_even_without_a_second_packet() {
        let (mut e, mut rx) = fixture();
        let end = Instant::now() + Duration::from_millis(300);
        e.rumble("group:one", 32768, end);
        assert!(matches!(rx.try_recv(), Ok(Req::Output(_))));
        e.tick(end);
        assert!(matches!(rx.try_recv(),Ok(Req::Stop(id)) if id.id=="one"));
        assert!(rx.try_recv().is_err());
    }
}
