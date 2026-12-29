//! Project Settings' display snapshot onto the small subset needed by chat.
//! Do not put hardware serials, scale lists or arbitrary EDID strings in a prompt.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Snapshot {
    available: bool,
    outputs: Vec<Output>,
}
#[derive(Deserialize)]
struct Output {
    name: String,
    enabled: bool,
    current: Option<Mode>,
    modes: Vec<Mode>,
}
#[derive(Deserialize)]
struct Mode {
    width: u32,
    height: u32,
    refresh: u32, // millihertz
}

fn hz(millihertz: u32) -> String {
    format!("{:.3}", millihertz as f64 / 1000.)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

pub(super) fn describe(displays: &serde_json::Value, all_modes: bool) -> Result<String> {
    let snapshot = Snapshot::deserialize(displays)?;
    ensure!(
        snapshot.available,
        "Display information is unavailable in Settings."
    );
    if snapshot.outputs.is_empty() {
        return Ok("No monitors reported by Settings.".into());
    }
    let mut sections = Vec::new();
    for (index, output) in snapshot.outputs.into_iter().enumerate() {
        let name = if !output.name.is_empty()
            && output.name.len() <= 64
            && output
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            output.name
        } else {
            format!("Monitor {}", index + 1)
        };
        let status = match (output.enabled, output.current) {
            (false, _) => "disabled".into(),
            (true, Some(m)) => format!("{} × {} at {} Hz", m.width, m.height, hz(m.refresh)),
            _ => "current mode unavailable".into(),
        };
        let mut section = format!("**{name}** · {status}");
        if all_modes {
            let mut rates = BTreeMap::<_, BTreeSet<_>>::new();
            for mode in output.modes {
                rates
                    .entry((mode.width, mode.height))
                    .or_default()
                    .insert(mode.refresh);
            }
            if rates.is_empty() {
                section.push_str("\n\nNo modes reported.");
            } else {
                section.push_str("\n\n| Resolution | Refresh rate (Hz) |\n| --- | --- |");
                for ((w, h), values) in rates.into_iter().rev() {
                    let rates = values
                        .into_iter()
                        .rev()
                        .map(hz)
                        .collect::<Vec<_>>()
                        .join(", ");
                    section.push_str(&format!("\n| {w} × {h} | {rates} |"));
                }
            }
        }
        sections.push(section);
    }
    Ok(sections.join("\n\n"))
}

#[test]
fn groups_modes_by_output_without_leaking_metadata() {
    use serde_json::json;
    let mode = json!({"width":2560,"height":1440,"refresh":99946});
    let snapshot = json!({"available":true,"outputs":[
        {"name":"DP-2","enabled":true,"serial":"private","current":mode,"modes":[
            mode, mode, {"width":2560,"height":1440,"refresh":60000},
            {"width":1920,"height":1080,"refresh":59940}]},
        {"name":"[bad](https://example.org)","enabled":false,"current":mode,"modes":[]}
    ]});
    let brief = describe(&snapshot, false).unwrap();
    assert_eq!(
        brief,
        "**DP-2** · 2560 × 1440 at 99.946 Hz\n\n**Monitor 2** · disabled"
    );
    let full = describe(&snapshot, true).unwrap();
    assert!(full.contains("| 2560 × 1440 | 99.946, 60 |\n| 1920 × 1080 | 59.94 |"));
    assert!(full.ends_with("disabled\n\nNo modes reported."));
    assert!(!full.contains("private"));
    assert!(describe(&json!({"available":false,"outputs":[]}), true).is_err());
}
