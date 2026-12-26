//! Requests from the sandbox portal share the shell's access dialog. A
//! shortcut registration is valid only for the lifetime of its session.
use crate::{
    core::{
        DBUS_PATH, request::run_request, response::Response, session::Session,
        session_manager::SessionManager,
    },
    gui::UiProxy,
    portals::access::gui::AccessUi,
    tr,
};
use futures_util::StreamExt;
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};
use tokio::sync::{Mutex, Notify};
use zbus::{
    ObjectServer, fdo, interface,
    message::Header,
    zvariant::{OwnedObjectPath, OwnedValue, Str, Value},
};

type Options = HashMap<String, OwnedValue>;
type Shortcut = (String, Options);
type Reply = Response<Options>;
type Capture = fn() -> Result<String, String>;
pub static CAPTURE: OnceLock<Capture> = OnceLock::new();
const COMPOSITOR: &str = "org.uflinux.Compositor1";
const PATH: &str = "/org/uflinux/Compositor1";
const KEYS: &str = "org.freedesktop.impl.portal.GlobalShortcuts";

fn sender(header: &Header<'_>) -> fdo::Result<String> {
    header
        .sender()
        .map(|name| name.as_str().to_owned())
        .ok_or_else(|| fdo::Error::Failed("Missing sender".into()))
}

fn prompt(app: &str, parent: String, title: String, body: String, grant: String) -> AccessUi {
    AccessUi {
        app_id: app.into(),
        parent_window: parent,
        activation_token: None,
        title,
        subtitle: app.into(),
        body,
        modal: true,
        deny_label: Some(tr("Cancel")),
        grant_label: Some(grant),
        icon: None,
        choices: None,
    }
}

