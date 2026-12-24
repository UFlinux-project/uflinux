use super::{MONITOR, Options, VIRTUAL, WINDOW};
use futures_util::{StreamExt, future::try_join_all};
use std::time::Duration;
use tokio::time::timeout;
use zbus::{
    Connection, Proxy,
    connection::Builder,
    fdo::DBusProxy,
    names::BusName,
    proxy::{OwnerChangedStream, SignalStream},
    zvariant::{OwnedObjectPath, OwnedValue, Str, Type, Value},
};

const SHELL: &str = "org.uflinux.Compositor1";
const DISPLAY: &str = "org.gnome.Mutter.DisplayConfig";
const CAST: &str = "org.gnome.Mutter.ScreenCast";
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const STREAM: &str = "org.gnome.Mutter.ScreenCast.Stream";
const CAST_PATH: &str = "/org/gnome/Mutter/ScreenCast";
const RESTORE_PROVIDER: &str = "UFLinux";
const RESTORE_VERSION: u32 = 1;

type Monitor = (String, String, String, String);
type Mode = (String, i32, i32, f64, f64, Vec<f64>, Options);
type LogicalMonitor = (i32, i32, f64, u32, bool, Vec<Monitor>, Options);
type DisplayState = (
    u32,
    Vec<(Monitor, Vec<Mode>, Options)>,
    Vec<LogicalMonitor>,
    Options,
);
type Windows = Vec<(u64, String, String, bool, bool, bool, bool)>;
type Streams = Vec<(u32, Options)>;
type SavedSources = (String, Vec<(u32, OwnedValue)>);

fn unpack<T: Type + TryFrom<OwnedValue>>(data: OwnedValue) -> Option<T> {
    // Validate the full shape before asking zvariant to unpack tuple fields.
    let data = match Value::from(data) {
        Value::Value(inner) => OwnedValue::try_from(*inner).ok()?,
        value => OwnedValue::try_from(value).ok()?,
    };
    if data.value_signature() != T::SIGNATURE {
        return None;
    }
    data.try_into().ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Monitor(Monitor),
    Window { id: u64, app: String },
    Virtual,
}

impl Source {
    pub(super) fn kind(&self) -> u32 {
        match self {
            Self::Monitor(..) => MONITOR,
            Self::Window { .. } => WINDOW,
            Self::Virtual => VIRTUAL,
        }
    }

    fn stream_id(&self) -> String {
        match self {
            Self::Monitor((connector, ..)) => format!("monitor:{connector}"),
            Self::Window { id, .. } => format!("window:{id}"),
            Self::Virtual => "virtual".into(),
        }
    }
}

pub(super) struct Target {
    pub source: Source,
    pub label: String,
}

pub(super) struct Inventory {
    pub targets: Vec<Target>,
    generation: String,
    pub owner: String,
}

pub(super) async fn owner(bus: &Connection, service: &'static str) -> zbus::fdo::Result<String> {
    let proxy = DBusProxy::new(bus).await?;
    let name = BusName::try_from(service).expect("constant D-Bus service name");
    Ok(proxy.get_name_owner(name).await?.to_string())
}

impl Inventory {
    pub(super) async fn read(bus: &Connection, types: u32) -> zbus::Result<Self> {
        let shell = owner(bus, SHELL).await?;
        // ListWindows also checks the session lock, even for monitor-only requests.
        let windows: Windows = bus
            .call_method(
                Some(shell.as_str()),
                "/org/uflinux/Compositor1",
                Some(SHELL),
                "ListWindows",
                &(),
            )
            .await?
            .body()
            .deserialize()?;
        let mut targets = Vec::new();
        if types & MONITOR != 0 {
            let state: DisplayState = bus
                .call_method(
                    Some(shell.as_str()),
                    "/org/gnome/Mutter/DisplayConfig",
                    Some(DISPLAY),
                    "GetCurrentState",
                    &(),
                )
                .await?
                .body()
                .deserialize()?;
            // A mirrored group has one logical picture. Offer it once using its first connector.
            for spec in state
                .2
                .into_iter()
                .filter_map(|logical| logical.5.into_iter().next())
            {
                let display_name = state
                    .1
                    .iter()
                    .find(|monitor| monitor.0 == spec)
                    .and_then(|monitor| monitor.2.get("display-name"))
                    .and_then(|name| <&str>::try_from(name).ok());
                let label = match display_name {
                    Some(name) if name != spec.0 => format!("{name} ({})", spec.0),
                    _ => spec.0.clone(),
                };
                targets.push(Target {
                    source: Source::Monitor(spec),
                    label,
                });
            }
        }
        if types & WINDOW != 0 {
            targets.extend(windows.into_iter().map(|(id, app, title, ..)| {
                let label = if title.is_empty() {
                    if app.is_empty() {
                        super::tr("Untitled Window")
                    } else {
                        app.clone()
                    }
                } else {
                    title
                };
                Target {
                    source: Source::Window { id, app },
                    label,
                }
            }));
        }
        if types & VIRTUAL != 0 {
            targets.push(Target {
                source: Source::Virtual,
                label: super::tr("New Virtual Display"),
            });
        }
        Ok(Self {
            targets,
            generation: format!("{}/{}", bus.server_guid(), shell),
            owner: shell,
        })
    }

