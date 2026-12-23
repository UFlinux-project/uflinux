mod boot;
mod haptics;
mod monitor;
mod nvidia;
mod operations;
mod power;
mod power_limits;
mod printing;
mod routes;
mod users;

/// Flags a message this service returns over D-Bus, which the Settings window translates when
/// it shows it; the service itself only ships the English text. Extraction only.
const fn mark(text: &str) -> &str {
    text
}

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let result = match arguments.as_slice() {
        [argument, input] if argument == "--monitor-worker" => monitor::worker(input),
        [argument] if argument == "--setup-nvidia" => nvidia::setup(),
        [argument] if argument == "--prepare-nvidia-initramfs" => {
            nvidia::prepare_installer_initramfs()
        }
        [argument] if argument == "--migrate-nvidia-unlock" => nvidia::migrate_gpu_unlock(),
        [argument] if argument == "--synchronize-nvdriver" => nvidia::synchronize_nvdriver(),
        [argument] if argument == "--repair-printing" => printing::repair_running_service(),
        _ => operations::run(),
    };
    if let Err(error) = result {
        eprintln!("uflinux-settings-system: {error}");
        std::process::exit(1);
    }
}
