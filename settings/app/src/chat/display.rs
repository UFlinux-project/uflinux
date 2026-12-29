//! Model output can suggest a mode. Only a native user action can test or keep it.
use crate::widgets::tr;
use adw::prelude::*;
use settings_core::{Action, Displays, Mode, Output, OutputConfig, bus, layout};
use std::time::{Duration, Instant};

#[derive(serde::Deserialize)]
struct Snapshot {
    displays: Displays,
}

async fn snapshot() -> Result<Displays, String> {
    let raw = bus::session("GetCachedState", None).await?;
    let state: Snapshot = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    Ok(state.displays)
}

fn dimensions(text: &str) -> Option<(i32, i32)> {
    // Keep the space between the height and a following refresh rate.
    // In "from 2560x1440 to 1920x1080" the last pair is the destination.
    for (i, separator) in text.rmatch_indices(['x', 'X', '×']) {
        let w = text[..i]
            .trim_end()
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()?;
        let h = text[i + separator.len()..]
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?;
        if let (Ok(w), Ok(h)) = (w.parse(), h.parse()) {
            return Some((w, h));
        }
    }
    None
}

fn refresh(text: &str) -> Option<i32> {
    let lower = text.to_lowercase().replace(',', ".");
    let (before, _) = lower.rsplit_once("hz")?;
    let rate = before
        .trim_end()
        .rsplit(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?
        .parse::<f64>()
        .ok()?;
    Some((rate * 1000.).round() as i32)
}

fn label(name: &str, mode: &Mode) -> String {
    let hz = format!("{:.3}", mode.refresh as f64 / 1000.);
    format!(
        "{name} · {} × {} · {} Hz",
        mode.width,
        mode.height,
        hz.trim_end_matches('0').trim_end_matches('.')
    )
}

// Keep the other outputs and use the exact advertised timing and scale values.
fn candidate(output: &Output, index: usize) -> Option<OutputConfig> {
    let mut config = output.config();
    config.mode = Some(output.modes.get(index)?.clone());
    if let Some(scales) = output.mode_scales.get(index) {
        let scales = scales.choices(&mut config.adaptive_sync);
        config.scale = scales[layout::nearest_scale(scales, config.scale)?];
    }
    Some(config)
}

struct Choice {
    output: usize,
    config: OutputConfig,
    label: String,
}

fn choices(outputs: &[Output], request: &str, hint: &str) -> (Vec<Choice>, Option<usize>) {
    let size = dimensions(request).or_else(|| dimensions(hint));
    let rate = refresh(request).or_else(|| refresh(hint));
    let named = [request, hint].into_iter().find_map(|s| {
        outputs.iter().position(|o| {
            s.split(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c))
                .any(|word| word.eq_ignore_ascii_case(&o.name))
        })
    });
    let mut items = Vec::new();
    let mut best = None;
    let mut distance = u32::MAX;
    let multiple = outputs.iter().filter(|o| o.enabled).count() > 1;
    for (i, o) in outputs.iter().enumerate().filter(|(_, o)| o.enabled) {
        for (j, m) in o.modes.iter().enumerate() {
            let Some(config) = candidate(o, j) else {
                continue;
            };
            let mut text = label(&o.name, m);
            if config.scale != o.scale {
                text.push_str(&format!(" · {:.0}%", config.scale * 100.));
            }
            if config.adaptive_sync != o.adaptive_sync {
                text.push_str(if config.adaptive_sync {
                    " · VRR on"
                } else {
                    " · VRR off"
                });
            }
            let current = o.current.as_ref();
            let desired = size.or_else(|| current.map(|m| (m.width, m.height)));
            let delta = m.refresh.abs_diff(
                rate.or_else(|| current.map(|m| m.refresh))
                    .unwrap_or(m.refresh),
            );
            if named.map_or(!multiple, |id| id == i)
                && desired == Some((m.width, m.height))
                && (rate.is_none() || delta < 500)
                && delta < distance
            {
                best = Some(items.len());
                distance = delta;
            }
            items.push(Choice {
                output: i,
                config,
                label: text,
            });
        }
    }
    (items, best)
}

