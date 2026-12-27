//! One frame per request. No persistent stream or background preview timer.
use super::{Crop, Toplevel, mark};
use glib::{Variant, variant::ToVariant};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const CAST: &str = "org.gnome.Mutter.ScreenCast";
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const SHELL: &str = "org.uflinux.Compositor1";
type Frame = (i32, i32, Vec<u8>);

fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<Variant>,
) -> Result<Variant, String> {
    bus.call_sync(
        Some(if interface == SHELL { SHELL } else { CAST }),
        path,
        interface,
        method,
        args.as_ref(),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
    )
    .map_err(|e| e.to_string())
}

pub fn windows(bus: &gio::DBusConnection) -> Result<HashMap<u32, Toplevel>, String> {
    type Entry = (u64, String, String, bool, bool, bool, bool);
    let (list,) = call(bus, "/org/uflinux/Compositor1", SHELL, "ListWindows", None)?
        .get::<(Vec<Entry>,)>()
        .ok_or(mark("Invalid window list"))?;
    Ok(list
        .into_iter()
        .enumerate()
        .map(|(index, (id, app, title, ..))| {
            (
                index as u32,
                Toplevel {
                    app,
                    title,
                    identifier: id.to_string(),
                    done: true,
                    proxy: None,
                },
            )
        })
        .collect())
}

pub enum Source<'a> {
    Window(&'a str),
    Output(&'a str),
}

pub fn frame(
    bus: &gio::DBusConnection,
    source: Source<'_>,
    cursor: bool,
    limit: Option<(u32, u32)>,
    crop: Option<Crop>,
    cancel: &AtomicBool,
) -> Result<Frame, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(mark("Capture cancelled").into());
    }
    let empty = HashMap::<String, Variant>::new();
    let session = call(
        bus,
        "/org/gnome/Mutter/ScreenCast",
        CAST,
        "CreateSession",
        Some((empty,).to_variant()),
    )?
    .child_value(0);
    let path = session.str().ok_or(mark("Missing session object"))?;
    let context = glib::MainContext::new();
    let result = context.with_thread_default(|| {
        let mut props = HashMap::from([("cursor-mode", u32::from(cursor).to_variant())]);
        let (method, args) = match source {
            Source::Window(id) => {
                let id = id.parse::<u64>().map_err(|e| e.to_string())?;
                props.insert("window-id", id.to_variant());
                props.insert("uflinux-snapshot", true.to_variant());
                if let Some(size) = limit {
                    props.insert("uflinux-thumbnail", size.to_variant());
                }
                ("RecordWindow", (props,).to_variant())
            }
            Source::Output(name) => ("RecordMonitor", (name, props).to_variant()),
        };
        let stream = call(bus, path, SESSION, method, Some(args))?.child_value(0);
        let node = std::rc::Rc::new(std::cell::Cell::new(None));
        let target = node.clone();
        let _subscription = bus.subscribe_to_signal(
            Some(CAST),
            Some("org.gnome.Mutter.ScreenCast.Stream"),
            Some("PipeWireStreamAdded"),
            Some(stream.str().ok_or(mark("Missing stream object"))?),
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| target.set(signal.parameters.child_value(0).get::<u32>()),
        );
        call(bus, path, SESSION, "Start", None)?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let id = context
            .block_on(async {
                while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                    if let Some(id) = node.get() {
                        return Some(id);
                    }
                    glib::timeout_future(Duration::from_millis(5)).await;
                }
                None
            })
            .ok_or(mark("PipeWire frame unavailable"))?;
        read_frame(id, limit, crop, cancel)
    });
    let _ = call(bus, path, SESSION, "Stop", None);
    result.map_err(|e| e.to_string())?
}

