//! Loopback-only Buttplug v3/v4 facade for the session's active endpoints.
//! Only the worker owns hardware. Neither device addresses nor application
//! settings can be obtained or modified over the WebSocket.
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use settings_core::haptics::{Command, Feature, PORT, Samples, State};
use std::{
    collections::BTreeMap,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async_with_config,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
        http::{Uri, header::ORIGIN},
        protocol::WebSocketConfig,
    },
};

const LIMIT: usize = 64 * 1024;
const MAX_BATCH: usize = 32;
const APPROVAL_WAIT: Duration = Duration::from_secs(60);
const LABEL_LIMIT: usize = 100;
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

type Socket = WebSocketStream<TcpStream>;
type View = (State, Samples);
type Result<T, E = &'static str> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum Event {
    Client { name: String, token: u64 },
    Lost { token: u64 },
    Command { token: u64, request: Command },
}

pub struct Server {
    states: watch::Sender<View>,
    task: JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        // The socket lives inside the listener task, never in a detached task.
        self.task.abort();
    }
}

fn loopback(address: IpAddr) -> io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind((address, PORT))?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

async fn accept(v4: &TcpListener, v6: Option<&TcpListener>) -> io::Result<TcpStream> {
    let (stream, _) = if let Some(v6) = v6 {
        tokio::select! {
            result = v4.accept() => result?,
            result = v6.accept() => result?,
        }
    } else {
        v4.accept().await?
    };
    Ok(stream)
}

impl Server {
    pub fn bind(tx: mpsc::Sender<Event>) -> Result<Self, String> {
        let v4 = loopback(Ipv4Addr::LOCALHOST.into()).map_err(|e| e.to_string())?;
        // Browsers may resolve localhost to ::1 first. Both listeners share
        // a single session. Never split localhost across two applications.
        let v6 = match loopback(Ipv6Addr::LOCALHOST.into()) {
            Ok(listener) => Some(listener),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
                ) || matches!(
                    e.raw_os_error(),
                    Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT)
                ) =>
            {
                None
            }
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self::listen(v4, v6, tx))
    }

    fn listen(v4: TcpListener, v6: Option<TcpListener>, tx: mpsc::Sender<Event>) -> Self {
        let (states, rx) = watch::channel(View::default());
        let task = tokio::spawn(async move {
            while let Ok(stream) = accept(&v4, v6.as_ref()).await {
                let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
                let session = serve(stream, token, &tx, rx.clone());
                tokio::pin!(session);
                loop {
                    tokio::select! {
                        biased;
                        _ = tx.closed() => return,
                        _ = &mut session => break,
                        // Refuse concurrent connections rather than queueing them
                        // for the previous client's authorization.
                        result = accept(&v4, v6.as_ref()) => if result.is_err() {return},
                    }
                }
                if tx.send(Event::Lost { token }).await.is_err() {
                    break;
                }
            }
        });
        Self { states, task }
    }

    pub fn update(&self, state: &State, samples: &Samples) {
        self.states.send_if_modified(|(old, values)| {
            if old == state && values == samples {
                return false;
            }
            old.clone_from(state);
            values.clone_from(samples);
            true
        });
    }
}

fn one(value: &Value) -> Result<(&str, &Value)> {
    let object = value
        .as_object()
        .filter(|o| o.len() == 1)
        .ok_or("Expected one message")?;
    let (key, body) = object.iter().next().ok_or("Empty message")?;
    if !body.is_object() {
        return Err("Expected message parameters");
    }
    Ok((key, body))
}
fn number(value: &Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or("Invalid integer")
}
fn id(body: &Value) -> Result<u32> {
    let n = number(&body["Id"])?;
    if n == 0 {
        return Err("Reserved message id");
    }
    Ok(n)
}
fn batch(text: &str) -> Result<Vec<Value>> {
    let messages: Vec<Value> = serde_json::from_str(text).map_err(|_| "Invalid JSON")?;
    if messages.is_empty() || messages.len() > MAX_BATCH {
        return Err("Invalid batch size");
    }
    Ok(messages)
}
fn failure(id: u32, code: u8, text: &str) -> Value {
    json!({"Error":{"Id":id,"ErrorCode":code,"ErrorMessage":text}})
}
fn ok(id: u32) -> Value {
    json!({"Ok":{"Id":id}})
}
async fn send(socket: &mut Socket, messages: &[Value]) -> Result<()> {
    if messages.is_empty() {
        return Ok(());
    }
    let data = serde_json::to_string(messages).map_err(|_| "Encoding failed")?;
    timeout(
        Duration::from_secs(2),
        socket.send(Message::Text(data.into())),
    )
    .await
    .map_err(|_| "Socket stalled")?
    .map_err(|_| "Socket closed")
}

