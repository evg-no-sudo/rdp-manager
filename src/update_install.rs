use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Deb(&'static str),
    AppImage,
    Manual,
}

pub fn target() -> Target {
    if std::env::var_os("APPIMAGE").is_some() {
        return Target::AppImage;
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

pub fn install_deb(tag: &str, platform: &str) -> InstallResult<bool> {
    let version = tag.strip_prefix('v').ok_or("Invalid release tag")?;
    let version = version.strip_suffix("-beta").unwrap_or(version);
    if !version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'-'))
    {
        return Err("Invalid release tag".into());
    }
    let filename = format!("rdp-manager_{version}_{platform}_amd64.deb");
    let base = format!("{}/releases/download/{tag}", crate::updates::REPOSITORY);
    let temp = tempfile::tempdir()?;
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
    let mut sha = Sha256::new();
    io::copy(&mut std::fs::File::open(&package)?, &mut sha)?;
    if format!("{:x}", sha.finalize()) != expected {
        return Err("Package checksum mismatch".into());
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
            &format!("Version: {version}"),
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

fn verify_manifest(key: &Path, manifest: &Path, signature: &Path) -> InstallResult<()> {
    let status = Command::new("/usr/bin/openssl")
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
