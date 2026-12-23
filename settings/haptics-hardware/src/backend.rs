use btleplug::api::Peripheral as _;
use buttplug_client::{
    ButtplugClient, ButtplugClientDevice, ButtplugClientDeviceEvent, ButtplugClientEvent,
};
use buttplug_client_in_process::ButtplugInProcessClientConnectorBuilder;
use buttplug_core::{ButtplugResultFuture, message::ButtplugServerMessageV4};
use buttplug_server::{
    ButtplugServerBuilder,
    device::{
        ServerDeviceManagerBuilder,
        hardware::communication::{
            HardwareCommunicationManager, HardwareCommunicationManagerBuilder,
            HardwareCommunicationManagerEvent as Found,
        },
    },
};
use buttplug_server_device_config::{DeviceConfigurationManager, load_protocol_configs};
use futures_util::StreamExt;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{
        mpsc::{self, UnboundedReceiver, UnboundedSender},
        oneshot,
    },
    task::{JoinHandle, JoinSet},
    time::timeout,
};

use crate::{Candidate, DeviceId, Event, Request, Transport, ble, features, wired};

type Events = UnboundedSender<Event>;
const IO_TIME: Duration = Duration::from_secs(3);

fn error(events: &Events, id: Option<&str>, message: impl ToString) {
    let _ = events.send(Event::Error {
        id: id.map(str::to_owned),
        message: message.to_string(),
    });
}

async fn bounded<T, E: ToString>(
    duration: Duration,
    future: impl Future<Output = Result<T, E>>,
) -> Result<T, String> {
    timeout(duration, future)
        .await
        .map_err(|_| "Device operation timed out".to_string())?
        .map_err(|e| e.to_string())
}

