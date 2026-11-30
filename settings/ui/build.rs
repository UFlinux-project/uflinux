include!("../shared/build.rs");

fn main() {
    // The shared page sources ask for the Adwaita-only pages; this crate is the
    // one that does not have them. Declaring the cfg keeps `cargo check` quiet
    // about it in both interfaces.
    println!("cargo::rustc-check-cfg=cfg(uflinux_adwaita)");
    polkit_agent();
}
