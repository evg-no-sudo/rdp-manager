fn main() {
    println!("cargo:rerun-if-changed=data/icons.gresource.xml");
    println!("cargo:rerun-if-changed=data/symbols");
    println!("cargo:rerun-if-changed=data/icons/hicolor/scalable");
    let dest =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icons.gresource");
    assert!(std::process::Command::new("glib-compile-resources")
        .args(["--sourcedir=data", "data/icons.gresource.xml", "--target"])
        .arg(dest)
        .status()
        .expect("glib-compile-resources required")
        .success());
    println!("cargo:rerun-if-changed=native/clipboard_limits.h");
    let mut constants = String::new();
    for line in include_str!("native/clipboard_limits.h").lines() {
        if let Some(def) = line.strip_prefix("#define RDPM_") {
            let (name, value) = def.split_once(' ').unwrap();
            if let Ok(limit) = value.parse::<usize>() {
                constants.push_str(&format!("pub const {name}: usize = {limit};\n"));
            }
        }
    }
    std::fs::write(
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("clipboard_limits.rs"),
        constants,
    )
    .unwrap();
    println!("cargo:rerun-if-changed=native/rdp_bridge.c");
    println!("cargo:rerun-if-changed=native/rdp_bridge.h");
    println!("cargo:rerun-if-changed=native/wayland_scale.c");
    println!("cargo:rerun-if-changed=native/window_position.c");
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
    println!("cargo:rerun-if-changed=native/h264_probe.c");
    build.file("native/h264_probe.c");
    let ff = |name| pkg_config::Config::new().cargo_metadata(false).probe(name);
    let libs = (ff("libavcodec"), ff("libavutil"));
    if let (Ok(codec), Ok(util)) = &libs {
        build
            .includes(&codec.include_paths)
            .includes(&util.include_paths)
            .define("RDPM_HAVE_FFMPEG", None);
    }
    build
        .file("native/rdp_bridge.c")
        .file("native/wayland_scale.c")
        .file("native/window_position.c")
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
    if let (Ok(_), Ok(_)) = libs {
        println!("cargo:rustc-link-lib=avcodec");
        println!("cargo:rustc-link-lib=avutil");
    }
    // Keep system library directories behind the bundled GTK on Debian 12.
    println!("cargo:rustc-link-lib=wayland-client");
}
