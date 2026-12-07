mod audio;
mod bluetooth;
mod capture;
mod devices;
mod display;
mod network;
mod nvidia;
mod printing;
mod rdp;
mod session;
mod vpn;

pub use session::{Session, run_headless};

unsafe extern "C" {
    fn uflinux_renderer_probe() -> libc::c_int;
}

pub fn renderer_probe() -> libc::c_int {
    // The probe owns its graphics handles and takes no pointers from Rust.
    unsafe { uflinux_renderer_probe() }
}