pub struct Screenshot(pub UiProxy, pub SessionManager);

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }

    async fn screenshot(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Reply> {
        let request = prompt(
            &app_id,
            parent_window,
            tr("Share a screenshot?"),
            tr(
                "The app will receive an image of your primary display, including any visible windows.",
            ),
            tr("Share Screenshot"),
        );
        Ok(run_request(
            server,
            self.1.clone(),
            &app_id,
            &sender(&header)?,
            handle,
            async {
                let Some(capture) = CAPTURE.get() else {
                    return Response::other();
                };
                if let Err(e) = request.run(&self.0).await {
                    return Response::from_ui_error(e);
                }
                match tokio::task::spawn_blocking(*capture).await {
                    Ok(Ok(uri)) => {
                        Response::success(HashMap::from([("uri".into(), Str::from(uri).into())]))
                    }
                    Ok(Err(error)) => {
                        eprintln!("Screenshot failed {error}");
                        Response::other()
                    }
                    Err(_) => Response::other(),
                }
            },
        )
        .await)
    }

    async fn pick_color(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Reply> {
        Ok(run_request(
            server,
            self.1.clone(),
            &app_id,
            &sender(&header)?,
            handle,
            async {
                let Some(frame) = FRAME.get() else {
                    return Response::other();
                };
                let Ok(Ok((w, h, pixels))) = tokio::task::spawn_blocking(*frame).await else {
                    return Response::other();
                };
                match select_color(&self.0, app_id.clone(), w, h, pixels).await {
                    Ok(rgb) => match OwnedValue::try_from(Value::from(rgb)) {
                        Ok(value) => Response::success(HashMap::from([("color".into(), value)])),
                        Err(_) => Response::other(),
                    },
                    Err(error) => Response::from_ui_error(error),
                }
            },
        )
        .await)
    }
}

type Frame = fn() -> Result<(i32, i32, Vec<u8>), String>;
pub static FRAME: OnceLock<Frame> = OnceLock::new();

fn pixel_index(w: i32, h: i32, width: f64, height: f64, x: f64, y: f64) -> Option<usize> {
    let scale = (width / f64::from(w)).min(height / f64::from(h));
    if scale <= 0. {
        return None;
    }
    let x = ((x - width / 2.) / scale + f64::from(w) / 2.).floor() as i32;
    let y = ((y - height / 2.) / scale + f64::from(h) / 2.).floor() as i32;
    ((0..w).contains(&x) && (0..h).contains(&y)).then(|| 4 * (y as usize * w as usize + x as usize))
}

async fn select_color(
    proxy: &UiProxy,
    app: String,
    w: i32,
    h: i32,
    rgba: Vec<u8>,
) -> Result<(f64, f64, f64), crate::gui::UiError> {
    use crate::gui::{PortalDispatcher, UiError, dialog::CustomDialog, run_ui_task};
    use gtk4::{gdk, glib, prelude::*};
    run_ui_task(
        proxy,
        move |send, context, closed| {
            let dialog = CustomDialog::new(&tr("Pick a Color"), true);
            dialog.window.set_default_size(850, 620);
            let text = gtk4::Label::new(Some(&tr("Select a pixel to share its color.")));
            text.set_xalign(0.);
            text.add_css_class("title-3");
            dialog.content_area.append(&text);
            let app = gtk4::Label::new(Some(&app));
            app.set_xalign(0.);
            app.add_css_class("dim-label");
            dialog.content_area.append(&app);
            let bytes = glib::Bytes::from_owned(rgba);
            let texture =
                gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &bytes, w as usize * 4);
            let image = gtk4::Picture::for_paintable(&texture);
            image.set_vexpand(true);
            image.set_can_shrink(true);
            image.set_cursor_from_name(Some("crosshair"));
            dialog.content_area.append(&image);
            let cancel = gtk4::Button::with_label(&tr("Cancel"));
            dialog.action_area.append(&cancel);
            let value = gtk4::Label::new(None);
            value.add_css_class("monospace");
            dialog.action_area.prepend(&value);
            let sample = move |widget: &gtk4::Widget, x, y| {
                let i = pixel_index(w, h, widget.width().into(), widget.height().into(), x, y)?;
                Some((bytes[i], bytes[i + 1], bytes[i + 2]))
            };
            let hover = gtk4::EventControllerMotion::new();
            let preview = sample.clone();
            hover.connect_motion(move |motion, x, y| {
                let Some(widget) = motion.widget() else {
                    return;
                };
                value.set_label(
                    &preview(&widget, x, y)
                        .map(|(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}"))
                        .unwrap_or_default(),
                );
            });
            image.add_controller(hover);
            let click = gtk4::GestureClick::new();
            let accept = send.clone();
            click.connect_released(move |gesture, _, x, y| {
                let Some(widget) = gesture.widget() else {
                    return;
                };
                if let Some((r, g, b)) = sample(&widget, x, y) {
                    let _ = accept.dispatch(Ok((
                        f64::from(r) / 255.,
                        f64::from(g) / 255.,
                        f64::from(b) / 255.,
                    )));
                }
            });
            image.add_controller(click);
            let reject = send.clone();
            cancel.connect_clicked(move |_| {
                let _ = reject.dispatch(Err(UiError::Rejected));
            });
            let keys = gtk4::EventControllerKey::new();
            let escape = send.clone();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    let _ = escape.dispatch(Err(UiError::Rejected));
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            dialog.window.add_controller(keys);
            dialog.window.connect_close_request(move |_| {
                let _ = send.dispatch(Err(UiError::Rejected));
                glib::Propagation::Proceed
            });
            dialog.window.present();
            context.spawn_local(async move {
                let _ = closed.await;
                dialog.window.destroy();
            });
        },
        || UiError::Closed,
    )
    .await
}

#[test]
fn sampling_respects_letterboxing() {
    assert_eq!(pixel_index(100, 50, 200., 200., 0., 49.), None);
    assert_eq!(pixel_index(100, 50, 200., 200., 0., 50.), Some(0));
    assert_eq!(pixel_index(100, 50, 200., 200., 199., 149.), Some(4 * 4999));
    assert_eq!(pixel_index(100, 50, 200., 200., 199., 150.), None);
}

#[derive(Clone)]
struct Key {
    id: String,
    trigger: String,
    description: String,
    action: u32,
}
struct Owner {
    app: String,
    sender: String,
    keys: Vec<Key>,
}
type Owners = Arc<Mutex<HashMap<OwnedObjectPath, Owner>>>;

fn accelerator(trigger: &str) -> Option<String> {
    let mut parts = trigger.split('+').collect::<Vec<_>>();
    let key = parts.pop()?;
    if key.is_empty()
        || key.len() > 40
        || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return None;
    }
    let mut prefix = String::new();
    for modifier in parts {
        prefix.push_str(match modifier {
            "CTRL" => "<Control>",
            "ALT" => "<Alt>",
            "LOGO" | "SUPER" => "<Super>",
            "SHIFT" => "<Shift>",
            _ => return None,
        });
    }
    if prefix.is_empty() || prefix == "<Shift>" {
        return None;
    }
    Some(prefix + key)
}

