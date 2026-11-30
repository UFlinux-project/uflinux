include!("../shared/build.rs");

fn main() {
    // The full Settings window is the libadwaita interface: it owns the pages
    // the taskbar popups never reach. See shared/pages/mod.rs.
    println!("cargo::rustc-check-cfg=cfg(uflinux_adwaita)");
    println!("cargo::rustc-cfg=uflinux_adwaita");
    polkit_agent();
}
