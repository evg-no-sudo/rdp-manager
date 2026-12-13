use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Deb(&'static str),
    AppImage,
    Manual,
}

pub fn target() -> Target {
    if std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some() {
        return if image_path().is_ok() {
            Target::AppImage
        } else {
            Target::Manual
        };
    }
    if std::env::consts::ARCH != "x86_64" || Path::new("/.flatpak-info").exists() {
        return Target::Manual;
    }
    let Ok(os_release) = std::fs::read_to_string("/etc/os-release") else {
        return Target::Manual;
    };
    deb_target(&os_release)
}

fn deb_target(os_release: &str) -> Target {
    let get = |key| {
        os_release
            .lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| (name == key).then(|| value.trim_matches(['"', '\''])))
    };
    match (get("ID"), get("VERSION_ID"), get("UBUNTU_CODENAME")) {
        (Some("ubuntu"), Some("24.04"), _) | (Some("linuxmint"), _, Some("noble")) => {
            Target::Deb("ubuntu24.04")
        }
        (Some("ubuntu"), Some("26.04"), _) | (Some("linuxmint"), _, Some("resolute")) => {
            Target::Deb("ubuntu26.04")
        }
        (Some("debian"), Some("12"), _) => Target::Deb("debian12"),
        (Some("debian"), Some("13"), _) => Target::Deb("debian13"),
        _ => Target::Manual,
    }
}

type InstallResult<T> = Result<T, Box<dyn std::error::Error>>;

fn download(
    client: &reqwest::blocking::Client,
    url: &str,
    path: &Path,
    max: u64,
) -> InstallResult<()> {
    let response = client.get(url).send()?.error_for_status()?;
    let size = io::copy(
        &mut response.take(max + 1),
        &mut std::fs::File::create(path)?,
    )?;
    if size == 0 || size > max {
        return Err("Invalid release asset size".into());
    }
    Ok(())
}

fn image_path() -> InstallResult<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDIR").ok_or("Missing APPDIR")?);
    let path = PathBuf::from(std::env::var_os("APPIMAGE").ok_or("Missing APPIMAGE")?);
    let app = dir.join("usr/lib/rdp-manager");
    let exe = std::env::current_exe()?.canonicalize()?;
    // The compatibility launcher executes ld-linux directly. /proc/self/exe
    // then points at the loader, and the original arguments identify its target.
    if !path.is_absolute()
        || (exe != app.join("rdp-manager").canonicalize()?
            && (exe != app.join("compat/ld-linux-x86-64.so.2").canonicalize()?
                || !compat_launch(&app, &std::fs::read("/proc/self/cmdline")?)))
    {
        return Err("Not running from the expected AppImage".into());
    }
    Ok(path)
}

fn compat_launch(app: &Path, cmdline: &[u8]) -> bool {
    let mut args = cmdline.split(|&b| b == 0);
    args.next()
        == Some(
            app.join("compat/ld-linux-x86-64.so.2")
                .as_os_str()
                .as_bytes(),
        )
        && args.next() == Some(&b"--inhibit-cache"[..])
        && args.next() == Some(&b"--library-path"[..])
        && args.next().is_some()
        && args.next() == Some(app.join("rdp-manager").as_os_str().as_bytes())
}

fn check_image(path: &Path) -> InstallResult<std::fs::Metadata> {
    let meta = path.symlink_metadata()?;
    let owner = std::fs::metadata("/proc/self")?.uid();
    if !meta.is_file() || meta.uid() != owner || meta.nlink() != 1 {
        return Err("AppImage must be a regular file owned by the current user".into());
    }
    let mut header = [0; 11];
    std::fs::File::open(path)?.read_exact(&mut header)?;
    if &header[..4] != b"\x7fELF" || &header[8..] != b"AI\x02" {
        return Err("Invalid AppImage header".into());
    }
    Ok(meta)
}

fn replace_image(path: &Path, original: &std::fs::Metadata, package: &Path) -> InstallResult<()> {
    check_image(package)?;
    let now = check_image(path)?;
    if (
        original.dev(),
        original.ino(),
        original.ctime(),
        original.ctime_nsec(),
    ) != (now.dev(), now.ino(), now.ctime(), now.ctime_nsec())
    {
        return Err("AppImage changed while downloading".into());
    }
    let file = std::fs::File::open(package)?;
    file.set_permissions(std::fs::Permissions::from_mode(original.mode() & 0o755))?;
    file.sync_all()?;
    std::fs::rename(package, path)?;
    Ok(())
}

pub fn restart_command() -> InstallResult<Command> {
    if std::env::var_os("APPIMAGE").is_none() {
        return Ok(Command::new("/usr/bin/rdp-manager"));
    }
    let image = image_path()?;
    let appdir = PathBuf::from(std::env::var_os("APPDIR").ok_or("Missing APPDIR")?);
    appimage_restart(&image, &appdir)
}

