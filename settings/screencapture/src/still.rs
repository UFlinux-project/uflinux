//! Save compositor frames in the configured screenshot format.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use settings_core::CaptureFormat;

use crate::backend::{Outcome, Target};
use crate::wayland_capture::Client;

pub struct Window {
    pub identifier: String,
    pub label: String,
    pub app: String,
}

pub fn windows() -> Result<Vec<Window>, String> {
    let client = Client::connect(&AtomicBool::new(false))?;
    let mut windows: Vec<_> = client
        .windows()?
        .filter(|window| !window.identifier.is_empty())
        .map(|window| Window {
            identifier: window.identifier.clone(),
            app: window.app.clone(),
            label: match (window.title.is_empty(), window.app.is_empty()) {
                (false, false) => format!("{} — {}", window.title, window.app),
                (false, true) => window.title.clone(),
                (true, false) => window.app.clone(),
                (true, true) => crate::tr("Untitled window"),
            },
        })
        .collect();
    windows.sort_by(|a, b| a.label.cmp(&b.label).then(a.identifier.cmp(&b.identifier)));
    Ok(windows)
}

pub fn capture(
    target: &Target,
    path: &Path,
    format: CaptureFormat,
    include_cursor: bool,
) -> Outcome {
    match capture_image(target, include_cursor).and_then(|image| save(&image, path, format)) {
        Ok(()) => Outcome::Saved(path.to_owned()),
        Err(error) => Outcome::Failed(error),
    }
}

fn capture_image(target: &Target, cursor: bool) -> Result<gdk_pixbuf::Pixbuf, String> {
    let cancel = AtomicBool::new(false);
    let mut client = Client::connect(&cancel)?;
    let (width, height, pixels) = match target {
        Target::Window(identifier) => {
            let window = client
                .windows()?
                .find(|window| window.identifier == *identifier)
                .cloned()
                .ok_or(crate::mark("The selected window was closed"))?;
            client.window_frame(&window, cursor, None, &cancel)?
        }
        Target::Screen(monitor, _) | Target::Area(monitor, _) => {
            let crop = match target {
                Target::Area(_, region) => Some(crate::wayland_capture::Crop {
                    origin: (region.x, region.y),
                    extent: (region.width, region.height),
                    output: (region.output.width(), region.output.height()),
                }),
                _ => None,
            };
            client.output_frame(monitor, cursor, crop, &cancel)?
        }
    };
    let image = gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(pixels),
        gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        width,
        height,
        width * 4,
    );
    Ok(image)
}

fn save(image: &gdk_pixbuf::Pixbuf, path: &Path, format: CaptureFormat) -> Result<(), String> {
    let bytes = match format {
        CaptureFormat::Png => image
            .save_to_bufferv("png", &[])
            .map_err(|error| error.to_string())?,
        CaptureFormat::Jpeg => image
            .save_to_bufferv("jpeg", &[("quality", "95")])
            .map_err(|error| error.to_string())?,
        CaptureFormat::Webp => {
            let mut output = std::ptr::null_mut();
            let pixels = image.read_pixel_bytes();
            // The pixbuf owns valid RGBA rows for the duration of the call.
            let len = unsafe {
                WebPEncodeLosslessRGBA(
                    pixels.as_ref().as_ptr(),
                    image.width(),
                    image.height(),
                    image.rowstride(),
                    &mut output,
                )
            };
            if len == 0 {
                return Err(crate::mark("Could not encode WebP screenshot").into());
            }
            let result = write_image(path, unsafe { std::slice::from_raw_parts(output, len) });
            unsafe { WebPFree(output.cast()) };
            return result;
        }
    };
    write_image(path, &bytes)
}

fn write_image(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    if let Err(error) = std::io::Write::write_all(&mut file, bytes) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error.to_string());
    }
    Ok(())
}

#[link(name = "webp")]
unsafe extern "C" {
    fn WebPEncodeLosslessRGBA(
        rgba: *const u8,
        width: i32,
        height: i32,
        stride: i32,
        output: *mut *mut u8,
    ) -> usize;
    fn WebPFree(pointer: *mut libc::c_void);
}

pub fn preview(id: &str, limit: (u32, u32)) -> Result<(i32, i32, Vec<u8>), String> {
    let cancel = AtomicBool::new(false);
    let mut client = Client::connect(&cancel)?;
    let window = client
        .windows()?
        .find(|window| window.identifier == id)
        .cloned()
        .ok_or(crate::mark("The selected window was closed"))?;
    client.window_frame(&window, false, Some(limit), &cancel)
}

pub async fn bounds(id: &str) -> Option<(i32, i32, i32, i32)> {
    use glib::variant::ToVariant;
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    bus.call_future(
        Some("org.uflinux.Compositor1"),
        "/org/uflinux/Compositor1",
        "org.uflinux.Compositor1",
        "WindowBounds",
        Some(&(id.parse::<u64>().ok()?,).to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        1000,
    )
    .await
    .ok()?
    .get::<((i32, i32, i32, i32),)>()
    .map(|v| v.0)
}
