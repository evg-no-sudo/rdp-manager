fn main() {
    println!("cargo:rerun-if-changed=native/rdp_bridge.c");
    println!("cargo:rerun-if-changed=native/rdp_bridge.h");
    println!("cargo:rerun-if-changed=native/wayland_scale.c");
    let wayland = pkg_config::Config::new()
        .cargo_metadata(false)
        .atleast_version("1.20")
        .probe("wayland-client")
        .expect("libwayland-dev required");
    let probe = |metadata| {
        let library = pkg_config::Config::new()
            .cargo_metadata(metadata)
            .atleast_version("3.25")
            .probe("freerdp-client3")
            .expect("FreeRDP 3.25+ development headers are required (freerdp3-dev)");
        let winpr = pkg_config::Config::new()
            .cargo_metadata(metadata)
            .atleast_version("3.0")
            .probe("winpr3")
            .expect("WinPR 3 development headers are required (libwinpr3-dev)");
        (library, winpr)
    };
    let (library, winpr) = probe(false);
    let mut build = cc::Build::new();
    build
        .file("native/rdp_bridge.c")
        .file("native/wayland_scale.c")
        .includes(wayland.include_paths)
        .std("gnu11")
        .warnings(true);
    for path in library
        .include_paths
        .iter()
        .chain(winpr.include_paths.iter())
    {
        build.flag("-isystem").flag(path.as_os_str());
    }
    build.compile("rdp_manager_bridge");
    // With --as-needed, link FreeRDP after the bridge that references it.
    probe(true);
    // Keep system library directories behind the bundled GTK on Debian 12.
    println!("cargo:rustc-link-lib=wayland-client");
}
