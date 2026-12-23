//! Each exported controller has a private socket to the existing system helper.
//! The broker owns the kernel descriptor and validates all gamepad codes.
use gio::prelude::*;
use glib::variant::ToVariant;
use serde_json::{Value, json};
use settings_core::{SYSTEM_NAME, SYSTEM_PATH, haptics::*};
use std::{
    collections::BTreeMap,
    io,
    os::{fd::FromRawFd, unix::net::UnixDatagram},
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    members: Vec<(String, Vec<Feature>)>,
    rumble: bool,
    pub link: Option<Link>,
}
impl Layout {
    // Keep an absent member's slots until the entire endpoint is retired.
    pub fn reconcile(&mut self, devices: &[Device]) {
        for d in devices {
            let sensors = d.inputs.iter().filter(|f| f.sensor()).cloned().collect();
            if let Some((_, existing)) = self.members.iter_mut().find(|(id, _)| id == &d.id) {
                *existing = sensors;
            } else {
                self.members.push((d.id.clone(), sensors));
            }
            self.rumble |= d.outputs.iter().any(|f| d.output_map(f).linked);
        }
    }
    pub fn physical(link: Link) -> Self {
        Self {
            rumble: link.mirror,
            link: Some(link),
            ..Default::default()
        }
    }
    fn counts(&self) -> (usize, usize) {
        if let Some(link) = &self.link {
            let buttons = link.routes.iter().filter(|r| r.button()).count();
            return (link.routes.len() - buttons, buttons);
        }
        self.members
            .iter()
            .flat_map(|(_, fs)| fs)
            .fold((0, 0), |(axes, buttons), f| {
                if f.button() {
                    (axes, buttons + 1)
                } else {
                    (axes + 1, buttons)
                }
            })
    }
    pub fn supported(&self) -> bool {
        let (a, b) = self.counts();
        a <= 8 && b <= 16 && (a + b > 0 || self.rumble)
    }
    fn frame(
        &self,
        endpoint: &str,
        state: &State,
        samples: &Samples,
        latches: &mut crate::gamepad::Latches,
    ) -> Vec<u8> {
        if let Some(link) = &self.link {
            let mut axes = Vec::new();
            let mut buttons = 0u16;
            let mut bit = 0;
            for r in &link.routes {
                let d = state.devices.iter().find(|d| d.id == r.id);
                let v = latches.map(r, reading(d, samples, &r.feature));
                if r.button() {
                    buttons |= v << bit;
                    bit += 1;
                } else {
                    axes.push(v)
                }
            }
            return json!({"op":"input","axes":axes,"buttons":buttons})
                .to_string()
                .into_bytes();
        }
        let mut axes = Vec::new();
        let mut buttons = 0u16;
        let mut bit = 0;
        for (id, features) in &self.members {
            let d = state
                .devices
                .iter()
                .find(|d| &d.id == id && d.endpoint() == endpoint);
            for f in features {
                let val = reading(d, samples, &f.key()).unwrap_or(0.);
                if f.button() {
                    if val >= 0.5 && bit < 16 {
                        buttons |= 1 << bit;
                    }
                    bit += 1;
                } else {
                    axes.push((val * 65535.).round() as u16);
                }
            }
        }
        json!({"op":"input","axes":axes,"buttons":buttons})
            .to_string()
            .into_bytes()
    }
}
fn reading(d: Option<&Device>, samples: &Samples, key: &str) -> Option<f64> {
    let d = d?;
    let f = d.inputs.iter().find(|f| f.key() == key)?;
    let raw = *samples.get(&d.id)?.get(key)?;
    let (lo, hi) = (f64::from(f.min), f64::from(f.max));
    if hi <= lo {
        return None;
    }
    let m = d.profile.inputs.get(key).cloned().unwrap_or_default();
    let normalized = (f64::from(raw) - lo) / (hi - lo);
    let calibrated = ((normalized * 100. - f64::from(m.low))
        / f64::from(m.high.saturating_sub(m.low).max(1)))
    .clamp(0., 1.);
    Some(if m.invert {
        1. - calibrated
    } else {
        calibrated
    })
}
#[derive(Debug)]
pub enum Event {
    Ready,
    Rumble(u16, std::time::Instant),
    Unavailable,
}
pub type Notice = (String, u64, Event);

