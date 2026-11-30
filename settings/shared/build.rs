// Build script shared by both Settings user interfaces. The polkit agent is
// the only C in the tree, and both interfaces can raise an authorization
// prompt, so both compile it. Spliced into `ui/build.rs` and `app/build.rs`,
// which each add their own cfg lines; paths are relative to the calling
// package directory, so this file cannot use an inner doc comment.
pub fn polkit_agent() {
    println!("cargo:rerun-if-changed=../shared/polkit-agent.c");
    let pkg = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("polkit-agent-1")
        .unwrap();
    cc::Build::new()
        .file("../shared/polkit-agent.c")
        .includes(pkg.include_paths)
        .compile("uflinux_polkit_agent");
    for path in pkg.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for name in pkg.libs {
        println!("cargo:rustc-link-lib={name}");
    }
}
