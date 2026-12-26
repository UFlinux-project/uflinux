use crate::routes;
use glib::variant::ToVariant;
use settings_core::{bus, *};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::HashMap,
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) fn command(executable: &str, args: &[&str], timeout: u64) -> Result<String> {
    let mut process = Command::new(executable);
    process.args(args).env("LC_ALL", "C");
    // TLP's non-secret runtime status must remain readable in the user session.
    unsafe {
        process.pre_exec(|| {
            libc::umask(0o022);
            Ok(())
        });
    }
    let mut child = process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| format!("Cannot start {executable}"))?;
    let began = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let mut output = String::new();
            if let Some(stdout) = child.stdout.take() {
                stdout
                    .take(128 * 1024)
                    .read_to_string(&mut output)
                    .map_err(|e| e.to_string())?;
            }
            if !status.success() {
                return Err(crate::mark("{executable} rejected the operation")
                    .replace("{executable}", executable)
                    .into());
            }
            return Ok(output);
        }
        if began.elapsed() > Duration::from_secs(timeout) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::mark("{executable} timed out")
                .replace("{executable}", executable)
                .into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
async fn setup_network_authorized(
    bus: &gio::DBusConnection,
    sender: &str,
    operation: &SystemAction,
) -> bool {
    use std::os::unix::fs::MetadataExt;

    if !matches!(
        operation,
        SystemAction::Enterprise { .. }
            | SystemAction::SetRoutes { .. }
            | SystemAction::HiddenProfile { .. }
            | SystemAction::ForgetCredentials { .. }
    ) {
        return false;
    }

    let active_account = || {
        let marker = |path| {
            fs::symlink_metadata(path)
                .is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0)
        };
        if marker("/run/uflinux-live") {
            Some("live")
        } else if marker("/var/lib/uflinux/oobe/pending") {
            Some("greetd")
        } else {
            None
        }
    };
    let Some(account) = active_account() else {
        return false;
    };
    let uid = bus::call_with_timeout(
        bus,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetConnectionUnixUser",
        Some(&(sender,).to_variant()),
        5000,
    )
    .await
    .ok()
    .and_then(|value| value.get::<(u32,)>().map(|(uid,)| uid));
    let local_uid = fs::read_to_string("/etc/passwd").ok().and_then(|passwd| {
        passwd.lines().find_map(|line| {
            let mut fields = line.split(':');
            (fields.next()? == account).then(|| fields.nth(1)?.parse::<u32>().ok())?
        })
    });
    uid.is_some_and(|uid| uid != 0 && Some(uid) == local_uid) && active_account() == Some(account)
}

async fn authorized(
    bus: &gio::DBusConnection,
    sender: &str,
    operation: &SystemAction,
) -> Result<()> {
    if setup_network_authorized(bus, sender, operation).await {
        return Ok(());
    }
    let action = match operation {
        SystemAction::Status {}
        | SystemAction::PowerStatus {}
        | SystemAction::BootStatus {}
        | SystemAction::GetRoutes { .. } => return Ok(()),
        SystemAction::PowerLimits { request } => match request {
            settings_core::power_limits::Request::Status {} => return Ok(()),
            _ => "org.uflinux.settings.power-limits",
        },
        SystemAction::SetMitigations { .. } | SystemAction::SetBootMenu { .. } => {
            "org.uflinux.settings.boot-options"
        }
        SystemAction::Bluetooth { .. } => "org.uflinux.settings.bluetooth",
        SystemAction::SetLoginTheme { .. } => "org.uflinux.settings.login-theme",
        SystemAction::SetLoginPrivacy { .. } => "org.uflinux.settings.login-privacy",
        SystemAction::SetPowerProfile { .. } => "org.uflinux.settings.power-profile",
        SystemAction::SetPowerButtons { .. } => "org.uflinux.settings.power-admin",
        SystemAction::DdcDiscover {}
        | SystemAction::DdcBrightness { .. }
        | SystemAction::Monitor { .. } => "org.uflinux.settings.brightness",
        SystemAction::ForgetCredentials { ssid } if !credentials().contains_key(ssid) => {
            return Ok(());
        }
        SystemAction::HiddenProfile { .. } | SystemAction::ForgetCredentials { .. } => {
            "org.uflinux.settings.connect"
        }
        SystemAction::SetRoutes { .. } | SystemAction::Enterprise { .. } => {
            "org.uflinux.settings.network-admin"
        }
        SystemAction::Printing { printing } => match printing {
            settings_core::PrintingSystemAction::Status {} => return Ok(()),
            _ => "org.uflinux.settings.printing",
        },
        SystemAction::Nvidia { nvidia } => match nvidia {
            settings_core::NvidiaSystemAction::Status {} => return Ok(()),
            _ => "org.uflinux.settings.nvidia",
        },
        SystemAction::SetTimezone { .. }
        | SystemAction::SetTime { .. }
        | SystemAction::SetTimeSync { .. } => "org.uflinux.settings.datetime",
        // Today every variant above carries a rule, so nothing reaches this arm and
        // rustc says so. It stays: a variant added later without a rule lands here
        // and is refused, instead of quietly inheriting the permission of the arm
        // that happens to precede it.
        #[allow(unreachable_patterns)]
        _ => {
            return Err(crate::mark("No authorization rule is defined for this operation").into());
        }
    };
    check_permission(bus, sender, action).await
}