fn appimage_restart(image: &Path, appdir: &Path) -> InstallResult<Command> {
    let mut command = Command::new(image);
    // The runtime consumes --appimage-extract-and-run before GTK sees argv.
    // FUSE mounts have their own filesystem, extracted directories share
    // their parent's device. Do not rely on /dev/fuse or a temporary prefix.
    let dir = appdir.canonicalize()?;
    let parent = dir.parent().ok_or("Invalid APPDIR")?;
    if dir.metadata()?.dev() == parent.metadata()?.dev() {
        command.env("APPIMAGE_EXTRACT_AND_RUN", "1");
    }
    for name in [
        "APPDIR",
        "APPIMAGE",
        "LD_LIBRARY_PATH",
        "GSETTINGS_SCHEMA_DIR",
        "RDP_MANAGER_ICON_PATH",
    ] {
        command.env_remove(name);
    }
    Ok(command)
}

pub fn install(tag: &str, target: Target) -> InstallResult<bool> {
    let version = crate::updates::asset_version(tag).ok_or("Invalid release tag")?;
    let (filename, image) = match target {
        Target::Deb(platform) => (format!("rdp-manager_{version}_{platform}_amd64.deb"), None),
        Target::AppImage => {
            let path = image_path()?;
            let original = check_image(&path)?;
            (
                format!("rdp-manager_{version}_x86_64.AppImage"),
                Some((path, original)),
            )
        }
        Target::Manual => return Err("Manual update required".into()),
    };
    let base = format!("{}/releases/download/{tag}", crate::updates::REPOSITORY);
    // Stage on the same filesystem so rename is atomic, even while mounted.
    let temp = match &image {
        Some((path, _)) => tempfile::tempdir_in(path.parent().ok_or("Missing image directory")?)?,
        None => tempfile::tempdir()?,
    };
    let manifest = temp.path().join("SHA256SUMS");
    let signature = temp.path().join("SHA256SUMS.sig");
    let key = temp.path().join("release-signing-public.pem");
    let package = temp.path().join(&filename);
    std::fs::write(&key, include_bytes!("../data/release-signing-public.pem"))?;
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("Linux-RDP-Manager")
        .timeout(Duration::from_secs(90))
        .build()?;
    download(&client, &format!("{base}/SHA256SUMS"), &manifest, 16_384)?;
    download(&client, &format!("{base}/SHA256SUMS.sig"), &signature, 1024)?;
    verify_manifest(&key, &manifest, &signature)?;

    let sums = std::fs::read_to_string(&manifest)?;
    let expected =
        manifest_digest(&sums, &filename).ok_or("Package missing from signed manifest")?;
    download(
        &client,
        &format!("{base}/{filename}"),
        &package,
        128 * 1024 * 1024,
    )?;
    verify_download(&package, expected)?;
    if let Some((path, original)) = image {
        replace_image(&path, &original, &package)?;
        return Ok(true);
    }
    let output = Command::new("/usr/bin/dpkg-deb")
        .arg("--field")
        .arg(&package)
        .args(["Package", "Version", "Architecture"])
        .output()?;
    let fields = String::from_utf8(output.stdout)?;
    if !output.status.success()
        || !fields.lines().eq([
            "Package: rdp-manager",
            &format!(
                "Version: {}",
                version.replace("-rc.", "~rc.").replace("-beta.", "~beta.")
            ),
            "Architecture: amd64",
        ])
    {
        return Err("Unexpected DEB metadata".into());
    }
    let result = Command::new("/usr/bin/pkexec")
        .args(["/usr/bin/apt-get", "--yes", "--no-remove", "install"])
        .arg(&package)
        .output()?;
    match result.status.code() {
        Some(0) => Ok(true),
        Some(126) => Ok(false),
        _ => Err(String::from_utf8_lossy(&result.stderr)
            .trim()
            .to_owned()
            .into()),
    }
}

fn verify_download(package: &Path, expected: &str) -> InstallResult<()> {
    let mut sha = Sha256::new();
    io::copy(&mut std::fs::File::open(package)?, &mut sha)?;
    if format!("{:x}", sha.finalize()) != expected {
        return Err("Package checksum mismatch".into());
    }
    Ok(())
}

fn verify_manifest(key: &Path, manifest: &Path, signature: &Path) -> InstallResult<()> {
    let status = Command::new("/usr/bin/openssl")
        .env_remove("LD_LIBRARY_PATH")
        .args(["pkeyutl", "-verify", "-pubin", "-rawin", "-inkey"])
        .arg(key)
        .arg("-in")
        .arg(manifest)
        .arg("-sigfile")
        .arg(signature)
        .output()?;
    if !status.status.success() {
        return Err("Invalid release signature".into());
    }
    Ok(())
}

