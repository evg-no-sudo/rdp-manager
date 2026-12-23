//! A driver fault in the preflight must not take down GTK or delay a connection.
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Mutex, Once},
    thread,
    time::{Duration, Instant},
};

pub fn child() -> gtk::glib::ExitCode {
    extern "C" {
        fn rdp_manager_probe_h264() -> i32;
    }
    if unsafe { rdp_manager_probe_h264() } == 0 {
        gtk::glib::ExitCode::SUCCESS
    } else {
        gtk::glib::ExitCode::FAILURE
    }
}

fn fingerprint() -> String {
    let mut hash = Sha256::new();
    hash.update(crate::build_version());
    for name in [
        "FREERDP_HWCTX_TYPE",
        "FREERDP_HWCTX_DEVICE",
        "LIBVA_DRIVER_NAME",
        "LIBVA_DRIVERS_PATH",
        "CUDA_VISIBLE_DEVICES",
        "APPIMAGE",
    ] {
        hash.update(format!("{name}={:?}", env::var_os(name)));
    }
    for path in ["/proc/sys/kernel/osrelease", "/proc/driver/nvidia/version"] {
        if let Ok(bytes) = fs::read(path) {
            hash.update(bytes);
        }
    }
    let mut drivers = vec![
        PathBuf::from("/usr/lib/x86_64-linux-gnu/libcuda.so.1"),
        PathBuf::from("/usr/lib/libcuda.so.1"),
    ];
    let dirs = env::var_os("LIBVA_DRIVERS_PATH")
        .unwrap_or_else(|| "/usr/lib/x86_64-linux-gnu/dri:/usr/lib64/dri:/usr/lib/dri".into());
    for dir in env::split_paths(&dirs) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .ends_with("_drv_video.so")
            {
                drivers.push(entry.path());
            }
        }
    }
    drivers.sort();
    for path in drivers {
        if let Ok(meta) = fs::metadata(&path) {
            hash.update(format!("{path:?}:{}:{:?}", meta.len(), meta.modified()));
        }
    }
    let mut cards: Vec<_> = fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .map(|e| e.path().join("device"))
        .collect();
    cards.sort();
    for card in cards {
        hash.update(format!("{card:?}:{:?}", card.join("driver").canonicalize()));
        for attr in [
            "vendor",
            "device",
            "revision",
            "subsystem_device",
            "driver/module/version",
        ] {
            if let Ok(bytes) = fs::read(card.join(attr)) {
                hash.update(bytes);
            }
        }
    }
    format!("{:x}", hash.finalize())
}

fn bounded(command: &mut Command, limit: Duration) -> io::Result<bool> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
        }
    }
}

struct Cache {
    path: PathBuf,
    key: String,
    users: usize,
}
impl Cache {
    fn save(&self, status: &str) -> io::Result<()> {
        let dir = self.path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(file, "{} {}", self.key, status)?;
        file.persist(&self.path)?;
        Ok(())
    }
    fn check(&self, retry: bool, test: impl FnOnce() -> io::Result<bool>) -> io::Result<bool> {
        if let Ok(s) = fs::read_to_string(&self.path) {
            if let Some(status) = s.trim_end().strip_prefix(&self.key).filter(|_| !retry) {
                match status {
                    " ready" => return Ok(true),
                    " failed" => return Ok(false),
                    " active" => {
                        eprintln!("[rdp-gpu] previous session ended unexpectedly; using CPU");
                        return Ok(false);
                    }
                    _ => (),
                }
            }
        }
        let start = Instant::now();
        let ok = test()?;
        let status = if ok { "ready" } else { "failed" };
        self.save(status)?;
        eprintln!(
            "[rdp-gpu] probe={status} elapsed_ms={}",
            start.elapsed().as_millis()
        );
        Ok(ok)
    }
    fn begin(&mut self) -> io::Result<()> {
        if self.users == 0 {
            self.save("active")?;
        }
        self.users += 1;
        Ok(())
    }
    fn finish(&mut self) {
        if self.users > 0 {
            self.users -= 1;
            if self.users == 0 {
                let _ = self.save("ready");
            }
        }
    }
}

static START: Once = Once::new();
static READY: Mutex<Option<Cache>> = Mutex::new(None);
pub fn start() {
    if cfg!(test) || env::var("RDP_MANAGER_H264_DECODER").as_deref() == Ok("software") {
        return;
    }
    START.call_once(|| {
        let _ = thread::Builder::new().name("gpu-check".into()).spawn(|| {
            let cache = Cache {
                path: gtk::glib::user_cache_dir().join("rdp-manager/h264-status"),
                key: fingerprint(),
                users: 0,
            };
            let result = cache.check(
                env::var("RDP_MANAGER_RECHECK_GPU").as_deref() == Ok("1"),
                || {
                    bounded(
                        Command::new(env::current_exe()?).arg("--probe-h264"),
                        Duration::from_secs(3),
                    )
                },
            );
            match result {
                Ok(true) => *READY.lock().unwrap() = Some(cache),
                Ok(false) => (),
                Err(_) => eprintln!("[rdp-gpu] preflight unavailable; using CPU"),
            }
        });
    });
}

pub struct Lease;
pub fn acquire(quality: u32) -> Option<Lease> {
    if !matches!(quality, 0 | 4) {
        return None;
    }
    start();
    READY.lock().ok()?.as_mut()?.begin().ok()?;
    Some(Lease)
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(cache) = READY.lock().unwrap().as_mut() {
            cache.finish();
        }
    }
}
// GTK can exit before the last RDP worker completes its disconnect.
pub fn shutdown() {
    if let Some(cache) = READY.lock().unwrap().take() {
        if cache.users > 0 {
            let _ = cache.save("ready");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crash_timeout_and_success() {
        for (command, expected) in [
            ("exit 0", true),
            ("exit 1", false),
            ("kill -KILL $$", false),
            ("exec sleep 10", false),
        ] {
            assert_eq!(
                bounded(
                    Command::new("sh").args(["-c", command]),
                    Duration::from_millis(120)
                )
                .unwrap(),
                expected
            );
        }
    }
    #[test]
    fn cached_results_and_session_markers() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Cache {
            path: dir.path().join("status"),
            key: "v1".into(),
            users: 0,
        };
        assert!(!c.check(false, || Ok(false)).unwrap());
        assert!(!c.check(false, || panic!()).unwrap());
        c.key = "v2".into();
        assert!(c.check(false, || Ok(true)).unwrap());
        c.begin().unwrap();
        c.begin().unwrap();
        c.finish();
        assert!(!c.check(false, || panic!()).unwrap());
        c.finish();
        assert!(c.check(false, || panic!()).unwrap());
        assert!(c.check(true, || Ok(true)).unwrap());
        fs::write(&c.path, "broken").unwrap();
        assert!(!c.check(false, || Ok(false)).unwrap());
    }
}
