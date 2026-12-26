pub fn network_link() {
    native_helper("../shared/network-link.c", "libmnl", "uflinux_network_link");
}

fn native_helper(source: &str, library: &str, name: &str) {
    println!("cargo:rerun-if-changed={source}");
    let pkg = pkg_config::Config::new()
        .cargo_metadata(false)
        .probe(library)
        .unwrap();
    cc::Build::new()
        .file(source)
        .includes(pkg.include_paths)
        .compile(name);
    for path in pkg.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for name in pkg.libs {
        println!("cargo:rustc-link-lib={name}");
    }
}
