//! Desktop1 client. The file manager owns the files and their placements.
/// Flags a label this file hands straight to a GTK setter, so the message
/// extractor still picks it up; the label is translated at `tr` time.
const fn mark(text: &str) -> &str {
    text
}
use crate::desktop_grid as input;
use crate::textures;
use glib::variant::ToVariant;
use gtk::prelude::*;
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    path::Path,
    rc::Rc,
    time::Duration,
};

const NAME: &str = "org.uflinux.FileManager.Desktop1";
const PATH: &str = "/org/uflinux/FileManager/Desktop";
const RENDERER: &str = "org.uflinux.FileManager.Desktop.Renderer";
const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const CELL: i32 = 96;
const INSET: i32 = 8;
const ICON: i32 = 48;
const CALL_TIMEOUT: i32 = 2000;

#[derive(Clone)]
pub struct Output {
    pub connector: String,
    pub window: gtk::ApplicationWindow,
    pub grid: gtk::Fixed,
    pub input: Rc<input::Grid>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Geometry {
    monitor: u8,
    columns: u16,
    rows: u16,
    cell_w: i32,
    cell_h: i32,
}

impl Geometry {
    fn for_size(monitor: u8, width: i32, height: i32) -> Option<Self> {
        let columns = ((width - INSET) / CELL).min(64);
        let rows = ((height - INSET) / CELL).min(512);
        (columns > 0 && rows > 0).then_some(Self {
            monitor,
            columns: columns as u16,
            rows: rows as u16,
            cell_w: CELL,
            cell_h: CELL,
        })
    }

