use anyhow::{Context, Result, bail, ensure};
use ash::vk;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    time::Instant,
};
use uflinux_ai_client::*;

const MIN: u64 = 4 << 30;

// Shared-memory GPUs must have enough unused budget when the model loads.
fn suitable(kind: vk::PhysicalDeviceType, size: u64, available: u64) -> bool {
    kind != vk::PhysicalDeviceType::CPU
        && size >= MIN
        && (kind != vk::PhysicalDeviceType::INTEGRATED_GPU || available >= MIN)
}

/// Scope the loader and the driver's memory allocations to the probe.
pub fn device() -> Result<usize> {
    // SAFETY: Vulkan returns the arrays used here. Every pNext points to a
    // stack variable that outlives its call. Destroy the instance before Entry.
    unsafe {
        let entry = ash::Entry::load()?;
        ensure!(
            entry
                .try_enumerate_instance_version()
                .ok()
                .flatten()
                .unwrap_or(0)
                >= vk::API_VERSION_1_2,
            "The llama.cpp backend requires Vulkan 1.2 or newer."
        );
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
        let instance = entry
            .create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )
            .map_err(|_| anyhow::anyhow!("Vulkan unavailable"))?;
        let mut best = None;
        for (i, d) in instance
            .enumerate_physical_devices()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let props = instance.get_physical_device_properties(d);
            let discrete = props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU;
            // Match ggml_vk_device_is_supported in the packaged llama.cpp.
            // Let the backend select any optional acceleration at runtime.
            let mut storage = vk::PhysicalDevice16BitStorageFeatures::default();
            instance.get_physical_device_features2(
                d,
                &mut vk::PhysicalDeviceFeatures2::default().push_next(&mut storage),
            );
            if storage.storage_buffer16_bit_access == vk::FALSE
                || !instance
                    .get_physical_device_queue_family_properties(d)
                    .iter()
                    .any(|q| q.queue_flags.contains(vk::QueueFlags::COMPUTE))
            {
                continue;
            }
            let has_budget = instance
                .enumerate_device_extension_properties(d)
                .unwrap_or_default()
                .iter()
                .any(|e| {
                    std::ffi::CStr::from_ptr(e.extension_name.as_ptr())
                        == ash::ext::memory_budget::NAME
                });
            let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
            let mut mem = vk::PhysicalDeviceMemoryProperties2::default();
            if has_budget {
                mem = mem.push_next(&mut budget)
            }
            instance.get_physical_device_memory_properties2(d, &mut mem);
            let memory = mem.memory_properties;
            for (j, h) in memory.memory_heaps_as_slice().iter().enumerate() {
                if !h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                    continue;
                }
                let available = budget.heap_budget[j].saturating_sub(budget.heap_usage[j]);
                if suitable(props.device_type, h.size, available) {
                    best = best.max(Some((discrete, available, h.size, i)));
                }
            }
        }
        instance.destroy_instance(None);
        best.map(|item| item.3)
            .context("Local AI requires a Vulkan GPU with at least 4 GiB of device memory.")
    }
}

#[derive(Deserialize)]
struct Asset {
    repo: String,
    revision: String,
    name: String,
    bytes: u64,
    sha256: String,
}
fn manifest() -> Vec<Asset> {
    serde_json::from_str(include_str!("../models.json")).unwrap()
}
fn digest(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut f, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
pub async fn download(with_chat: bool) -> Result<()> {
    device()?;
    ensure!(
        Path::new(LOCAL).is_file(),
        "Install the UFlinux AI package first"
    );
    let dir = model_dir();
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(".download"))?;
    lock.try_lock().context("Download already in progress")?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(60))
        .build()?;
    for m in manifest()
        .into_iter()
        .filter(|m| with_chat || m.name != SPARK)
    {
        let dest = dir.join(&m.name);
        if dest.is_file() && digest(&dest)? == m.sha256 {
            continue;
        }
        let partial = dest.with_extension("part");
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&partial)
            .await?;
        let mut written = file.metadata().await?.len();
        if written > m.bytes {
            file.set_len(0).await?;
            written = 0
        }
        if written < m.bytes {
            let url = format!(
                "https://huggingface.co/{}/resolve/{}/{}",
                m.repo, m.revision, m.name
            );
            let mut response = client
                .get(url)
                .header("Range", format!("bytes={written}-"))
                .send()
                .await?
                .error_for_status()?;
            if response.status() == 200 {
                file.set_len(0).await?;
                written = 0
            } else {
                ensure!(
                    response.status() == 206
                        && response
                            .headers()
                            .get("content-range")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|s| s.starts_with(&format!("bytes {written}-"))),
                    "Invalid resume response"
                )
            }
            let mut last = 0;
            while let Some(bytes) = response.chunk().await? {
                written += bytes.len() as u64;
                ensure!(written <= m.bytes, "Incorrect download size");
                file.write_all(&bytes).await?;
                if written - last >= 16 << 20 {
                    eprintln!("{} {}%", m.name, written * 100 / m.bytes);
                    last = written;
                }
            }
        }
        file.sync_all().await?;
        drop(file);
        ensure!(written == m.bytes, "Download interrupted");
        if digest(&partial)? != m.sha256 {
            std::fs::remove_file(partial)?;
            bail!("Model checksum failed")
        }
        std::fs::rename(partial, dest)?;
    }
    Ok(())
}