// Mutter may put a smaller window inside a larger stream buffer. Work in
// buffer pixels throughout, including on fractional-scale outputs. Let GTK
// center the result in the card instead of baking black bars into the image.
fn thumbnail(
    buffer: &gstreamer::BufferRef,
    info: &gstreamer_video::VideoInfo,
    (max_width, max_height): (u32, u32),
) -> Result<Frame, String> {
    use gstreamer_video::{
        VideoConverter, VideoConverterConfig, VideoCropMeta, VideoFormat, VideoFrameRef, VideoInfo,
        prelude::*,
    };

    let (w, h) = (info.width(), info.height());
    let (x, y, width, height) = buffer
        .meta::<VideoCropMeta>()
        .map(|meta| meta.rect())
        .unwrap_or((0, 0, w, h));
    if width == 0
        || height == 0
        || max_width == 0
        || max_height == 0
        || x.checked_add(width).is_none_or(|right| right > w)
        || y.checked_add(height).is_none_or(|bottom| bottom > h)
    {
        return Err(mark("Invalid window crop").into());
    }
    let ratio = (max_width as f64 / width as f64)
        .min(max_height as f64 / height as f64)
        .min(1.0);
    let ow = ((width as f64 * ratio).round() as u32).max(1);
    let oh = ((height as f64 * ratio).round() as u32).max(1);
    let size = super::buffer_len(ow, oh, true).ok_or(mark("Frame exceeds capture limit"))?;
    let src = VideoFrameRef::from_buffer_ref_readable(buffer, info).map_err(|e| e.to_string())?;
    if src.plane_stride()[0] < w as i32 * 4 {
        return Err(mark("Invalid window stride").into());
    }
    let out = VideoInfo::builder(VideoFormat::Rgba, ow, oh)
        .fps(info.fps())
        .build()
        .map_err(|e| e.to_string())?;
    // A single converter scales from the mapped native frame directly into
    // the small RGBA buffer. No full-size copy or pipeline renegotiation.
    let mut config = VideoConverterConfig::new();
    config.set_resampler_method(gstreamer_video::VideoResamplerMethod::Linear);
    config.set_src_x(x as i32);
    config.set_src_y(y as i32);
    config.set_src_width(Some(width as i32));
    config.set_src_height(Some(height as i32));
    let converter = VideoConverter::new(info, &out, Some(config)).map_err(|e| e.to_string())?;
    let mut result = gstreamer::Buffer::with_size(size).map_err(|e| e.to_string())?;
    {
        let mut dest = VideoFrameRef::from_buffer_ref_writable(result.make_mut(), &out)
            .map_err(|e| e.to_string())?;
        converter.frame_ref(&src, &mut dest);
    }
    let mut pixels = result
        .map_readable()
        .map_err(|e| e.to_string())?
        .as_slice()
        .to_vec();
    // Fast packed conversions can copy the undefined X byte into alpha.
    // Normalize only opaque formats, preserving real window transparency.
    if matches!(info.format(), VideoFormat::Bgrx | VideoFormat::Rgbx) {
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    Ok((ow as i32, oh as i32, pixels))
}

fn read_frame(
    id: u32,
    limit: Option<(u32, u32)>,
    crop: Option<Crop>,
    cancel: &AtomicBool,
) -> Result<Frame, String> {
    use gstreamer::{self as gst, prelude::*};
    use gstreamer_video::{VideoFrameRef, VideoInfo, prelude::*};
    gst::init().map_err(|e| e.to_string())?;
    let transform = if limit.is_some() {
        "video/x-raw,format=(string){ BGRx, BGRA, RGBx, RGBA }"
    } else {
        "videoconvert ! video/x-raw,format=RGBA"
    };
    let pipe = gst::parse::launch(&format!(
        "pipewiresrc path={id} num-buffers=1 ! {transform} ! appsink name=frame sync=false max-buffers=1 wait-on-eos=false"
    )).map_err(|e| e.to_string())?.downcast::<gst::Pipeline>().map_err(|_| mark("Missing capture pipeline"))?;
    let sink = pipe
        .by_name("frame")
        .and_then(|e| e.downcast::<gstreamer_app::AppSink>().ok())
        .ok_or(mark("Missing frame sink"))?;
    let result = (|| {
        pipe.set_state(gst::State::Playing)
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let sample = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(mark("Capture cancelled").into());
            }
            if let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
                break sample;
            }
            if sink.is_eos() || Instant::now() > deadline {
                return Err(mark("PipeWire frame unavailable").into());
            }
        };
        let info = VideoInfo::from_caps(sample.caps().ok_or(mark("No frame format"))?)
            .map_err(|e| e.to_string())?;
        let (w, h) = (info.width(), info.height());
        super::buffer_len(w, h, false).ok_or(mark("Frame exceeds capture limit"))?;
        let buffer = sample.buffer().ok_or(mark("No frame"))?;
        if let Some(limit) = limit {
            return thumbnail(buffer, &info, limit);
        }
        let frame =
            VideoFrameRef::from_buffer_ref_readable(buffer, &info).map_err(|e| e.to_string())?;
        let stride = usize::try_from(frame.plane_stride()[0]).map_err(|e| e.to_string())?;
        let bytes = frame.plane_data(0).map_err(|e| e.to_string())?;
        let (x, y, width, height) = if let Some(area) = crop {
            super::crop_bounds(area, w, h).ok_or(mark("Invalid capture region"))?
        } else {
            (0, 0, w, h)
        };
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in y..y + height {
            let start = row as usize * stride + (x * 4) as usize;
            pixels.extend_from_slice(
                bytes
                    .get(start..start + width as usize * 4)
                    .ok_or(mark("Truncated PipeWire frame"))?,
            );
        }
        Ok((width as i32, height as i32, pixels))
    })();
    let _ = pipe.set_state(gst::State::Null);
    result
}