    fn contains(self, cell: Slot) -> bool {
        cell.monitor == self.monitor && cell.col < self.columns && cell.row < self.rows
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
struct Slot {
    monitor: u8,
    col: u16,
    row: u16,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Item {
    id: String,
    name: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    link: bool,
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
    kind: Kind,
    tooltip: Option<String>,
    at: Option<Slot>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    File,
    Directory,
    Launcher,
}

impl Kind {
    fn fallback(self) -> &'static str {
        match self {
            Self::File => "text-x-generic",
            Self::Directory => "folder",
            Self::Launcher => "application-x-executable",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "lowercase")]
enum Reply {
    Ok,
    Model {
        version: u32,
        generation: u64,
        desktop: String,
        #[serde(default)]
        writable: bool,
        #[serde(default)]
        thumbnails: bool,
        thumbnail_size: Option<u32>,
        #[serde(default)]
        items: Vec<Item>,
    },
    Thumbnail {
        format: String,
        fd: Option<i32>,
    },
}

struct Tile {
    item: Item,
    grid: gtk::Fixed,
    widget: gtk::Box,
    thumbnail: Option<u32>,
    writable: bool,
}

impl Drop for Tile {
    fn drop(&mut self) {
        self.grid.remove(&self.widget);
    }
}

struct Thumbnail {
    image: glib::WeakRef<gtk::Image>,
    path: String,
    request_size: u32,
    display_size: i32,
}

#[derive(Default)]
pub struct DesktopIcons {
    pub insets: Cell<[i32; 4]>,
    painted_origin: Cell<[i32; 2]>,
    painted_directory: RefCell<String>,
    notifications: std::rc::Weak<crate::notifications::Center>,
    writable: Cell<bool>,
    bus: RefCell<Option<gio::DBusConnection>>,
    subscriptions: RefCell<Vec<gio::SignalSubscription>>,
    outputs: RefCell<Vec<Output>>,
    monitor_ids: RefCell<HashMap<String, u8>>,
    grids: RefCell<Vec<Geometry>>,
    sent: RefCell<Vec<Geometry>>,
    generation: Cell<Option<u64>>,
    epoch: Cell<u64>,
    timer: RefCell<Option<glib::SourceId>>,
    busy: Cell<bool>,
    dirty: Cell<bool>,
    tiles: RefCell<HashMap<String, Tile>>,
    thumbnails: RefCell<VecDeque<Thumbnail>>,
    decoding: Cell<usize>,
}

impl DesktopIcons {
    pub fn new(notifications: &Rc<crate::notifications::Center>) -> Rc<Self> {
        let mut icons = Self::default();
        icons.notifications = Rc::downgrade(notifications);
        Rc::new(icons)
    }
    pub fn connect(self: &Rc<Self>) {
        if !gtk4_layer_shell::is_supported() && !uflinux_settings_daemon::compositor::active() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
                return;
            };
            // REPLACE_EXISTING | DO_NOT_QUEUE. The Files fallback allows replacement.
            let Ok(reply) = bus
                .call_future(
                    Some(DBUS),
                    DBUS_PATH,
                    DBUS,
                    "RequestName",
                    Some(&(RENDERER, 6u32).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    CALL_TIMEOUT,
                )
                .await
            else {
                return;
            };
            if !matches!(reply.get::<(u32,)>(), Some((1 | 4,))) {
                return;
            }
            if let Some(icons) = weak.upgrade() {
                icons.subscribe(&bus);
                icons.bus.replace(Some(bus));
                icons.schedule();
            }
        });
    }

    fn subscribe(self: &Rc<Self>, bus: &gio::DBusConnection) {
        let weak = Rc::downgrade(self);
        let changed = bus.subscribe_to_signal(
            Some(NAME),
            Some(NAME),
            Some("Changed"),
            Some(PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef { parameters, .. }| {
                #[derive(Deserialize)]
                struct Change {
                    generation: u64,
                }
                let Some(icons) = weak.upgrade() else { return };
                let Some((body,)) = parameters.get::<(String,)>() else {
                    return;
                };
                let Ok(change) = serde_json::from_str::<Change>(&body) else {
                    return;
                };
                if icons
                    .generation
                    .get()
                    .is_none_or(|drawn| change.generation > drawn)
                {
                    icons.schedule();
                }
            },
        );
        let weak = Rc::downgrade(self);
        let owner = bus.subscribe_to_signal(
            Some(DBUS),
            Some(DBUS),
            Some("NameOwnerChanged"),
            Some(DBUS_PATH),
            Some(NAME),
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef { parameters, .. }| {
                let Some(icons) = weak.upgrade() else { return };
                let Some((_, previous, current)) = parameters.get::<(String, String, String)>()
                else {
                    return;
                };
                if !previous.is_empty() {
                    icons.epoch.set(icons.epoch.get().wrapping_add(1));
                    icons.generation.set(None);
                    icons.sent.borrow_mut().clear();
                    icons.tiles.borrow_mut().clear();
                    icons.writable.set(false);
                    for output in icons.outputs.borrow().iter() {
                        output.input.update(
                            0,
                            "",
                            false,
                            input::Shape::default(),
                            std::iter::empty(),
                        )
                    }
                    icons.update_input_regions();
                    icons.thumbnails.borrow_mut().clear();
                }
                if !current.is_empty() || !previous.is_empty() {
                    icons.schedule();
                }
            },
        );
        self.subscriptions.borrow_mut().extend([changed, owner]);
    }

    pub fn set_outputs(self: &Rc<Self>, outputs: Vec<Output>) {
        self.outputs.replace(outputs);
        self.schedule();
    }

    pub fn schedule(self: &Rc<Self>) {
        if self.bus.borrow().is_none() {
            return;
        }
        let mut timer = self.timer.borrow_mut();
        if let Some(old) = timer.take() {
            old.remove();
        }
        let weak = Rc::downgrade(self);
        *timer = Some(glib::timeout_add_local_once(
            Duration::from_millis(100),
            move || {
                if let Some(icons) = weak.upgrade() {
                    icons.timer.borrow_mut().take();
                    icons.refresh();
                }
            },
        ));
    }

    fn geometries(&self) -> Vec<Geometry> {
        let mut ids = self.monitor_ids.borrow_mut();
        let mut outputs = self.outputs.borrow().clone();
        outputs.sort_by(|a, b| a.connector.cmp(&b.connector));
        outputs
            .into_iter()
            .filter_map(|output| {
                let monitor = if let Some(id) = ids.get(&output.connector) {
                    *id
                } else {
                    let id = (0..=u8::MAX).find(|id| !ids.values().any(|used| used == id))?;
                    ids.insert(output.connector, id);
                    id
                };
                let [b, l, r, t] = self.insets.get();
                Geometry::for_size(
                    monitor,
                    output.window.width() - l - r,
                    output.window.height() - b - t,
                )
            })
            .take(8)
            .collect()
    }

    fn refresh(self: &Rc<Self>) {
        let grids = self.geometries();
        self.grids.replace(grids.clone());
        self.tiles.borrow_mut().retain(|_, tile| {
            self.outputs
                .borrow()
                .iter()
                .any(|output| output.grid == tile.grid)
                && tile
                    .item
                    .at
                    .is_some_and(|slot| grids.iter().any(|g| g.contains(slot)))
        });
        self.update_input_regions();
        if self.busy.get() {
            self.dirty.set(true);
            return;
        }
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        if grids.is_empty() {
            return;
        }
        self.busy.set(true);
        let send_geometry = *self.sent.borrow() != grids;
        let epoch = self.epoch.get();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let geometry_ok = !send_geometry
                || matches!(
                    call(
                        &bus,
                        "SetGeometry",
                        json!({"method":"set-geometry","monitors":grids})
                    )
                    .await,
                    Ok(Reply::Ok)
                );
            let model = if geometry_ok {
                call(&bus, "GetModel", json!({"method":"get-model"}))
                    .await
                    .ok()
            } else {
                None
            };
            let Some(icons) = weak.upgrade() else { return };
            icons.busy.set(false);
            if icons.epoch.get() == epoch {
                if geometry_ok {
                    icons.sent.replace(grids.clone());
                }
                if *icons.grids.borrow() == grids {
                    if let Some(model) = model {
                        icons.paint(model);
                    }
                }
            }
            if icons.dirty.replace(false) {
                icons.schedule();
            }
        });
    }

