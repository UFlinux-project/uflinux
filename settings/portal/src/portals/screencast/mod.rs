mod gui;
mod mutter;

use crate::{
    core::{request::run_request, response::Response, session_manager::SessionManager},
    gui::UiProxy,
    tr,
};
use futures_util::StreamExt;
use mutter::{Inventory, Recording, Source};
use parking_lot::Mutex;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, oneshot, watch},
    time::timeout,
};
use zbus::{
    ObjectServer, Proxy, fdo, interface,
    message::Header,
    object_server::SignalEmitter,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const FRONTEND: &str = "org.freedesktop.portal.Desktop";
const MONITOR: u32 = 1;
const WINDOW: u32 = 2;
const VIRTUAL: u32 = 4;
const TYPES: u32 = MONITOR | WINDOW | VIRTUAL;
const CURSORS: u32 = 7;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
type Options = HashMap<String, OwnedValue>;
type Reply = Response<Options>;

struct Selection {
    types: u32,
    cursor: u32,
    multiple: bool,
    persist: u32,
    restore: Option<OwnedValue>,
}

fn number(options: &Options, key: &str, default: u32) -> Option<u32> {
    options
        .get(key)
        .map_or(Some(default), |value| u32::try_from(value).ok())
}

impl Selection {
    fn parse(mut options: Options) -> Option<Self> {
        let types = number(&options, "types", MONITOR)?;
        let cursor = number(&options, "cursor_mode", 1)?;
        let persist = number(&options, "persist_mode", 0)?;
        let multiple = options
            .get("multiple")
            .map_or(Some(false), |v| bool::try_from(v).ok())?;
        if types == 0 || types & !TYPES != 0 || persist > 2 {
            return None;
        }
        let cursor = match cursor {
            1 => 0, // Hidden
            2 => 1, // Embedded
            4 => 2, // Metadata
            _ => return None,
        };
        Some(Self {
            types,
            cursor,
            multiple,
            persist,
            restore: options.remove("restore_data"),
        })
    }
}

enum Phase {
    Created,
    Selected(Selection),
    Starting,
}

struct Cast {
    owner: String,
    app: String,
    phase: Mutex<Phase>,
    stop: watch::Sender<bool>,
    ready: Mutex<Option<oneshot::Sender<Recording>>>,
}

struct CastSession(Arc<Cast>);

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl CastSession {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    fn close(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        if header.sender().map(|name| name.as_str()) != Some(self.0.owner.as_str()) {
            return Err(fdo::Error::AccessDenied(
                "ScreenCast session belongs to another connection".into(),
            ));
        }
        self.0.stop.send_replace(true);
        Ok(())
    }

    #[zbus(signal)]
    async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

pub struct ScreenCast {
    ui: UiProxy,
    manager: SessionManager,
    sessions: Arc<Mutex<HashMap<OwnedObjectPath, Arc<Cast>>>>,
}

impl ScreenCast {
    pub fn new(ui: UiProxy, manager: SessionManager) -> Self {
        Self {
            ui,
            manager,
            sessions: Arc::default(),
        }
    }

    async fn frontend(&self, header: &Header<'_>) -> fdo::Result<String> {
        let owner = timeout(
            STARTUP_TIMEOUT,
            mutter::owner(self.manager.connection(), FRONTEND),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|owner| {
            header
                .sender()
                .is_some_and(|sender| sender.as_str() == owner)
        })
        .ok_or_else(|| {
            fdo::Error::AccessDenied("ScreenCast requires the desktop portal frontend".into())
        })?;
        Ok(owner)
    }

    fn session(&self, path: &OwnedObjectPath, owner: &str, app: &str) -> Option<Arc<Cast>> {
        self.sessions
            .lock()
            .get(path)
            .filter(|cast| cast.owner == owner && cast.app == app && !*cast.stop.borrow())
            .cloned()
    }

    async fn record(
        &self,
        mut selection: Selection,
        app_id: &str,
        parent_window: String,
        activation_token: Option<String>,
    ) -> Result<(Recording, Options), Reply> {
        let types = selection.types;
        let read = || async {
            timeout(
                STARTUP_TIMEOUT,
                Inventory::read(self.manager.connection(), types),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(Response::other)
        };
        let mut inventory = read().await?;
        if inventory.targets.is_empty() {
            return Err(Response::other());
        }
        let restored = selection
            .restore
            .take()
            .filter(|_| selection.persist != 0)
            .and_then(|data| inventory.restore(app_id, data, selection.multiple));
        let (sources, remember) = if let Some(sources) = restored {
            (sources, true)
        } else {
            let chooser = gui::choose(
                &self.ui,
                app_id.to_owned(),
                parent_window,
                activation_token,
                std::mem::take(&mut inventory.targets),
                selection.multiple,
                selection.persist != 0,
            );
            tokio::select! {
                choice = chooser => choice.map_err(Response::from_ui_error)?,
                _ = mutter::wait_until_unavailable(self.manager.connection()) => return Err(Response::other()),
            }
        };
        let current = read().await?;
        if !current.same_session(&inventory) || !current.still_has(&sources) {
            return Err(Response::other());
        }
        let (recording, streams) = match timeout(
            STARTUP_TIMEOUT,
            Recording::start(&sources, selection.cursor, &current.owner),
        )
        .await
        {
            Ok(Ok(started)) => started,
            Ok(Err(error)) => {
                tracing::warn!(%error, "Could not start Mutter ScreenCast");
                return Err(Response::other());
            }
            Err(_) => {
                tracing::warn!("Timed out starting Mutter ScreenCast");
                return Err(Response::other());
            }
        };
        let mut results = Options::from([("streams".into(), streams)]);
        if let Some(data) = remember
            .then(|| current.remember(app_id, &sources))
            .flatten()
        {
            results.insert("persist_mode".into(), selection.persist.into());
            results.insert("restore_data".into(), data);
        } else {
            results.insert("persist_mode".into(), 0u32.into());
        }
        Ok((recording, results))
    }
}

#[interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        TYPES
    }

    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        CURSORS
    }

    #[zbus(out_args("response", "results"))]
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Reply> {
        let frontend = Proxy::new_owned(
            self.manager.connection().clone(),
            FRONTEND,
            crate::core::DBUS_PATH,
            "org.freedesktop.portal.ScreenCast",
        )
        .await?;
        let mut owner_changed = frontend.receive_owner_changed().await?;
        let owner = self.frontend(&header).await?;
        let (stop, mut closing) = watch::channel(false);
        let (ready, recording) = oneshot::channel::<Recording>();
        let gone = Arc::new(Notify::new());
        let cast = Arc::new(Cast {
            owner,
            app: app_id,
            phase: Mutex::new(Phase::Created),
            stop,
            ready: Mutex::new(Some(ready)),
        });
        if !server
            .at(&session_handle, CastSession(cast.clone()))
            .await?
        {
            return Ok(Response::other());
        }
        if self
            .manager
            .register(
                &cast.app,
                &cast.owner,
                session_handle.as_str(),
                gone.clone(),
            )
            .is_err()
        {
            let _ = server.remove::<CastSession, _>(&session_handle).await;
            return Ok(Response::other());
        }
        self.sessions
            .lock()
            .insert(session_handle.clone(), cast.clone());

        let sessions = self.sessions.clone();
        let server = server.clone();
        let manager = self.manager.clone();
        tokio::spawn(async move {
            let compositor_closed = async {
                let Ok(mut recording) = recording.await else {
                    return false;
                };
                recording.closed().await;
                true
            };
            let notify_frontend = tokio::select! {
                biased;
                _ = closing.wait_for(|closed| *closed) => false,
                _ = owner_changed.next() => false,
                _ = gone.notified() => false,
                closed = compositor_closed => closed,
            };
            cast.stop.send_replace(true);
            if notify_frontend
                && let Ok(emitter) = SignalEmitter::new(manager.connection(), &session_handle)
            {
                let _ = CastSession::closed(&emitter).await;
            }
            sessions.lock().remove(&session_handle);
            manager.unregister(&cast.app, &cast.owner, session_handle.as_str());
            let _ = server.remove::<CastSession, _>(&session_handle).await;
        });
        Ok(Response::success(Options::new()))
    }

    #[zbus(out_args("response", "results"))]
    async fn select_sources(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        options: Options,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Reply> {
        let owner = self.frontend(&header).await?;
        let Some(cast) = self.session(&session_handle, &owner, &app_id) else {
            return Ok(Response::other());
        };
        let mut phase = cast.phase.lock();
        if !matches!(*phase, Phase::Created) {
            return Ok(Response::other());
        }
        let Some(selection) = Selection::parse(options) else {
            return Ok(Response::other());
        };
        *phase = Phase::Selected(selection);
        Ok(Response::success(Options::new()))
    }

    #[zbus(out_args("response", "results"))]
    async fn start(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: Options,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Reply> {
        let owner = self.frontend(&header).await?;
        let Some(cast) = self.session(&session_handle, &owner, &app_id) else {
            return Ok(Response::other());
        };
        let selection = {
            let mut phase = cast.phase.lock();
            if !matches!(*phase, Phase::Selected(_)) {
                return Ok(Response::other());
            }
            let Phase::Selected(selection) = std::mem::replace(&mut *phase, Phase::Starting) else {
                unreachable!("phase was selected")
            };
            selection
        };
        let activation_token = options
            .get("activation_token")
            .and_then(|v| <&str>::try_from(v).ok())
            .map(str::to_owned);
        let mut closing = cast.stop.subscribe();
        let response = run_request(server, self.manager.clone(), &app_id, &owner, handle, async {
            let result = tokio::select! {
                biased;
                _ = closing.wait_for(|closed| *closed) => return Response::other(),
                result = self.record(selection, &app_id, parent_window, activation_token) => result,
            };
            let (recording, streams) = match result {
                Ok(result) => result,
                Err(response) => return response,
            };
            if let Some(sender) = cast.ready.lock().take() && sender.send(recording).is_ok() {
                return Response::success(streams);
            }
            Response::other()
        }).await;
        // The frontend closes the session after a failed or cancelled Start.
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_defaults_to_one_monitor_with_hidden_cursor() {
        let selection = Selection::parse(Options::new()).unwrap();
        assert_eq!(selection.types, MONITOR);
        assert_eq!(selection.cursor, 0);
        assert_eq!(selection.persist, 0);
        assert!(!selection.multiple);
    }

    #[test]
    fn rejects_invalid_source_cursor_persistence_and_multiple_options() {
        for (key, value) in [
            ("types", 0u32.into()),
            ("types", 8u32.into()),
            ("cursor_mode", 3u32.into()),
            ("persist_mode", 3u32.into()),
            ("multiple", 1u32.into()),
        ] {
            assert!(Selection::parse(Options::from([(key.into(), value)])).is_none());
        }
        let selection = Selection::parse(Options::from([
            ("types".into(), TYPES.into()),
            ("cursor_mode".into(), 4u32.into()),
            ("persist_mode".into(), 2u32.into()),
            ("multiple".into(), true.into()),
        ]))
        .unwrap();
        assert_eq!(selection.types, TYPES);
        assert_eq!(selection.cursor, 2);
        assert_eq!(selection.persist, 2);
        assert!(selection.multiple);
    }
}
