//! Mutter's software renderer publishes shared-memory buffers. GSR's PipeWire
//! import expects DMA-BUF, even when its encoder runs on the CPU.
use crate::backend::{Job, Target};
use gstreamer::{self as gst, prelude::*};
use settings_core::{AudioSource, CaptureQuality};

pub fn required() -> bool {
    std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|s| s == "1" || s == "true")
        || !std::fs::read_dir("/dev/dri").is_ok_and(|mut dir| {
            dir.any(|e| e.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("renderD")))
        })
}

pub fn pipeline(job: &Job, node: u32) -> Result<gst::Pipeline, String> {
    gst::init().map_err(|e| e.to_string())?;
    let fps = job.prefs.fps;
    let bitrate = match job.prefs.quality {
        CaptureQuality::Medium => 3000,
        CaptureQuality::High => 6000,
        CaptureQuality::VeryHigh => 10000,
        CaptureQuality::Ultra => 18000,
        CaptureQuality::ConstantBitrate => job.prefs.bitrate_kbps,
    };
    let mux = match job.prefs.container.as_deref() {
        Some("mkv") => "matroskamux",
        Some("flv") => "flvmux",
        _ => "mp4mux",
    };
    // Never interpolate output paths, device strings or arbitrary codec names.
    let mut description = format!(
        "pipewiresrc name=source path={node} keepalive-time=150 do-timestamp=true ! queue name=frames max-size-buffers=3 leaky=downstream ! videocrop name=crop ! videoconvert ! videoscale add-borders=true ! videorate ! capsfilter name=canvas ! x264enc tune=zerolatency speed-preset=ultrafast bitrate={bitrate} key-int-max={fps} ! h264parse ! queue ! {mux} name=mux ! filesink name=file"
    );
    if job.prefs.audio_source != AudioSource::None {
        description.push_str(" audiomixer name=mixer ! audioconvert ! audioresample ! voaacenc ! aacparse ! queue ! mux. ");
        if job.prefs.audio_source != AudioSource::Input {
            description.push_str(" pulsesrc device=@DEFAULT_MONITOR@ ! queue ! audioconvert ! audioresample ! mixer. ");
        }
        if job.prefs.audio_source != AudioSource::Output {
            description.push_str(" pulsesrc ! queue ! audioconvert ! audioresample ! mixer. ");
        }
    }
    let pipe = gst::parse::launch(&description)
        .map_err(|e| e.to_string())?
        .downcast::<gst::Pipeline>()
        .map_err(|_| crate::mark("Missing video pipeline"))?;
    pipe.by_name("file")
        .ok_or(crate::mark("Missing video output"))?
        .set_property("location", job.path.to_string_lossy().as_ref());
    let crop = pipe
        .by_name("crop")
        .ok_or(crate::mark("Missing crop filter"))?;
    let canvas = pipe
        .by_name("canvas")
        .ok_or(crate::mark("Missing video canvas"))?;
    let target = job.target.clone();
    let configured = std::sync::Once::new();
    let filter = crop.downgrade();
    crop.static_pad("sink")
        .ok_or(crate::mark("Missing crop input"))?
        .add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
            let Some(crop) = filter.upgrade() else {
                return gst::PadProbeReturn::Remove;
            };
            let Some(video) = pad
                .current_caps()
                .and_then(|caps| gstreamer_video::VideoInfo::from_caps(&caps).ok())
            else {
                return gst::PadProbeReturn::Drop;
            };
            let (w, h) = (video.width(), video.height());
            let (x, y, width, height) = match &target {
                Target::Screen(_, geometry) => {
                    if geometry.width() <= 0 || geometry.height() <= 0 {
                        return gst::PadProbeReturn::Drop;
                    }
                    (0, 0, w, h)
                }
                Target::Window(_) => info
                    .buffer()
                    .and_then(|buf| buf.meta::<gstreamer_video::VideoCropMeta>())
                    .map(|m| m.rect())
                    .unwrap_or((0, 0, w, h)),
                Target::Area(_, r) => {
                    let scale = |v: i32, total: i32, pixels: u32| {
                        ((i64::from(v) * i64::from(pixels)) / i64::from(total)) as u32
                    };
                    let x = scale(r.x, r.output.width(), w);
                    let y = scale(r.y, r.output.height(), h);
                    (
                        x,
                        y,
                        scale(r.x + r.width, r.output.width(), w) - x,
                        scale(r.y + r.height, r.output.height(), h) - y,
                    )
                }
            };
            if width < 2
                || height < 2
                || x.saturating_add(width) > w
                || y.saturating_add(height) > h
            {
                return gst::PadProbeReturn::Drop;
            }
            configured.call_once(|| {
                let caps = gst::Caps::builder("video/x-raw")
                    .field("width", (width & !1) as i32)
                    .field("height", (height & !1) as i32)
                    .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                    .field("format", "I420")
                    .field("framerate", gst::Fraction::new(fps as i32, 1))
                    .build();
                canvas.set_property("caps", &caps);
            });
            for (name, v) in [
                ("left", x),
                ("top", y),
                ("right", w - x - width),
                ("bottom", h - y - height),
            ] {
                if crop.property::<i32>(name) != v as i32 {
                    crop.set_property(name, v as i32);
                }
            }
            gst::PadProbeReturn::Ok
        });
    Ok(pipe)
}

// PipeWire can remove the node before Mutter signals Session.Closed.
// Inject EOS downstream of the disconnected source to flush the muxer.
pub fn finalize(pipe: &gst::Pipeline) {
    let _ = pipe.set_state(gst::State::Playing);
    for name in ["frames", "mixer"] {
        if let Some(element) = pipe.by_name(name) {
            for pad in element.sink_pads() {
                pad.send_event(gst::event::Eos::new());
            }
        }
    }
}