    fn paint(self: &Rc<Self>, reply: Reply) {
        let Reply::Model {
            version: 1,
            generation,
            desktop,
            writable,
            thumbnails,
            thumbnail_size,
            items,
        } = reply
        else {
            return;
        };
        if self
            .generation
            .get()
            .is_some_and(|drawn| generation < drawn)
        {
            return;
        }
        if *self.painted_directory.borrow() != desktop {
            self.tiles.borrow_mut().clear();
            self.thumbnails.borrow_mut().clear();
            self.painted_directory.replace(desktop.clone());
        }
        self.generation.set(Some(generation));
        self.writable.set(writable);
        let grids = self.grids.borrow();
        let ids = self.monitor_ids.borrow();
        let outputs = self.outputs.borrow();
        // Panel placement can move every icon without changing a single
        // provider slot. Keep the existing widgets and decoded thumbnails.
        let [_, left, _, top] = self.insets.get();
        let moved = self.painted_origin.replace([left, top]) != [left, top];
        let mut previous = std::mem::take(&mut *self.tiles.borrow_mut());
        let mut next = HashMap::new();
        for item in items.into_iter().take(2048) {
            let Some(slot) = item
                .at
                .filter(|&slot| grids.iter().any(|grid| grid.contains(slot)))
            else {
                continue;
            };
            let Some(output) = outputs
                .iter()
                .find(|output| ids.get(&output.connector) == Some(&slot.monitor))
            else {
                continue;
            };
            let mut components = Path::new(&item.id).components();
            if !matches!(components.next(), Some(std::path::Component::Normal(name)) if name == item.id.as_str())
                || components.next().is_some()
                || next.contains_key(&item.id)
            {
                continue;
            }
            let mut old = previous.remove(&item.id);
            // A Place changes geometry only. Keep the decoded image and focus.
            if let Some(tile) = old.as_mut()
                && (moved || tile.item.at != item.at)
            {
                let x = f64::from(INSET + self.insets.get()[1] + i32::from(slot.col) * CELL);
                let y = f64::from(INSET + self.insets.get()[3] + i32::from(slot.row) * CELL);
                if tile.grid == output.grid {
                    tile.grid.move_(&tile.widget, x, y)
                } else {
                    tile.grid.remove(&tile.widget);
                    output.grid.put(&tile.widget, x, y);
                    tile.grid = output.grid.clone()
                }
                tile.item.at = item.at;
            }
            let tile = match old {
                Some(tile)
                    if tile.item == item
                        && tile.grid == output.grid
                        && tile.thumbnail
                            == thumbnails.then_some(thumbnail_size.unwrap_or(128))
                        && tile.writable == writable =>
                {
                    tile
                }
                _ => self.create_tile(
                    item,
                    slot,
                    output,
                    writable,
                    thumbnails.then_some((&desktop, thumbnail_size.unwrap_or(128))),
                ),
            };
            next.insert(tile.item.id.clone(), tile);
        }
        for output in outputs.iter() {
            let Some(grid) = grids
                .iter()
                .find(|g| Some(&g.monitor) == ids.get(&output.connector))
            else {
                continue;
            };
            let shape = input::Shape {
                monitor: grid.monitor,
                columns: grid.columns,
                rows: grid.rows,
                width: CELL,
                height: CELL,
                inset: [INSET + self.insets.get()[1], INSET + self.insets.get()[3]],
            };
            output.input.update(
                generation,
                &desktop,
                writable,
                shape,
                next.values().filter_map(|t| {
                    let p = t.item.at?;
                    (p.monitor == grid.monitor).then(|| input::Tile {
                        id: t.item.id.clone(),
                        app: t.item.app_id.clone(),
                        folder: t.item.kind == Kind::Directory,
                        pos: input::Pos {
                            monitor: p.monitor,
                            col: p.col,
                            row: p.row,
                        },
                        widget: t.widget.clone().upcast(),
                    })
                }),
            );
        }
        self.tiles.replace(next);
        drop(previous);
        self.update_input_regions();
        self.load_thumbnails();
    }