pub(crate) async fn check_permission(
    bus: &gio::DBusConnection,
    sender: &str,
    action: &str,
) -> Result<()> {
    let details: HashMap<String, String> = HashMap::new();
    let subject = HashMap::from([("name".to_string(), sender.to_variant())]);
    let parameters = (("system-bus-name", subject), action, details, 1u32, "").to_variant();
    let response = bus::call(
        bus,
        "org.freedesktop.PolicyKit1",
        "/org/freedesktop/PolicyKit1/Authority",
        "org.freedesktop.PolicyKit1.Authority",
        "CheckAuthorization",
        Some(&parameters),
    )
    .await?;
    let yes = response
        .get::<((bool, bool, HashMap<String, String>),)>()
        .map(|r| r.0.0)
        .unwrap_or(false);
    if yes {
        Ok(())
    } else {
        Err(crate::mark("Administrator authorization was denied or canceled").into())
    }
}
// The sender supplies a rendered image, never a path for the service to open.
async fn set_sign_in_background(
    conn: &gio::DBusConnection,
    sender: &str,
    image: glib::Variant,
) -> Result<String> {
    let invalid = crate::mark("Invalid sign-in image.");
    let data = image.fixed_array::<u8>().map_err(|_| invalid)?;
    if sender.is_empty()
        || (!data.is_empty()
            && (!data.starts_with(b"\x89PNG\r\n\x1a\n") || !greeter::valid_picture(data)))
    {
        return Err(invalid.into());
    }
    check_permission(conn, sender, "org.uflinux.settings.login-background").await?;
    gio::spawn_blocking(move || {
        let path = Path::new(greeter::BACKGROUND);
        let data = image.fixed_array::<u8>().map_err(|_| invalid)?;
        if data.is_empty() {
            if let Err(e) = fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.to_string());
            }
        } else {
            files::atomic(path, data, 0o644)?;
        }
        Ok(String::new())
    })
    .await
    .map_err(|_| invalid)?
}