fn manifest_digest<'a>(manifest: &'a str, filename: &str) -> Option<&'a str> {
    manifest.lines().find_map(|line| {
        let (digest, name) = line.split_once("  ")?;
        (name == filename && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(digest)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Set RDP_QA_IMAGES to a directory with previous.AppImage, the new AppImage, public.pem and signed SHA256SUMS"]
    fn upgrade_signed_image() {
        let root = PathBuf::from(std::env::var_os("RDP_QA_IMAGES").unwrap());
        let work = tempfile::tempdir().unwrap();
        let image = work.path().join("custom-name.AppImage");
        std::fs::copy(root.join("previous.AppImage"), &image).unwrap();
        let original = check_image(&image).unwrap();
        let manifest = root.join("SHA256SUMS");
        let key = root.join("public.pem");
        let sig = root.join("SHA256SUMS.sig");
        verify_manifest(&key, &manifest, &sig).unwrap();
        let bad_sig = work.path().join("invalid.sig");
        let mut bytes = std::fs::read(&sig).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&bad_sig, bytes).unwrap();
        assert!(verify_manifest(&key, &manifest, &bad_sig).is_err());
        let sums = std::fs::read_to_string(&manifest).unwrap();
        let file = format!("rdp-manager_{}_x86_64.AppImage", crate::build_version());
        let digest = manifest_digest(&sums, &file).unwrap();
        let package = work.path().join("download");
        std::fs::write(&package, b"corrupt").unwrap();
        assert!(verify_manifest(&key, &package, &sig).is_err());
        assert!(verify_download(&package, digest).is_err());
        std::fs::copy(root.join(file), &package).unwrap();
        verify_download(&package, digest).unwrap();
        replace_image(&image, &original, &package).unwrap();
        verify_download(&image, digest).unwrap();
        assert!(Command::new(image)
            .args(["--appimage-extract-and-run", "--help"])
            .status()
            .unwrap()
            .success());
    }

    #[test]
    fn restart_preserves_extraction_without_forcing_it_for_mounts() {
        let temp = tempfile::tempdir().unwrap();
        let image = temp.path().join("custom name.AppImage");
        let dir = temp.path().join("arbitrary directory");
        std::fs::create_dir(&dir).unwrap();
        let command = appimage_restart(&image, &dir).unwrap();
        assert_eq!(command.get_program(), image.as_os_str());
        assert!(command
            .get_envs()
            .any(|(key, value)| key == "APPIMAGE_EXTRACT_AND_RUN" && value == Some("1".as_ref())));
        for name in [
            "APPDIR",
            "APPIMAGE",
            "LD_LIBRARY_PATH",
            "GSETTINGS_SCHEMA_DIR",
            "RDP_MANAGER_ICON_PATH",
        ] {
            assert!(command
                .get_envs()
                .any(|(key, value)| key == name && value.is_none()));
        }
        // procfs is a separate mount in the Linux test environment.
        let mounted = appimage_restart(&image, Path::new("/proc")).unwrap();
        assert!(!mounted
            .get_envs()
            .any(|(key, _)| key == "APPIMAGE_EXTRACT_AND_RUN"));
    }

    #[test]
    fn compatibility_loader_must_run_the_bundled_client() {
        let cmd = b"/app/compat/ld-linux-x86-64.so.2\0--inhibit-cache\0--library-path\0libs\0/app/rdp-manager\0";
        assert!(compat_launch(Path::new("/app"), cmd));
        assert!(!compat_launch(Path::new("/other"), cmd));
        assert!(!compat_launch(Path::new("/app"), &cmd[..cmd.len() - 2]));
    }

    #[test]
    fn image_replacement_is_atomic_and_rejects_stale_destinations() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("client.AppImage");
        let download = dir.path().join("download");
        let initial = b"\x7fELF1234AI\x02old";
        let new = b"\x7fELF1234AI\x02new";
        std::fs::write(&image, initial).unwrap();
        std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o750)).unwrap();
        let meta = check_image(&image).unwrap();
        std::fs::write(&download, b"not an image").unwrap();
        assert!(replace_image(&image, &meta, &download).is_err());
        assert_eq!(std::fs::read(&image).unwrap(), initial);
        std::fs::write(&download, new).unwrap();
        replace_image(&image, &meta, &download).unwrap();
        assert_eq!(std::fs::read(&image).unwrap(), new);
        assert_eq!(image.metadata().unwrap().mode() & 0o777, 0o750);
        std::fs::write(&download, initial).unwrap();
        assert!(replace_image(&image, &meta, &download).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&image, &link).unwrap();
        assert!(check_image(&link).is_err());
    }

    #[test]
    fn selects_only_matching_platform_and_exact_manifest_asset() {
        assert_eq!(
            deb_target("ID=linuxmint\nUBUNTU_CODENAME=noble"),
            Target::Deb("ubuntu24.04")
        );
        assert_eq!(
            deb_target("ID=ubuntu\nVERSION_ID=26.04"),
            Target::Deb("ubuntu26.04")
        );
        assert_eq!(
            deb_target("ID=debian\nVERSION_ID=12"),
            Target::Deb("debian12")
        );
        assert_eq!(
            deb_target("ID=debian\nVERSION_ID=\"13\""),
            Target::Deb("debian13")
        );
        let digest = "a".repeat(64);
        let manifest = format!("{digest}  other.deb\n{digest}  expected.deb\n");
        assert_eq!(
            manifest_digest(&manifest, "expected.deb"),
            Some(digest.as_str())
        );
        assert_eq!(manifest_digest(&manifest, "pected.deb"), None);
    }
}