    fn update_input_regions(&self) {
        for output in self.outputs.borrow().iter() {
            if let Some(surface) = output.window.surface() {
                if gtk4_layer_shell::is_supported() {
                    output.window.set_keyboard_mode(KeyboardMode::OnDemand);
                }
                surface.set_input_region(None);
            }
        }
    }

    fn create_tile(
        self: &Rc<Self>,
        item: Item,
        slot: Slot,
        output: &Output,
        writable: bool,
        thumbnail: Option<(&String, u32)>,
    ) -> Tile {
        let name = if item.name.is_empty() {
            &item.id
        } else {
            &item.name
        };
        // Grid hit testing and folder drops use the whole cell. Only its
        // contents have rounded corners.
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("desktop-icon");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        content.set_vexpand(true);
        widget.append(&content);
        widget.set_focusable(true);
        widget.set_size_request(CELL, CELL);
        widget.set_valign(gtk::Align::Center);
        widget.set_tooltip_text(Some(item.tooltip.as_deref().unwrap_or(name)));
        widget.update_property(&[gtk::accessible::Property::Label(name)]);
        let image = gtk::Image::new();
        image.set_pixel_size(ICON);
        if item.icon.starts_with('/') {
            let icon = gio::FileIcon::new(&gio::File::for_path(&item.icon));
            image.set_from_gicon(&icon);
        } else {
            // GTK tries every candidate in the current theme before moving
            // to hicolor, where many apps install their only icon.
            let theme = gtk::IconTheme::for_display(&image.display());
            let name = if !item.icon.is_empty() && theme.has_icon(&item.icon) {
                &item.icon
            } else {
                item.kind.fallback()
            };
            image.set_icon_name(Some(name));
        }
        content.append(&image);
        let label = gtk::Label::new(Some(name));
        label.set_wrap(true);
        label.set_lines(2);
        label.set_max_width_chars(10);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        content.append(&label);
        let x = f64::from(INSET + self.insets.get()[1] + i32::from(slot.col) * CELL);
        let y = f64::from(INSET + self.insets.get()[3] + i32::from(slot.row) * CELL);
        output.grid.put(&widget, x, y);

        if let Some((desktop, size)) = thumbnail.filter(|_| item.kind == Kind::File && !item.link) {
            let path = Path::new(desktop).join(&item.id);
            if path.is_absolute() {
                let display_size = (ICON * output.window.scale_factor()).clamp(ICON, 512);
                let bucket = (display_size as u32).next_power_of_two().max(128);
                self.thumbnails.borrow_mut().push_back(Thumbnail {
                    image: image.downgrade(),
                    path: path.to_string_lossy().into_owned(),
                    request_size: size.clamp(128, bucket),
                    display_size,
                });
            }
        }
        Tile {
            item,
            grid: output.grid.clone(),
            widget,
            thumbnail: thumbnail.map(|(_, size)| size),
            writable,
        }
    }