pub struct Runtime {
    child: Child,
    pub socket: PathBuf,
    embedding: bool,
    pub used: Instant,
}
/// Reap on normal transitions. Drop is the fallback for cancelled futures.
pub async fn unload(runtime: &mut Option<Runtime>) {
    if let Some(mut r) = runtime.take() {
        let _ = r.child.kill().await;
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = std::fs::remove_file(&self.socket);
    }
}
pub fn pressure() -> bool {
    std::fs::read_to_string("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find_map(|s| {
            s.strip_prefix("MemAvailable:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .is_some_and(|kb| kb < 512 * 1024)
}
pub async fn start(state: &mut Option<Runtime>, embedding: bool) -> Result<reqwest::Client> {
    if let Some(r) = state.as_mut()
        && (r.embedding != embedding || r.child.try_wait()?.is_some())
    {
        let _ = r.child.kill().await;
        *state = None;
    }
    if let Some(r) = state {
        r.used = Instant::now();
        return client(&r.socket);
    }
    let gpu = device()?;
    let socket =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("Missing session directory")?)
            .join(format!("uflinux-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let http = client(&socket)?;
    let dir = model_dir();
    let mut cmd = Command::new(LOCAL);
    cmd.env_clear()
        .env("GGML_VK_VISIBLE_DEVICES", gpu.to_string());
    for key in [
        "HOME",
        "XDG_RUNTIME_DIR",
        "XDG_CACHE_HOME",
        "LD_LIBRARY_PATH",
        "VK_DRIVER_FILES",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    cmd.arg("-m")
        .arg(dir.join(if embedding { QWEN } else { SPARK }))
        .arg("--host")
        .arg(&socket)
        .args([
            "--device",
            "Vulkan0",
            "-ot",
            "token_embd.weight=Vulkan0",
            "--fit",
            "off",
            "-ngl",
            "all",
            "-c",
            "4096",
            "-np",
            "1",
            "-b",
            if embedding { "4096" } else { "512" },
            "-ub",
            "256",
            // The chat supplies its own bounded history. Keeping previous
            // prompt states in host RAM can cost hundreds of MiB per turn.
            "--cache-ram",
            "0",
            "--no-webui",
            "--no-warmup",
        ]);
    if embedding {
        cmd.env("LLAMA_MEDIA_MARKER", "<__media__>")
            .arg("--mmproj")
            .arg(dir.join(VISION))
            .args([
                "--mmproj-device",
                "Vulkan0",
                "--embedding",
                "--pooling",
                "last",
                "--image-max-tokens",
                "512",
            ]);
    } else {
        cmd.args([
            "--jinja",
            "--reasoning",
            "off",
            "--temp",
            "0.25",
            "--ctx-checkpoints",
            "1",
        ]);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if cfg!(test) {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);
    let pid = std::process::id();
    // SAFETY: only async-signal-safe syscalls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::getppid() as u32 != pid
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut r = Runtime {
        child: cmd.spawn()?,
        embedding,
        socket,
        used: Instant::now(),
    };
    for _ in 0..600 {
        if r.child.try_wait()?.is_some() {
            bail!("Vulkan model failed to load. Check available GPU memory and driver support.")
        }
        if http
            .get("http://localhost/health")
            .timeout(Duration::from_secs(1))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            *state = Some(r);
            return Ok(http);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("Timed out loading the local model")
}
fn client(path: &Path) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .unix_socket(path.to_owned())
        .pool_max_idle_per_host(0)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(180))
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpu_memory_without_optional_extensions() {
        use vk::PhysicalDeviceType as Device;
        assert!(suitable(Device::DISCRETE_GPU, MIN, 0));
        assert!(suitable(Device::VIRTUAL_GPU, MIN, 0));
        assert!(!suitable(Device::CPU, MIN, MIN));
        assert!(!suitable(Device::DISCRETE_GPU, MIN - 1, MIN));
        assert!(!suitable(Device::INTEGRATED_GPU, MIN, MIN - 1));
        assert!(suitable(Device::INTEGRATED_GPU, MIN, MIN));
    }
    #[test]
    fn pinned() {
        let m = manifest();
        assert_eq!(
            m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            [SPARK, QWEN, VISION]
        );
        assert!(
            m.iter()
                .all(|m| m.sha256.len() == 64 && m.revision.len() == 40)
        );
    }
}
