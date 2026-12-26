//! Wallpaper drawn by the shell itself. The service still validates and stores
//! the appearance, but the pixels belong to this process, so a wallpaper no
//! longer costs the session a second compositor client and its own heap.
use crate::desktop_icons::{DesktopIcons, Output};
use gtk::{gdk, graphene::Rect, prelude::*, subclass::prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use settings_core::Appearance;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

/// Longest edge a wallpaper is decoded to. The service already refuses images
/// above sixteen megapixels; decoding to the size the output actually has,
/// rather than the size the file has, keeps the surface proportional to the
/// monitor instead of to whatever image the user picked.
const MAX_EDGE: i32 = 4096;
#[path = "native_background.rs"]
mod native_background;
#[path = "wallpaper_cache.rs"]
mod wallpaper_cache;
type Pixels = (glib::Bytes, bool, i32, i32, i32);
type Key = (String, String, i32, i32);

struct Images {
    decoded: RefCell<HashMap<Key, glib::WeakRef<gdk::MemoryTexture>>>,
    loading: RefCell<HashMap<Key, Vec<Weak<Surface>>>>,
}

impl Images {
    fn new() -> Self {
        Self {
            decoded: RefCell::new(HashMap::new()),
            loading: RefCell::new(HashMap::new()),
        }
    }
}

/// Background colour used when a stored colour is invalid.
const FALLBACK: (f64, f64, f64) = (0x10 as f64 / 255., 0x2c as f64 / 255., 0x46 as f64 / 255.);

// Snapshot the shared texture directly. A DrawingArea would retain a separate
// Cairo rendering of the wallpaper for each output.
mod canvas {
    use super::*;

    #[derive(Default)]
    pub struct Canvas {
        pub(super) surface: std::cell::OnceCell<Weak<Surface>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "UflinuxWallpaperCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(surface) = self.surface.get().and_then(Weak::upgrade) {
                let widget = self.obj();
                surface.paint(snapshot, widget.width(), widget.height());
            }
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<canvas::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// One output's wallpaper.
struct Surface {
    owner: Weak<Background>,
    pending: RefCell<Option<std::sync::Arc<()>>>,
    /// The output's name, which decides the entry this surface shows. A
    /// monitor re-created by a hotplug announces itself before its name
    /// arrives, so this starts empty and is filled in when it does.
    output: RefCell<String>,
    monitor: gtk::gdk::Monitor,
    window: gtk::ApplicationWindow,
    canvas: Canvas,
    grid: gtk::Fixed,
    input: Rc<crate::desktop_grid::Grid>,
    color: RefCell<String>,
    /// The wallpaper entry currently painted on this output, if any.
    entry: RefCell<Option<(String, String)>>,
    /// The decoded image behind that entry, keyed by everything that decides
    /// its size, so a new file, fit mode or resolution re-decodes.
    image: RefCell<Option<(Key, gdk::MemoryTexture)>>,
    desired: RefCell<Option<Key>>,
    native: RefCell<Option<(Key, String, String)>>,
    images: Rc<Images>,
    /// The file that last failed to decode, reported through the status action.
    failed: RefCell<Option<String>>,
}

pub struct Background {
    application: gtk::Application,
    surfaces: RefCell<Vec<Rc<Surface>>>,
    appearance: RefCell<Appearance>,
    icons: Rc<DesktopIcons>,
    images: Rc<Images>,
    /// Run after a surface is created or destroyed, so the shell re-reports
    /// what is on screen. A monitor being re-created replaces its surface
    /// without a new appearance ever arriving, and whatever reads the reported
    /// state would otherwise keep the one taken while the surface was gone.
    on_change: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Background {
    pub fn new(
        application: &gtk::Application,
        notifications: &Rc<crate::notifications::Center>,
    ) -> Rc<Self> {
        let background = Rc::new(Self {
            application: application.clone(),
            surfaces: RefCell::new(Vec::new()),
            appearance: RefCell::new(Appearance::default()),
            icons: DesktopIcons::new(notifications),
            images: Rc::new(Images::new()),
            on_change: RefCell::new(None),
        });
        if let Some(display) = gtk::gdk::Display::default() {
            let monitors = display.monitors();
            let weak = Rc::downgrade(&background);
            monitors.connect_items_changed(move |monitors, _, _, _| {
                if let Some(background) = weak.upgrade() {
                    background.sync(monitors);
                }
            });
            background.sync(&monitors);
        }
        background.icons.connect();
        background
    }

    /// Paints the appearance the service published. Called once the service
    /// state has arrived and again whenever `Changed` carries a different one.
    pub fn set(self: &Rc<Self>, appearance: Appearance) {
        let insets = appearance.desktop.insets();
        if self.icons.insets.replace(insets) != insets {
            self.icons.schedule();
        }
        *self.appearance.borrow_mut() = appearance;
        let appearance = self.appearance.borrow();
        for surface in self.surfaces.borrow().iter() {
            surface.retarget(&appearance);
        }
    }

    /// Installs the callback run once the surfaces no longer match the monitors.
    pub fn set_on_change(&self, on_change: Rc<dyn Fn()>) {
        *self.on_change.borrow_mut() = Some(on_change);
    }

    /// Points one surface back at the current appearance and lets the shell
    /// re-report what is on screen, for when its output's name arrives only
    /// after the surface was made.
    fn refresh(self: &Rc<Self>, surface: &Rc<Surface>) {
        surface.retarget(&self.appearance.borrow());
        self.sync_icons();
        let on_change = self.on_change.borrow().clone();
        if let Some(on_change) = on_change {
            on_change();
        }
    }

    /// What is on screen, so a test can wait for a wallpaper instead of sleeping
    /// and so a broken image is visible without staring at the monitor.
    pub fn status(&self) -> serde_json::Value {
        let surfaces = self.surfaces.borrow();
        serde_json::json!({
            "outputs": surfaces
                .iter()
                .map(|surface| {
                    let entry = surface.entry.borrow().clone();
                    serde_json::json!({
                        "output": surface.output.borrow().clone(),
                        "renderer": if surface.native.borrow().is_some() {"mutter"} else {"gtk"},
                        "file": entry.as_ref().map(|entry| entry.0.clone()),
                        "fit": entry.as_ref().map(|entry| entry.1.clone()),
                        "color": &*surface.color.borrow(),
                    })
                })
                .collect::<Vec<_>>(),
            "failed": surfaces
                .iter()
                .filter_map(|surface| surface.failed.borrow().clone())
                .collect::<Vec<_>>(),
        })
    }

    fn sync(self: &Rc<Self>, monitors: &gio::ListModel) {
        let current: Vec<_> = (0..monitors.n_items())
            .filter_map(|index| monitors.item(index)?.downcast::<gtk::gdk::Monitor>().ok())
            // A display whose compositor connection broke mid-hotplug keeps
            // the old monitor objects in the list, marked invalid, until the
            // whole list is rebuilt. Building a surface for one of those
            // addresses a wl_output the compositor already destroyed, which
            // the protocol answers by killing the client.
            .filter(|monitor| monitor.is_valid())
            .collect();
        let mut changed = false;
        self.surfaces.borrow_mut().retain(|surface| {
            let keep = current.contains(&surface.monitor);
            if !keep {
                surface.window.destroy();
                changed = true;
            }
            keep
        });
        for monitor in current {
            let known = self
                .surfaces
                .borrow()
                .iter()
                .any(|surface| surface.monitor == monitor);
            if known {
                continue;
            }
            if let Some(surface) = self.create(&monitor) {
                surface.retarget(&self.appearance.borrow());
                // A monitor that has just re-appeared often has no name yet,
                // because the compositor announces it before sending the
                // output's details. Watch for the name so the surface can
                // match a per-output entry and report what it really shows.
                let weak = Rc::downgrade(self);
                let weak_surface = Rc::downgrade(&surface);
                monitor.connect_notify_local(Some("connector"), move |monitor, _| {
                    let (Some(background), Some(surface)) =
                        (weak.upgrade(), weak_surface.upgrade())
                    else {
                        return;
                    };
                    let Some(name) = monitor.connector() else {
                        return;
                    };
                    let name = name.to_string();
                    if name.is_empty() || *surface.output.borrow() == name {
                        return;
                    }
                    *surface.output.borrow_mut() = name;
                    background.refresh(&surface);
                });
                self.surfaces.borrow_mut().push(surface);
                changed = true;
            }
        }
        // A surface that replaced the one lost with its monitor is only visible
        // to the rest of the shell once the reported state is taken again.
        if changed {
            self.sync_icons();
            let on_change = self.on_change.borrow().clone();
            if let Some(on_change) = on_change {
                on_change();
            }
        }
    }

    fn sync_icons(&self) {
        self.icons.set_outputs(
            self.surfaces
                .borrow()
                .iter()
                .filter_map(|surface| {
                    let connector = surface.output.borrow();
                    if connector.is_empty() {
                        return None;
                    }
                    Some(Output {
                        connector: connector.clone(),
                        window: surface.window.clone(),
                        grid: surface.grid.clone(),
                        input: surface.input.clone(),
                    })
                })
                .collect(),
        );
    }

    fn create(self: &Rc<Self>, monitor: &gtk::gdk::Monitor) -> Option<Rc<Surface>> {
        let window = gtk::ApplicationWindow::builder()
            .application(&self.application)
            .title(crate::tr("UFlinux wallpaper"))
            .decorated(false)
            .build();
        if gtk4_layer_shell::is_supported() {
            window.init_layer_shell();
            window.set_namespace(Some("uflinux-desktop-wallpaper"));
            window.set_layer(Layer::Background);
            window.set_monitor(Some(monitor));
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
            // The wallpaper covers the whole output, so it reserves nothing and
            // lets the panel keep its exclusive zone.
            window.set_exclusive_zone(0);
            window.set_keyboard_mode(KeyboardMode::OnDemand);
        } else if uflinux_settings_daemon::compositor::active() {
            if let Some(connector) = monitor.connector() {
                window.set_title(Some(&format!("uflinux:wallpaper:{connector}")));
                window.set_default_size(monitor.geometry().width(), monitor.geometry().height());
            }
        }
        window.add_css_class("uf-wallpaper");
        let canvas = glib::Object::new::<Canvas>();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&canvas));
        let grid = gtk::Fixed::new();
        grid.set_direction(gtk::TextDirection::Ltr);
        overlay.add_overlay(&grid);
        window.set_child(Some(&overlay));
        let weak = Rc::downgrade(&self.icons);
        let input = crate::desktop_grid::Grid::install(&overlay, move |method, request| {
            if let Some(icons) = weak.upgrade() {
                icons.action(method, request)
            }
        });
        let icons = Rc::downgrade(&self.icons);
        window.connect_realize(move |window| {
            if let Some(surface) = window.surface() {
                let icons = icons.clone();
                surface.connect_layout(move |_, _, _| {
                    if let Some(icons) = icons.upgrade() {
                        icons.schedule();
                    }
                });
            }
        });
        let surface = Rc::new(Surface {
            owner: Rc::downgrade(self),
            pending: RefCell::default(),
            output: RefCell::new(
                monitor
                    .connector()
                    .map(|name| name.to_string())
                    .unwrap_or_default(),
            ),
            monitor: monitor.clone(),
            window,
            canvas,
            grid,
            input,
            color: RefCell::new(String::new()),
            entry: RefCell::new(None),
            image: RefCell::new(None),
            desired: RefCell::new(None),
            native: RefCell::new(None),
            images: self.images.clone(),
            failed: RefCell::new(None),
        });
        let _ = surface.canvas.imp().surface.set(Rc::downgrade(&surface));
        surface.window.present();
        Some(surface)
    }
}

impl Surface {
    /// Points this output at whatever the appearance now says it should show,
    /// dropping the decoded image so the next draw decodes the new one.
    fn retarget(&self, appearance: &Appearance) {
        let output = self.output.borrow();
        let (wallpaper, color) = appearance.background(&output);
        let changed = match (wallpaper.as_ref(), self.entry.borrow().as_ref()) {
            (Some(w), Some((path, fit))) => w.file != *path || w.fit != *fit,
            (None, None) => false,
            _ => true,
        };
        let retry = self.failed.take().is_some();
        if !changed && !retry && *self.color.borrow() == color {
            return;
        }
        *self.color.borrow_mut() = color.to_owned();
        // Native wallpapers include the composited background color.
        self.clear_native();
        self.desired.take();
        if changed || retry {
            self.entry
                .replace(wallpaper.map(|w| (w.file.clone(), w.fit.clone())));
            self.image.take();
        }
        self.canvas.queue_draw();
    }

    fn paint(self: &Rc<Self>, snapshot: &gtk::Snapshot, width: i32, height: i32) {
        if let Some((key, _, _)) = self.native.borrow().as_ref() {
            if (key.2, key.3) == (width, height) {
                return;
            }
        }
        if self.native.borrow().is_some() {
            self.clear_native();
        }
        let bounds = Rect::new(0., 0., width as f32, height as f32);
        let (r, g, b) = parse_color(&self.color.borrow());
        snapshot.append_color(&gdk::RGBA::new(r as f32, g as f32, b as f32, 1.), &bounds);
        let Some((file, fit)) = self.entry.borrow().clone() else {
            return;
        };
        let Some(texture) = self.decoded(&file, &fit, width, height) else {
            return;
        };
        let size = (texture.width(), texture.height());
        let (sx, sy) = paint_scale(&fit, (width, height), size);
        let w = (sx * f64::from(size.0)) as f32;
        let h = (sy * f64::from(size.1)) as f32;
        if fit == "tile" {
            let tile = Rect::new(0., 0., w, h);
            snapshot.push_repeat(&bounds, Some(&tile));
            snapshot.append_texture(&texture, &tile);
        } else {
            let x = (width as f32 - w) / 2.;
            let y = (height as f32 - h) / 2.;
            snapshot.push_clip(&bounds);
            // Keep odd-sized, unscaled images on pixel boundaries.
            if fit == "center" {
                snapshot.append_scaled_texture(
                    &texture,
                    gtk::gsk::ScalingFilter::Nearest,
                    &Rect::new(x.ceil(), y.ceil(), w, h),
                );
            } else {
                snapshot.append_texture(&texture, &Rect::new(x, y, w, h));
            }
        }
        snapshot.pop();
    }

    /// Share the decoded pixels between equal outputs. The cache holds weak
    /// references so unplugging the last consumer releases the pixel buffer.
    fn decoded(
        self: &Rc<Self>,
        file: &str,
        fit: &str,
        width: i32,
        height: i32,
    ) -> Option<gdk::MemoryTexture> {
        let key = (file.to_string(), fit.to_string(), width, height);
        if let Some((cached, texture)) = self.image.borrow().as_ref() {
            if *cached == key {
                return Some(texture.clone());
            }
        }
        if self.desired.borrow().as_ref() == Some(&key) {
            return None;
        }
        self.image.take();
        self.desired.replace(Some(key.clone()));
        if wallpaper_cache::eligible(file) && self.handoff(key.clone(), None) {
            return None;
        }
        self.decode(key)
    }

    fn decode(self: &Rc<Self>, key: Key) -> Option<gdk::MemoryTexture> {
        let mut decoded = self.images.decoded.borrow_mut();
        decoded.retain(|_, image| image.upgrade().is_some());
        if let Some(image) = decoded.get(&key).and_then(glib::WeakRef::upgrade) {
            self.image.replace(Some((key, image.clone())));
            self.failed.take();
            return Some(image);
        }
        drop(decoded);
        let mut loading = self.images.loading.borrow_mut();
        if let Some(waiters) = loading.get_mut(&key) {
            waiters.push(Rc::downgrade(self));
            return None;
        }
        loading.insert(key.clone(), vec![Rc::downgrade(self)]);
        drop(loading);
        let images = Rc::downgrade(&self.images);
        let (file, fit, width, height) = key.clone();
        glib::spawn_future_local(async move {
            let decoded = gio::spawn_blocking(move || {
                let pixels = decode_target(&file, &fit, width, height)
                    .and_then(|(w, h)| {
                        gdk_pixbuf::Pixbuf::from_file_at_scale(&file, w, h, false).ok()
                    })
                    .or_else(|| {
                        // Alpine can run without a working sandboxed pixbuf loader
                        // during first login. Only use the direct decoder for our
                        // own installed wallpapers.
                        if !wallpaper_cache::eligible(&file) {
                            return None;
                        }
                        let texture = gdk::Texture::from_filename(&file).ok()?;
                        let (w, h) =
                            decode_size((texture.width(), texture.height()), &fit, width, height);
                        #[allow(deprecated)]
                        gdk::pixbuf_get_from_texture(&texture)?.scale_simple(
                            w,
                            h,
                            gdk_pixbuf::InterpType::Bilinear,
                        )
                    })?;
                Some((
                    pixels.read_pixel_bytes(),
                    pixels.has_alpha(),
                    pixels.width(),
                    pixels.height(),
                    pixels.rowstride(),
                ))
            })
            .await
            .ok()
            .flatten();
            let image = decoded
                .clone()
                .map(|(bytes, alpha, width, height, stride)| {
                    let format = if alpha {
                        gdk::MemoryFormat::R8g8b8a8
                    } else {
                        gdk::MemoryFormat::R8g8b8
                    };
                    gdk::MemoryTexture::new(width, height, format, &bytes, stride as usize)
                });
            let Some(images) = images.upgrade() else {
                return;
            };
            let waiters = images.loading.borrow_mut().remove(&key).unwrap_or_default();
            if let Some(image) = &image {
                images
                    .decoded
                    .borrow_mut()
                    .insert(key.clone(), image.downgrade());
            }
            for surface in waiters.into_iter().filter_map(|waiter| waiter.upgrade()) {
                if surface.desired.borrow().as_ref() != Some(&key) {
                    continue;
                }
                if let Some(image) = &image {
                    surface.image.replace(Some((key.clone(), image.clone())));
                    surface.failed.take();
                    if let Some(pixels) = decoded.clone() {
                        surface.handoff(key.clone(), Some(pixels));
                    }
                } else {
                    surface.failed.replace(Some(key.0.clone()));
                }
                surface.canvas.queue_draw();
            }
        });
        None
    }
}

fn decode_target(file: &str, fit: &str, width: i32, height: i32) -> Option<(i32, i32)> {
    let (_, native_width, native_height) = gdk_pixbuf::Pixbuf::file_info(file)?;
    Some(decode_size(
        (native_width.max(1), native_height.max(1)),
        fit,
        width,
        height,
    ))
}

// Let GTK enlarge the texture at paint time. Upscaling during decode keeps
// extra pixels resident for the session without adding detail.
fn decode_size(native: (i32, i32), fit: &str, width: i32, height: i32) -> (i32, i32) {
    // Center and tile draw the image at its own scale, so it must not be shrunk
    // to the output; both are clipped or repeated instead.
    if fit == "center" || fit == "tile" {
        return clamp(native);
    }
    if fit == "stretch" {
        return clamp((width.min(native.0), height.min(native.1)));
    }
    let (scale, _) = paint_scale(fit, (width, height), native);
    let scale = scale.min(1.);
    clamp((
        (f64::from(native.0) * scale).round() as i32,
        (f64::from(native.1) * scale).round() as i32,
    ))
}

/// Shrinks a decode request to `MAX_EDGE` without changing its aspect ratio.
fn clamp(size: (i32, i32)) -> (i32, i32) {
    let (w, h) = (size.0.max(1), size.1.max(1));
    let longest = w.max(h);
    if longest <= MAX_EDGE {
        return (w, h);
    }
    let scale = f64::from(MAX_EDGE) / f64::from(longest);
    (
        (f64::from(w) * scale).round().max(1.) as i32,
        (f64::from(h) * scale).round().max(1.) as i32,
    )
}

/// The colour behind the image. The service only accepts `#rrggbb`, but a
/// release build aborts on a panic and this process is the whole session.
fn parse_color(color: &str) -> (f64, f64, f64) {
    let digits = match color.strip_prefix('#') {
        Some(digits) if digits.len() == 6 => digits,
        _ => return FALLBACK,
    };
    let channel = |range: std::ops::Range<usize>| {
        u8::from_str_radix(&digits[range], 16)
            .map(|value| f64::from(value) / 255.)
            .ok()
    };
    match (channel(0..2), channel(2..4), channel(4..6)) {
        (Some(red), Some(green), Some(blue)) => (red, green, blue),
        _ => FALLBACK,
    }
}

fn paint_scale(mode: &str, (w, h): (i32, i32), (iw, ih): (i32, i32)) -> (f64, f64) {
    let x = w.max(1) as f64 / iw.max(1) as f64;
    let y = h.max(1) as f64 / ih.max(1) as f64;
    match mode {
        "stretch" => (x, y),
        "fit" => (x.min(y), x.min(y)),
        "center" | "tile" => (1., 1.),
        _ => (x.max(y), x.max(y)),
    }
}

#[test]
fn capped_wallpapers_fill_the_canvas() {
    for size in [(4096, 1152), (2304, 4096), (4096, 2304)] {
        let (x, y) = paint_scale("fill", (5120, 2880), size);
        assert!(x * size.0 as f64 >= 5120. && y * size.1 as f64 >= 2880.);
        assert_eq!(x, y);
        assert_eq!(paint_scale("tile", (5120, 2880), size), (1., 1.));
    }
}

#[test]
fn wallpaper_decode_only_downsamples() {
    let native = (2560, 1600);
    for mode in ["fill", "fit", "stretch", "center", "tile"] {
        assert_eq!(decode_size(native, mode, 3840, 2160), native);
    }
    assert_eq!(decode_size(native, "fill", 1920, 1080), (1920, 1200));
    assert_eq!(decode_size(native, "fit", 1920, 1080), (1728, 1080));
    assert_eq!(decode_size(native, "stretch", 3840, 1080), (2560, 1080));
    assert_eq!(decode_size((8192, 1024), "fill", 3840, 2160), (4096, 512));
}