struct Scan {
    transport: Transport,
    cancel: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Scan {
    fn start(transport: Transport, events: Events) -> Self {
        let (cancel, stop) = oneshot::channel();
        let _ = events.send(Event::Scanning(transport, true));
        let task = tokio::spawn(async move {
            let result = match transport {
                Transport::Ble => ble::scan(&events, stop).await,
                Transport::Usb => tokio::select! {
                    _ = stop => Ok(()),
                    peer = wired::usb_peer() => peer.map(|peer| {
                        let _ = events.send(Event::Discovered(peer.candidate));
                    }),
                },
                Transport::Serial => wired::serial_ports().map(|ports| {
                    for port in ports {
                        let _ = events.send(Event::Discovered(port));
                    }
                }),
            };
            if let Err(message) = result {
                error(&events, None, message);
            }
            let _ = events.send(Event::Scanning(transport, false));
        });
        Self {
            transport,
            cancel,
            task,
        }
    }
}

async fn stop_scan(scan: &mut Option<Scan>) {
    if let Some(scan) = scan.take() {
        let _ = scan.cancel.send(());
        let _ = scan.task.await;
    }
}

struct Worker {
    transport: Transport,
    generation: u64,
    ready: Arc<AtomicBool>,
    commands: UnboundedSender<Request>,
    cancel: Option<oneshot::Sender<()>>,
}

impl Worker {
    fn authorized(&self, id: &DeviceId) -> bool {
        self.generation == id.generation
            && self.cancel.is_some()
            && self.ready.load(Ordering::Acquire)
    }
}

fn collides(transport: Transport, other: Transport) -> bool {
    matches!(
        (transport, other),
        (Transport::Usb, Transport::Usb | Transport::Ble) | (Transport::Ble, Transport::Usb)
    )
}

pub(crate) async fn run(mut requests: UnboundedReceiver<Request>, events: Events) {
    let mut scan: Option<Scan> = None;
    let mut workers = BTreeMap::<String, Worker>::new();
    let mut connections = JoinSet::<(String, Result<(), String>)>::new();
    let mut generation = 0;
    loop {
        let request = tokio::select! {
            biased;
            done = connections.join_next(), if !connections.is_empty() => {
                match done {
                    Some(Ok((id, result))) => {
                        workers.remove(&id);
                        if let Err(reason) = result { error(&events,Some(&id),reason); }
                        let _ = events.send(Event::Disconnected(id));
                    }
                    Some(Err(e)) => { error(&events,None,e); break; }
                    None => (),
                }
                continue;
            }
            _ = events.closed() => break,
            request = requests.recv() => match request { Some(request) => request, None => break },
        };
        match request {
            Request::Scan(transport) => {
                stop_scan(&mut scan).await;
                if workers.values().any(|w| collides(transport, w.transport)) {
                    error(
                        &events,
                        None,
                        "Disconnect the conflicting Bluetooth or Lovense USB transport first",
                    );
                    let _ = events.send(Event::Scanning(transport, false));
                    continue;
                }
                scan = Some(Scan::start(transport, events.clone()));
            }
            Request::StopScan => stop_scan(&mut scan).await,
            Request::Connect(candidate) => {
                let key = candidate.id.clone();
                let transport = candidate.transport;
                if workers.contains_key(&key) {
                    continue;
                }
                if workers.values().any(|w| collides(transport, w.transport)) {
                    error(
                        &events,
                        Some(&key),
                        "Conflicting Bluetooth or Lovense USB connection",
                    );
                    let _ = events.send(Event::Disconnected(key));
                    continue;
                }
                if scan
                    .as_ref()
                    .is_some_and(|s| collides(transport, s.transport))
                {
                    stop_scan(&mut scan).await;
                }
                generation += 1;
                let id = DeviceId {
                    id: key.clone(),
                    generation,
                };
                let (commands, inbox) = mpsc::unbounded_channel();
                let (cancel, cancelled) = oneshot::channel();
                let ready = Arc::new(AtomicBool::new(false));
                workers.insert(
                    key.clone(),
                    Worker {
                        commands,
                        transport,
                        generation,
                        ready: ready.clone(),
                        cancel: Some(cancel),
                    },
                );
                let tx = events.clone();
                connections.spawn(async move {
                    let result = connection(candidate, id, inbox, tx, ready, cancelled).await;
                    (key, result)
                });
            }
            Request::Disconnect(id) => {
                if let Some(worker) = workers.get_mut(&id) {
                    worker.cancel.take();
                }
            }
            Request::StopAll => {
                for worker in workers.values() {
                    let _ = worker.commands.send(Request::StopAll);
                }
            }
            Request::Output(crate::Target { device: ref id, .. })
            | Request::Stop(ref id)
            | Request::SuppressPreset(ref id)
            | Request::ReadBattery(ref id) => {
                if let Some(worker) = workers.get(&id.id).filter(|w| w.authorized(id)) {
                    let _ = worker.commands.send(request);
                } else {
                    error(&events, Some(&id.id), "Stale or disconnected device");
                }
            }
            Request::Shutdown => break,
        }
    }
    drop(workers);
    stop_scan(&mut scan).await;
    while let Some(Ok((id, result))) = connections.join_next().await {
        if let Err(reason) = result {
            error(&events, Some(&id), reason);
        }
        let _ = events.send(Event::Disconnected(id));
    }
    let _ = events.send(Event::ShutdownComplete);
}

// A single-use manager lets the server identify just the authorized connector.
// Each connection owns its manager, so a failed scan or a recycled library
// device index cannot accidentally start or redirect another connection.
struct Chosen(Option<Found>);
struct OneDevice {
    selected: Option<Found>,
    events: mpsc::Sender<Found>,
}

impl HardwareCommunicationManagerBuilder for Chosen {
    fn finish(&mut self, events: mpsc::Sender<Found>) -> Box<dyn HardwareCommunicationManager> {
        Box::new(OneDevice {
            selected: self.0.take(),
            events,
        })
    }
}
impl HardwareCommunicationManager for OneDevice {
    fn name(&self) -> &'static str {
        "SelectedPeripheral"
    }
    fn can_scan(&self) -> bool {
        self.selected.is_some()
    }
    fn start_scanning(&mut self) -> ButtplugResultFuture {
        let events = self.events.clone();
        let selected = self.selected.take();
        Box::pin(async move {
            if let Some(selected) = selected {
                let _ = events.send(selected).await;
            }
            let _ = events.send(Found::ScanningFinished).await;
            Ok(())
        })
    }
    fn stop_scanning(&mut self) -> ButtplugResultFuture {
        Box::pin(async { Ok(()) })
    }
}

