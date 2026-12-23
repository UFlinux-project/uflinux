//! One authorised, connected socket per endpoint. The privileged descriptor stays in this
//! process. The session owns device selection, grouping and the lifetime of the connection.
use crate::{mark, operations};
use gio::prelude::*;
use glib::variant::ToVariant;
use serde::Deserialize;
use serde_json::{Value, json};
use settings_core::{Result as SettingsResult, bus};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of_val,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::OpenOptionsExt,
    },
    sync::atomic::{AtomicUsize, Ordering},
};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
const DEVICE: &str = "/dev/uflinux-haptics";
const MAX_PACKET: usize = 1024;
const MAX_ENDPOINTS: usize = 32;

// modules/uflinux-haptics/uflinux-haptics.h. All fields are fixed width, native endian.
const VERSION: u16 = 1;
const AXES: usize = 8;
const BUTTONS: u16 = 16;
const RUMBLE: u16 = 1;
const GAMEPAD: u16 = 2;
const MAGIC: u32 = 0xb7;
type Config = [u16; 4]; // ABI version, axis count, button count, feature flags

#[repr(C)]
struct Link {
    input: u32,
    flags: u32,
    axes: [u16; AXES],
    buttons: [u16; BUTTONS as usize],
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Create {
        axes: u16,
        buttons: u16,
        rumble: bool,
    },
    Link {
        input: u32,
        mirror: bool,
        axes: Vec<Option<u16>>,
        buttons: Vec<Option<u16>>,
    },
    Input {
        axes: Vec<u16>,
        buttons: u16,
    },
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire) != 0
}

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

fn check_socket(socket: &OwnedFd, uid: u32) -> Result<(), String> {
    let fd = socket.as_raw_fd();
    let mut kind = 0i32;
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut peer = libc::sockaddr_un {
        sun_family: 0,
        sun_path: [0; 108],
    };
    let mut kind_len = size_of_val(&kind) as libc::socklen_t;
    let mut cred_len = size_of_val(&credentials) as libc::socklen_t;
    let mut peer_len = size_of_val(&peer) as libc::socklen_t;
    // SAFETY: all output buffers are live and sized for the stated options.
    let ok = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&raw mut kind).cast(),
            &mut kind_len,
        ) == 0
            && kind == libc::SOCK_SEQPACKET
            && libc::getpeername(fd, (&raw mut peer).cast(), &mut peer_len) == 0
            && peer.sun_family == libc::AF_UNIX as libc::sa_family_t
            && libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut credentials).cast(),
                &mut cred_len,
            ) == 0
            && cred_len as usize == size_of_val(&credentials)
            && credentials.uid == uid
    };
    if !ok {
        return Err(mark("Expected a connected haptics socket owned by the caller").into());
    }
    Ok(())
}

fn open_device() -> Result<File, String> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(DEVICE)
    };
    let unavailable = mark("The running kernel does not provide UFlinux haptics");
    let file = match open() {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            crate::operations::command("/sbin/modprobe", &["uflinux-haptics"], 5)
                .map_err(|_| unavailable)?;
            open().map_err(|_| unavailable)?
        }
        Err(_) => return Err(unavailable.into()),
    };
    let mut caps = Config::default();
    // SAFETY: the ioctl writes exactly one Config.
    if unsafe { libc::ioctl(file.as_raw_fd(), libc::_IOR::<Config>(MAGIC, 0), &mut caps) } != 0
        || caps != [VERSION, AXES as u16, BUTTONS, RUMBLE | GAMEPAD]
    {
        return Err(mark("Incompatible UFlinux haptics kernel interface").into());
    }
    Ok(file)
}

pub(crate) async fn open(
    conn: &gio::DBusConnection,
    sender: &str,
    params: glib::Variant,
    invocation: &gio::DBusMethodInvocation,
) -> SettingsResult<String> {
    let invalid = mark("Invalid controller connection");
    if sender.is_empty() || params.get::<(glib::variant::Handle,)>().map(|h| h.0.0) != Some(0) {
        return Err(invalid.into());
    }
    let fd = invocation
        .message()
        .unix_fd_list()
        .filter(|l| l.length() == 1)
        .ok_or(invalid)?
        .get(0)
        .map_err(|_| invalid)?;
    operations::check_permission(conn, sender, "org.uflinux.settings.haptics").await?;
    let uid = bus::call(
        conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetConnectionUnixUser",
        Some(&(sender,).to_variant()),
    )
    .await?
    .get::<(u32,)>()
    .ok_or(invalid)?
    .0;
    serve(fd, uid)?;
    Ok("ok".into())
}

fn serve(socket: OwnedFd, uid: u32) -> Result<(), String> {
    check_socket(&socket, uid)?;
    let previous = ACTIVE.fetch_add(1, Ordering::AcqRel);
    let slot = Slot;
    if previous >= MAX_ENDPOINTS {
        return Err(mark("Too many active haptics endpoints").into());
    }
    let device = open_device()?;
    std::thread::Builder::new()
        .name("haptics".into())
        .spawn(move || {
            let _slot = slot;
            if let Err(message) = relay(&socket, device) {
                let _ = send(&socket, json!({"op":"error", "message":message}));
            }
        })
        .map_err(|_| mark("Cannot start the haptics worker"))?;
    Ok(())
}