fn list(keys: &[Key]) -> Reply {
    let entries: Vec<Shortcut> = keys
        .iter()
        .map(|k| {
            (
                k.id.clone(),
                HashMap::from([
                    (
                        "description".into(),
                        Str::from(k.description.clone()).into(),
                    ),
                    (
                        "trigger_description".into(),
                        Str::from(k.trigger.clone()).into(),
                    ),
                ]),
            )
        })
        .collect();
    let Ok(value) = OwnedValue::try_from(Value::from(entries)) else {
        return Response::other();
    };
    Response::success(HashMap::from([("shortcuts".into(), value)]))
}

pub struct Shortcuts {
    proxy: UiProxy,
    manager: SessionManager,
    sessions: Owners,
}
impl Shortcuts {
    pub fn new(proxy: UiProxy, manager: SessionManager) -> Self {
        let sessions = Owners::default();
        let bus = manager.connection().clone();
        let owners = sessions.clone();
        tokio::spawn(async move {
            let Ok(compositor) = zbus::Proxy::new(&bus, COMPOSITOR, PATH, COMPOSITOR).await else {
                return;
            };
            let Ok(mut events) = compositor.receive_signal("Shortcut").await else {
                return;
            };
            while let Some(event) = events.next().await {
                let Ok((action, down, time)) = event.body().deserialize::<(u32, bool, u64)>()
                else {
                    continue;
                };
                let target = owners.lock().await.iter().find_map(|(path, owner)| {
                    owner
                        .keys
                        .iter()
                        .find(|k| k.action == action)
                        .map(|key| (path.clone(), key.id.clone()))
                });
                if let Some((path, id)) = target {
                    let signal = if down { "Activated" } else { "Deactivated" };
                    let _ = bus
                        .emit_signal(
                            None::<&str>,
                            DBUS_PATH,
                            KEYS,
                            signal,
                            &(path, id, time, Options::new()),
                        )
                        .await;
                }
            }
        });
        Self {
            proxy,
            manager,
            sessions,
        }
    }
}