    pub fn action(&self, method: &'static str, request: serde_json::Value) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let notifications = self.notifications.clone();
        glib::MainContext::default().spawn_local(async move {
            if let Err(error) = call(&bus, method, request).await {
                if method == "CreateAppShortcut"
                    && let Some(n) = notifications.upgrade()
                {
                    n.report(&crate::tr("Could not create desktop shortcut"), &error);
                }
                eprintln!("Desktop icons {method}: {error}");
            }
        });
    }

    fn load_thumbnails(self: &Rc<Self>) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let limit = if crate::low_memory() || settings_core::memory::pressure() {
            1
        } else {
            2
        };
        while self.decoding.get() < limit {
            let Some(job) = self.thumbnails.borrow_mut().pop_front() else {
                break;
            };
            if job.image.upgrade().is_none() {
                continue;
            }
            self.decoding.set(self.decoding.get() + 1);
            let weak = Rc::downgrade(self);
            let bus = bus.clone();
            glib::MainContext::default().spawn_local(async move {
                if let Some(picture) = thumbnail(&bus, &job).await {
                    if let (Some(image), Ok(texture)) =
                        (job.image.upgrade(), textures::for_pixbuf(&picture))
                    {
                        image.set_paintable(Some(&texture));
                    }
                }
                if let Some(icons) = weak.upgrade() {
                    icons.decoding.set(icons.decoding.get() - 1);
                    icons.load_thumbnails();
                }
            });
        }
    }
}

impl Drop for DesktopIcons {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.get_mut().take() {
            timer.remove();
        }
        self.subscriptions.get_mut().clear();
        if let Some(bus) = self.bus.get_mut().take() {
            bus.call(
                Some(DBUS),
                DBUS_PATH,
                DBUS,
                "ReleaseName",
                Some(&(RENDERER,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                CALL_TIMEOUT,
                gio::Cancellable::NONE,
                |_| {},
            );
        }
    }
}

pub fn trash_pinned(id: String, app_id: String, app: std::rc::Weak<crate::app::App>) {
    glib::spawn_future_local(async move {
        let result = match gio::bus_get_future(gio::BusType::Session).await {
            Ok(bus) => {
                call(
                    &bus,
                    "TrashAppShortcut",
                    json!({"method":"trash-app-shortcut","id":id,"app_id":app_id}),
                )
                .await
            }
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = result
            && let Some(app) = app.upgrade()
        {
            app.notifications.report(
                &crate::tr("App pinned, but the desktop shortcut could not be moved to Trash"),
                &e,
            );
        }
    });
}

async fn call(
    bus: &gio::DBusConnection,
    method: &str,
    body: serde_json::Value,
) -> Result<Reply, String> {
    let result = bus
        .call_future(
            Some(NAME),
            PATH,
            NAME,
            method,
            Some(&(body.to_string(),).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT,
        )
        .await
        .map_err(|error| error.to_string())?;
    decode(&result).ok_or_else(|| mark("Invalid desktop provider reply").into())
}

fn decode(reply: &glib::Variant) -> Option<Reply> {
    let (body,) = reply.get::<(String,)>()?;
    if body.len() > 2 * 1024 * 1024 {
        return None;
    }
    serde_json::from_str(&body).ok()
}

async fn thumbnail(bus: &gio::DBusConnection, job: &Thumbnail) -> Option<gdk_pixbuf::Pixbuf> {
    let body = json!({"method":"request-thumbnail","path":job.path,"size":job.request_size});
    let (reply, descriptors) = bus
        .call_with_unix_fd_list_future(
            Some(NAME),
            PATH,
            NAME,
            "RequestThumbnail",
            Some(&(body.to_string(),).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT,
            None::<&gio::UnixFDList>,
        )
        .await
        .ok()?;
    let Reply::Thumbnail {
        format,
        fd: Some(index),
    } = decode(&reply)?
    else {
        return None;
    };
    if format != "png" {
        return None;
    }
    let stream = gio_unix::InputStream::take_fd(descriptors?.get(index).ok()?);
    gdk_pixbuf::Pixbuf::from_stream_at_scale_future(
        &stream,
        job.display_size,
        job.display_size,
        true,
    )
    .await
    .ok()
}