    pub(super) fn still_has(&self, sources: &[Source]) -> bool {
        sources
            .iter()
            .all(|source| self.targets.iter().any(|target| &target.source == source))
    }

    pub(super) fn same_session(&self, previous: &Self) -> bool {
        self.generation == previous.generation
    }

    pub(super) fn remember(&self, app_id: &str, sources: &[Source]) -> Option<OwnedValue> {
        let entries = sources
            .iter()
            .map(|source| {
                let data = match source {
                    Source::Monitor(spec) => Value::from((self.generation.as_str(), spec.clone())),
                    Source::Window { id, app } => {
                        Value::from((self.generation.as_str(), *id, app.as_str()))
                    }
                    Source::Virtual => Value::from(true),
                };
                Ok((source.kind(), OwnedValue::try_from(data)?))
            })
            .collect::<Result<Vec<_>, zbus::zvariant::Error>>()
            .ok()?;
        let data = OwnedValue::try_from(Value::from((app_id, entries))).ok()?;
        OwnedValue::try_from(Value::from((RESTORE_PROVIDER, RESTORE_VERSION, data))).ok()
    }

    pub(super) fn restore(
        &self,
        app_id: &str,
        data: OwnedValue,
        multiple: bool,
    ) -> Option<Vec<Source>> {
        let (provider, version, data): (String, u32, OwnedValue) = unpack(data)?;
        if provider != RESTORE_PROVIDER || version != RESTORE_VERSION {
            return None;
        }
        let (saved_app, items): SavedSources = unpack(data)?;
        if saved_app != app_id
            || items.is_empty()
            || (!multiple && items.len() != 1)
            || items.len() > self.targets.len()
        {
            return None;
        }
        let mut sources = Vec::with_capacity(items.len());
        for (kind, data) in items {
            let source = match kind {
                MONITOR => {
                    let (generation, spec): (String, Monitor) = unpack(data)?;
                    let same_session = generation == self.generation;
                    let serial = spec.3.trim();
                    let has_serial = !serial.is_empty()
                        && serial != "0"
                        && !serial.eq_ignore_ascii_case("unknown");
                    let mut matches = self.targets.iter().filter_map(|target| {
                        let Source::Monitor(current) = &target.source else {
                            return None;
                        };
                        ((same_session && current == &spec)
                            || (has_serial
                                && (&current.1, &current.2, &current.3)
                                    == (&spec.1, &spec.2, &spec.3)))
                            .then_some(&target.source)
                    });
                    let source = matches.next()?.clone();
                    if matches.next().is_some() {
                        return None;
                    }
                    source
                }
                WINDOW => {
                    let (generation, id, app): (String, u64, String) = unpack(data)?;
                    if generation != self.generation {
                        return None;
                    }
                    Source::Window { id, app }
                }
                VIRTUAL if unpack::<bool>(data)? => Source::Virtual,
                _ => return None,
            };
            if sources.contains(&source)
                || !self.targets.iter().any(|target| target.source == source)
            {
                return None;
            }
            sources.push(source);
        }
        Some(sources)
    }
}

pub(super) async fn wait_until_unavailable(bus: &Connection) -> zbus::Result<()> {
    let proxy = Proxy::new_owned(bus.clone(), SHELL, "/org/uflinux/Compositor1", SHELL).await?;
    let mut windows_changed = proxy.receive_signal("WindowsChanged").await?;
    let mut owner_changed = proxy.receive_owner_changed().await?;
    loop {
        timeout(
            Duration::from_secs(5),
            proxy.call::<_, _, Windows>("ListWindows", &()),
        )
        .await
        .map_err(|error| zbus::Error::Failure(error.to_string()))??;
        tokio::select! {
            Some(_) = windows_changed.next() => {},
            _ = owner_changed.next() => return Ok(()),
        }
    }
}

// Mutter tracks casts by their D-Bus peer. A private connection guarantees that even
// cancelling an in-flight CreateSession call releases the resources it may have created.
struct CastConnection(Connection);

impl Drop for CastConnection {
    fn drop(&mut self) {
        let bus = self.0.clone();
        tokio::spawn(async move {
            let _ = bus.close().await;
        });
    }
}

pub(super) struct Recording {
    _bus: CastConnection,
    closed: SignalStream<'static>,
    owner_changed: OwnerChangedStream<'static>,
}