#[interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl Shortcuts {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    async fn create_session(
        &self,
        #[zbus(header)] header: Header<'_>,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Options,
    ) -> fdo::Result<Reply> {
        let sender = sender(&header)?;
        let cancel = Arc::new(Notify::new());
        let manager = self.manager.clone();
        let path = session_handle;
        if !path
            .as_str()
            .starts_with("/org/freedesktop/portal/desktop/session/")
            || manager
                .register(&app_id, &sender, path.as_str(), cancel.clone())
                .is_err()
        {
            return Ok(Response::other());
        }
        let session = Session::new(path.as_str().into(), Some(cancel.clone()));
        if !matches!(
            manager
                .connection()
                .object_server()
                .at(&path, session)
                .await,
            Ok(true)
        ) {
            manager.unregister(&app_id, &sender, path.as_str());
            return Ok(Response::other());
        }
        let owners = self.sessions.clone();
        owners.lock().await.insert(
            path.clone(),
            Owner {
                app: app_id.clone(),
                sender: sender.clone(),
                keys: vec![],
            },
        );
        tokio::spawn(async move {
            cancel.notified().await;
            let bus = manager.connection();
            let owner = owners.lock().await.remove(&path);
            if let Some(owner) = owner {
                for key in owner.keys {
                    let _ = bus
                        .call_method(
                            Some(COMPOSITOR),
                            PATH,
                            Some(COMPOSITOR),
                            "UnbindShortcut",
                            &(key.action,),
                        )
                        .await;
                }
            }
            manager.unregister(&app_id, &sender, path.as_str());
            let _ = bus.object_server().remove::<Session, _>(&path).await;
        });
        Ok(Response::success(Options::new()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn bind_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<Shortcut>,
        parent_window: String,
        _options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<Reply> {
        let sender = sender(&header)?;
        let Some(app) = self
            .sessions
            .lock()
            .await
            .get(&session_handle)
            .filter(|o| o.sender == sender && o.keys.is_empty())
            .map(|o| o.app.clone())
        else {
            return Ok(Response::other());
        };
        let mut pending = Vec::new();
        for (id, properties) in shortcuts.into_iter().take(16) {
            let text = |name| properties.get(name).and_then(|v| <&str>::try_from(v).ok());
            let Some(trigger) = text("preferred_trigger") else {
                continue;
            };
            let Some(key) = accelerator(trigger) else {
                continue;
            };
            let description = text("description").unwrap_or(&id).to_string();
            if description.len() > 100 || description.chars().any(char::is_control) {
                continue;
            }
            pending.push((
                key,
                Key {
                    id,
                    description,
                    trigger: trigger.into(),
                    action: 0,
                },
            ));
        }
        if pending.is_empty() {
            return Ok(list(&[]));
        }
        let body = pending
            .iter()
            .map(|(_, k)| format!("{}  ·  {}", k.trigger, k.description))
            .collect::<Vec<_>>()
            .join("\n");
        let request = prompt(
            &app,
            parent_window,
            tr("Allow global shortcuts?"),
            body,
            tr("Allow"),
        );
        let approved: Reply =
            run_request(server, self.manager.clone(), &app, &sender, handle, async {
                match request.run(&self.proxy).await {
                    Ok(_) => Response::success(Options::new()),
                    Err(e) => Response::from_ui_error(e),
                }
            })
            .await;
        if approved.0 != 0 {
            return Ok(approved);
        }
        let bus = self.manager.connection();
        let mut sessions = self.sessions.lock().await;
        let Some(owner) = sessions
            .get_mut(&session_handle)
            .filter(|o| o.sender == sender && o.keys.is_empty())
        else {
            return Ok(Response::other());
        };
        for (accelerator, mut key) in pending {
            let Ok(reply) = bus
                .call_method(
                    Some(COMPOSITOR),
                    PATH,
                    Some(COMPOSITOR),
                    "BindShortcut",
                    &(accelerator,),
                )
                .await
            else {
                continue;
            };
            if let Ok(action) = reply.body().deserialize::<u32>()
                && action != 0
            {
                key.action = action;
                owner.keys.push(key);
            }
        }
        Ok(list(&owner.keys))
    }

    async fn list_shortcuts(
        &self,
        #[zbus(header)] header: Header<'_>,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
    ) -> fdo::Result<Reply> {
        let sender = sender(&header)?;
        let sessions = self.sessions.lock().await;
        Ok(sessions
            .get(&session_handle)
            .filter(|o| o.sender == sender)
            .map_or_else(Response::other, |o| list(&o.keys)))
    }

    #[zbus(signal)]
    async fn activated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: OwnedObjectPath,
        shortcut_id: String,
        timestamp: u64,
        options: Options,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn deactivated(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: OwnedObjectPath,
        shortcut_id: String,
        timestamp: u64,
        options: Options,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn shortcuts_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<Shortcut>,
    ) -> zbus::Result<()>;
}

#[test]
fn portal_key_translation() {
    assert_eq!(
        accelerator("CTRL+SHIFT+f").as_deref(),
        Some("<Control><Shift>f")
    );
    for key in ["f", "SHIFT+x", "CTRL+", "CTRL+<Alt>q"] {
        assert!(accelerator(key).is_none());
    }
}
