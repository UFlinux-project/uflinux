include!("../shared/build.rs");

fn main() {
    // This cfg selects full Settings pages, independent of toolkit initialization.
    println!("cargo::rustc-check-cfg=cfg(uflinux_adwaita)");
    println!("cargo::rustc-check-cfg=cfg(uflinux_setup)");
    native_helpers();
    quick_icons();
}