pub fn run() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(crate::mark("The system service must be D-Bus activated as root").into());
    }
    if std::env::args().any(|a| a == "--power-event") {
        return glib::MainContext::default().block_on(crate::power::button_event());
    }
    if std::env::args().any(|a| a == "--restore-routes") && !routes::configured() {
        return Ok(());
    }
    // A headless verification session keeps this service resident so a
    // privileged operation never has to reach D-Bus activation, which under
    // qemu-user cannot elevate through the target setuid helper. Production
    // activation is unchanged and still idles out below.
    let resident = std::env::args().any(|a| a == "--resident");
    let context = glib::MainContext::default();
    let (_connection, _subscription, mainloop) = context.block_on(async {
        let connection = gio::bus_get_future(gio::BusType::System)
            .await
            .map_err(|e| e.to_string())?;
        let mainloop = glib::MainLoop::new(None, false);
        let active = Rc::new(Cell::new(0u32));
        let last = Rc::new(Cell::new(Instant::now()));
        let info = gio::DBusNodeInfo::for_xml(bus::SYSTEM_XML)
            .map_err(|e| e.to_string())?
            .interfaces()[0]
            .clone();
        let live = active.clone();
        let recent = last.clone();
        connection
            .register_object(SYSTEM_PATH, &info)
            .method_call(move |conn, sender, _, _, method, parameters, invocation| {
                let background = method == "SetSignInBackground";
                let haptics = method == "OpenHaptics";
                if haptics || background || method == "ManageUser" {
                    if live.get() >= 8 {
                        invocation
                            .return_dbus_error("org.uflinux.Settings.Error.Busy", "Service busy");
                        return;
                    }
                    let live = live.clone();
                    let recent = recent.clone();
                    live.set(live.get() + 1);
                    let sender = sender.unwrap_or_default().to_owned();
                    glib::spawn_future_local(async move {
                        let result = if haptics {
                            crate::haptics::open(&conn, &sender, parameters, &invocation).await
                        } else if background {
                            set_sign_in_background(&conn, &sender, parameters.child_value(0)).await
                        } else {
                            crate::users::manage(&conn, &sender, parameters, &invocation).await
                        };
                        match result {
                            Ok(value) => invocation.return_value(Some(&(value,).to_variant())),
                            Err(error) => invocation
                                .return_dbus_error("org.uflinux.Settings.Error.Failed", &error),
                        }
                        live.set(live.get() - 1);
                        recent.set(Instant::now());
                    });
                    return;
                }
                if method != "Execute" {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.UnknownMethod",
                        "Unknown operation",
                    );
                    return;
                }
                let Some((raw,)) = parameters.get::<(String,)>() else {
                    invocation.return_dbus_error(
                        "org.uflinux.Settings.Error.Invalid",
                        crate::mark("Invalid request"),
                    );
                    return;
                };
                if raw.len() > MAX_REQUEST || live.get() >= 8 {
                    invocation.return_dbus_error(
                        "org.uflinux.Settings.Error.Busy",
                        crate::mark("Request too large or service busy"),
                    );
                    return;
                }
                let Ok(operation) = serde_json::from_str::<SystemAction>(&raw) else {
                    invocation.return_dbus_error(
                        "org.uflinux.Settings.Error.Invalid",
                        crate::mark("Unknown typed operation"),
                    );
                    return;
                };
                let Some(sender) = sender.map(str::to_string) else {
                    return;
                };
                let live = live.clone();
                let recent = recent.clone();
                live.set(live.get() + 1);
                recent.set(Instant::now());
                let conn = conn.clone();
                glib::MainContext::default().spawn_local(async move {
                    let result = async {
                        authorized(&conn, &sender, &operation).await?;
                        execute(conn, &operation).await
                    }
                    .await;
                    match result {
                        Ok(value) => {
                            invocation.return_value(Some(&(value.to_string(),).to_variant()))
                        }
                        Err(error) => invocation
                            .return_dbus_error("org.uflinux.Settings.Error.Failed", &error),
                    }
                    live.set(live.get() - 1);
                    recent.set(Instant::now());
                });
            })
            .build()
            .map_err(|e| e.to_string())?;
        // D-Bus forwards the activating call as soon as the name is acquired.
        // Export the object first so that the first request cannot race startup.
        bus::request_name(&connection, SYSTEM_NAME)?;
        let restoring = Rc::new(Cell::new(false));
        let in_progress = restoring.clone();
        let subscription = connection.subscribe_to_signal(
            Some("net.connman"),
            None,
            None,
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |gio::DBusSignalRef {
                      connection: bus, ..
                  }| {
                if !routes::configured() || in_progress.replace(true) {
                    return;
                }
                let bus = bus.clone();
                let flag = in_progress.clone();
                glib::timeout_add_local_once(Duration::from_millis(300), move || {
                    glib::MainContext::default().spawn_local(async move {
                        let _ = routes::restore(bus).await;
                        flag.set(false);
                    });
                });
            },
        );
        let bus = connection.clone();
        glib::MainContext::default().spawn_local(async move {
            let _ = routes::restore(bus).await;
        });
        let quit = mainloop.clone();
        glib::timeout_add_local(Duration::from_secs(10), move || {
            if !resident
                && !crate::haptics::active()
                && active.get() == 0
                && last.get().elapsed() > Duration::from_secs(45)
                && !routes::configured()
            {
                quit.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        Ok::<_, String>((connection, subscription, mainloop))
    })?;
    mainloop.run();
    Ok(())
}
async fn execute(bus: gio::DBusConnection, operation: &SystemAction) -> Result<serde_json::Value> {
    match operation {
        SystemAction::SetRoutes {
            service,
            routes: items,
        } => {
            routes::set(&bus, service.clone(), items.clone()).await?;
            return Ok(serde_json::json!({"ok":true}));
        }
        SystemAction::GetRoutes { service } => {
            return serde_json::to_value(routes::list(service)?).map_err(|e| e.to_string());
        }
        _ => {}
    }
    let operation = operation.clone();
    gio::spawn_blocking(move||match operation {
        SystemAction::Status {}=>serde_json::to_value(status()).map_err(|e|e.to_string()),
        SystemAction::PowerStatus {}=>serde_json::to_value(settings_core::power::status()).map_err(|e|e.to_string()),
        SystemAction::PowerLimits { request } => serde_json::to_value(crate::power_limits::execute(request)?).map_err(|e|e.to_string()),
        SystemAction::SetLoginTheme { theme } => {
            theme.choice.validate()?;
            files::save_json(Path::new(settings_core::theme::LOGIN), &theme, 0o644)?;
            Ok(serde_json::Value::Bool(true))
        }
        SystemAction::SetLoginPrivacy { hide } => {
            files::save_json(Path::new(greeter::POLICY), &greeter::Policy { hide_accounts: hide }, 0o644)?;
            Ok(serde_json::Value::Bool(hide))
        }
        SystemAction::BootStatus {}=>serde_json::to_value(crate::boot::status()).map_err(|e|e.to_string()),
        SystemAction::SetMitigations{enabled}=>serde_json::to_value(crate::boot::set(enabled)?).map_err(|e|e.to_string()),
        SystemAction::SetBootMenu{visible}=>serde_json::to_value(crate::boot::set_menu(visible)?).map_err(|e|e.to_string()),
        SystemAction::SetPowerProfile{profile}=>{crate::power::set_profile(profile)?;serde_json::to_value(settings_core::power::status()).map_err(|e|e.to_string())}
        SystemAction::SetPowerButtons{on_ac,on_battery}=>{crate::power::set_buttons(on_ac,on_battery)?;serde_json::to_value(settings_core::power::status()).map_err(|e|e.to_string())}
        SystemAction::SetTimezone{timezone}=>{timezone_set(&timezone)?;Ok(serde_json::json!({"ok":true}))}
        SystemAction::SetTime{utc_seconds}=>{
            if status().time_sync_enabled{return Err(crate::mark("Disable automatic time before setting the clock").into());}
            if !(0..=253402300799).contains(&utc_seconds){return Err(crate::mark("Date must be between 1970 and 9999").into());}
            let time=libc::timespec{tv_sec:utc_seconds as _,tv_nsec:0};
            if unsafe{libc::clock_settime(libc::CLOCK_REALTIME,&time)}!=0{return Err(crate::mark("The kernel rejected the clock change").into());}
            if Path::new("/dev/rtc").exists()||Path::new("/dev/rtc0").exists(){let _=command("/sbin/hwclock",&["-w","-u"],3);}
            Ok(serde_json::json!({"ok":true}))
        }
        SystemAction::SetTimeSync{enabled}=>{
            settings_core::clock::set_time_sync(enabled)?;
            Ok(serde_json::json!({"ok":true}))
        }
        SystemAction::Monitor{monitor}=>crate::monitor::request(&monitor),
        SystemAction::DdcDiscover {}=>serde_json::to_value(crate::monitor::inventory()?.brightness).map_err(|e|e.to_string()),
        SystemAction::DdcBrightness{id,percent}=>crate::monitor::adjust(&id,percent),
        SystemAction::Enterprise{profile}=>{enterprise(&profile)?;Ok(serde_json::json!({"ok":true}))}
        SystemAction::ForgetCredentials{ssid}=>{
            let mut known=credentials();if let Some(directory)=known.remove(&ssid){
                files::save_json(Path::new("/var/lib/uflinux-settings/credentials.json"),&known,0o600)?;
                remove_certificate(&directory)?;
            }Ok(serde_json::json!({"ok":true}))
        }
        SystemAction::HiddenProfile{ssid,passphrase}=>{
            if ssid.is_empty()||ssid.len()>32||ssid.contains(['\0','\r','\n'])||(!passphrase.is_empty()&&!(8..=63).contains(&passphrase.len()))||passphrase.contains(['\0','\r','\n']){return Err(crate::mark("Use a 1–32 byte SSID and an 8–63 character passphrase, or no passphrase for an open network").into());}
            let path=iwd_path(&ssid,if passphrase.is_empty(){"open"}else{"psk"});private_directory(Path::new("/var/lib/iwd"))?;
            let security=if passphrase.is_empty(){String::new()}else{format!("[Security]\nPassphrase={}\n",escape(&passphrase))};
            files::atomic(&path,format!("{security}[Settings]\nHidden=true\nAutoConnect=false\n").as_bytes(),0o600)?;
            Ok(serde_json::json!({"ok":true}))
        }
        SystemAction::Bluetooth { enabled } => {
            command(
                "/usr/libexec/uflinux-bluetooth-hotplug",
                &[if enabled { "enable" } else { "disable" }],
                30,
            )?;
            Ok(serde_json::json!({"ok":true}))
        }
        SystemAction::Printing{printing}=>crate::printing::execute(printing),
        SystemAction::Nvidia{nvidia}=>crate::nvidia::execute(&nvidia),
        _=>Err(crate::mark("Unknown operation").into()),
    }).await.map_err(|_|crate::mark("System worker failed").to_string())?
}
fn status() -> DateTime {
    settings_core::clock::status()
}
fn timezone_set(timezone: &str) -> Result<()> {
    if timezone.is_empty()
        || timezone.len() > 128
        || timezone.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_+-".contains(&c))
        })
    {
        return Err(crate::mark("Choose an installed IANA timezone").into());
    }
    let directory = Path::new("/usr/share/zoneinfo")
        .canonicalize()
        .map_err(|_| crate::mark("Timezone data is unavailable"))?;
    let source = directory
        .join(timezone)
        .canonicalize()
        .map_err(|_| crate::mark("Unknown timezone"))?;
    if !source.starts_with(&directory)
        || !source.is_file()
        || !fs::read(&source)
            .map_err(|e| e.to_string())?
            .starts_with(b"TZif")
    {
        return Err(crate::mark("Invalid timezone data").into());
    }
    let temporary = PathBuf::from(format!("/etc/.uflinux-localtime-{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    std::os::unix::fs::symlink(&source, &temporary).map_err(|e| e.to_string())?;
    fs::rename(&temporary, "/etc/localtime").map_err(|e| e.to_string())?;
    files::atomic(
        Path::new("/etc/timezone"),
        format!("{timezone}\n").as_bytes(),
        0o644,
    )
}
fn private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|e| e.to_string())?;
    if path.is_symlink() {
        return Err(crate::mark("Protected state directory must not be a symbolic link").into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())
}
fn iwd_path(ssid: &str, extension: &str) -> PathBuf {
    // Match iwd storage_get_network_file_path(), not just its filename decoder:
    // iwd reopens safe ASCII names using their plain canonical filename.
    if ssid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_ ".contains(&b))
    {
        return Path::new("/var/lib/iwd").join(format!("{ssid}.{extension}"));
    }
    let hex = ssid
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    Path::new("/var/lib/iwd").join(format!("={hex}.{extension}"))
}
fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(' ', "\\s")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
fn enterprise(profile: &Enterprise) -> Result<()> {
    validate::enterprise(profile)?;
    private_directory(Path::new("/var/lib/iwd"))?;
    let mut digest = Sha256::new();
    for value in [
        &profile.ssid,
        &profile.ca_pem,
        &profile.client_certificate_pem,
        &profile.private_key_pem,
    ] {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    let identifier = format!("{:x}", digest.finalize());
    let dir = Path::new("/var/lib/uflinux-settings/certificates").join(&identifier);
    private_directory(&dir)?;
    let ca = dir.join("ca.pem");
    files::atomic(&ca, profile.ca_pem.as_bytes(), 0o600)?;
    command(
        "/usr/bin/openssl",
        &[
            "x509",
            "-in",
            ca.to_str().ok_or(crate::mark("Invalid certificate path"))?,
            "-noout",
            "-checkend",
            "0",
        ],
        5,
    )?;
    let mut config = format!(
        "[Security]\nEAP-Method={}\nEAP-Identity={}\nEAP-{}-CACert={}\nEAP-{}-ServerDomainMask={}\n",
        profile.method,
        escape(if profile.anonymous_identity.is_empty() {
            &profile.identity
        } else {
            &profile.anonymous_identity
        }),
        profile.method,
        ca.display(),
        profile.method,
        profile.server_domain
    );
    if profile.method == "TLS" {
        let cert = dir.join("client.pem");
        let key = dir.join("key.pem");
        files::atomic(&cert, profile.client_certificate_pem.as_bytes(), 0o600)?;
        files::atomic(&key, profile.private_key_pem.as_bytes(), 0o600)?;
        command(
            "/usr/bin/openssl",
            &[
                "x509",
                "-in",
                cert.to_str().unwrap(),
                "-noout",
                "-checkend",
                "0",
            ],
            5,
        )?;
        config.push_str(&format!(
            "EAP-TLS-ClientCert={}\nEAP-TLS-ClientKey={}\n",
            cert.display(),
            key.display()
        ));
        // iwd rejects even an empty passphrase property for unencrypted keys.
        if !profile.key_password.is_empty() {
            config.push_str(&format!(
                "EAP-TLS-ClientKeyPassphrase={}\n",
                escape(&profile.key_password)
            ));
        }
    } else {
        let phase = if profile.method == "PEAP" {
            "MSCHAPV2"
        } else {
            "Tunneled-PAP"
        };
        config.push_str(&format!(
            "EAP-{}-Phase2-Method={}\nEAP-{}-Phase2-Identity={}\nEAP-{}-Phase2-Password={}\n",
            profile.method,
            phase,
            profile.method,
            escape(&profile.identity),
            profile.method,
            escape(&profile.password)
        ));
    }
    config.push_str("[Settings]\nAutoConnect=false\n");
    files::atomic(&iwd_path(&profile.ssid, "8021x"), config.as_bytes(), 0o600)?;
    let mut known = credentials();
    let previous = known.insert(profile.ssid.clone(), identifier.clone());
    files::save_json(
        Path::new("/var/lib/uflinux-settings/credentials.json"),
        &known,
        0o600,
    )?;
    if let Some(previous) = previous {
        if previous != identifier && !known.values().any(|v| v == &previous) {
            remove_certificate(&previous)?;
        }
    }
    Ok(())
}
fn credentials() -> std::collections::BTreeMap<String, String> {
    files::read_json(Path::new("/var/lib/uflinux-settings/credentials.json"))
}
fn remove_certificate(identifier: &str) -> Result<()> {
    if identifier.len() != 64 || !identifier.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(crate::mark("Invalid protected certificate identifier").into());
    }
    let path = Path::new("/var/lib/uflinux-settings/certificates").join(identifier);
    if path.is_symlink() {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    } else if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iwd_uses_its_canonical_plain_or_hex_filename() {
        assert_eq!(
            iwd_path("Test Wi-Fi", "psk"),
            Path::new("/var/lib/iwd/Test Wi-Fi.psk")
        );
        assert_eq!(
            iwd_path("a/b", "psk"),
            Path::new("/var/lib/iwd/=612f62.psk")
        );
    }
    #[test]
    fn protected_fields_escape_keyfile_metacharacters() {
        let text = " space \\ value\t";
        let key = glib::KeyFile::new();
        key.load_from_data(
            &format!("[Security]\nPassword={}\n", escape(text)),
            glib::KeyFileFlags::NONE,
        )
        .unwrap();
        assert_eq!(key.string("Security", "Password").unwrap().as_str(), text);
    }
    #[test]
    fn timezone_paths_cannot_escape() {
        for s in [
            "../../etc",
            "/etc/passwd",
            "Europe/../etc",
            "Europe/Prague\n",
        ] {
            assert!(timezone_set(s).is_err());
        }
    }
    #[test]
    fn certificate_cleanup_rejects_paths() {
        assert!(remove_certificate("../outside").is_err());
    }
}
