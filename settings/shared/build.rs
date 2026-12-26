include!("native.rs");

pub fn native_helpers() {
    network_link();
    native_helper(
        "../shared/polkit-agent.c",
        "polkit-agent-1",
        "uflinux_polkit_agent",
    );
}

pub fn quick_icons() {
    println!("cargo:rerun-if-changed=../shared/icons");
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
        .join("quick-icons.gresource");
    let status = std::process::Command::new("glib-compile-resources")
        .args([
            "../shared/icons/quick.gresource.xml",
            "--sourcedir=../shared/icons",
            "--target",
        ])
        .arg(output)
        .status()
        .expect("glib-compile-resources is required to build Quick Settings icons");
    assert!(status.success(), "Failed to compile Quick Settings icons");
}
