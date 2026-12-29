mod apps;
mod displays;
mod settings;
use crate::{
    agent::{Action, Session},
    index,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
pub(crate) use settings::normalize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Duration};
use tokio::process::Command;
use zbus::{Connection, Proxy};
async fn proxy<'a>(
    bus: &'a Connection,
    name: &'static str,
    path: &'static str,
) -> Result<Proxy<'a>> {
    Ok(Proxy::new(bus, name, path, name).await?)
}
fn launch(bin: &str, args: &[&str]) -> Result<Value> {
    use std::process::Stdio;
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(json!("Launch requested"))
}

async fn command(bin: &str, args: &[&str]) -> Result<Value> {
    let out = tokio::time::timeout(
        Duration::from_secs(8),
        Command::new(bin).args(args).kill_on_drop(true).output(),
    )
    .await??;
    ensure!(out.status.success(), "Operation failed");
    Ok(json!(
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(2400)
            .collect::<String>()
    ))
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with(['-', '.'])
        && id.len() < 140
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c))
}
async fn files(s: &Session, a: Action) -> Result<Value> {
    let p = Path::new(&a.target);
    let op = a.operation.as_str();
    let dest = Path::new(&a.value);
    let profile = &s.profile;
    ensure!(
        profile.local() || profile.text || profile.images,
        "Approve a file type in AI Settings first"
    );
    // Never inspect a guessed path. A list request outside the permitted
    // tree can only discover the same approved roots as an empty request.
    if op == "semantic-search" {
        let library = s.library.as_ref().context("Search unavailable")?;
        ensure!(
            library.sources.get().is_none(),
            "Search already completed. Use the existing matches."
        );
        return library
            .retrieve(
                profile,
                if a.target.trim().is_empty() {
                    &s.question
                } else {
                    &a.target
                },
                true,
            )
            .await;
    }
    if matches!(op, "mkdir" | "create-text") {
        ensure!(
            index::visible(p)
                && p.file_name().is_some()
                && p.parent()
                    .is_some_and(|parent| index::approved(parent, profile)),
            "Choose a destination inside an approved folder"
        );
        if op == "mkdir" {
            fs::create_dir(p)?;
        } else {
            use std::io::Write;
            ensure!(
                profile.text
                    && matches!(
                        p.extension().and_then(|s| s.to_str()),
                        Some("txt" | "md" | "csv" | "rst")
                    ),
                "Choose an approved text format"
            );
            let mut file = fs::File::create_new(p)?;
            file.write_all(a.value.as_bytes())?;
        }
        return Ok(json!("Created"));
    }
    if op == "roots" || (op == "list" && !index::approved(p, profile)) {
        return Ok(json!(profile.roots));
    }
    ensure!(
        index::approved(p, profile),
        "Choose an approved path in AI Settings"
    );
    if op == "info" {
        let metadata = fs::metadata(p)?;
        return Ok(
            json!({"folder":metadata.is_dir(),"bytes":metadata.len(),"read_only":metadata.permissions().readonly()}),
        );
    }
    if op == "reveal" {
        let folder = if p.is_dir() {
            p
        } else {
            p.parent().context("No containing folder")?
        };
        ensure!(
            index::approved(folder, profile),
            "Choose an approved folder"
        );
        return launch(
            "/usr/bin/uflinux-files",
            &[folder.to_str().context("Invalid path")?],
        );
    }
    if op == "find" {
        ensure!(
            p.is_dir() && !a.value.trim().is_empty(),
            "Use an approved folder and a filename fragment"
        );
        let needle = a.value.to_lowercase();
        let hits = walkdir::WalkDir::new(p)
            .max_depth(8)
            .into_iter()
            .filter_entry(|e| !e.file_type().is_symlink() && index::visible(e.path()))
            .take(5000)
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&needle)
                    && index::approved(e.path(), profile)
            })
            .take(30)
            .map(|e| e.into_path())
            .collect::<Vec<_>>();
        return Ok(json!(hits));
    }
    if op == "list" {
        let list = fs::read_dir(p)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| index::approved(p, profile))
            .take(40)
            .collect::<Vec<_>>();
        return Ok(json!(list));
    }
    ensure!(p.is_file(), "Select a regular file");
    match op {
        "read" => {
            ensure!(
                profile.text
                    && matches!(
                        p.extension().and_then(|e| e.to_str()),
                        Some(
                            "txt"
                                | "md"
                                | "rst"
                                | "csv"
                                | "org"
                                | "tex"
                                | "rs"
                                | "py"
                                | "js"
                                | "c"
                                | "h"
                        )
                    ),
                "Only approved text files may be read"
            );
            Ok(json!(String::from_utf8(index::read(p, 4096)?)?))
        }
        "trash" => command("/usr/bin/gio", &["trash", "--", &a.target]).await,
        "copy" | "move" | "rename" => {
            ensure!(
                index::visible(dest)
                    && dest
                        .parent()
                        .is_some_and(|parent| index::approved(parent, profile))
                    && dest.file_name().is_some(),
                "Invalid destination"
            );
            if op == "copy" {
                use std::os::unix::fs::OpenOptionsExt;
                let mut input = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(p)?;
                ensure!(input.metadata()?.is_file(), "Not a regular file");
                let mut output = fs::File::create_new(dest)?;
                if let Err(e) =
                    tokio::task::spawn_blocking(move || std::io::copy(&mut input, &mut output))
                        .await?
                {
                    let _ = fs::remove_file(dest);
                    return Err(e.into());
                }
            } else {
                let from = std::ffi::CString::new(a.target)?;
                let to = std::ffi::CString::new(a.value)?;
                // SAFETY: both paths are live C strings. NOREPLACE closes the overwrite race.
                if unsafe {
                    libc::renameat2(
                        libc::AT_FDCWD,
                        from.as_ptr(),
                        libc::AT_FDCWD,
                        to.as_ptr(),
                        libc::RENAME_NOREPLACE,
                    )
                } != 0
                {
                    return Err(std::io::Error::last_os_error().into());
                }
            }
            Ok(json!("Completed"))
        }
        _ => bail!("Unsupported file operation"),
    }
}
fn keywords(topic: &str) -> Vec<String> {
    topic
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() >= 3)
        .map(str::to_lowercase)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "the" | "how" | "and" | "uflinux" | "org" | "docs"
            )
        })
        .take(24)
        .collect()
}

