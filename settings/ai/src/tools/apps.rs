use super::{launch, valid_id};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
const DESKTOP: &str = "/usr/share/applications";

fn launcher(id: &str) -> Option<(String, String)> {
    if !valid_id(id) || !id.ends_with(".desktop") {
        return None;
    }
    let path = Path::new(DESKTOP).join(id);
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return None;
    }
    let entry = std::fs::read_to_string(path).ok()?;
    let mut name = None;
    let mut app = false;
    for line in entry
        .lines()
        .skip_while(|l| *l != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
    {
        match line {
            "NoDisplay=true" if id != "org.uflinux.ScreenCapture.desktop" => return None,
            "Hidden=true" => return None,
            "Type=Application" => app = true,
            _ => {
                if let Some(label) = line.strip_prefix("Name=") {
                    name = Some(label.to_owned())
                }
            }
        }
    }
    app.then_some((id.to_owned(), name?))
}

fn results(entries: Vec<(String, String)>) -> Value {
    let installed = entries
        .into_iter()
        .map(|(id, name)| json!({"desktop_id":id,"name":name}))
        .collect::<Vec<_>>();
    json!({"installed_applications":installed})
}

pub(super) async fn find(bus: &zbus::Connection, text: &str) -> Result<Value> {
    // Use the desktop's localized index when ready. Restrict results to
    // launchers we can actually open, even when Search returns full paths.
    if !text.is_empty() {
        let search = super::proxy(bus, "org.uflinux.Search1", "/org/uflinux/Search").await?;
        let req = json!({"method":"search-apps","text":text,"page_size":24}).to_string();
        if let Ok(Ok(reply)) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            search.call::<_, _, String>("SearchApps", &(req,)),
        )
        .await
            && let Ok(data) = serde_json::from_str::<Value>(&reply)
            && let Some(hits) = data["hits"].as_array()
        {
            let entries: Vec<_> = hits
                .iter()
                .filter_map(|h| launcher(Path::new(h["path"].as_str()?).file_name()?.to_str()?))
                .take(24)
                .collect();
            if !entries.is_empty() {
                return Ok(results(entries));
            }
        }
    }
    // A cold index may return no results.
    let query = text;
    let query = query.to_lowercase().replace([' ', '-'], "");
    let mut matches = std::fs::read_dir(DESKTOP)?
        .flatten()
        .filter_map(|e| launcher(e.file_name().to_str()?))
        .filter(|(id, label)| {
            [id, label]
                .iter()
                .any(|s| s.to_lowercase().replace([' ', '-'], "").contains(&query))
        })
        .collect::<Vec<_>>();
    matches.sort();
    matches.truncate(24);
    Ok(results(matches))
}

pub(super) fn id(t: &str) -> Result<String> {
    let app = match t.to_lowercase().as_str() {
        "files" | "uflinux-files" => "org.uflinux.Files.desktop",
        "software" | "store" => "org.uflinux.Software.desktop",
        "settings" => "org.uflinux.Settings.desktop",
        "system information" | "hardinfo2" => "org.uflinux.SystemInformation.desktop",
        "browser" | "webbrowser" => "webbrowser.desktop",
        "capture" | "screen capture" => "org.uflinux.ScreenCapture.desktop",
        "mission center" => "io.missioncenter.MissionCenter.desktop",
        "disks" => "org.gnome.DiskUtility.desktop",
        _ => t,
    };
    let (id, _) =
        launcher(app).context("Unknown or hidden system launcher. Use desktop apps first.")?;
    Ok(id)
}

pub(super) fn open(t: &str) -> Result<Value> {
    let path = Path::new(DESKTOP).join(id(t)?);
    ensure!(path.is_file(), "Application unavailable");
    launch("/usr/bin/gio", &["launch", path.to_str().unwrap()])
}