fn send(socket: &OwnedFd, message: Value) -> Result<(), &'static str> {
    let packet = message.to_string();
    // SAFETY: the JSON bytes live through send. Never block a teardown on the peer.
    let sent = unsafe {
        libc::send(
            socket.as_raw_fd(),
            packet.as_ptr().cast(),
            packet.len(),
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        )
    };
    if sent != packet.len() as isize {
        return Err("Haptics session is not receiving events");
    }
    Ok(())
}

fn receive(socket: &OwnedFd) -> Result<Option<Request>, &'static str> {
    let mut buf = [0u8; MAX_PACKET];
    // MSG_TRUNC returns the full length, including bytes that did not fit. Never parse a prefix.
    // SAFETY: recv can write at most buf.len() bytes.
    let len = unsafe {
        libc::recv(
            socket.as_raw_fd(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            libc::MSG_DONTWAIT | libc::MSG_TRUNC,
        )
    };
    if len == 0 {
        return Ok(None);
    }
    let invalid = "Invalid haptics packet";
    let bytes = buf.get(..len as usize).ok_or(invalid)?;
    serde_json::from_slice(bytes).map(Some).map_err(|_| invalid)
}

fn config(axes: u16, buttons: u16, rumble: bool) -> Result<Config, &'static str> {
    if axes > AXES as u16 || buttons > BUTTONS || (axes == 0 && buttons == 0 && !rumble) {
        return Err("Invalid haptics endpoint capabilities");
    }
    Ok([VERSION, axes, buttons, u16::from(rumble)])
}

fn input_frame(
    cfg: Config,
    sequence: u32,
    axes: &[u16],
    buttons: u16,
) -> Result<[u8; 24], &'static str> {
    if axes.len() != cfg[1] as usize
        || (cfg[1] == 0 && cfg[2] == 0)
        || u32::from(buttons) >> cfg[2] != 0
    {
        return Err("Haptics input does not match the endpoint");
    }
    let mut frame = [0u8; 24];
    frame[..4].copy_from_slice(&sequence.to_ne_bytes());
    frame[4..6].copy_from_slice(&buttons.to_ne_bytes());
    for (out, axis) in frame[8..].as_chunks_mut::<2>().0.iter_mut().zip(axes) {
        out.copy_from_slice(&axis.to_ne_bytes());
    }
    Ok(frame)
}

fn gamepad_link(
    cfg: Config,
    input: u32,
    mirror: bool,
    axes: &[Option<u16>],
    buttons: &[Option<u16>],
) -> Result<Link, &'static str> {
    let invalid = "Invalid gamepad mapping";
    if (mirror && cfg[3] & RUMBLE == 0)
        || axes.len() > cfg[1] as usize
        || buttons.len() > cfg[2] as usize
        || (!mirror && axes.iter().chain(buttons).all(Option::is_none))
    {
        return Err(invalid);
    }
    let mut link = Link {
        input,
        flags: u32::from(mirror),
        axes: [u16::MAX; AXES],
        buttons: [u16::MAX; BUTTONS as usize],
    };
    for (slot, &code) in axes.iter().enumerate() {
        if let Some(code) = code {
            if !matches!(code, 0..=5 | 9 | 10 | 16 | 17) || link.axes.contains(&code) {
                return Err(invalid);
            }
            link.axes[slot] = code;
        }
    }
    for (slot, &code) in buttons.iter().enumerate() {
        if let Some(code) = code {
            if !matches!(code, 304..=318 | 544..=547) || link.buttons.contains(&code) {
                return Err(invalid);
            }
            link.buttons[slot] = code;
        }
    }
    Ok(link)
}