// Keep room for the tool schema, conversation and answer in a 4K context.
// An article can be much longer. Prefer the section addressing this question.
fn excerpt(html: &scraper::Html, question: &str) -> String {
    let terms = keywords(question);
    let mut sections = vec![String::new()];
    let mut best = 0;
    let mut best_score = 0;
    let select =
        scraper::Selector::parse("main h1, main h2, main h3, main p, main li, main pre").unwrap();
    for el in html.select(&select).take(300) {
        let heading = matches!(el.value().name(), "h1" | "h2" | "h3");
        if heading {
            sections.push(String::new());
        }
        let text = el.text().collect::<String>();
        let lower = text.to_lowercase();
        let hits = terms
            .iter()
            .filter(|term| lower.contains(term.as_str()))
            .count();
        let score = if heading { hits * 3 } else { hits };
        if score > best_score {
            best_score = score;
            best = sections.len() - 1;
        }
        let section = sections.last_mut().unwrap();
        section.push_str(text.trim());
        section.push('\n');
    }
    sections[best..]
        .iter()
        .flat_map(|s| s.chars())
        .take(2000)
        .collect()
}

#[test]
fn docs_excerpt_finds_late_sections_and_bounds_context() {
    let html = scraper::Html::parse_document(&format!(
        "<main><h1>Overview</h1><p>{}</p><h2>Printing</h2><p>Enable CUPS</p></main>",
        "ø".repeat(6000)
    ));
    assert_eq!(
        excerpt(&html, "How to enable printing?"),
        "Printing\nEnable CUPS\n"
    );
    assert_eq!(excerpt(&html, "unrelated").chars().count(), 2000);
}

