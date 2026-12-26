mod rds_stream;
use glib::variant::ToVariant;
use settings_core::{bus, *};
use std::io::{Read, Write};

fn main() {
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    let _ = gettextrs::bindtextdomain(
        "uflinux-settings",
        option_env!("LOCALEDIR").unwrap_or("/usr/share/locale"),
    );
    let _ = gettextrs::bind_textdomain_codeset("uflinux-settings", "UTF-8");

    if let Err(e) = run() {
        eprintln!("{}", tr(&e));
        std::process::exit(1);
    }
}
async fn execute_system(operation: &SystemAction) -> Result<String> {
    let request = serde_json::to_string(operation)
        .map_err(|_| crate::mark("Cannot encode system operation"))?;
    let connection = gio::bus_get_future(gio::BusType::System)
        .await
        .map_err(|e| e.to_string())?;
    let reply = bus::call_with_timeout(
        &connection,
        SYSTEM_NAME,
        SYSTEM_PATH,
        SYSTEM_NAME,
        "Execute",
        Some(&(request,).to_variant()),
        bus::timeout_for_system(operation),
    )
    .await?;
    reply
        .get::<(String,)>()
        .map(|(raw,)| raw)
        .ok_or_else(|| crate::mark("Invalid system reply").into())
}

fn seed_desktop(dir: &std::path::Path, installer: Option<&std::path::Path>) -> std::io::Result<()> {
    use std::{
        fs,
        io::{ErrorKind, Write},
    };
    fs::create_dir_all(dir)?;
    for (file, title, icon, url) in [
        (
            "uflinux-computer.desktop",
            tr("This Computer"),
            "computer",
            "computer://",
        ),
        (
            "uflinux-trash.desktop",
            tr("Recycle Bin"),
            "user-trash",
            "trash://",
        ),
    ] {
        let key = glib::KeyFile::new();
        for (field, value) in [
            ("Type", "Link"),
            ("Name", &title),
            ("Icon", icon),
            ("URL", url),
        ] {
            key.set_string("Desktop Entry", field, value);
        }
        let path = dir.join(file);
        match fs::File::create_new(&path) {
            Ok(mut output) => {
                if let Err(e) = output.write_all(key.to_data().as_bytes()) {
                    let _ = fs::remove_file(path);
                    return Err(e);
                }
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    if let Some(source) = installer
        && let Err(e) = std::os::unix::fs::symlink(source, dir.join("uflinux-installer.desktop"))
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    Ok(())
}

/// Run once in a newly-created account, after locale and XDG initialization.
/// Skip disabled XDG folders, and never replace an existing file or symlink.
fn seed_contents(input: &mut std::fs::File, output: &mut std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // Both descriptors are live, and output was created exclusively for this seed.
    if unsafe { libc::ioctl(output.as_raw_fd(), libc::FICLONE, input.as_raw_fd()) } == 0 {
        return Ok(());
    }
    // A reflink is an optimisation and never a requirement, so any refusal copies instead:
    // a filesystem without shareable extents answers EOPNOTSUPP or EINVAL, a seccomp filter
    // or LSM that blocks the ioctl answers EPERM, and the seeded file has to appear either
    // way. Only a failure of the copy itself is a failure to seed.
    std::io::copy(input, output).map(|_| ())
}

fn seed_home() -> Result<()> {
    use glib::UserDirectory::{Music, Pictures, Templates, Videos};
    use std::{fs, path::Path};
    let home = glib::home_dir();
    let seed = home.join(".uflinux-appearance");
    if seed.is_file() {
        let p: desktop::Personalization = theme::read(&seed, 1024)?;
        if !p.valid() {
            return Err(mark("Unknown theme or accent").into());
        }
        let dir = files::config_dir();
        if !dir.join("theme.json").exists() {
            let mut prefs = theme::Preferences::default();
            prefs.choice.preset = p.theme;
            files::save_json(&dir.join("theme.json"), &prefs, 0o600)?;
        }
        if !dir.join("appearance.json").exists() {
            let mut a = Appearance::default();
            a.desktop.layout = p.layout;
            // load_appearance imports the scheme into GSettings on the session bus.
            a.color_scheme = if p.light { theme::LIGHT } else { theme::DARK }.into();
            files::save_json(&dir.join("appearance.json"), &a, 0o600)?;
        }
        fs::remove_file(seed).map_err(|e| e.to_string())?;
    }
    let desktop_marker = home.join(".uflinux-desktop-seed");
    if desktop_marker.is_file() {
        // Consume separately so retrying sample media never restores removed icons.
        fs::remove_file(desktop_marker).map_err(|e| e.to_string())?;
        if let Some(dir) = glib::user_special_dir(glib::UserDirectory::Desktop)
            && dir.is_absolute()
            && dir != home
        {
            let installer = Path::new("/usr/share/applications/org.uflinux.Installer.desktop");
            let live = Path::new("/run/uflinux-live").is_file() && installer.is_file();
            if let Err(e) = seed_desktop(&dir, live.then_some(installer)) {
                eprintln!("{}: {e}", dir.display());
            }
        }
    }
    let marker = home.join(".uflinux-seed");
    if !marker.is_file() {
        return Ok(());
    }
    let source = Path::new("/usr/share/uflinux/samples");
    let mut failed = false;
    for (kind, file, label) in [
        (Pictures, "Road.webp", "Road.webp".into()),
        (Pictures, "ColdWarm.webp", "ColdWarm.webp".into()),
        (Music, "Carefree.ogg", "Carefree.ogg".into()),
        (Music, "DreamCulture.ogg", "Dream Culture.ogg".into()),
        (Videos, "BellevueCanyon.mp4", "Bellevue Canyon.mp4".into()),
        (Templates, "blank.txt", tr("Text Document")),
        (Templates, "blank.md", tr("Markdown Document")),
        (Templates, "blank.html", tr("Web Page")),
        (Templates, "blank.csv", tr("CSV Table")),
        (Templates, "blank.json", tr("JSON Document")),
        (Templates, "blank.sh", tr("Shell Script")),
        (Templates, "blank.odt", tr("OpenDocument Text")),
        (Templates, "blank.ods", tr("OpenDocument Spreadsheet")),
        (Templates, "blank.odp", tr("OpenDocument Presentation")),
    ] {
        let Some(dir) = glib::user_special_dir(kind) else {
            continue;
        };
        if !dir.is_absolute() || dir == home || label.contains('/') {
            continue;
        }
        let name = if kind == Templates {
            format!("{}.{}", label, &file[6..])
        } else {
            label
        };
        let result = (|| -> std::io::Result<()> {
            let mut input = fs::File::open(source.join(file))?;
            fs::create_dir_all(&dir)?;
            let target = dir.join(name);
            let mut output = fs::File::create_new(&target)?;
            if let Err(e) = seed_contents(&mut input, &mut output) {
                let _ = fs::remove_file(target);
                return Err(e);
            }
            Ok(())
        })();
        if let Err(e) = result
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            eprintln!("{file}: {e}");
            failed = true;
        }
    }
    if !failed {
        fs::remove_file(marker).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn run() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("rds-stream") {
        return rds_stream::run().map_err(|e| e.to_string());
    }
    if std::env::args().nth(1).as_deref() == Some("seed-home") {
        return seed_home();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Called before D-Bus starts. Emit only known fields from validated preferences.
    if args.first().map(String::as_str) == Some("session-locale") {
        let p: uflinux_locale::Preferences =
            files::read_json(&files::config_dir().join("localization.json"));
        if p.validate() {
            if !p.locale.is_empty() {
                println!("LANG={}", p.locale);
            }
            if !p.region.is_empty() {
                println!("REGION={}", p.region);
            }
            if !p.keyboard.is_empty() {
                println!("LAYOUT={}\nVARIANT={}", p.keyboard, p.variant);
            }
        }
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("message-language") {
        if let Some(locale) = args.get(1).filter(|locale| uflinux_locale::valid(locale)) {
            let language = uflinux_locale::Language::from_code(locale);
            println!("{}", language.catalog_codes().join(":"));
        }
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("renderer") {
        println!(
            "{}",
            std::env::var("UFLINUX_RENDERER").unwrap_or_else(|_| "UFlinux / Mutter".into())
        );
        return Ok(());
    }
    // A boot policy command run through doas can come from a machine without
    // a desktop session. The system service authorizes and applies the change,
    // and a running desktop watches the policy file for updates.
    let system_boot = matches!(
        args.first().map(String::as_str),
        Some("boot-menu" | "mitigations")
    ) && unsafe { libc::geteuid() } == 0;
    if !system_boot && args.first().map(String::as_str) != Some("system-request") {
        bus::adopt_caller_bus();
    }
    glib::MainContext::default().block_on(async {
        if args.first().map(String::as_str)==Some("system-request") {
            let mut raw=String::new();std::io::stdin().lock().take(MAX_REQUEST as u64+1).read_to_string(&mut raw).map_err(|e|e.to_string())?;
            if raw.len()>MAX_REQUEST{return Err(crate::tr("Request too large"));}
            let operation: SystemAction=serde_json::from_str(&raw).map_err(|_|crate::mark("Invalid typed system request"))?;
            println!("{}", execute_system(&operation).await?);
            return Ok(());
        }
        let number=|| args.get(1).ok_or(crate::tr("Missing value"))?.parse::<f64>().map_err(|_|crate::mark("Invalid value").to_string());
        let enabled=||match args.get(1).map(String::as_str){Some("on")=>Ok(true),Some("off")=>Ok(false),_=>Err(crate::tr("Choose on or off"))};
        let action=match args.first().map(String::as_str) {
            Some("status") => {
                let method = if args.get(1).is_some_and(|s| s == "--cached") {
                    "GetCachedState"
                } else {
                    "GetState"
                };
                println!("{}", bus::session(method, None).await?);
                return Ok(());
            }
            Some("brightness")=>Action::AdjustBrightness{delta:number()?},
            Some("volume")=>Action::AdjustVolume{delta:number()?},
            Some("mute")=>Action::ToggleMute { input: false },
            Some("mic-mute")=>Action::ToggleMute { input: true },
            Some("network")=>Action::Networking{enabled:enabled()?},
            Some("bluetooth") => {
                let device=|| args.get(2).cloned().ok_or(crate::tr("Specify a Bluetooth device path"));
                match args.get(1).map(String::as_str) {
                    Some("status")|None=>{let state: Snapshot=serde_json::from_str(&bus::session("GetCachedState",None).await?).map_err(|_|crate::mark("Invalid state"))?;
                        println!("{}",serde_json::to_string_pretty(&state.bluetooth).unwrap());return Ok(())},
                    Some("on"|"off")=>Action::BluetoothPower{enabled:enabled()?},
                    Some("scan")=>Action::BluetoothScan{},
                    Some("stop")=>Action::BluetoothStopScan{},
                    Some("pair")=>Action::BluetoothPair{device:device()?},
                    Some("connect")=>Action::BluetoothConnect{device:device()?},
                    Some("disconnect")=>Action::BluetoothDisconnect{device:device()?},
                    Some("refresh")=>Action::BluetoothRefresh{device:device()?},
                    Some("forget")=>Action::BluetoothUnpair{device:device()?},
                    Some("set")=>Action::BluetoothControl{device:device()?,id:args.get(3).ok_or(crate::tr("Missing control"))?.clone(),value:args.get(4).ok_or(crate::tr("Missing value"))?.clone()},
                    _=>return Err(crate::tr("Use bluetooth status|on|off|scan|stop|pair|connect|disconnect|forget|refresh|set"))
                }
            },
            Some("wifi")=>Action::Wifi{enabled:enabled()?},
            Some("scan")=>Action::Scan {},
            Some("vpn") if args.get(1).map(String::as_str)==Some("start")=>Action::VpnActivate {},
            Some("power-profile")=>Action::SetPowerProfile{profile:PowerProfile::parse(args.get(1).ok_or(crate::tr("Choose a power profile"))?)?},
            Some("mitigations")=>match args.get(1).map(String::as_str){
                Some("status")=>Action::System{operation:SystemAction::BootStatus {}},
                Some("on")|Some("off")=>Action::System{operation:SystemAction::SetMitigations{enabled:enabled()?}},
                _=>return Err(crate::tr("Usage: uflinux-settingsctl mitigations status|on|off")),
            },
            Some("boot-menu")=>match args.get(1).map(String::as_str){
                Some("status")=>Action::System{operation:SystemAction::BootStatus {}},
                Some("show")=>Action::System{operation:SystemAction::SetBootMenu{visible:true}},
                Some("hide")=>Action::System{operation:SystemAction::SetBootMenu{visible:false}},
                _=>return Err(crate::tr("Usage: uflinux-settingsctl boot-menu status|show|hide")),
            },
            Some("request")=> {
                // Automation uses stdin, never a password-bearing command argument.
                let mut input=String::new();
                std::io::stdin().lock().take(MAX_REQUEST as u64+1).read_to_string(&mut input).map_err(|e|e.to_string())?;
                if input.len()>MAX_REQUEST {return Err(crate::tr("Request too large"));}
                serde_json::from_str(&input).map_err(|_|crate::mark("Invalid typed request").to_string())?
            }
            _=>return Err(crate::tr("Usage: uflinux-settingsctl status|renderer|volume DELTA|brightness DELTA|mute|mic-mute|power-profile power-saver/balanced/performance|mitigations status/on/off|boot-menu status/show/hide|network on/off|wifi on/off|scan|bluetooth status|vpn start|request|system-request < request.json")),
        };
        if system_boot
            && let Action::System { operation } = &action
        {
            println!("{}", execute_system(operation).await?);
            return Ok(());
        }
        let show_osd = args.last().is_some_and(|arg| arg == "--osd")
            && matches!(args.first().map(String::as_str), Some("volume" | "mute" | "mic-mute" | "brightness"));
        let result = if show_osd {
            bus::execute_hotkey(&action).await?
        } else {
            bus::execute(&action).await?
        };
        writeln!(std::io::stdout(),"{result}").map_err(|e|e.to_string())
    })
}

fn tr(message: &str) -> String {
    if message.is_empty() {
        return String::new();
    }
    gettextrs::dgettext("uflinux-settings", message)
}

/// Flags a message this process prints or returns untranslated, so that it reaches the
/// catalogue of whoever shows it. Extraction only, it returns its argument.
const fn mark(text: &str) -> &str {
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seed_files_are_independent_after_writing() {
        let dir = glib::tmp_dir().join(glib::uuid_string_random().as_str());
        std::fs::create_dir(&dir).unwrap();
        let original = dir.join("original");
        let copy = dir.join("copy");
        std::fs::write(&original, b"sample").unwrap();
        let mut src = std::fs::File::open(&original).unwrap();
        let mut dst = std::fs::File::create_new(&copy).unwrap();
        seed_contents(&mut src, &mut dst).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"sample");
        std::fs::write(&copy, b"changed").unwrap();
        assert_eq!(std::fs::read(&original).unwrap(), b"sample");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn desktop_shortcuts_are_removable_files_and_preserve_collisions() {
        let dir = glib::tmp_dir().join(glib::uuid_string_random().as_str());
        std::fs::create_dir(&dir).unwrap();
        let desktop = dir.join("Plocha");
        seed_desktop(&desktop, None).unwrap();
        let computer = desktop.join("uflinux-computer.desktop");
        let trash = desktop.join("uflinux-trash.desktop");
        let installer = desktop.join("uflinux-installer.desktop");
        assert!(
            std::fs::read_to_string(&computer)
                .unwrap()
                .contains("URL=computer://")
        );
        assert!(
            std::fs::read_to_string(&trash)
                .unwrap()
                .contains("URL=trash://")
        );
        assert!(!installer.is_symlink());
        std::fs::remove_file(&computer).unwrap();
        std::os::unix::fs::symlink("missing", &computer).unwrap();
        let app = dir.join("installer.desktop");
        seed_desktop(&desktop, Some(&app)).unwrap();
        assert_eq!(installer.read_link().unwrap(), app);
        assert!(computer.is_symlink());
        assert!(!desktop.join("missing").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