async fn connection(
    candidate: Candidate,
    id: DeviceId,
    inbox: UnboundedReceiver<Request>,
    events: Events,
    ready: Arc<AtomicBool>,
    mut cancelled: oneshot::Receiver<()>,
) -> Result<(), String> {
    let config = load_protocol_configs(&None, &None, false)
        .and_then(|mut b| b.finish())
        .map_err(|e| e.to_string())?;
    let mut ble_device = None;
    let model = ble::ModelCheck::default();
    let mut _usb_guard = None;
    let found = match candidate.transport {
        Transport::Ble => {
            let (found, peripheral) = tokio::select! {
                biased;
                _ = &mut cancelled => return Ok(()),
                result = bounded(IO_TIME,ble::select(&candidate, model.clone())) => result?,
            };
            ble_device = Some(peripheral);
            found
        }
        Transport::Usb => {
            let peer = tokio::select! {
                biased;
                _ = &mut cancelled => return Ok(()),
                result = wired::usb_peer() => result?,
            };
            if candidate != peer.candidate {
                return Err("USB peer has changed. Scan again.".into());
            }
            _usb_guard = Some(peer._manager);
            peer.found
        }
        Transport::Serial => wired::serial(&candidate, &config)?,
    };
    let session = Session {
        candidate,
        id,
        events,
        ready,
        inbox,
    };
    let result = session.run(config, found, model, cancelled).await;
    // A failed identification may leave a connected GATT link before
    // Buttplug registers a device, beyond the server's cleanup path.
    if let Some(device) = ble_device
        && matches!(timeout(IO_TIME, device.is_connected()).await, Ok(Ok(true)))
    {
        let _ = timeout(IO_TIME, device.disconnect()).await;
    }
    result
}

struct Session {
    candidate: Candidate,
    id: DeviceId,
    events: Events,
    ready: Arc<AtomicBool>,
    inbox: UnboundedReceiver<Request>,
}

impl Session {
    async fn run(
        mut self,
        config: DeviceConfigurationManager,
        found: Found,
        model: ble::ModelCheck,
        cancelled: oneshot::Receiver<()>,
    ) -> Result<(), String> {
        let Found::DeviceFound { ref address, .. } = found else {
            return Err("Expected one device".into());
        };
        let address = address.clone();
        let mut builder = ServerDeviceManagerBuilder::new(config);
        builder.comm_manager(Chosen(Some(found)));
        let server = ButtplugServerBuilder::new(builder.finish().map_err(|e| e.to_string())?)
            .finish()
            .map_err(|e| e.to_string())?;
        let manager = server.device_manager();
        let shutdown = server.shutdown();
        let connector = ButtplugInProcessClientConnectorBuilder::default()
            .server(server)
            .finish();
        let client = ButtplugClient::new("UFLinux Haptics");
        let mut messages = client.event_stream();
        let expected = self.candidate.clone();
        let identify = async {
            client.connect(connector).await.map_err(|e| e.to_string())?;
            client.start_scanning().await.map_err(|e| e.to_string())?;
            while let Some(message) = messages.next().await {
                match message {
                    ButtplugClientEvent::DeviceAdded(device) => {
                        let record = manager
                            .device_info(device.index())
                            .ok_or("Device already disconnected")?;
                        let identity = record.identifier();
                        let mission =
                            model.verify(identity.protocol(), identity.identifier().as_deref())?;
                        if *identity.address() != address
                            || expected
                                .protocol
                                .as_ref()
                                .is_some_and(|p| p != identity.protocol())
                            || (expected.transport == Transport::Usb
                                && identity.protocol() != "lovense")
                        {
                            return Err("Unexpected device identifier or protocol".to_string());
                        }
                        return Ok((device, mission));
                    }
                    ButtplugClientEvent::Error(e) => return Err(e.to_string()),
                    ButtplugClientEvent::ServerDisconnect | ButtplugClientEvent::PingTimeout => {
                        break;
                    }
                    _ => (),
                }
            }
            Err("Buttplug disconnected during identification".to_string())
        };
        let result = tokio::select! {
            biased;
            _ = cancelled => Ok(()),
            result = async {
                let (device, mission) = bounded(Duration::from_secs(15),identify).await?;
                self.control(device, mission).await
            } => result,
        };
        self.ready.store(false, Ordering::Release);
        if client.connected() {
            if let Err(e) = bounded(IO_TIME, client.stop_all_devices()).await {
                error(&self.events, Some(&self.id.id), e);
            }
            let _ = bounded(IO_TIME, client.disconnect()).await;
        }
        let closed = bounded(Duration::from_secs(8), shutdown).await.map(|_| ());
        result.and(closed)
    }