fn relay(socket: &OwnedFd, mut device: File) -> Result<(), &'static str> {
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [watch(socket.as_raw_fd()), watch(device.as_raw_fd())];
    let mut endpoint = None;
    let mut sequence = 0u32;
    let mut linked = false;
    let failed = "Haptics endpoint disconnected";
    loop {
        let timeout = if endpoint.is_some() { -1 } else { 5000 };
        // SAFETY: poll writes only revents for the two live descriptors.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        let closed = libc::POLLERR | libc::POLLHUP | libc::POLLNVAL;
        if n <= 0 || fds[0].revents & closed != 0 {
            return Ok(());
        }
        if fds[1].revents & closed != 0 {
            return Err(failed);
        }
        if fds[1].revents & libc::POLLIN != 0 {
            let mut event = [0u8; 8];
            if device.read(&mut event).map_err(|_| failed)? != event.len() {
                return Err(failed);
            }
            let word = |i: usize| u16::from_ne_bytes([event[i], event[i + 1]]);
            let source = if word(6) == 1 { "gamepad" } else { "virtual" };
            send(
                socket,
                json!({"op":"rumble", "source":source, "strong":word(0),
                "weak":word(2), "duration_ms":word(4)}),
            )?;
        }
        if fds[0].revents & libc::POLLIN == 0 {
            continue;
        }
        match (receive(socket)?, endpoint) {
            (None, _) => return Ok(()),
            (
                Some(Request::Create {
                    axes,
                    buttons,
                    rumble,
                }),
                None,
            ) => {
                let cfg = config(axes, buttons, rumble)?;
                // SAFETY: cfg has the fixed four-u16 layout the driver copies from userspace.
                if unsafe { libc::ioctl(device.as_raw_fd(), libc::_IOW::<Config>(MAGIC, 1), &cfg) }
                    != 0
                {
                    return Err("Cannot register the haptics endpoint");
                }
                endpoint = Some(cfg);
                send(socket, json!({"op":"ready"}))?;
            }
            (
                Some(Request::Link {
                    input,
                    mirror,
                    axes,
                    buttons,
                }),
                Some(cfg),
            ) if !linked => {
                let link = gamepad_link(cfg, input, mirror, &axes, &buttons)?;
                // SAFETY: Link is a fixed C layout. The driver resolves inputN and
                // checks the physical bus and every requested code at attach time.
                if unsafe { libc::ioctl(device.as_raw_fd(), libc::_IOW::<Link>(MAGIC, 2), &link) }
                    != 0
                {
                    return Err("The gamepad is unavailable or does not support this mapping");
                }
                linked = true;
                send(socket, json!({"op":"linked"}))?;
            }
            (Some(Request::Input { axes, buttons }), Some(cfg)) => {
                sequence = sequence.wrapping_add(1);
                let frame = input_frame(cfg, sequence, &axes, buttons)?;
                if device.write(&frame).map_err(|_| failed)? != frame.len() {
                    return Err(failed);
                }
            }
            _ => return Err("Unexpected haptics operation"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd;

    #[test]
    fn only_a_matching_local_packet_peer_is_accepted() {
        let mut fds = [-1; 2];
        // SAFETY: successful socketpair initialises two owned, distinct descriptors.
        let (a, b, uid) = unsafe {
            assert_eq!(
                libc::socketpair(
                    libc::AF_UNIX,
                    libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                    0,
                    fds.as_mut_ptr()
                ),
                0
            );
            (
                OwnedFd::from_raw_fd(fds[0]),
                OwnedFd::from_raw_fd(fds[1]),
                libc::geteuid(),
            )
        };
        check_socket(&a, uid).unwrap();
        assert!(check_socket(&a, uid.wrapping_add(1)).is_err());
        let (stream, _) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(check_socket(&stream.into(), uid).is_err());
        send(
            &b,
            json!({"op":"create", "axes":1,"buttons":0,"rumble":false}),
        )
        .unwrap();
        assert!(matches!(
            receive(&a),
            Ok(Some(Request::Create { axes: 1, .. }))
        ));
        send(
            &b,
            json!({"op":"input", "buttons":1,"axes":[], "keycode":3}),
        )
        .unwrap();
        assert!(receive(&a).is_err());
        send(&b, json!("a".repeat(MAX_PACKET))).unwrap();
        assert!(receive(&a).is_err());
    }

    #[test]
    fn gamepad_accepts_only_unique_mapped_controls() {
        assert_eq!(size_of::<Link>(), 56);
        let cfg = config(2, 1, true).unwrap();
        let link = gamepad_link(cfg, 23, true, &[Some(0), None], &[Some(304)]).unwrap();
        assert_eq!(link.axes[..2], [0, u16::MAX]);
        assert_eq!(link.buttons[0], 304);
        assert!(gamepad_link(cfg, 23, false, &[Some(0), Some(0)], &[]).is_err());
        assert!(gamepad_link(cfg, 23, false, &[], &[Some(30)]).is_err());
        assert!(gamepad_link(cfg, 23, false, &[Some(57)], &[]).is_err());
        assert!(gamepad_link(cfg, 23, false, &[], &[Some(304), Some(305)]).is_err());
        assert!(gamepad_link(cfg, 23, false, &[], &[]).is_err());
        assert!(gamepad_link(config(1, 0, false).unwrap(), 23, true, &[], &[]).is_err());
    }

    #[test]
    fn frames_are_bounded_by_immutable_capabilities() {
        assert!(config(0, 0, false).is_err());
        assert!(config(9, 0, false).is_err());
        assert!(config(0, 17, false).is_err());
        assert!(input_frame(config(0, 0, true).unwrap(), 1, &[], 0).is_err());
        let cfg = config(2, 1, false).unwrap();
        assert!(input_frame(cfg, 1, &[1], 0).is_err());
        assert!(input_frame(cfg, 1, &[1, 2], 2).is_err());
        let frame = input_frame(cfg, 7, &[2, u16::MAX], 1).unwrap();
        assert_eq!(&frame[..4], &7u32.to_ne_bytes());
        assert_eq!(&frame[8..10], &2u16.to_ne_bytes());
        assert_eq!(&frame[10..12], &u16::MAX.to_ne_bytes());
        assert_eq!(&frame[12..], &[0; 12]);
        assert!(input_frame(config(8, 16, true).unwrap(), 1, &[0; 8], u16::MAX).is_ok());
    }
}