impl Recording {
    pub(super) async fn start(
        sources: &[Source],
        cursor: u32,
        compositor: &str,
    ) -> zbus::Result<(Self, OwnedValue)> {
        let bus = CastConnection(
            Builder::session()?
                .method_timeout(Duration::from_secs(5))
                .build()
                .await?,
        );
        let service = Proxy::new_owned(bus.0.clone(), CAST, CAST_PATH, CAST).await?;
        let mut owner_changed = service.receive_owner_changed().await?;
        let destination = owner(&bus.0, CAST).await?;
        if destination != compositor {
            return Err(zbus::Error::Failure(
                "The compositor changed before capture".into(),
            ));
        }
        let service = Proxy::new_owned(bus.0.clone(), destination.clone(), CAST_PATH, CAST).await?;
        let path: OwnedObjectPath = service.call("CreateSession", &(Options::new(),)).await?;
        let session = Proxy::new_owned(bus.0.clone(), destination.clone(), path, SESSION).await?;
        let mut closed = session.receive_signal("Closed").await?;

        let prepare = async {
            let mut streams = Vec::with_capacity(sources.len());
            for source in sources {
                let mut properties = Options::from([("cursor-mode".into(), cursor.into())]);
                let path: OwnedObjectPath = match source {
                    Source::Monitor((connector, ..)) => {
                        session
                            .call("RecordMonitor", &(connector, properties))
                            .await?
                    }
                    Source::Window { id, .. } => {
                        properties.insert("window-id".into(), (*id).into());
                        session.call("RecordWindow", &(properties,)).await?
                    }
                    Source::Virtual => session.call("RecordVirtual", &(properties,)).await?,
                };
                let stream =
                    Proxy::new_owned(bus.0.clone(), destination.clone(), path, STREAM).await?;
                let ready = stream.receive_signal("PipeWireStreamAdded").await?;
                streams.push((source, stream, ready));
            }
            session.call::<_, _, ()>("Start", &()).await?;
            let streams: Streams = try_join_all(streams.into_iter().map(
                |(source, stream, mut ready)| async move {
                    let signal = ready.next().await.ok_or_else(|| {
                        zbus::Error::Failure("PipeWire stream ended at startup".into())
                    })?;
                    let node: u32 = signal.body().deserialize()?;
                    let mut properties: Options = stream.get_property("Parameters").await?;
                    properties.retain(|name, _| matches!(name.as_str(), "position" | "size"));
                    properties.insert("source_type".into(), source.kind().into());
                    properties.insert("id".into(), Str::from(source.stream_id()).into());
                    Ok::<_, zbus::Error>((node, properties))
                },
            ))
            .await?;
            Ok::<_, zbus::Error>(OwnedValue::try_from(Value::from(streams))?)
        };
        let streams = tokio::select! {
            result = prepare => result?,
            _ = closed.next() => return Err(zbus::Error::Failure("Mutter closed the capture during startup".into())),
            _ = owner_changed.next() => return Err(zbus::Error::Failure("Mutter restarted during capture startup".into())),
        };
        Ok((
            Self {
                _bus: bus,
                closed,
                owner_changed,
            },
            streams,
        ))
    }

    pub(super) async fn closed(&mut self) {
        tokio::select! {
            _ = self.closed.next() => {},
            _ = self.owner_changed.next() => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inventory(generation: &str, sources: &[Source]) -> Inventory {
        Inventory {
            targets: sources
                .iter()
                .cloned()
                .map(|source| Target {
                    source,
                    label: String::new(),
                })
                .collect(),
            generation: generation.into(),
            owner: ":1.2".into(),
        }
    }

    fn monitor(connector: &str) -> Source {
        Source::Monitor((
            connector.into(),
            "Vendor".into(),
            "Model".into(),
            "1234".into(),
        ))
    }

    #[test]
    fn restore_matches_only_approved_sources_for_the_same_app() {
        let sources = [
            monitor("DP-1"),
            Source::Window {
                id: 7,
                app: "org.uflinux.Files".into(),
            },
            Source::Virtual,
        ];
        let current = inventory("first", &sources);
        let save = || current.remember("org.example.Call", &sources).unwrap();
        assert_eq!(
            current.restore("org.example.Call", save(), true).unwrap(),
            sources
        );
        assert!(current.restore("org.example.Other", save(), true).is_none());
        assert!(current.restore("org.example.Call", save(), false).is_none());
        assert!(
            inventory("new", &sources)
                .restore("org.example.Call", save(), true)
                .is_none()
        );
        assert!(
            inventory("first", &sources[..2])
                .restore("org.example.Call", save(), true)
                .is_none()
        );
    }

    #[test]
    fn restore_matches_a_unique_display_across_compositor_restarts() {
        let sources = [monitor("DP-1")];
        let old = inventory("first", &sources);
        let save = || old.remember("org.example.Call", &sources).unwrap();
        let one = [monitor("DP-2")];
        assert_eq!(
            inventory("new", &one)
                .restore("org.example.Call", save(), false)
                .unwrap(),
            one
        );
        let ambiguous = [monitor("DP-2"), monitor("DP-3")];
        assert!(
            inventory("new", &ambiguous)
                .restore("org.example.Call", save(), false)
                .is_none()
        );
    }

    #[test]
    fn foreign_or_malformed_restore_data_returns_to_the_chooser() {
        let current = inventory("first", &[Source::Virtual]);
        let data =
            OwnedValue::try_from(Value::from(("GNOME", 1u32, OwnedValue::from(true)))).unwrap();
        assert!(current.restore("org.example.Call", data, false).is_none());
        assert!(
            current
                .restore("org.example.Call", 1u32.into(), false)
                .is_none()
        );
    }
}