    async fn control(
        &mut self,
        device: ButtplugClientDevice,
        mission: Option<&ble::Mission>,
    ) -> Result<(), String> {
        let mut messages = device.event_stream();
        let mut info = features::describe(&device, self.candidate.clone(), self.id.clone());
        let (sender, mut touch) = mpsc::channel(16);
        if let Some(mission) = mission {
            let index = device
                .device_features()
                .keys()
                .max()
                .copied()
                .map_or(Some(0), |i| i.checked_add(1))
                .ok_or("No free feature index")?;
            info.inputs
                .push(mission.listen(self.id.clone(), index, sender)?);
        }
        if info.outputs.is_empty() && info.inputs.is_empty() {
            return Err("No supported features".into());
        }
        self.ready.store(true, Ordering::Release);
        let _ = self.events.send(Event::Connected(info.clone()));
        let mut queue = VecDeque::new();
        let mut modes = std::collections::BTreeMap::new();
        let mut sensors = JoinSet::new();
        let read = |sensors: &mut JoinSet<Result<(), String>>, battery_only| {
            let device = device.clone();
            let id = self.id.clone();
            let events = self.events.clone();
            sensors.spawn(async move {
                bounded(
                    IO_TIME,
                    features::sensors(&device, &id, &events, battery_only),
                )
                .await
            });
        };
        read(&mut sensors, false);
        loop {
            while let Ok(request) = self.inbox.try_recv() {
                enqueue(&mut queue, request);
            }
            if !device.connected() || self.inbox.is_closed() {
                return Ok(());
            }
            tokio::select! {
                request = self.inbox.recv() => match request {
                    Some(request) => enqueue(&mut queue,request),
                    None => return Ok(()),
                },
                message = messages.next() => match message {
                    Some(ButtplugClientDeviceEvent::Message(ButtplugServerMessageV4::InputReading(sample))) => {
                        let _ = self.events.send(features::reading(&self.id,sample.feature_index(),sample.reading()));
                    }
                    Some(ButtplugClientDeviceEvent::Message(_)) => (),
                    _ => return Ok(()),
                },
                Some(done) = sensors.join_next(), if !sensors.is_empty() => {
                    if let Ok(Err(reason)) = done { error(&self.events,Some(&self.id.id),reason); }
                }
                Some(event) = touch.recv(), if mission.is_some() => {
                    let _ = self.events.send(event);
                }
                _ = std::future::ready(()), if !queue.is_empty() => {
                    match queue.pop_front() {
                        Some(Request::Output(target)) => {
                            // Different command types can drive the same axis. Stop
                            // either active loop before changing modes, even for
                            // direct commands sent rapidly by different clients.
                            if let Some(reset) = switch_mode(&mut modes, &info, &target) {
                                bounded(IO_TIME,features::write(&device,&info,&reset)).await?;
                            }
                            bounded(IO_TIME,features::write(&device,&info,&target)).await?;
                        }
                        Some(Request::Stop(_) | Request::StopAll) => {
                            bounded(IO_TIME,device.stop_features(false,true)).await?;
                            modes.clear();
                        }
                        Some(Request::SuppressPreset(_)) => {
                            if let Some(mission) = mission {
                                // The worker requests suppression only while idle.
                                // A normal stop here would double the first write.
                                bounded(IO_TIME,mission.silence()).await?;
                            } else {
                                error(&self.events, Some(&self.id.id), "Not a verified Mission 2");
                            }
                        }
                        Some(Request::ReadBattery(_)) if sensors.is_empty() => read(&mut sensors,true),
                        _ => (),
                    }
                }
            }
        }
    }
}