// A model may repeat the previous reply instead of calling the tool on a
// follow-up. The user's own request can also offer the picker. Never extract
// actions from assistant Markdown or from tool-supplied document content.
fn requested(request: &str) -> bool {
    let lower = request.to_lowercase();
    let words = || lower.split(|c: char| !c.is_alphanumeric());
    let display = words().any(|w| {
        matches!(
            w,
            "resolution"
                | "resolutions"
                | "monitor"
                | "screen"
                | "display"
                | "refresh"
                | "rozlišení"
                | "rozliseni"
                | "monitoru"
                | "obrazovky"
        )
    });
    let change = words().any(|w| {
        matches!(
            w,
            "switch"
                | "change"
                | "set"
                | "use"
                | "try"
                | "přepni"
                | "prepni"
                | "nastav"
                | "změň"
                | "zmen"
        )
    });
    let mode = dimensions(request).is_some() || refresh(request).is_some();
    (display && (mode || change)) || (mode && change)
}

pub(super) fn offer(
    thread: &gtk::Box,
    win: &adw::Window,
    request: &str,
    suggestion: Option<String>,
) {
    if request.starts_with(settings_core::ai::visual::PREFIX)
        || (suggestion.is_none() && !requested(request))
    {
        return;
    }
    let hint = suggestion.unwrap_or_default();
    let button = gtk::Button::with_label(&tr("Change resolution…"));
    button.set_halign(gtk::Align::Start);
    button.add_css_class("pill");
    button.set_margin_bottom(8);
    let status = gtk::Label::builder()
        .wrap(true)
        .xalign(0.)
        .visible(false)
        .build();
    thread.append(&button);
    thread.append(&status);
    let request = request.to_owned();
    button.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |button| {
            button.set_sensitive(false);
            status.set_visible(false);
            glib::spawn_future_local(glib::clone!(
                #[weak]
                button,
                #[weak]
                win,
                #[strong]
                status,
                #[strong]
                request,
                #[strong]
                hint,
                async move {
                    let result = choose(&win, &request, &hint)
                        .await
                        .unwrap_or_else(|e| Some(tr(bus::error_message(&e)).to_string()));
                    if let Some(text) = result {
                        status.set_text(&text);
                        status.set_visible(true);
                    }
                    button.set_sensitive(true);
                }
            ));
        }
    ));
}

