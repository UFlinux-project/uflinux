use glib::variant::ToVariant;
use settings_core::{bus, *};
use std::io::{Read, Write};

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
async fn execute_system(operation: &SystemAction) -> Result<String> {
    let request = serde_json::to_string(operation).map_err(|_| "Cannot encode system operation")?;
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
        .ok_or_else(|| "Invalid system reply".into())
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("renderer") {
        let user_dir = files::config_dir().parent().unwrap().join("labwc");
        let mut sources = vec![user_dir.join("environment")];
        let mut extra = std::fs::read_dir(user_dir.join("environment.d"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "env"))
            .collect::<Vec<_>>();
        extra.sort();
        sources.extend(extra);
        let mut explicit = None;
        for path in sources {
            if let Ok(text) = std::fs::read_to_string(path) {
                for line in text.lines() {
                    if let Some((key, value)) = line.trim().split_once('=') {
                        if key == "WLR_RENDERER" && ["vulkan", "gles2", "pixman"].contains(&value) {
                            explicit = Some(value.to_string());
                        }
                    }
                }
            }
        }
        if let Some(renderer) = explicit {
            println!("explicit:{renderer}");
        } else {
            println!(
                "{}",
                match uflinux_settings_daemon::renderer_probe() {
                    2 => "vulkan",
                    1 => "gles2",
                    _ => "pixman",
                }
            );
        }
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
            if raw.len()>MAX_REQUEST{return Err("Request too large".into());}
            let operation: SystemAction=serde_json::from_str(&raw).map_err(|_|"Invalid typed system request")?;
            println!("{}", execute_system(&operation).await?);
            return Ok(());
        }
        let number=|| args.get(1).ok_or("Missing value")?.parse::<f64>().map_err(|_|"Invalid value".to_string());
        let enabled=||match args.get(1).map(String::as_str){Some("on")=>Ok(true),Some("off")=>Ok(false),_=>Err("Choose on or off".to_string())};
        let action=match args.first().map(String::as_str) {
            Some("status")=> { println!("{}",bus::session("GetState",None).await?); return Ok(()); }
            Some("brightness")=>Action::AdjustBrightness{delta:number()?},
            Some("volume")=>Action::AdjustVolume{delta:number()?},
            Some("mute")=>Action::ToggleMute {},
            Some("network")=>Action::Networking{enabled:enabled()?},
            Some("wifi")=>Action::Wifi{enabled:enabled()?},
            Some("scan")=>Action::Scan {},
            Some("vpn") if args.get(1).map(String::as_str)==Some("start")=>Action::VpnActivate {},
            Some("power-profile")=>Action::SetPowerProfile{profile:PowerProfile::parse(args.get(1).ok_or("Choose a power profile")?)?},
            Some("mitigations")=>match args.get(1).map(String::as_str){
                Some("status")=>Action::System{operation:SystemAction::BootStatus {}},
                Some("on")|Some("off")=>Action::System{operation:SystemAction::SetMitigations{enabled:enabled()?}},
                _=>return Err("Usage: uflinux-settingsctl mitigations status|on|off".into()),
            },
            Some("boot-menu")=>match args.get(1).map(String::as_str){
                Some("status")=>Action::System{operation:SystemAction::BootStatus {}},
                Some("show")=>Action::System{operation:SystemAction::SetBootMenu{visible:true}},
                Some("hide")=>Action::System{operation:SystemAction::SetBootMenu{visible:false}},
                _=>return Err("Usage: uflinux-settingsctl boot-menu status|show|hide".into()),
            },
            Some("request")=> {
                // Automation uses stdin, never a password-bearing command argument.
                let mut input=String::new();
                std::io::stdin().lock().take(MAX_REQUEST as u64+1).read_to_string(&mut input).map_err(|e|e.to_string())?;
                if input.len()>MAX_REQUEST {return Err("Request too large".into());}
                serde_json::from_str(&input).map_err(|_|"Invalid typed request".to_string())?
            }
            _=>return Err("Usage: uflinux-settingsctl status|renderer|volume DELTA|brightness DELTA|mute|power-profile power-saver/balanced/performance|mitigations status/on/off|boot-menu status/show/hide|network on/off|wifi on/off|scan|vpn start|request|system-request < request.json".into()),
        };
        if system_boot
            && let Action::System { operation } = &action
        {
            println!("{}", execute_system(operation).await?);
            return Ok(());
        }
        let result=bus::execute(&action).await?;
        writeln!(std::io::stdout(),"{result}").map_err(|e|e.to_string())
    })
}