async fn fetch_docs(topic: &str, search: bool, question: &str) -> Result<Value> {
    let root = reqwest::Url::parse("https://docs.uflinux.org/")?;
    let mut url = if search {
        root.clone()
    } else {
        root.join(topic)?
    };
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    ensure!(
        url.origin() == root.origin()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.path().ends_with('/')
            && url
                .path()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_".contains(&b)),
        "Only UFlinux documentation pages are available"
    );
    let cache = uflinux_ai_client::data().join(format!("docs-{:x}", Sha256::digest(url.path())));
    let cached = fs::metadata(&cache).is_ok_and(|m| {
        m.len() <= 1024 * 1024
            && m.modified()
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|t| t.as_secs() < 86400)
    });
    let bytes = if cached {
        fs::read(&cache)?
    } else {
        let mut response = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()?
            .get(url.clone())
            .send()
            .await?;
        ensure!(response.status().is_success(), "Page unavailable");
        let mut data = vec![];
        while let Some(chunk) = response.chunk().await? {
            ensure!(data.len() + chunk.len() <= 1024 * 1024, "Page too large");
            data.extend_from_slice(&chunk)
        }
        if fs::read_dir(cache.parent().unwrap())?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("docs-"))
            .count()
            < 16
            || cache.is_file()
        {
            uflinux_ai_client::write(&cache, &data)?;
        }
        data
    };
    let html = scraper::Html::parse_document(&String::from_utf8_lossy(&bytes));
    if search {
        let terms = keywords(topic);
        let mut links = std::collections::BTreeMap::new();
        for a in html.select(&scraper::Selector::parse("a[href]").unwrap()) {
            let Some(href) = a.attr("href") else { continue };
            let Ok(dest) = root.join(href) else { continue };
            if dest.origin() != root.origin()
                || dest.fragment().is_some()
                || dest.path().trim_matches('/').len() <= 3
            {
                continue;
            }
            let label = a.text().collect::<String>().trim().to_owned();
            let title = label.to_lowercase();
            let path = dest.path().to_lowercase();
            let score = terms
                .iter()
                .map(|term| {
                    if title.contains(term) {
                        3
                    } else if path.contains(term) {
                        1
                    } else {
                        0
                    }
                })
                .sum::<usize>();
            if score > 0 && !label.is_empty() {
                links.entry(dest.to_string()).or_insert((score, label));
            }
        }
        let mut hits = links.into_iter().collect::<Vec<_>>();
        hits.sort_by_key(|(_, (score, _))| std::cmp::Reverse(*score));
        Ok(json!(
            hits.into_iter()
                .take(6)
                .map(|(url, (_, title))| [title, url])
                .collect::<Vec<_>>()
        ))
    } else {
        Ok(json!({"source":url.as_str(),"excerpt":excerpt(&html, question)}))
    }
}
// Resolve the best search result here. Small models often loop on the
// navigation list or generate invalid paths when asked for a second call.
async fn documentation(s: &Session, topic: &str, search: bool) -> Result<Value> {
    let result = fetch_docs(topic, search, &s.question).await?;
    let article = if search {
        let Some(url) = result[0][1].as_str() else {
            return Ok(
                json!({"message":"No matching pages. Tell the user the topic was not found."}),
            );
        };
        match fetch_docs(url, false, &s.question).await {
            Ok(article) => article,
            Err(_) => return Ok(json!({"links":result,"message":"Could not read the top match."})),
        }
    } else {
        result
    };
    if let (Some(url), Some(text)) = (article["source"].as_str(), article["excerpt"].as_str()) {
        *s.docs_source.lock().await = Some((url.to_owned(), text.to_owned()));
    }
    Ok(article)
}

// A core ID is only unique within a socket. Omit the physical count if
// a platform does not export a complete topology.
fn cpu_report(info: &str) -> Result<String> {
    let mut name = None;
    let mut logical = 0;
    let mut identified = 0;
    let mut cores = std::collections::BTreeSet::new();
    for block in info.split("\n\n") {
        let mut processor = false;
        let mut socket = None;
        let mut core = None;
        for (k, v) in block.lines().filter_map(|line| line.split_once(':')) {
            let v = v.trim();
            match k.trim() {
                "model name" | "cpu" | "Hardware" | "uarch" if name.is_none() && !v.is_empty() => {
                    name = Some(v)
                }
                "processor" => processor = true,
                "physical id" => socket = v.parse::<u32>().ok(),
                "core id" => core = v.parse::<u32>().ok(),
                _ => {}
            }
        }
        if processor {
            logical += 1;
            if let (Some(s), Some(c)) = (socket, core) {
                identified += 1;
                cores.insert((s, c));
            }
        }
    }
    let name = name
        .context("Processor name unavailable")?
        .replace('`', "'");
    let mut report = format!("**CPU** · `{name}`");
    if logical > 0 {
        if identified == logical {
            report.push_str(&format!("\n\n- Physical cores: {}", cores.len()));
        }
        report.push_str(&format!("\n- Logical processors: {logical}"));
    }
    Ok(report)
}

