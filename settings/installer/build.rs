include!("../shared/native.rs");

fn main() {
    network_link();
    println!("cargo::rustc-check-cfg=cfg(uflinux_adwaita)");
    println!("cargo::rustc-check-cfg=cfg(uflinux_setup)");
    println!("cargo::rustc-cfg=uflinux_adwaita");
    println!("cargo::rustc-cfg=uflinux_setup");
}