#[test]
#[ignore = "Needs UFlinux compositor, Meta-0, a visible window, PipeWire and WirePlumber"]
fn capture_virtual_monitor_and_thumbnail() {
    let cancel = AtomicBool::new(false);
    let mut client = super::Client::connect(&cancel).unwrap();
    let window = client.windows().unwrap().next().unwrap().clone();
    let (w, h, pixels) = client
        .window_frame(&window, false, Some((320, 180)), &cancel)
        .unwrap();
    assert!(w > 0 && w <= 320 && h > 0 && h <= 180);
    assert_eq!(pixels.len(), (w * h * 4) as usize);
    assert!(pixels.chunks_exact(4).any(|p| p[0] > 25));
    let (w, h, pixels) = client.window_frame(&window, false, None, &cancel).unwrap();
    // gtk4-demo occupies only part of the virtual 1280 × 720 output.
    assert!(w > 0 && w < 1280 && h > 0 && h <= 720);
    assert_eq!(pixels.len(), (w * h * 4) as usize);
    let crop = Crop {
        origin: (41, 32),
        extent: (463, 220),
        output: (1280, 720),
    };
    let (w, h, pixels) = client
        .output_frame("Meta-0", true, Some(crop), &cancel)
        .unwrap();
    assert_eq!((w, h, pixels.len()), (463, 220, 463 * 220 * 4));
}

#[test]
fn thumbnails_fit_the_visible_window_without_borders() {
    use gstreamer_video::{VideoCropMeta, VideoFormat, VideoInfo};
    // riscv64 packages are compiled through qemu-user TCG, and starting
    // GStreamer there dies inside its own libraries, which takes this whole test
    // binary with it before any test can report anything. The scaling below is
    // what the three architectures that compile natively check, and a riscv64
    // machine runs the same code under a kernel rather than an emulator. Skip the
    // phase for that architecture, as the audio protocol check does for the same
    // emulator, and say so where a failing run would print it.
    if cfg!(target_arch = "riscv64") {
        eprintln!("Thumbnail scaling skipped: GStreamer does not start under qemu-user TCG.");
        return;
    }
    // Scaling is library code, so nothing here asks a plugin for anything, and a
    // build root is not a place to trust the loader that reading a registry of
    // them needs. The variables are set before the start, which is the only
    // moment they are read.
    for name in ["GST_PLUGIN_SYSTEM_PATH", "GST_PLUGIN_PATH"] {
        // SAFETY: this is the only test in the binary that starts GStreamer, and
        // the environment lock keeps the write clear of any concurrent read.
        unsafe { std::env::set_var(name, "") };
    }
    gstreamer::init().unwrap();
    let info = VideoInfo::builder(VideoFormat::Bgrx, 800, 600)
        .build()
        .unwrap();
    for (width, height, expected) in [
        (720, 240, (320, 107)),
        (300, 540, (100, 180)),
        (400, 400, (180, 180)),
        (47, 21, (47, 21)),
    ] {
        // Filled through a buffer of the kind a frame really arrives in, so the
        // converter is given memory of the kind it is written to be given.
        let mut frame = gstreamer::Buffer::with_size(info.size()).unwrap();
        {
            let mut buffer = frame.make_mut();
            let mut map = buffer.map_writable().unwrap();
            let data = map.as_mut_slice();
            for y in 12..12 + height {
                for x in 20..20 + width {
                    let index = ((y * 800 + x) * 4) as usize;
                    data[index..index + 4].copy_from_slice(&[30, 70, 180, 0]);
                }
            }
        }
        VideoCropMeta::add(frame.make_mut(), (20, 12, width, height));
        let (w, h, pixels) = thumbnail(&frame, &info, (320, 180)).unwrap();
        assert_eq!((w, h), expected);
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        assert!(pixels.chunks_exact(4).all(|p| p == [180, 70, 30, 255]));
    }

    let alpha = VideoInfo::builder(VideoFormat::Bgra, 2, 1).build().unwrap();
    let mut rgba = gstreamer::Buffer::with_size(8).unwrap();
    {
        let mut buffer = rgba.make_mut();
        let mut map = buffer.map_writable().unwrap();
        map.as_mut_slice()
            .copy_from_slice(&[12, 39, 42, 87, 0, 0, 0, 0]);
    }
    assert_eq!(
        thumbnail(&rgba, &alpha, (320, 180)).unwrap().2,
        [42, 39, 12, 87, 0, 0, 0, 0]
    );

    let mut frame = gstreamer::Buffer::with_size(info.size()).unwrap();
    let (w, h, _) = thumbnail(&frame, &info, (320, 180)).unwrap();
    assert_eq!((w, h), (240, 180));
    VideoCropMeta::add(frame.make_mut(), (u32::MAX, 0, 10, 10));
    assert!(thumbnail(&frame, &info, (320, 180)).is_err());
}