async fn choose(win: &adw::Window, request: &str, hint: &str) -> Result<Option<String>, String> {
    let state = snapshot().await?;
    if state.pending.is_some() {
        return Err("Confirm or revert the previous display change first".into());
    }
    let (items, selected) = choices(&state.outputs, request, hint);
    if !state.available || items.is_empty() {
        return Err("No connected display has a usable mode".into());
    }
    // GtkDropDown automatically selects the first item on some GTK versions.
    // Keep an explicit placeholder so an unsupported request can't select it.
    let placeholder = tr("Choose a display mode");
    let labels: Vec<_> = std::iter::once(placeholder.as_str())
        .chain(items.iter().map(|c| c.label.as_str()))
        .collect();
    let dropdown = gtk::DropDown::from_strings(&labels);
    dropdown.set_enable_search(true);
    dropdown.update_property(&[gtk::accessible::Property::Label(&tr(
        "Resolution and refresh rate",
    ))]);
    dropdown.set_selected(selected.map_or(0, |i| i as u32 + 1));
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Change resolution?"))
        .body(if selected.is_none() {
            tr("Choose an available monitor and mode to preview. The previous settings return after 15 seconds unless you keep the change.")
        } else {
            tr("Review the monitor and mode. The previous settings return after 15 seconds unless you keep the change.")
        })
        .extra_child(&dropdown)
        .build();
    dialog.add_response("cancel", &tr("Cancel"));
    dialog.add_response("test", &tr("Preview"));
    dialog.set_response_appearance("test", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("test", selected.is_some());
    dropdown.connect_selected_notify(glib::clone!(
        #[weak]
        dialog,
        move |d| {
            dialog.set_response_enabled(
                "test",
                d.selected() > 0 && d.selected() != gtk::INVALID_LIST_POSITION,
            );
        }
    ));
    if dialog.choose_future(Some(win)).await != "test" {
        return Ok(None);
    }
    let Some(choice) = dropdown
        .selected()
        .checked_sub(1)
        .and_then(|i| items.get(i as usize))
    else {
        return Ok(None);
    };
    // A monitor can be unplugged or edited in Settings while the picker is open.
    let live = snapshot().await?;
    if !win.is_visible()
        || live.pending.is_some()
        || !live.available
        || serde_json::to_vec(&live.outputs).map_err(|e| e.to_string())?
            != serde_json::to_vec(&state.outputs).map_err(|e| e.to_string())?
    {
        return Err("Display settings changed. Please try again.".into());
    }
    let mut outputs: Vec<_> = live.outputs.iter().map(Output::config).collect();
    if outputs[choice.output].mode == choice.config.mode {
        return Ok(Some(tr("This display mode is already active.").to_string()));
    }
    outputs[choice.output] = choice.config.clone();
    let result = bus::execute(&Action::ApplyDisplays {
        outputs,
        hdr: false,
    })
    .await?;
    let id = result["id"]
        .as_u64()
        .ok_or_else(|| tr("Invalid Settings reply"))?;
    let seconds = result["confirmation_seconds"]
        .as_u64()
        .unwrap_or(15)
        .min(15) as u32;
    confirm(win, id, seconds, &choice.label).await.map(Some)
}

async fn confirm(win: &adw::Window, id: u64, seconds: u32, mode: &str) -> Result<String, String> {
    let dialog = adw::AlertDialog::builder()
        .heading(tr("Keep these display settings?"))
        .body_use_markup(false)
        .body(format!(
            "{mode}\n\n{}",
            crate::pages::display_seconds_left(seconds)
        ))
        .build();
    dialog.add_response("revert", &tr("Revert"));
    dialog.add_response("keep", &tr("Keep settings"));
    dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("revert"));
    dialog.set_close_response("revert");
    let start = Instant::now();
    let title = mode.to_owned();
    let timer = glib::timeout_add_local(
        Duration::from_secs(1),
        glib::clone!(
            #[weak]
            dialog,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                let left = seconds.saturating_sub(start.elapsed().as_secs() as u32);
                if left == 0 {
                    dialog.force_close();
                } else {
                    dialog.set_body(&format!(
                        "{title}\n\n{}",
                        crate::pages::display_seconds_left(left)
                    ));
                }
                glib::ControlFlow::Continue
            }
        ),
    );
    let keep = win.is_visible() && dialog.choose_future(Some(win)).await == "keep";
    timer.remove();
    if keep {
        bus::execute(&Action::ConfirmDisplays { id }).await?;
        Ok(format!("{} {mode}", tr("Display settings saved.")))
    } else {
        if snapshot().await?.pending == Some(id) {
            bus::execute(&Action::RevertDisplays {}).await?;
        }
        Ok(tr("The display change was not kept.").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings_core::ModeScales;

    fn output(name: &str) -> Output {
        let current = Mode {
            width: 2560,
            height: 1440,
            refresh: 99946,
            preferred: false,
        };
        let hd = Mode {
            width: 1920,
            height: 1080,
            refresh: 60000,
            preferred: false,
        };
        Output {
            enabled: true,
            name: name.into(),
            scale: 1.25,
            x: 120,
            hdr: true,
            modes: vec![
                current.clone(),
                hd.clone(),
                Mode {
                    refresh: 100000,
                    ..hd
                },
            ],
            current: Some(current),
            ..Output::default()
        }
    }

    #[test]
    fn a_follow_up_can_offer_the_picker_without_a_second_tool_call() {
        assert!(requested("switch to 1600x900"));
        assert!(requested("please change my resolution"));
        assert!(requested("Přepni rozlišení monitoru na 1920 × 1080"));
        assert!(!requested("resize the photo to 1920x1080"));
        assert!(!requested("how do I switch workspaces?"));
    }

    #[test]
    fn resolves_only_advertised_timings() {
        let outputs = [output("DP-2")];
        for request in [
            "1920x1080 60Hz",
            "2560×1440 to 1920 X 1080 at 60 Hz",
            "1920 × 1080 @ 59,94 Hz",
        ] {
            assert_eq!(choices(&outputs, request, "").1, Some(1));
        }
        assert_eq!(choices(&outputs, "1920x1080", "").1, Some(2));
        assert_eq!(choices(&outputs, "1920x1080 144Hz", "").1, None);
        assert_eq!(choices(&outputs, "3840x2160", "1920x1080").1, None);
    }

    #[test]
    fn multiple_outputs_and_mode_specific_scaling() {
        let mut outputs = [output("DP-1"), output("DP-2")];
        assert_eq!(choices(&outputs, "switch to 1920x1080", "").1, None);
        outputs[1].mode_scales = vec![
            ModeScales::default(),
            ModeScales {
                fixed: vec![1.0],
                variable: vec![],
            },
            ModeScales::default(),
        ];
        let (items, i) = choices(&outputs, "DP-2 to 1920x1080", "");
        let item = &items[i.unwrap()];
        assert_eq!(item.output, 1);
        assert_eq!(item.config.scale, 1.0);
        assert!(item.config.hdr);
        assert_eq!(item.config.x, 120);
        outputs[1].enabled = false;
        assert_eq!(choices(&outputs, "DP-2 to 1920x1080", "").1, None);
    }
}
