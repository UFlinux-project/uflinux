//! Publish recording controls on the session bus for the desktop panel.
use gio::prelude::*;

use crate::{backend::Recorder, recording_bus};

const CAST: &str = "org.gnome.Mutter.ScreenCast";
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";

pub struct Controls {
    session: Option<String>,
    closed: Option<gio::SignalSubscription>,
    bus: gio::DBusConnection,
    export: Option<gio::ActionGroupExportId>,
    group: gio::SimpleActionGroup,
}

impl Controls {
    pub fn claim() -> Result<Self, String> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .map_err(|error| error.to_string())?;
        let group = gio::SimpleActionGroup::new();
        let export = bus
            .export_action_group(recording_bus::PATH, &group)
            .map_err(|error| error.to_string())?;
        let controls = Self {
            session: None,
            closed: None,
            bus,
            export: Some(export),
            group,
        };
        // DO_NOT_QUEUE. A second shortcut press must not start a recorder later.
        let result = controls
            .bus
            .call_sync(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "RequestName",
                Some(&(recording_bus::NAME, 4u32).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                2000,
                gio::Cancellable::NONE,
            )
            .map_err(|error| error.to_string())?;
        if result.get::<(u32,)>() != Some((1,)) {
            return Err(crate::mark("A screen recording is already running").into());
        }
        Ok(controls)
    }

    // Keep ownership on the GTK main context until the encoder finishes muxing.
    pub async fn open_stream(&mut self, job: &crate::backend::Job) -> Result<u32, String> {
        use crate::backend::Target;
        use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};
        let call = |path: &str, interface: &str, method: &str, args: Option<glib::Variant>| {
            self.bus.call_future(
                Some(CAST),
                path,
                interface,
                method,
                args.as_ref(),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                3000,
            )
        };
        let empty = HashMap::<String, glib::Variant>::new();
        let reply = call(
            "/org/gnome/Mutter/ScreenCast",
            CAST,
            "CreateSession",
            Some((empty,).to_variant()),
        )
        .await
        .map_err(|e| e.to_string())?;
        let path = reply
            .child_value(0)
            .str()
            .ok_or(crate::mark("Missing session object"))?
            .to_owned();
        self.session = Some(path.clone());
        let closed = Rc::new(Cell::new(false));
        let cancelled = closed.clone();
        self.closed = Some(self.bus.subscribe_to_signal(
            Some(CAST),
            Some(SESSION),
            Some("Closed"),
            Some(&path),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                cancelled.set(true);
                crate::RECORDER.with(|r| {
                    if let Some(recorder) = r.borrow().as_ref() {
                        recorder.stop()
                    }
                });
            },
        ));
        // Embedded cursor, so its position stays aligned with crop and scale.
        let mut props = HashMap::from([(
            "cursor-mode",
            u32::from(job.prefs.include_cursor).to_variant(),
        )]);
        let (method, args) = match &job.target {
            Target::Window(id) => {
                let id = id.parse::<u64>().map_err(|e| e.to_string())?;
                props.insert("window-id", id.to_variant());
                ("RecordWindow", (props,).to_variant())
            }
            Target::Screen(connector, _) | Target::Area(connector, _) => {
                if connector.is_empty() {
                    return Err(crate::mark("Missing display connector").into());
                }
                ("RecordMonitor", (connector, props).to_variant())
            }
        };
        let stream = call(&path, SESSION, method, Some(args))
            .await
            .map_err(|e| e.to_string())?
            .child_value(0);
        let id = Rc::new(Cell::new(None));
        let notify = id.clone();
        let _subscription = self.bus.subscribe_to_signal(
            Some(CAST),
            Some("org.gnome.Mutter.ScreenCast.Stream"),
            Some("PipeWireStreamAdded"),
            Some(stream.str().ok_or(crate::mark("Missing stream object"))?),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| notify.set(signal.parameters.child_value(0).get::<u32>()),
        );
        call(&path, SESSION, "Start", None)
            .await
            .map_err(|e| e.to_string())?;
        for _ in 0..300 {
            if closed.get() {
                return Err(crate::mark("Capture source disappeared").into());
            }
            if let Some(node) = id.get() {
                return Ok(node);
            }
            glib::timeout_future(Duration::from_millis(10)).await;
        }
        Err(crate::mark("PipeWire stream unavailable").into())
    }

    pub fn attach(&self, recorder: &Recorder) {
        let group = &self.group;
        let stop = gio::SimpleAction::new("stop", None);
        let pause = gio::SimpleAction::new_stateful("pause", None, &false.to_variant());
        let started = gio::SimpleAction::new_stateful("started", None, &0i64.to_variant());
        started.set_enabled(false);
        let encoder = gio::SimpleAction::new_stateful("encoder", None, &"".to_variant());
        encoder.set_enabled(false);
        pause.set_enabled(false);
        stop.connect_activate({
            let recorder = recorder.clone();
            let pause = pause.clone();
            move |action, _| {
                action.set_enabled(false);
                pause.set_enabled(false);
                recorder.stop();
            }
        });
        let paused_at = gio::SimpleAction::new_stateful("paused-at", None, &0i64.to_variant());
        paused_at.set_enabled(false);
        group.add_action(&paused_at);
        pause.connect_change_state({
            let started = started.clone();
            let recorder = recorder.clone();
            move |action, state| {
                let Some(paused) = state.and_then(|state| state.get::<bool>()) else {
                    return;
                };
                let previous = paused_at
                    .state()
                    .and_then(|v| v.get::<i64>())
                    .unwrap_or_default();
                if (previous != 0) == paused {
                    return;
                }
                if recorder.set_paused(paused).is_ok() {
                    let now = glib::monotonic_time();
                    if !paused && let Some(start) = started.state().and_then(|v| v.get::<i64>()) {
                        started.set_state(&(start + now - previous).to_variant());
                    }
                    paused_at.set_state(&(if paused { now } else { 0 }).to_variant());
                    action.set_state(&paused.to_variant());
                }
            }
        });
        group.add_action(&started);
        group.add_action(&encoder);
        group.add_action(&pause);
        group.add_action(&stop);
    }

    pub fn mark_started(&self, software: bool) {
        let encoder = if software { "software" } else { "hardware" };
        for (name, value) in [
            ("encoder", encoder.to_variant()),
            ("started", glib::monotonic_time().to_variant()),
        ] {
            if let Some(action) = self
                .group
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_state(&value);
            }
        }
        if self.group.is_action_enabled("stop") {
            if let Some(pause) = self
                .group
                .lookup_action("pause")
                .and_downcast::<gio::SimpleAction>()
            {
                pause.set_enabled(true);
            }
        }
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        self.closed.take();
        if let Some(path) = self.session.take() {
            self.bus.call(
                Some(CAST),
                &path,
                SESSION,
                "Stop",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                1500,
                gio::Cancellable::NONE,
                |_| {},
            );
        }
        // The process exits after releasing the exported controls. D-Bus
        // removes the well-known name when the connection closes.
        if let Some(export) = self.export.take() {
            self.bus.unexport_action_group(export);
        }
    }
}

pub fn stop() -> Result<(), String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|error| error.to_string())?;
    bus.call_sync(
        Some(recording_bus::NAME),
        recording_bus::PATH,
        "org.gtk.Actions",
        "Activate",
        Some(
            &(
                "stop",
                Vec::<glib::Variant>::new(),
                std::collections::HashMap::<String, glib::Variant>::new(),
            )
                .to_variant(),
        ),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}