fn connect(layout: &Layout) -> Option<UnixDatagram> {
    let mut fds = [-1; 2];
    // SAFETY: socketpair initializes both file descriptors on success. Each
    // descriptor is transferred exactly once. send/recv preserve packet boundaries.
    let (a, b) = unsafe {
        if libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        ) != 0
        {
            return None;
        }
        (
            UnixDatagram::from_raw_fd(fds[0]),
            UnixDatagram::from_raw_fd(fds[1]),
        )
    };
    let fdl = gio::UnixFDList::new();
    let handle = glib::variant::Handle(fdl.append(b).ok()?);
    let system = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()?;
    system
        .call_with_unix_fd_list_sync(
            Some(SYSTEM_NAME),
            SYSTEM_PATH,
            SYSTEM_NAME,
            "OpenHaptics",
            Some(&(handle,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            10_000,
            Some(&fdl),
            gio::Cancellable::NONE,
        )
        .ok()?;
    drop(fdl);
    a.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let (axes, buttons) = layout.counts();
    a.send(
        json!({"op":"create","axes":axes,"buttons":buttons,"rumble":layout.rumble})
            .to_string()
            .as_bytes(),
    )
    .ok()?;
    let mut buf = [0; 1024];
    let len = a.recv(&mut buf).ok()?;
    if serde_json::from_slice::<Value>(&buf[..len]).ok()?["op"] != "ready" {
        return None;
    }
    if let Some(link) = &layout.link {
        let codes = |button| {
            link.routes
                .iter()
                .filter(|r| r.button() == button)
                .map(|r| r.code)
                .collect::<Vec<_>>()
        };
        let msg = json!({"op":"link","input":link.input,"mirror":link.mirror,"axes":codes(false),"buttons":codes(true)});
        a.send(msg.to_string().as_bytes()).ok()?;
        let n = a.recv(&mut buf).ok()?;
        if serde_json::from_slice::<Value>(&buf[..n]).ok()?["op"] != "linked" {
            return None;
        }
    }
    a.set_nonblocking(true).ok()?;
    Some(a)
}
pub struct Controller {
    pub layout: Layout,
    pub token: u64,
    task: JoinHandle<()>,
    frames: mpsc::Sender<Vec<u8>>,
    latches: crate::gamepad::Latches,
    last: Vec<u8>,
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Controller {
    pub fn open(id: String, layout: Layout, token: u64, network: mpsc::Sender<Notice>) -> Self {
        let (frames, mut rx) = mpsc::channel::<Vec<u8>>(64);
        let params = layout.clone();
        let physical = params.link.is_some();
        let task = tokio::spawn(async move {
            let notify = |event| network.send((id.clone(), token, event));
            let run = async {
                let std = tokio::task::spawn_blocking(move || connect(&params))
                    .await
                    .ok()
                    .flatten()
                    .ok_or(io::ErrorKind::NotConnected)?;
                let socket = tokio::net::UnixDatagram::from_std(std)?;
                let _ = notify(Event::Ready).await;
                let mut buf = [0; 1024];
                loop {
                    tokio::select! {
                        value=rx.recv()=>{
                            let Some(frame)=value else{break};
                            socket.send(&frame).await?;
                        }
                        value=socket.recv(&mut buf)=>{
                            let n=value?;
                            if n==0 {break}
                            let v:Value=serde_json::from_slice(&buf[..n])?;
                            if v["op"]!="rumble" {break}
                            if physical && v["source"]!="gamepad" {continue}
                            let intensity=v["strong"].as_u64().unwrap_or(0).max(v["weak"].as_u64().unwrap_or(0));
                            let deadline=std::time::Instant::now()+Duration::from_millis(v["duration_ms"].as_u64().unwrap_or(0).min(5000));
                            if notify(Event::Rumble(intensity.min(65535) as u16,deadline)).await.is_err(){break}
                        }
                    }
                }
                io::Result::Ok(())
            };
            let _ = run.await;
            let _ = notify(Event::Unavailable).await;
        });
        Self {
            layout,
            token,
            task,
            frames,
            latches: Default::default(),
            last: vec![],
        }
    }
    pub fn sync(&mut self, endpoint: &str, state: &State, samples: &Samples) -> bool {
        if self.layout.counts() == (0, 0) {
            return true;
        }
        let packet = self
            .layout
            .frame(endpoint, state, samples, &mut self.latches);
        if packet == self.last {
            return true;
        }
        if self.frames.try_send(packet.clone()).is_err() {
            return false;
        }
        self.last = packet;
        true
    }
}
pub type Controllers = BTreeMap<String, Controller>;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_survive_missing_member() {
        let device = |id: &str| Device {
            id: id.into(),
            inputs: vec![
                Feature {
                    index: 0,
                    kind: "Pressure".into(),
                    max: 100,
                    ..Default::default()
                },
                Feature {
                    index: 1,
                    kind: "Button".into(),
                    max: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut l = Layout::default();
        let mut state = State {
            devices: vec![device("a"), device("b")],
            ..Default::default()
        };
        l.reconcile(&state.devices);
        let samples: Samples =
            serde_json::from_value(json!({"a":{"1:Button":1},"b":{"0:Pressure":100,"1:Button":1}}))
                .unwrap();
        state.devices.remove(0);
        l.reconcile(&state.devices);
        assert_eq!(l.counts(), (2, 2));
        let v: Value =
            serde_json::from_slice(&l.frame("b", &state, &samples, &mut Default::default()))
                .unwrap();
        assert_eq!(v, json!({"op":"input","axes":[0,65535],"buttons":2}));
        state.devices[0].profile.group = Some("elsewhere".into());
        let v: Value =
            serde_json::from_slice(&l.frame("b", &state, &samples, &mut Default::default()))
                .unwrap();
        assert_eq!(v, json!({"op":"input","axes":[0,0],"buttons":0}));
    }
}