fn switch_mode(
    modes: &mut std::collections::BTreeMap<u32, bool>,
    info: &crate::DeviceInfo,
    target: &crate::Target,
) -> Option<crate::Target> {
    let osc = match target.kind.as_str() {
        "Oscillate" => true,
        "Position" | "HwPositionWithDuration" => false,
        _ => return None,
    };
    let previous = modes.insert(target.feature_index, osc)?;
    if osc == previous
        || !info
            .outputs
            .iter()
            .any(|f| f.feature_index == target.feature_index && f.kind == "Oscillate" && f.min == 0)
    {
        return None;
    }
    Some(crate::Target {
        kind: "Oscillate".into(),
        value: 0.,
        duration_ms: None,
        ..target.clone()
    })
}

fn enqueue(queue: &mut VecDeque<Request>, request: Request) {
    match &request {
        Request::Output(target) => {
            queue.retain(|entry| {
                !matches!(entry, Request::SuppressPreset(_))
                    && !matches!(entry,Request::Output(old)
                if old.feature_index == target.feature_index && old.kind == target.kind)
            });
        }
        Request::SuppressPreset(_) => {
            queue.retain(|entry| !matches!(entry, Request::SuppressPreset(_)))
        }
        Request::Stop(_) | Request::StopAll => queue.clear(),
        _ => (),
    }
    queue.push_back(request);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeviceInfo, Target};
    use std::{
        fs::File,
        io::Read,
        os::fd::{AsRawFd, FromRawFd},
    };

    fn output(id: &DeviceId, feature_index: u32, value: f64) -> Request {
        Request::Output(Target {
            device: id.clone(),
            feature_index,
            kind: "Vibrate".into(),
            value,
            duration_ms: None,
        })
    }

    #[test]
    fn stop_removes_pending_commands_before_a_new_value() {
        let id = DeviceId {
            id: "one".into(),
            generation: 2,
        };
        let mut queued = VecDeque::new();
        for value in 1..=100 {
            enqueue(&mut queued, output(&id, 0, f64::from(value) / 100.0));
            enqueue(&mut queued, output(&id, 1, 0.5));
        }
        assert_eq!(queued.len(), 2);
        enqueue(&mut queued, Request::Stop(id.clone()));
        enqueue(&mut queued, output(&id, 0, 0.2));
        assert_eq!(queued, vec![Request::Stop(id.clone()), output(&id, 0, 0.2)]);
        enqueue(&mut queued, Request::StopAll);
        assert_eq!(queued, vec![Request::StopAll]);
    }

    #[tokio::test]
    async fn stale_ids_and_shutdown_do_not_start_discovery() {
        let (commands, mut events) = crate::start();
        let id = DeviceId {
            id: "stale".into(),
            generation: 15,
        };
        commands.send(output(&id, 0, 0.7)).unwrap();
        assert!(
            matches!(events.recv().await,Some(Event::Error {id:Some(name),..}) if name=="stale")
        );
        commands.send(Request::SuppressPreset(id)).unwrap();
        assert!(
            matches!(events.recv().await,Some(Event::Error {id:Some(name),..}) if name=="stale")
        );
        commands.send(Request::Shutdown).unwrap();
        assert_eq!(events.recv().await, Some(Event::ShutdownComplete));
    }

    #[test]
    fn suppression_is_coalesced_and_never_overrides_newer_controls() {
        let id = DeviceId {
            id: "test".into(),
            generation: 2,
        };
        let suppress = Request::SuppressPreset(id.clone());
        for newer in [
            output(&id, 0, 0.2),
            Request::Stop(id.clone()),
            Request::StopAll,
        ] {
            let mut queue = VecDeque::new();
            enqueue(&mut queue, suppress.clone());
            enqueue(&mut queue, suppress.clone());
            assert_eq!(queue, vec![suppress.clone()]);
            enqueue(&mut queue, newer.clone());
            assert_eq!(queue, vec![newer]);
        }
    }

    struct TestPort {
        master: File,
        device: DeviceInfo,
        sender: UnboundedSender<Request>,
        cancel: oneshot::Sender<()>,
        task: JoinHandle<Result<(), String>>,
        _events: UnboundedReceiver<Event>,
    }

    impl TestPort {
        /// Only the PTY made by this test bypasses the production sysfs selector.
        async fn connect(profile: &str) -> Self {
            let (mut master, mut slave) = (-1, -1);
            // SAFETY: openpty receives two writable descriptors and null optional arguments.
            let rc = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            assert_eq!(rc, 0);
            // SAFETY: both descriptors were returned by openpty and each is owned once.
            let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
            let address = std::fs::read_link(format!("/proc/self/fd/{}", slave.as_raw_fd()))
                .unwrap()
                .display()
                .to_string();
            let config = load_protocol_configs(&None, &None, false)
                .unwrap()
                .finish()
                .unwrap();
            let found = wired::serial_connector(&address, Some(profile), &config).unwrap();
            let (sender, inbox) = mpsc::unbounded_channel();
            let (events, mut receiver) = mpsc::unbounded_channel();
            let (cancel, cancelled) = oneshot::channel();
            let id = DeviceId {
                id: address.clone(),
                generation: 1,
            };
            let candidate = Candidate {
                id: id.id.clone(),
                name: profile.into(),
                transport: Transport::Serial,
                address,
                protocol: Some(profile.into()),
            };
            let session = Session {
                candidate,
                id,
                events,
                ready: Arc::new(AtomicBool::new(false)),
                inbox,
            };
            let task = tokio::spawn(session.run(config, found, Default::default(), cancelled));
            let result = timeout(Duration::from_secs(5), receiver.recv())
                .await
                .unwrap();
            let Some(Event::Connected(device)) = result else {
                panic!("PTY identification failed: {result:?}")
            };
            drop(slave);
            Self {
                master,
                device,
                sender,
                cancel,
                task,
                _events: receiver,
            }
        }

        fn read(&mut self, expected: &[u8]) {
            let mut poll = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let mut bytes = Vec::new();
            while bytes.len() < expected.len() {
                // SAFETY: poll references one live descriptor and one valid pollfd.
                assert_eq!(
                    unsafe { libc::poll(&mut poll, 1, 2500) },
                    1,
                    "timed out waiting for {expected:?}"
                );
                let mut buf = [0u8; 256];
                let len = self.master.read(&mut buf).unwrap();
                assert!(len > 0);
                bytes.extend_from_slice(&buf[..len]);
            }
            assert!(
                bytes.windows(expected.len()).any(|x| x == expected),
                "{bytes:?} != {expected:?}"
            );
        }

        async fn shutdown(self) {
            self.cancel.send(()).unwrap();
            timeout(Duration::from_secs(5), self.task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn independent_serial_sessions_do_not_mix_even_when_both_use_index_zero() {
        let (mut a, mut b) = tokio::join!(
            TestPort::connect("nextlevelracing"),
            TestPort::connect("tcode-v03")
        );
        assert_ne!(a.device.id, b.device.id);
        assert_eq!(a.device.outputs.len(), 8);
        assert_eq!(b.device.outputs.len(), 1);
        assert_eq!(b.device.outputs[0].kind, "HwPositionWithDuration");
        a.sender.send(output(&a.device.id, 0, 0.5)).unwrap();
        b.sender
            .send(Request::Output(Target {
                device: b.device.id.clone(),
                feature_index: 0,
                kind: "HwPositionWithDuration".into(),
                value: 0.5,
                duration_ms: Some(300),
            }))
            .unwrap();
        a.read(b"M0128\r");
        b.read(b"L0500I300\n");
        a.sender.send(Request::Stop(a.device.id.clone())).unwrap();
        a.read(b"M00\r");
        tokio::join!(a.shutdown(), b.shutdown());
    }
}
