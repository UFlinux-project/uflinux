include!("../shared/build.rs");

fn main() {
    // This cfg selects full Settings pages, independent of toolkit initialization.
    println!("cargo::rustc-check-cfg=cfg(uflinux_adwaita)");
    println!("cargo::rustc-cfg=uflinux_adwaita");
    println!("cargo::rustc-check-cfg=cfg(uflinux_setup)");
    native_helpers();
    quick_icons();
    println!("cargo:rerun-if-changed=data/icons");
    println!("cargo:rerun-if-changed=data/icons.gresource.xml");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
        .join("settings-icons.gresource");
    let status = std::process::Command::new("glib-compile-resources")
        .args([
            "data/icons.gresource.xml",
            "--sourcedir=data/icons",
            "--target",
        ])
        .arg(output)
        .status()
        .expect("glib-compile-resources is required to build the Settings icons");
    assert!(status.success(), "Failed to compile Settings icons");
}