// Origin is useful context for a human, never proof of identity. A native
// client can supply any HTTP header. Never present ClientName alone as a site.
fn client_label(origin: Option<&str>, name: &str) -> Result<String> {
    let source = match origin {
        None | Some("null") => "App",
        Some(raw) => {
            let uri = raw.parse::<Uri>().map_err(|_| "Invalid client origin")?;
            if !matches!(uri.scheme_str(), Some("http" | "https"))
                || uri.host().is_none_or(str::is_empty)
                || raw.contains(['@', '?', '#', '\\'])
                || uri.path() != "/"
                || raw.len() > LABEL_LIMIT
            {
                return Err("Invalid client origin");
            }
            raw
        }
    };
    // Exclude line separators and direction controls from the prompt.
    if name.chars().any(|c| {
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err("Invalid client name");
    }
    if source.len() + 4 > LABEL_LIMIT {
        return Ok(source.into());
    }
    Ok(format!("{source} · {name}")
        .chars()
        .take(LABEL_LIMIT)
        .collect())
}

// Some clients pipeline their initial inventory request. Keep only the
// operation and id, never a command body, a sensor read or an actuator value.
#[derive(Debug)]
struct Hello {
    id: u32,
    name: String,
    version: u32,
    pending: Vec<(String, u32)>,
}
impl Hello {
    fn defer(&mut self, messages: &[Value]) -> Result<()> {
        if self.pending.len() + messages.len() > MAX_BATCH {
            return Err("Too many requests awaiting approval");
        }
        for message in messages {
            let (op, body) = one(message)?;
            if !matches!(
                op,
                "RequestDeviceList" | "Ping" | "StartScanning" | "StopScanning"
            ) {
                return Err("Wait for manual approval before sending commands");
            }
            self.pending.push((op.to_owned(), id(body)?));
        }
        Ok(())
    }
}

fn handshake(text: &str, origin: Option<&str>) -> Result<Hello> {
    let messages = batch(text)?;
    let ("RequestServerInfo", body) = one(&messages[0])? else {
        return Err("Expected RequestServerInfo");
    };
    let name = body["ClientName"]
        .as_str()
        .map(str::trim)
        .filter(|s| {
            !s.is_empty() && s.chars().count() <= LABEL_LIMIT && !s.chars().any(char::is_control)
        })
        .ok_or("Invalid client name")?;
    let version = match (
        body["MessageVersion"].as_u64(),
        body["ProtocolVersionMajor"].as_u64(),
    ) {
        (Some(3), None) => 3,
        (None, Some(4)) if number(&body["ProtocolVersionMinor"]).is_ok() => 4,
        _ => return Err("Expected Buttplug v3 or v4"),
    };
    let mut hello = Hello {
        id: id(body)?,
        name: client_label(origin, name)?,
        version,
        pending: vec![],
    };
    hello.defer(&messages[1..])?;
    Ok(hello)
}

async fn approve(
    socket: &mut Socket,
    rx: &mut watch::Receiver<View>,
    token: u64,
    hello: &mut Hello,
) -> Result<()> {
    let mut pending = false;
    loop {
        {
            let view = rx.borrow_and_update();
            let state = &view.0;
            if state.token == token && state.client.as_deref() == Some(&hello.name) {
                pending = true;
                if state.approved {
                    return Ok(());
                }
            } else if pending || state.token == token {
                return Err("Client denied");
            }
        }
        tokio::select! {
            result=rx.changed()=>result.map_err(|_|"Session ended")?,
            msg=socket.next()=>match msg {
                Some(Ok(Message::Ping(_) | Message::Pong(_)))=>(),
                Some(Ok(Message::Text(data)))=>hello.defer(&batch(&data)?)?,
                _=>return Err("Client disconnected before approval"),
            }
        }
    }
}

async fn serve(
    stream: TcpStream,
    token: u64,
    tx: &mpsc::Sender<Event>,
    mut rx: watch::Receiver<View>,
) -> Result<()> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(LIMIT))
        .max_frame_size(Some(LIMIT));
    let mut origin = None;
    // The callback's error type is fixed by tungstenite.
    #[allow(clippy::result_large_err)]
    let headers = |req: &Request, response: Response| {
        let mut origins = req.headers().get_all(ORIGIN).iter();
        origin = origins
            .next()
            .map(|value| value.to_str().unwrap_or_default().to_owned());
        if origins.next().is_some() {
            origin = Some(String::new());
        }
        Ok(response)
    };
    let mut socket = timeout(
        Duration::from_secs(5),
        accept_hdr_async_with_config(stream, headers, Some(config)),
    )
    .await
    .map_err(|_| "Upgrade timed out")?
    .map_err(|_| "Invalid WebSocket")?;
    let Some(Ok(Message::Text(text))) = timeout(Duration::from_secs(5), socket.next())
        .await
        .map_err(|_| "Handshake timeout")?
    else {
        return Err("Expected JSON handshake");
    };
    let mut hello = match handshake(&text, origin.as_deref()) {
        Ok(value) => value,
        Err(reason) => return send(&mut socket, &[failure(0, 1, reason)]).await,
    };
    tx.try_send(Event::Client {
        name: hello.name.clone(),
        token,
    })
    .map_err(|_| "Session busy")?;
    let result = timeout(
        APPROVAL_WAIT,
        approve(&mut socket, &mut rx, token, &mut hello),
    )
    .await
    .unwrap_or(Err("Manual approval timed out after 60 seconds"));
    if let Err(reason) = result {
        return send(&mut socket, &[failure(hello.id, 1, reason)]).await;
    }
    let Hello {
        id,
        name,
        version,
        pending,
    } = hello;
    let mut info = json!({"Id":id,"ServerName":"UFLinux Haptics","MaxPingTime":0});
    if version == 3 {
        info["MessageVersion"] = json!(3);
    } else {
        info["ProtocolVersionMajor"] = json!(4);
        info["ProtocolVersionMinor"] = json!(0);
    }
    send(&mut socket, &[json!({"ServerInfo":info})]).await?;
    let mut protocol = Protocol::new(version);
    let mut view = rx.borrow_and_update().clone();
    protocol.refresh(&view);
    for (op, request_id) in pending {
        let replies = protocol.message(&op, &json!({"Id":request_id}), &view, tx, token)?;
        send(&mut socket, &replies).await?;
    }
    loop {
        if view.0.token != token || !view.0.approved || view.0.client.as_deref() != Some(&name) {
            return Err("Access revoked");
        }
        tokio::select! {
            biased;
            result = rx.changed() => {
                result.map_err(|_|"Session ended")?;
                view=rx.borrow_and_update().clone();
                if view.0.token!=token || !view.0.approved || view.0.client.as_deref()!=Some(&name) {
                    return Err("Access revoked");
                }
                send(&mut socket,&protocol.refresh(&view)).await?;
            }
            msg=socket.next()=> {
                let text = match msg {
                    Some(Ok(Message::Text(data)))=>data,
                    Some(Ok(Message::Ping(_) | Message::Pong(_)))=>continue,
                    _=>return Ok(()),
                };
                let messages=match batch(&text) {
                    Ok(messages)=>messages,
                    Err(reason)=>return send(&mut socket,&[failure(0,3,reason)]).await,
                };
                let mut replies=vec![];
                let mut close=false;
                for msg in messages {
                    let (key,body)=one(&msg)?;
                    let request_id=crate::server::id(body)?;
                    if version==4 && key=="Disconnect" {
                        replies.push(ok(request_id));
                        close=true;
                        break;
                    }
                    match protocol.message(key,body,&view,tx,token) {
                        Ok(values)=>replies.extend(values),
                        Err(reason)=>replies.push(failure(request_id,3,reason)),
                    }
                }
                send(&mut socket,&replies).await?;
                if close {return Ok(())}
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Channel {
    device: String,
    generation: u64,
    feature: Feature,
    input: bool,
    group: Option<String>,
}

impl Channel {
    fn supports(&self, command: &str) -> bool {
        let f = &self.feature;
        match command {
            "SensorReadCmd" | "SensorSubscribeCmd" | "SensorUnsubscribeCmd" => self.input,
            "ScalarCmd" => !self.input && f.kind != "HwPositionWithDuration",
            "VibrateCmd" => !self.input && f.kind == "Vibrate",
            "RotateCmd" => !self.input && f.kind == "Rotate" && f.min < 0,
            "LinearCmd" => !self.input && f.kind == "HwPositionWithDuration",
            _ => false,
        }
    }

    fn descriptor(&self, index: usize) -> Value {
        let f = &self.feature;
        let mut obj = json!({"FeatureIndex":index,"FeatureDescription":f.label});
        if self.input {
            obj["Input"] = json!({(&f.kind):{"Value":[[f.min,f.max]],"Command":["Read","Subscribe","Unsubscribe"]}});
        } else {
            let mut props = json!({"Value":[f.min,f.max]});
            if let Some(duration) = f.duration {
                props["Duration"] = json!(duration);
            }
            obj["Output"] = json!({(&f.kind):props});
        }
        obj
    }

    fn descriptor3(&self) -> Value {
        let f = &self.feature;
        if self.input {
            json!({"FeatureDescriptor":f.label,"SensorType":f.kind,"SensorRange":[[f.min,f.max]]})
        } else {
            let kind = if f.kind == "HwPositionWithDuration" {
                "Position"
            } else {
                &f.kind
            };
            json!({"FeatureDescriptor":f.label,"ActuatorType":kind,"StepCount":f.max.unsigned_abs().max(f.min.unsigned_abs())})
        }
    }

    fn sample(&self, view: &View) -> Option<i32> {
        if self.feature.kind == "Battery" {
            return view
                .0
                .devices
                .iter()
                .find(|d| d.id == self.device && d.generation == self.generation)?
                .battery
                .map(i32::from);
        }
        view.1.get(&self.device)?.get(&self.feature.key()).copied()
    }

    fn set(&self, value: f64, duration_ms: u32) -> Result<Command> {
        if self.input
            || !value.is_finite()
            || !(if self.feature.min < 0 { -1.0 } else { 0.0 }..=if self.feature.max <= 0 {
                0.0
            } else {
                1.0
            })
                .contains(&value)
        {
            return Err("Invalid output range");
        }
        if let Some((min, max)) = self.feature.duration
            && !(min..=max).contains(&duration_ms)
        {
            return Err("Invalid motion duration");
        }
        let value = (100. * value).round() as i16;
        Ok(if let Some(group) = &self.group {
            Command::Signal {
                group: group.clone(),
                value: value as u8,
            }
        } else {
            Command::Set {
                id: self.device.clone(),
                generation: self.generation,
                feature: self.feature.key(),
                value,
                duration_ms,
            }
        })
    }

    fn output4(&self, body: &Value) -> Result<Command> {
        let (kind, params) = one(&body["Command"])?;
        let f = &self.feature;
        if self.input || kind != f.kind || f.max <= f.min {
            return Err("Unsupported output");
        }
        let value = params["Value"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|v| (f.min..=f.max).contains(v))
            .ok_or("Output out of range")?;
        let (min, max, x) = (f64::from(f.min), f64::from(f.max), f64::from(value));
        let level = if f.min >= 0 {
            (x - min) / (max - min)
        } else if f.max <= 0 {
            (x - max) / (max - min)
        } else if value < 0 {
            x / -min
        } else {
            x / max
        };
        let duration = if f.duration.is_some() {
            number(&params["Duration"])?
        } else {
            0
        };
        self.set(level, duration)
    }

    fn output3(&self, command: &str, body: &Value) -> Result<Command> {
        let field = match command {
            "ScalarCmd" if body["ActuatorType"] == self.feature.kind => "Scalar",
            "RotateCmd" | "VibrateCmd" => "Speed",
            "LinearCmd" => "Position",
            _ => return Err("Wrong actuator type"),
        };
        let mut value = body[field]
            .as_f64()
            .filter(|v| (0.0..=1.0).contains(v))
            .ok_or("Invalid output level")?;
        if command == "RotateCmd" && !body["Clockwise"].as_bool().ok_or("Invalid direction")? {
            value = -value;
        }
        self.set(
            value,
            if command == "LinearCmd" {
                number(&body["Duration"])?
            } else {
                0
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Endpoint {
    id: String,
    name: String,
    channels: Vec<Channel>,
}

fn endpoints(state: &State) -> Vec<Endpoint> {
    let mut list = BTreeMap::new();
    for device in &state.devices {
        let id = device.endpoint();
        let group = &device.profile.group;
        let entry = list.entry(id.clone()).or_insert_with(|| {
            let mut channels = Vec::new();
            if let Some(name) = group {
                channels.push(Channel {
                    device: id.clone(),
                    generation: 0,
                    input: false,
                    group: Some(name.clone()),
                    feature: Feature {
                        kind: "Vibrate".into(),
                        label: "Group intensity".into(),
                        max: 100,
                        ..Feature::default()
                    },
                });
            }
            Endpoint {
                id,
                name: group.as_ref().unwrap_or(&device.name).clone(),
                channels,
            }
        });
        for (input, features) in [(false, &device.outputs), (true, &device.inputs)] {
            for feature in features {
                // TouchMode is a vendor mode number. Inventing a wire sensor
                // type (or reporting it as pressure) breaks standard clients.
                if input
                    && !matches!(
                        feature.kind.as_str(),
                        "Battery" | "Rssi" | "Pressure" | "Button"
                    )
                {
                    continue;
                }
                let mut feature = feature.clone();
                if feature.label.is_empty() {
                    feature.label = feature.kind.clone();
                }
                if group.is_some() {
                    feature.label = format!("{} · {}", device.name, feature.label);
                }
                entry.channels.push(Channel {
                    device: device.id.clone(),
                    generation: device.generation,
                    feature,
                    input,
                    group: None,
                });
            }
        }
    }
    list.into_values().collect()
}

impl Endpoint {
    fn describe(&self, index: u32, version: u32) -> Value {
        let mut obj =
            json!({"DeviceIndex":index,"DeviceName":self.name,"DeviceMessageTimingGap":75});
        if version == 4 {
            let features: BTreeMap<_, _> = self
                .channels
                .iter()
                .enumerate()
                .map(|(i, f)| (i, f.descriptor(i)))
                .collect();
            obj["DeviceFeatures"] = json!(features);
        } else {
            let mut attrs = json!({"StopDeviceCmd":{}});
            for msg in [
                "ScalarCmd",
                "RotateCmd",
                "LinearCmd",
                "SensorReadCmd",
                "SensorSubscribeCmd",
            ] {
                let parts: Vec<_> = self
                    .channels
                    .iter()
                    .filter(|f| f.supports(msg))
                    .map(Channel::descriptor3)
                    .collect();
                if !parts.is_empty() {
                    attrs[msg] = json!(parts);
                }
            }
            obj["DeviceMessages"] = attrs;
        }
        obj
    }

    fn translate3(&self, command: &str, index: u32) -> Result<usize> {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, f)| f.supports(command))
            .nth(index as usize)
            .map(|(i, _)| i)
            .ok_or("Unknown feature")
    }

    fn outputs3(&self, command: &str, body: &Value) -> Result<Vec<Command>> {
        let field = match command {
            "ScalarCmd" => "Scalars",
            "VibrateCmd" => "Speeds",
            "RotateCmd" => "Rotations",
            "LinearCmd" => "Vectors",
            _ => return Err("Unsupported command"),
        };
        let params = body[field]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= MAX_BATCH)
            .ok_or("Invalid actuator list")?;
        // Validate the entire vector before sending any of it to the worker.
        params
            .iter()
            .map(|param| {
                let i = self.translate3(command, number(&param["Index"])?)?;
                self.channels[i].output3(command, param)
            })
            .collect()
    }
}

struct Protocol {
    version: u32,
    next: u32,
    devices: BTreeMap<u32, Endpoint>,
    // Device/feature index to last sent value, private to this WebSocket.
    subscriptions: BTreeMap<(u32, usize), Option<i32>>,
}

fn reading(
    version: u32,
    id: u32,
    index: u32,
    feature: usize,
    endpoint: &Endpoint,
    value: i32,
) -> Value {
    let kind = &endpoint.channels[feature].feature.kind;
    if version == 4 {
        json!({"InputReading":{"Id":id,"DeviceIndex":index,"FeatureIndex":feature,
            "Reading":{(kind):{"Value":value}}}})
    } else {
        let sensor = endpoint.channels[..feature]
            .iter()
            .filter(|c| c.input)
            .count();
        json!({"SensorReading":{"Id":id,"DeviceIndex":index,"SensorIndex":sensor,
            "SensorType":kind,"Data":[value]}})
    }
}
fn queue(tx: &mpsc::Sender<Event>, token: u64, commands: Vec<Command>) -> Result<()> {
    let slots = tx
        .try_reserve_many(commands.len())
        .map_err(|_| "Session queue full")?;
    for (slot, request) in slots.zip(commands) {
        slot.send(Event::Command { token, request });
    }
    Ok(())
}

impl Protocol {
    fn new(version: u32) -> Self {
        Self {
            version,
            next: 0,
            devices: BTreeMap::new(),
            subscriptions: BTreeMap::new(),
        }
    }

    fn list(&self, id: u32) -> Value {
        let devices: BTreeMap<_, _> = self
            .devices
            .iter()
            .map(|(&i, d)| (i, d.describe(i, self.version)))
            .collect();
        let data = if self.version == 4 {
            json!(devices)
        } else {
            json!(devices.into_values().collect::<Vec<_>>())
        };
        json!({"DeviceList":{"Id":id,"Devices":data}})
    }

    fn refresh(&mut self, view: &View) -> Vec<Value> {
        let mut messages = vec![];
        let current = endpoints(&view.0);
        // Keep indices stable for the lifetime of a layout and generation.
        // Never reuse an index after hotplug, a regroup, or a reconnect.
        let mut changed = false;
        self.devices.retain(|&i, old| {
            if current.contains(old) {
                return true;
            }
            changed = true;
            if self.version == 3 {
                messages.push(json!({"DeviceRemoved":{"Id":0,"DeviceIndex":i}}));
            }
            false
        });
        for endpoint in current {
            if self.devices.values().any(|d| *d == endpoint) {
                continue;
            }
            let i = self.next;
            self.next += 1;
            changed = true;
            if self.version == 3 {
                let mut added = endpoint.describe(i, 3);
                added["Id"] = json!(0);
                messages.push(json!({"DeviceAdded":added}));
            }
            self.devices.insert(i, endpoint);
        }
        if changed && self.version == 4 {
            messages.push(self.list(0));
        }
        self.subscriptions.retain(|&(index, feature), last| {
            let Some(endpoint) = self.devices.get(&index) else {
                return false;
            };
            if let Some(value) = endpoint.channels[feature].sample(view)
                && *last != Some(value)
            {
                messages.push(reading(self.version, 0, index, feature, endpoint, value));
                *last = Some(value);
            }
            true
        });
        messages
    }

    fn stop(
        &mut self,
        cmd: &str,
        body: &Value,
        tx: &mpsc::Sender<Event>,
        token: u64,
    ) -> Result<()> {
        let index =
            if cmd == "StopAllDevices" || (cmd == "StopCmd" && body.get("DeviceIndex").is_none()) {
                None
            } else {
                Some(number(&body["DeviceIndex"])?)
            };
        let feature = body
            .get("FeatureIndex")
            .map(number)
            .transpose()?
            .map(|n| n as usize);
        let endpoint = index
            .map(|i| self.devices.get(&i).ok_or("Device unavailable"))
            .transpose()?;
        let channel = feature
            .map(|i| {
                endpoint
                    .and_then(|d| d.channels.get(i))
                    .ok_or("Unknown feature")
            })
            .transpose()?;
        let flag = |name: &str| {
            body.get(name)
                .map_or(Ok(true), |v| v.as_bool().ok_or("Invalid stop option"))
        };
        let outputs = cmd != "StopCmd" || flag("Outputs")?;
        let inputs = cmd == "StopCmd" && flag("Inputs")?;
        if inputs {
            self.subscriptions.retain(|&(i, f), _| {
                index.is_some_and(|x| x != i) || feature.is_some_and(|x| x != f)
            });
        }
        if outputs {
            let request = match channel {
                Some(c) if c.input => return Ok(()),
                Some(c) if c.group.is_none() && !c.feature.positional() => c.set(0., 0)?,
                _ => Command::Stop {
                    target: endpoint.map(|d| d.id.clone()),
                },
            };
            queue(tx, token, vec![request])?;
        }
        Ok(())
    }

    fn message(
        &mut self,
        cmd: &str,
        body: &Value,
        view: &View,
        tx: &mpsc::Sender<Event>,
        token: u64,
    ) -> Result<Vec<Value>> {
        let request_id = id(body)?;
        let ack = vec![ok(request_id)];
        match (self.version, cmd) {
            (_, "RequestDeviceList") => return Ok(vec![self.list(request_id)]),
            (_, "Ping" | "StopScanning") => return Ok(ack),
            // Scan the approved session inventory only. Hardware discovery is
            // an independent, user-initiated Settings action.
            (_, "StartScanning") => {
                return Ok(vec![ok(request_id), json!({"ScanningFinished":{"Id":0}})]);
            }
            (3, "StopAllDevices" | "StopDeviceCmd") | (4, "StopCmd") => {
                self.stop(cmd, body, tx, token)?;
                return Ok(ack);
            }
            _ => (),
        }
        let index = number(&body["DeviceIndex"])?;
        let endpoint = self.devices.get(&index).ok_or("Device unavailable")?;
        match (self.version, cmd) {
            (4, "OutputCmd") => {
                let channel = endpoint
                    .channels
                    .get(number(&body["FeatureIndex"])? as usize)
                    .ok_or("Unknown feature")?;
                queue(tx, token, vec![channel.output4(body)?])?;
            }
            (3, "ScalarCmd" | "RotateCmd" | "VibrateCmd" | "LinearCmd") => {
                queue(tx, token, endpoint.outputs3(cmd, body)?)?;
            }
            (4, "InputCmd")
            | (3, "SensorReadCmd" | "SensorSubscribeCmd" | "SensorUnsubscribeCmd") => {
                let (feature, kind, action) = if self.version == 4 {
                    (
                        number(&body["FeatureIndex"])? as usize,
                        &body["Type"],
                        body["Command"].as_str().ok_or("Invalid input command")?,
                    )
                } else {
                    (
                        endpoint.translate3(cmd, number(&body["SensorIndex"])?)?,
                        &body["SensorType"],
                        match cmd {
                            "SensorReadCmd" => "Read",
                            "SensorSubscribeCmd" => "Subscribe",
                            _ => "Unsubscribe",
                        },
                    )
                };
                let input = endpoint
                    .channels
                    .get(feature)
                    .filter(|c| c.input && *kind == c.feature.kind)
                    .ok_or("Invalid sensor")?;
                let key = (index, feature);
                match action {
                    "Read" | "read" => {
                        if input.feature.kind == "Battery" {
                            queue(
                                tx,
                                token,
                                vec![Command::Battery {
                                    id: input.device.clone(),
                                }],
                            )?;
                        }
                        let value = input.sample(view).ok_or("No sensor sample yet")?;
                        return Ok(vec![reading(
                            self.version,
                            request_id,
                            index,
                            feature,
                            endpoint,
                            value,
                        )]);
                    }
                    "Subscribe" | "subscribe" => {
                        let sample = input.sample(view);
                        self.subscriptions.insert(key, sample);
                        if let Some(value) = sample {
                            return Ok(vec![
                                ok(request_id),
                                reading(self.version, 0, index, feature, endpoint, value),
                            ]);
                        }
                    }
                    "Unsubscribe" | "unsubscribe" => {
                        self.subscriptions.remove(&key);
                    }
                    _ => return Err("Unknown sensor command"),
                }
            }
            _ => return Err("Unsupported command"),
        }
        Ok(ack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings_core::haptics::{Device, Group, Profile};
    use tokio_tungstenite::connect_async;

    fn fixture() -> View {
        let device = Device {
            id: "private-device-id".into(),
            name: "Example".into(),
            generation: 2,
            profile: Profile {
                group: Some("Desk".into()),
                ..Profile::default()
            },
            outputs: vec![
                Feature {
                    kind: "Vibrate".into(),
                    max: 20,
                    ..Feature::default()
                },
                Feature {
                    index: 1,
                    kind: "Rotate".into(),
                    min: -20,
                    max: 20,
                    ..Feature::default()
                },
                Feature {
                    index: 2,
                    kind: "HwPositionWithDuration".into(),
                    max: 999,
                    duration: Some((10, 1000)),
                    ..Feature::default()
                },
            ],
            inputs: vec![
                Feature {
                    index: 3,
                    kind: "Battery".into(),
                    max: 100,
                    ..Feature::default()
                },
                Feature {
                    index: 4,
                    kind: "Pressure".into(),
                    max: 2000,
                    ..Feature::default()
                },
            ],
            battery: Some(88),
            ..Device::default()
        };
        let other = Device {
            id: "peer".into(),
            name: "Other".into(),
            inputs: vec![],
            ..device.clone()
        };
        let state = State {
            server: true,
            devices: vec![device, other],
            groups: BTreeMap::from([("Desk".into(), Group::default())]),
            ..State::default()
        };
        (state, Samples::default())
    }

    #[test]
    fn v3_vectors_use_per_message_indices_and_are_validated_together() {
        let view = fixture();
        let mut p = Protocol::new(3);
        p.refresh(&view);
        let list = p.list(2);
        let devices = list["DeviceList"]["Devices"].as_array().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(
            devices[0]["DeviceMessages"]["ScalarCmd"][0]["StepCount"],
            100
        );
        assert!(!list.to_string().contains("private-device-id"));
        let (tx, mut rx) = mpsc::channel(8);
        let mut body = json!({"Id":3,"DeviceIndex":0,"Scalars":[
            {"Index":0,"Scalar":0.76,"ActuatorType":"Vibrate"},
            {"Index":1,"Scalar":1.1,"ActuatorType":"Vibrate"}
        ]});
        assert!(p.message("ScalarCmd", &body, &view, &tx, 1).is_err());
        assert!(rx.try_recv().is_err());
        body["Scalars"][1]["Scalar"] = json!(0.3);
        p.message("ScalarCmd", &body, &view, &tx, 1).unwrap();
        assert!(
            matches!(rx.try_recv().unwrap(),Event::Command{request:Command::Signal{group,value:76},..} if group=="Desk")
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::Command {
                request: Command::Set {
                    value: 30,
                    generation: 2,
                    ..
                },
                ..
            }
        ));
        let body =
            json!({"Id":4,"DeviceIndex":0,"Rotations":[{"Index":0,"Speed":0.6,"Clockwise":false}]});
        p.message("RotateCmd", &body, &view, &tx, 1).unwrap();
        assert!(
            matches!(rx.try_recv().unwrap(),Event::Command{request:Command::Set{value:-60,feature,..},..} if feature=="1:Rotate")
        );
        let body =
            json!({"Id":5,"DeviceIndex":0,"Vectors":[{"Index":0,"Position":0.25,"Duration":400}]});
        p.message("LinearCmd", &body, &view, &tx, 1).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::Command {
                request: Command::Set {
                    value: 25,
                    duration_ms: 400,
                    ..
                },
                ..
            }
        ));
        let input = json!({"Id":6,"DeviceIndex":0,"SensorType":"Battery","SensorIndex":0});
        assert_eq!(
            p.message("SensorReadCmd", &input, &view, &tx, 1).unwrap()[0]["SensorReading"]["Data"],
            json!([88])
        );
    }

    #[test]
    fn v4_subscriptions_are_session_local_and_stale_indices_expire() {
        let mut view = fixture();
        let mut p = Protocol::new(4);
        p.refresh(&view);
        let list = p.list(2);
        let features = &list["DeviceList"]["Devices"]["0"]["DeviceFeatures"];
        assert_eq!(features["2"]["Output"]["Rotate"]["Value"], json!([-20, 20]));
        assert_eq!(
            features["5"]["Input"]["Pressure"]["Value"],
            json!([[0, 2000]])
        );
        let (tx, mut rx) = mpsc::channel(8);
        let body = json!({"Id":3,"DeviceIndex":0,"FeatureIndex":5,"Type":"Pressure","Command":"Subscribe"});
        assert_eq!(
            p.message("InputCmd", &body, &view, &tx, 1).unwrap(),
            vec![ok(3)]
        );
        view.1
            .entry("private-device-id".into())
            .or_default()
            .insert("4:Pressure".into(), 250);
        assert_eq!(
            p.refresh(&view)[0]["InputReading"]["Reading"]["Pressure"]["Value"],
            250
        );
        assert!(p.refresh(&view).is_empty());
        let output =
            json!({"Id":4,"DeviceIndex":0,"FeatureIndex":2,"Command":{"Rotate":{"Value":-5}}});
        p.message("OutputCmd", &output, &view, &tx, 1).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::Command {
                request: Command::Set { value: -25, .. },
                ..
            }
        ));
        p.message("StopCmd", &json!({"Id":5,"DeviceIndex":0}), &view, &tx, 1)
            .unwrap();
        assert!(
            matches!(rx.try_recv().unwrap(),Event::Command{request:Command::Stop{target:Some(target)},..} if target=="group:Desk")
        );
        assert!(p.subscriptions.is_empty());
        view.0.devices[0].generation += 1;
        p.refresh(&view);
        assert!(p.message("OutputCmd", &output, &view, &tx, 1).is_err());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn invalid_messages_and_privileged_commands_are_rejected() {
        assert!(batch("[]").is_err());
        assert!(batch(&json!(vec![0; MAX_BATCH + 1]).to_string()).is_err());
        assert!(
            handshake(
                r#"[{"RequestServerInfo":{"Id":1,"ClientName":"Test","MessageVersion":2}}]"#,
                None
            )
            .is_err()
        );
        let (tx, mut rx) = mpsc::channel(1);
        let view = fixture();
        let mut p = Protocol::new(4);
        p.refresh(&view);
        for cmd in [
            "RawWriteCmd",
            "Approve",
            "Connect",
            "Server",
            "Group",
            "Shutdown",
        ] {
            assert!(
                p.message(cmd, &json!({"Id":4,"DeviceIndex":0}), &view, &tx, 1)
                    .is_err()
            );
        }
        let scanned = p
            .message("StartScanning", &json!({"Id":5}), &view, &tx, 1)
            .unwrap();
        assert_eq!(scanned[1], json!({"ScanningFinished":{"Id":0}}));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn client_label_preserves_origin_and_bounds_untrusted_text() {
        let origin = "https://player.example:1234";
        assert_eq!(
            client_label(Some(origin), "Demo").unwrap(),
            "https://player.example:1234 · Demo"
        );
        assert_eq!(
            client_label(None, origin).unwrap(),
            format!("App · {origin}")
        );
        assert_eq!(client_label(Some("null"), "Demo").unwrap(), "App · Demo");
        let label = client_label(Some(origin), &"Ž".repeat(90)).unwrap();
        assert_eq!(label.chars().count(), LABEL_LIMIT);
        assert!(label.starts_with(origin));
        assert!(client_label(None, "name\u{202e}example.org").is_err());
        for malformed in [
            "https://first.example@second.example",
            "https://test.example/path",
            "data:test",
            "",
        ] {
            assert!(client_label(Some(malformed), "Demo").is_err());
        }
    }

    #[tokio::test]
    async fn browser_origin_and_pipelined_requests_do_not_bypass_approval() {
        timeout(Duration::from_secs(5), browser_session())
            .await
            .unwrap();
    }

    async fn browser_session() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let url = format!("ws://{}", v4.local_addr().unwrap());
        let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await.ok();
        let other = v6
            .as_ref()
            .map(|l| format!("ws://{}", l.local_addr().unwrap()));
        let (tx, mut rx) = mpsc::channel(8);
        let server = Server::listen(v4, v6, tx);
        let (mut state, samples) = fixture();
        server.update(&state, &samples);
        let mut request = url.clone().into_client_request().unwrap();
        request
            .headers_mut()
            .insert(ORIGIN, "https://player.example".parse().unwrap());
        let (mut socket, _) = connect_async(request).await.unwrap();
        socket
            .send(Message::Text(
                json!([
                {"RequestServerInfo":{"Id":1,"ClientName":"Web","MessageVersion":3}},
                {"RequestDeviceList":{"Id":2}}])
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(r#"[{"StartScanning":{"Id":3}}]"#.into()))
            .await
            .unwrap();
        let Some(Event::Client { name, token }) = rx.recv().await else {
            panic!()
        };
        assert_eq!(name, "https://player.example · Web");
        state.client = Some(name);
        state.token = token;
        state.approved = false;
        server.update(&state, &samples);
        if let Some(other) = &other {
            assert!(connect_async(other).await.is_err());
        }
        assert!(
            timeout(Duration::from_millis(40), socket.next())
                .await
                .is_err()
        );
        assert!(rx.try_recv().is_err());
        state.approved = true;
        server.update(&state, &samples);
        for (key, n) in [("ServerInfo", 1), ("DeviceList", 2), ("Ok", 3)] {
            let frame = socket.next().await.unwrap().unwrap();
            let data: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(data[0][key]["Id"], n);
        }
        assert!(rx.try_recv().is_err());
        socket.close(None).await.unwrap();
        assert!(matches!(rx.recv().await, Some(Event::Lost {token:t}) if t==token));
        let (mut early, _) = connect_async(other.unwrap_or(url)).await.unwrap();
        let request = json!([{"RequestServerInfo":{
            "Id":4,"ClientName":"Web","ProtocolVersionMajor":4,"ProtocolVersionMinor":0
        }}]);
        early
            .send(Message::Text(request.to_string().into()))
            .await
            .unwrap();
        assert!(matches!(rx.recv().await, Some(Event::Client {token:t,..}) if t!=token));
        let command = json!([{"OutputCmd":{
            "Id":5,"DeviceIndex":0,"FeatureIndex":0,"Command":{"Vibrate":{"Value":25}}
        }}]);
        early
            .send(Message::Text(command.to_string().into()))
            .await
            .unwrap();
        let frame = early.next().await.unwrap().unwrap();
        assert!(
            frame
                .to_text()
                .unwrap()
                .contains("Wait for manual approval")
        );
        assert!(matches!(rx.recv().await, Some(Event::Lost { .. })));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn loopback_socket_requires_fresh_approval_and_closes_on_revoke() {
        timeout(Duration::from_secs(8), async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let url = format!("ws://{}", listener.local_addr().unwrap());
            let (tx, mut rx) = mpsc::channel(8);
            let server = Server::listen(listener, None, tx);
            let (mut state, samples) = fixture();
            let mut last_token = 0;
            for version in [3, 4] {
                state.client = None;
                state.approved = false;
                state.token = 0;
                server.update(&state, &samples);
                let (mut socket, _) = connect_async(&url).await.unwrap();
                let mut hello = json!({"Id":1,"ClientName":"Test"});
                if version == 3 {
                    hello["MessageVersion"] = json!(3);
                } else {
                    hello["ProtocolVersionMajor"] = json!(4);
                    hello["ProtocolVersionMinor"] = json!(0);
                }
                socket
                    .send(Message::Text(
                        json!([{"RequestServerInfo":hello}]).to_string().into(),
                    ))
                    .await
                    .unwrap();
                let Some(Event::Client { name, token }) = rx.recv().await else {
                    panic!()
                };
                assert_ne!(token, last_token);
                last_token = token;
                state.token = token;
                state.client = Some(name);
                server.update(&state, &samples);
                assert!(
                    timeout(Duration::from_millis(40), socket.next())
                        .await
                        .is_err()
                );
                assert!(connect_async(&url).await.is_err());
                state.approved = true;
                server.update(&state, &samples);
                let response = socket.next().await.unwrap().unwrap().into_text().unwrap();
                let data = serde_json::from_str::<Value>(&response).unwrap();
                assert_eq!(data[0]["ServerInfo"]["Id"], 1);
                socket
                    .send(Message::Text(r#"[{"RequestDeviceList":{"Id":2}}]"#.into()))
                    .await
                    .unwrap();
                let response = socket.next().await.unwrap().unwrap().into_text().unwrap();
                assert!(response.contains("DeviceList") && !response.contains("private-device-id"));
                state.approved = false;
                server.update(&state, &samples);
                assert!(matches!(rx.recv().await,Some(Event::Lost{token:t}) if t==token));
            }
        })
        .await
        .unwrap();
    }
}