#[test]
fn count_cores_per_socket_only_when_reported() {
    let info = "processor: 0\nmodel name: Test\nphysical id: 0\ncore id: 0\n\nprocessor: 1\nphysical id: 0\ncore id: 0\n\nprocessor: 2\nphysical id: 1\ncore id: 0";
    let report = cpu_report(info).unwrap();
    assert!(report.contains("Physical cores: 2") && report.contains("Logical processors: 3"));
    assert!(
        !cpu_report("processor: 0\nuarch: Test")
            .unwrap()
            .contains("Physical cores")
    );
}

pub async fn execute(s: &Session, domain: &str, a: Action) -> Result<Value> {
    let op = a.operation.as_str();
    let t = a.target.as_str();
    match domain {
        "files" => return files(s, a).await,
        "docs" => return documentation(s, t, op == "search").await,
        "settings" | "audio" | "appearance" | "pointing" | "network" | "capture" | "printing"
        | "remote-desktop" => return settings::execute(s, domain, &a).await,
        "diagnostics" if matches!(op, "graphics" | "battery") => {
            return settings::execute(s, domain, &a).await;
        }
        "diagnostics" => {
            return match op {
                "gpu" => {
                    let output = command("/usr/bin/vulkaninfo", &["--summary"]).await?;
                    let names: Vec<_> = output
                        .as_str()
                        .unwrap_or_default()
                        .lines()
                        .filter_map(|line| line.split_once('='))
                        .filter(|(key, _)| key.trim() == "deviceName")
                        .map(|(_, value)| value.trim())
                        .collect();
                    ensure!(!names.is_empty(), "No Vulkan graphics device reported");
                    Ok(json!(names))
                }
                "memory" => command("/usr/bin/free", &["-h"]).await,
                "uptime" => command("/usr/bin/uptime", &[]).await,
                "cpu" => Ok(json!(cpu_report(&std::fs::read_to_string(
                    "/proc/cpuinfo"
                )?)?)),
                "open" => apps::open("hardinfo2"),
                "processes" => apps::open("mission center"),
                "disks" => apps::open("disks"),
                "storage" => command("/bin/df", &["-h", "/"]).await,
                "temperatures" => command("/usr/bin/sensors", &[]).await,
                "system" => command("/bin/uname", &["-srm"]).await,
                _ => bail!("Unknown diagnostic"),
            };
        }
        "desktop" => {
            if op == "apps" {
                return apps::find(&s.bus, t).await;
            }
            if op == "launch" {
                return apps::open(t);
            }
            if matches!(op, "start-menu" | "applications" | "overview" | "search") {
                return command("/usr/bin/uflinux-desktop", &[&format!("--{op}")]).await;
            }
            if op == "shortcut" {
                let t = apps::id(t)?;
                let db = proxy(
                    &s.bus,
                    "org.uflinux.FileManager.Desktop1",
                    "/org/uflinux/FileManager/Desktop",
                )
                .await?;
                let _:String=db.call("CreateAppShortcut",&(json!({"method":"create-app-shortcut","app_id":t,"monitor":0,"col":0,"row":0}).to_string(),)).await?;
                return Ok(json!("Shortcut requested"));
            }
            let wm = proxy(
                &s.bus,
                "org.uflinux.Compositor1",
                "/org/uflinux/Compositor1",
            )
            .await?;
            match op {
                "windows" => {
                    let list: Vec<(u64, String, String, bool, bool, bool, bool)> =
                        wm.call("ListWindows", &()).await?;
                    return Ok(json!(
                        list.into_iter()
                            .take(20)
                            .map(|w| json!({"id":w.0,"app":w.1,"focused":w.3,"minimized":w.4,"current_workspace":w.5}))
                            .collect::<Vec<_>>()
                    ));
                }
                "workspace" => {
                    wm.call::<_, _, ()>("WorkspaceAction", &(0u64, t.parse::<u32>()?))
                        .await?
                }
                "move-to-workspace" => {
                    let id = t.parse::<u64>()?;
                    ensure!(id != 0, "Select a window");
                    wm.call::<_, _, ()>("WorkspaceAction", &(id, a.value.parse::<u32>()?))
                        .await?;
                }
                "show-desktop" | "snap" => wm.call::<_, _, ()>("WindowAction", &(0u64, op)).await?,
                "focus" | "minimize" | "maximize" | "restore" | "close" => {
                    wm.call::<_, _, ()>("WindowAction", &(t.parse::<u64>()?, op))
                        .await?
                }
                _ => bail!("Unsupported desktop action"),
            }
        }
        "software" => {
            match op {
                "open" => return apps::open("software"),
                "updates" => return command("/sbin/apk", &["list", "--upgradable"]).await,
                "flatpaks" => {
                    return command(
                        "/usr/bin/flatpak",
                        &["list", "--system", "--app", "--columns=ref,version,origin"],
                    )
                    .await;
                }
                "install-flatpak" | "update-flatpak" | "remove-flatpak" => {
                    ensure!(
                        t.split('/').count() == 3 && t.split('/').all(valid_id),
                        "Specify one Flatpak name/arch/branch"
                    );
                    if op == "install-flatpak" {
                        ensure!(valid_id(&a.value), "Choose an official remote");
                    }
                }
                "status" | "refresh" => {}
                _ => ensure!(valid_id(t), "Specify one package"),
            }
            if op == "details" {
                return command("/sbin/apk", &["info", "--description", t]).await;
            }
            if op == "search" {
                return command("/sbin/apk", &["search", t]).await;
            }
            if op == "installed" {
                let status = Command::new("/sbin/apk")
                    .args(["info", "-e", t])
                    .output()
                    .await?;
                ensure!(
                    matches!(status.status.code(), Some(0 | 1)) && status.stderr.is_empty(),
                    "Cannot query installed packages"
                );
                return Ok(json!({"package":t,"installed":status.status.success()}));
            }
            let method = match op {
                "status" => "Status",
                "refresh" => "Refresh",
                "install" | "install-flatpak" => "InstallOfficial",
                "remove" | "remove-flatpak" => "Remove",
                "update" | "update-flatpak" => "Update",
                _ => bail!("Unsupported package operation"),
            };
            let bus = Connection::system().await?;
            let service = proxy(
                &bus,
                "org.uflinux.Software.System1",
                "/org/uflinux/Software/System",
            )
            .await?;
            let body = if matches!(op, "status" | "refresh") {
                json!({})
            } else if op == "install-flatpak" {
                json!({"kind":"flatpak","ref":t,"remote":a.value})
            } else if op.ends_with("-flatpak") {
                json!({"kind":"flatpak","ref":t})
            } else {
                json!({"kind":"apk","packages":[t]})
            };
            let raw: String = service.call(method, &(body.to_string(),)).await?;
            let reply: Value = serde_json::from_str(&raw)?;
            ensure!(
                reply["ok"] == true,
                "Software declined the request. Check UFlinux Software."
            );
            // The service counts this status query as an in-flight job.
            // Only its busy flag reports whether a transaction is running.
            if op == "status" {
                return Ok(json!({
                    "available":true, "transaction_running":reply["busy"],
                    "apk":reply["apk"], "flatpak":reply["flatpak"], "version":reply["version"]
                }));
            }
            return Ok(json!({"accepted":op,"package":t}));
        }
        "browser" => {
            if op == "open" {
                return apps::open("browser");
            }
            ensure!(
                zbus::fdo::DBusProxy::new(&s.bus)
                    .await?
                    .name_has_owner("org.uflinux.WebBrowser".try_into()?)
                    .await?,
                "Open UFlinux Web Browser to share a tab."
            );
            let browser = Proxy::new(
                &s.bus,
                "org.uflinux.WebBrowser",
                "/org/uflinux/WebBrowser/Tabs",
                "org.uflinux.WebBrowser.Tabs1",
            )
            .await?;
            let raw:String=browser.call("Request",&(json!({"operation":op,"grant":t,"value":a.value,"provider":s.profile.provider,"session":s.owner}).to_string(),)).await.context("Open an updated UFlinux Web Browser and share a regular tab")?;
            return Ok(serde_json::from_str(&raw)?);
        }
        _ => bail!("Unsupported tool"),
    }
    Ok(json!("Request accepted"))
}
