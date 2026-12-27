//! One FreeRDP owner thread per session. GTK never owns a FreeRDP context.
use crate::clipboard_files;
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
        Arc, Mutex,
    },
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

#[repr(C)]
struct Native {
    _private: [u8; 0],
}
#[repr(C)]
struct NativeClipboardFile {
    source: *const c_char,
    remote_name: *const c_char,
    size: u64,
    directory: c_int,
    identity: [u64; 6],
}
type FrameCallback = unsafe extern "C" fn(*mut c_void, *const u8, u32, u32, u32) -> c_int;
type CertCallback = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    *const c_char,
    u16,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
) -> c_int;
type ClipboardCallback = unsafe extern "C" fn(*mut c_void, *const c_char);
extern "C" {
    fn rdp_manager_initialize() -> c_int;
    fn rdp_manager_build_config() -> *const c_char;
    fn rdp_manager_new(
        host: *const c_char,
        port: u16,
        user: *const c_char,
        password: *const c_char,
        domain: *const c_char,
        shared_folder: *const c_char,
        smartcards: c_int,
        printers: c_int,
        audio_playback: c_int,
        microphone: c_int,
        legacy_rdp: c_int,
        gateway_host: *const c_char,
        gateway_port: u16,
        gateway_username: *const c_char,
        gateway_domain: *const c_char,
        gateway_password: *const c_char,
        width: u32,
        height: u32,
        desktop_scale: u32,
        keyboard_layout: u32,
        quality: u32,
        allow_hw: i32,
        opaque: *mut c_void,
        frame: FrameCallback,
        certificate: CertCallback,
        clipboard: ClipboardCallback,
    ) -> *mut Native;
    fn rdp_manager_clipboard_progress(
        native: *mut Native,
        sent: *mut u64,
        total: *mut u64,
        started: *mut i32,
        failed: *mut i32,
        count: *mut u32,
        generation: *mut u64,
    ) -> c_int;
    fn rdp_manager_clipboard_set_text(native: *mut Native, text: *const c_char) -> c_int;
    fn rdp_manager_clipboard_set_files(
        native: *mut Native,
        files: *const NativeClipboardFile,
        count: u32,
    ) -> c_int;
    fn rdp_manager_clipboard_receive_files(
        native: *mut Native,
        callback: ClipboardCallback,
        guard: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    );
    fn rdp_manager_unix_peer(native: *mut Native) -> c_int;
    fn rdp_manager_connect(native: *mut Native) -> c_int;
    fn rdp_manager_poll(native: *mut Native) -> c_int;
    fn rdp_manager_graphics_stats(native: *mut Native, output: *mut c_char, capacity: usize);
    fn rdp_manager_input(native: *mut Native, kind: u32, flags: u16, a: u16, b: u16) -> c_int;
    fn rdp_manager_cancel(native: *mut Native);
    fn rdp_manager_wake(native: *mut Native);
    fn rdp_manager_prepare_input(native: *mut Native);
    fn rdp_manager_error(native: *mut Native) -> u32;
    fn rdp_manager_retryable(native: *mut Native, connected: i32) -> i32;
    fn rdp_manager_error_name(native: *mut Native) -> *const c_char;
    fn rdp_manager_free(native: *mut Native);
}

pub fn diagnostics() -> String {
    let config = unsafe { CStr::from_ptr(rdp_manager_build_config()) }.to_string_lossy();
    let flags = config
        .split_whitespace()
        .filter(|v| {
            [
                "WITH_GFX_H264=",
                "WITH_VIDEO_FFMPEG=",
                "WITH_FFMPEG_HWACCEL=",
                "WITH_OPENH264=",
                "WITH_SIMD=",
                "WITH_SWSCALE=",
            ]
            .iter()
            .any(|prefix| v.starts_with(prefix))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("FreeRDP build capabilities (not proof of active GPU decoding):\n{flags}\nPresentation: GDI -> CPU copy -> GDK MemoryTexture; zero-copy not implemented.")
}

pub fn desktop_size(width: i32, height: i32, scale: u16) -> Option<(u16, u16)> {
    scaled_size(width, height, scale, 100)
}

pub fn scaled_size(width: i32, height: i32, local: u16, zoom: u16) -> Option<(u16, u16)> {
    if width < 1 || height < 1 || !(100..=500).contains(&local) || !(100..=500).contains(&zoom) {
        return None;
    }
    let w = f64::from(width) * f64::from(local) / f64::from(zoom);
    let h = f64::from(height) * f64::from(local) / f64::from(zoom);
    let factor = 1.0f64
        .min(8192.0 / w)
        .min(8192.0 / h)
        .min((16777216.0 / (w * h)).sqrt());
    let w = ((w * factor) as u32).clamp(200, 8192) & !1;
    let h = ((h * factor) as u32).clamp(200, 8192) & !1;
    Some((w as u16, h as u16))
}

pub struct Config {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub domain: String,
    pub password: Zeroizing<String>,
    pub shared_folder: String,
    pub smartcards: bool,
    pub printers: bool,
    pub audio_playback: bool,
    pub microphone: bool,
    pub legacy_rdp: bool,
    pub gateway_host: String,
    pub gateway_port: u16,
    pub gateway_username: String,
    pub gateway_password: Zeroizing<String>,
    pub width: u32,
    pub height: u32,
    pub desktop_scale: u16,
    pub keyboard_layout: u32,
    pub quality: u32,
}
#[derive(Debug)]
pub struct Certificate {
    pub host: String,
    pub port: u16,
    pub common: String,
    pub subject: String,
    pub issuer: String,
    pub fingerprint: String,
    pub old_fingerprint: String,
    pub changed: bool,
    pub gateway: bool,
}
pub enum CertificateDecision {
    Reject,
    Session,
    Remember,
}

pub enum Event {
    Connected,
    Reconnecting {
        attempt: usize,
        total: usize,
    },
    Clipboard(String),
    ClipboardFiles(String),
    Certificate(Certificate, mpsc::Sender<CertificateDecision>),
    Ended {
        code: u32,
        message: String,
        cancelled: bool,
        server_ended: bool,
    },
}
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}
#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub kind: u32,
    pub flags: u16,
    pub a: u16,
    pub b: u16,
}
impl Input {
    pub fn scan(code: u16, down: bool, repeat: bool) -> Self {
        Self {
            kind: 0,
            flags: if down {
                if repeat {
                    0x4000
                } else {
                    0
                }
            } else {
                0x8000
            } | if code & 0x100 != 0 { 0x100 } else { 0 },
            a: code & 0xff,
            b: 0,
        }
    }
    pub fn mouse(flags: u16, x: u16, y: u16) -> Self {
        Self {
            kind: 2,
            flags,
            a: x,
            b: y,
        }
    }
}
pub const MAX_CLIPBOARD_TEXT: usize = 1024 * 1024;

// One IME commit can contain thousands of characters. Keep it ordered
// with physical keys, and expand only a small batch per network poll.
enum PendingInput {
    Event(Input),
    Text(Vec<u16>),
}
fn unicode_pair(code: u16) -> [Input; 2] {
    [0, 0x8000].map(|flags| Input {
        kind: 1,
        flags,
        a: code,
        b: 0,
    })
}
pub struct Control {
    pub unix_peer: AtomicBool,
    stopped: AtomicBool,
    overflow: AtomicBool,
    native: Mutex<Option<usize>>,
    tx: SyncSender<PendingInput>,
    motion: Mutex<Option<Input>>,
    frame: Mutex<Option<Frame>>,
    resize: Mutex<Option<(u16, u16, u16)>>,
    clipboard: Mutex<Option<ClipboardOffer>>,
}
enum ClipboardOffer {
    Text(String),
    Files(Vec<clipboard_files::Entry>),
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipboardProgress {
    pub generation: u64,
    pub count: u32,
    pub sent: u64,
    pub total: u64,
    pub started: bool,
    pub failed: bool,
}

impl ClipboardProgress {
    pub fn complete(self) -> bool {
        !self.failed && self.total > 0 && self.sent == self.total
    }
}

impl Control {
    fn wake_input(&self) {
        if let Ok(native) = self.native.lock() {
            if let Some(native) = *native {
                unsafe {
                    rdp_manager_wake(native as *mut Native);
                }
            }
        }
    }
    #[cfg(test)]
    fn clipboard_progress(&self) -> ClipboardProgress {
        // The UI retries on its next timer tick when the bridge is busy.
        // Never interpret a missed sample as a zero-byte transfer.
        let start = std::time::Instant::now();
        loop {
            if let Some(progress) = self.try_clipboard_progress() {
                return progress;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "clipboard progress lock remained busy"
            );
            eprintln!("clipboard progress busy, retrying sample");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn try_clipboard_progress(&self) -> Option<ClipboardProgress> {
        let mut progress = ClipboardProgress::default();
        if let Ok(native) = self.native.lock() {
            if let Some(native) = *native {
                let (mut started, mut failed) = (0, 0);
                unsafe {
                    if rdp_manager_clipboard_progress(
                        native as *mut Native,
                        &mut progress.sent,
                        &mut progress.total,
                        &mut started,
                        &mut failed,
                        &mut progress.count,
                        &mut progress.generation,
                    ) == 0
                    {
                        return None;
                    }
                }
                progress.started = started != 0;
                progress.failed = failed != 0;
            }
        }
        Some(progress)
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        // Holding this mutex excludes freeing the pointer. The C operation only
        // requests cancellation/wake; protocol and input calls stay on the owner.
        if let Ok(native) = self.native.lock() {
            if let Some(native) = *native {
                unsafe {
                    rdp_manager_cancel(native as *mut Native);
                }
            }
        }
    }
    pub fn send(&self, input: Input) {
        self.enqueue(PendingInput::Event(input));
    }
    fn enqueue(&self, input: PendingInput) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        match self.tx.try_send(input) {
            Ok(()) => self.wake_input(),
            Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => {
                self.overflow.store(true, Ordering::Release);
                self.stop();
            }
        }
    }
    pub fn send_text(&self, text: &str) {
        let mut units = text.encode_utf16().peekable();
        while units.peek().is_some() && !self.stopped.load(Ordering::Acquire) {
            self.enqueue(PendingInput::Text(units.by_ref().take(4096).collect()));
        }
    }
    pub fn chord(&self, codes: &[u16]) {
        for &code in codes {
            self.send(Input::scan(code, true, false));
        }
        for &code in codes.iter().rev() {
            self.send(Input::scan(code, false, false));
        }
    }
    pub fn resize(&self, width: u16, height: u16, scale: u16) {
        if let Ok(mut pending) = self.resize.lock() {
            *pending = Some((width, height, scale));
        }
        self.wake_input();
    }
    pub fn motion(&self, x: u16, y: u16) {
        if let Ok(mut motion) = self.motion.lock() {
            *motion = Some(Input::mouse(0x0800, x, y));
        }
        self.wake_input();
    }
    pub fn clipboard_text(&self, text: String) {
        let text = if text.len() > MAX_CLIPBOARD_TEXT {
            String::new()
        } else {
            text
        };
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut pending) = self.clipboard.lock() {
            *pending = Some(ClipboardOffer::Text(text));
        }
        self.wake_input();
    }
    pub fn clipboard_files(&self, files: Vec<clipboard_files::Entry>) {
        if files.is_empty() || self.stopped.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut pending) = self.clipboard.lock() {
            *pending = Some(ClipboardOffer::Files(files));
        }
        self.wake_input();
    }
    pub fn take_frame(&self) -> Option<Frame> {
        self.frame.lock().ok()?.take()
    }
}

struct Callbacks {
    mount: Mutex<Option<clipboard_files::MountGuard>>,
    certificate_prompted: AtomicBool,
    control: Arc<Control>,
    events: mpsc::Sender<Event>,
}
unsafe extern "C" fn clipboard_callback(opaque: *mut c_void, text: *const c_char) {
    let _ = std::panic::catch_unwind(|| {
        if opaque.is_null() || text.is_null() {
            return;
        }
        let callbacks = unsafe { &*(opaque as *const Callbacks) };
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        if text.len() <= 1024 * 1024 {
            let _ = callbacks.events.send(Event::Clipboard(text.into_owned()));
        }
    });
}
unsafe extern "C" fn guard_mount(opaque: *mut c_void, path: *const c_char) -> c_int {
    std::panic::catch_unwind(|| {
        if path.is_null() {
            return None;
        }
        let callbacks = unsafe { &*(opaque as *const Callbacks) };
        let path = unsafe { CStr::from_ptr(path) }.to_str().ok()?;
        let mut guard = callbacks.mount.lock().ok()?;
        *guard = Some(clipboard_files::MountGuard::watch_mount(path)?);
        Some(1)
    })
    .ok()
    .flatten()
    .unwrap_or(0)
}

unsafe extern "C" fn clipboard_files_callback(opaque: *mut c_void, paths: *const c_char) {
    let _ = std::panic::catch_unwind(|| {
        let callbacks = unsafe { &*(opaque as *const Callbacks) };
        if let Ok(paths) = unsafe { CStr::from_ptr(paths) }.to_str() {
            if paths.starts_with('/') {
                if let Ok(mut guard) = callbacks.mount.lock() {
                    if guard.is_none() {
                        *guard = clipboard_files::MountGuard::watch(paths);
                    }
                }
            }
            let _ = callbacks
                .events
                .send(Event::ClipboardFiles(paths.to_owned()));
        }
    });
}
fn frame_size(width: u32, height: u32, stride: u32) -> Option<usize> {
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 16_777_216
        || stride < width.checked_mul(4)?
    {
        return None;
    }
    let size = (stride as usize).checked_mul(height as usize)?;
    (size <= 128 * 1024 * 1024).then_some(size)
}
fn copy_frame(source: &[u8], width: u32, height: u32, stride: u32) -> Option<Frame> {
    if source.len() < frame_size(width, height, stride)? {
        return None;
    }
    let line = width as usize * 4;
    let mut data = vec![0; line * height as usize];
    for (row, output) in data.chunks_exact_mut(line).enumerate() {
        output.copy_from_slice(&source[row * stride as usize..row * stride as usize + line]);
        for pixel in output.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
    }
    Some(Frame {
        width,
        height,
        data,
    })
}
unsafe extern "C" fn frame_callback(
    opaque: *mut c_void,
    data: *const u8,
    width: u32,
    height: u32,
    stride: u32,
) -> c_int {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if opaque.is_null() || data.is_null() {
            return 0;
        }
        let callbacks = unsafe { &*(opaque as *const Callbacks) };
        if callbacks.control.stopped.load(Ordering::Acquire) {
            return 0;
        }
        // Reserve the single presentation slot before copying megapixels.
        // Return 2 to keep native dirty state until GTK consumes the old frame.
        let Ok(mut latest) = callbacks.control.frame.lock() else {
            return 0;
        };
        if latest.is_some() {
            return 2;
        }
        let Some(size) = frame_size(width, height, stride) else {
            return 0;
        };
        // FreeRDP owns this stride*height GDI buffer and keeps it alive during the callback.
        let source = unsafe { std::slice::from_raw_parts(data, size) };
        let Some(frame) = copy_frame(source, width, height, stride) else {
            return 0;
        };
        *latest = Some(frame);
        1
    }))
    .unwrap_or(0)
}
unsafe fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .chars()
        .take(4096)
        .collect()
}
unsafe extern "C" fn certificate_callback(
    opaque: *mut c_void,
    flags: c_int,
    host: *const c_char,
    port: u16,
    common: *const c_char,
    subject: *const c_char,
    issuer: *const c_char,
    fingerprint: *const c_char,
    old: *const c_char,
) -> c_int {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if opaque.is_null() {
            return 0;
        }
        let callbacks = unsafe { &*(opaque as *const Callbacks) };
        callbacks
            .certificate_prompted
            .store(true, Ordering::Relaxed);
        let cert = unsafe {
            Certificate {
                host: text(host),
                port,
                common: text(common),
                subject: text(subject),
                issuer: text(issuer),
                fingerprint: text(fingerprint),
                old_fingerprint: text(old),
                // RDP_CERT_CHANGED and RDP_CERT_GATEWAY from rdp_bridge.h.
                changed: flags & 1 != 0,
                gateway: flags & 2 != 0,
            }
        };
        let (tx, rx) = mpsc::channel();
        if callbacks.events.send(Event::Certificate(cert, tx)).is_err() {
            return 0;
        }
        while !callbacks.control.stopped.load(Ordering::Acquire) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(decision) => {
                    return match decision {
                        CertificateDecision::Reject => 0,
                        CertificateDecision::Session => 1,
                        CertificateDecision::Remember => 2,
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return 0,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        0
    }))
    .unwrap_or(0)
}

const TLS_CONNECT_FAILED: u32 = 0x20008;
const RPC_INITIATED_DISCONNECT: u32 = 0x10001;
const RPC_INITIATED_LOGOFF: u32 = 0x10002;
const DISCONNECT_BY_USER: u32 = 0x1000b;
const LOGOFF_BY_USER: u32 = 0x1000c;

// A clean reboot can look like an administrator disconnect on Windows or
// a user logoff on xrdp. Never send credentials on a probe. An available
// listener, ambiguous DNS or a gateway means we respect the disconnect.
fn server_went_offline(config: &Config, control: &Control) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    if !config.gateway_host.is_empty() || control.is_stopped() {
        return false;
    }
    let Ok(mut addresses) = (config.host.as_str(), config.port).to_socket_addrs() else {
        return false;
    };
    let Some(address) = addresses.next() else {
        return false;
    };
    if addresses.next().is_some() {
        return false;
    }
    for _ in 0..2 {
        for _ in 0..10 {
            if control.is_stopped() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if control.is_stopped()
            || !matches!(
                TcpStream::connect_timeout(&address, Duration::from_millis(600)),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut)
            )
        {
            return false;
        }
    }
    !control.is_stopped()
}

fn connection_error(code: u32, name: &str, gateway: bool) -> String {
    let stage = match code {
        0x8007_59db => tr!(
            "RD Gateway отклонил вход. Проверьте разрешение на подключение к шлюзу (CAP)",
            "RD Gateway rejected sign-in. Check the connection authorization policy (CAP)"
        ),
        0x8007_59da => tr!(
            "RD Gateway запретил доступ к этому серверу. Проверьте политику доступа к ресурсам (RAP)",
            "RD Gateway denied access to this server. Check the resource authorization policy (RAP)"
        ),
        0x20016 if gateway => tr!(
            "Доступ запрещён. Проверьте учётные данные и права доступа к шлюзу и серверу",
            "Access denied. Check credentials and permissions for RD Gateway and the server"
        ),
        0x2000c if gateway => tr!(
            "Не удалось согласовать подключение через RD Gateway. Проверьте доступность службы шлюза и настройки безопасности RDP",
            "Could not negotiate a connection through RD Gateway. Check gateway service availability and RDP security settings"
        ),
        0x20004 | 0x20005 => tr!(
            "Не удалось определить адрес сервера",
            "Could not resolve the server address"
        ),
        0x20006 | 0x2000d => tr!(
            "Сервер недоступен или соединение прервано",
            "Server unreachable or connection interrupted"
        ),
        TLS_CONNECT_FAILED => tr!(
            "Ошибка TLS. Проверьте сертификат сервера",
            "TLS failed. Check the server certificate"
        ),
        0x2000c => tr!(
            "Не удалось согласовать режим безопасности RDP",
            "RDP security negotiation failed"
        ),
        0x20009 | 0x20014 | 0x20015 => tr!(
            "Ошибка входа. Проверьте имя пользователя, домен и пароль",
            "Sign-in failed. Check username, domain and password"
        ),
        0x2000e | 0x20013 => tr!("Требуется смена пароля", "Password change required"),
        0x20012 => tr!("Учётная запись отключена", "Account disabled"),
        0x20018 => tr!("Учётная запись заблокирована", "Account locked"),
        0x2000a | 0x20016 => tr!("Нет прав на подключение", "Access denied"),
        0x20003 => tr!(
            "Ошибка инициализации сеанса RDP",
            "RDP session initialization failed"
        ),
        _ => tr!("Не удалось подключиться", "Connection failed"),
    };
    format!("{stage} — {name} (0x{code:08X})")
}

#[cfg(test)]
fn start(config: Config) -> Result<(Arc<Control>, Receiver<Event>), String> {
    start_session(config, true)
}

// GTK can return from run() while FreeRDP is still tearing down channels.
// Stop every owner first, then join outside the lock before C library teardown.
type SessionWorker = (std::sync::Weak<Control>, std::thread::JoinHandle<()>);
static WORKERS: Mutex<Vec<SessionWorker>> = Mutex::new(Vec::new());

pub fn shutdown() {
    let workers = std::mem::take(&mut *WORKERS.lock().unwrap());
    stop_and_join(workers);
}

fn stop_and_join(workers: Vec<SessionWorker>) {
    for (control, _) in &workers {
        if let Some(control) = control.upgrade() {
            control.stop();
        }
    }
    for (_, worker) in workers {
        if worker.join().is_err() {
            eprintln!("[rdp] session worker panicked");
        }
    }
}

pub fn start_session(
    config: Config,
    reconnect: bool,
) -> Result<(Arc<Control>, Receiver<Event>), String> {
    let (tx, input) = mpsc::sync_channel(1024);
    let (events, rx) = mpsc::channel();
    let control = Arc::new(Control {
        stopped: AtomicBool::new(false),
        overflow: AtomicBool::new(false),
        native: Mutex::new(None),
        unix_peer: AtomicBool::new(false),
        tx,
        motion: Mutex::new(None),
        frame: Mutex::new(None),
        resize: Mutex::new(None),
        clipboard: Mutex::new(None),
    });
    let worker = control.clone();
    let handle = std::thread::Builder::new()
        .name("rdp-session".into())
        .spawn(move || {
            #[cfg(target_env = "gnu")]
            static ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            #[cfg(target_env = "gnu")]
            ACTIVE.fetch_add(1, Ordering::Relaxed);
            let mut callbacks = Box::new(Callbacks {
                certificate_prompted: AtomicBool::new(false),
                mount: Mutex::new(None),
                control: worker.clone(),
                events: events.clone(),
            });
            let mut config = config;
            let mut attempt = 0;
            let mut server_ended = false;
            let delays = [2, 4, 8, 15, 30, 30, 30, 30];
            let result = loop {
                callbacks
                    .certificate_prompted
                    .store(false, Ordering::Relaxed);
                if attempt > 0 {
                    if let Ok(mut pending) = worker.clipboard.lock() {
                        pending.take();
                    }
                }
                let mut connected = None;
                let mut retryable = false;
                let result = run(
                    &mut config,
                    &worker,
                    &input,
                    &mut callbacks,
                    &mut connected,
                    &mut retryable,
                );
                if let Some(since) = connected {
                    // A server repeatedly dropping us after login must not reset the budget.
                    if since.elapsed() >= Duration::from_secs(30) {
                        attempt = 0;
                    }
                    if matches!(result, Ok(RPC_INITIATED_LOGOFF | DISCONNECT_BY_USER)) {
                        server_ended = true;
                        break Ok(0);
                    }
                    if matches!(result, Ok(RPC_INITIATED_DISCONNECT | LOGOFF_BY_USER)) {
                        retryable = reconnect && server_went_offline(&config, &worker);
                        if !retryable {
                            server_ended = true;
                            break Ok(0);
                        }
                    }
                } else if attempt == 0 {
                    break result;
                } else if !config.gateway_host.is_empty()
                    && matches!(&result, Err(error) if error.code == TLS_CONNECT_FAILED)
                    && !callbacks.certificate_prompted.load(Ordering::Relaxed)
                {
                    // RD Gateway reports a reset during its TLS handshake with the
                    // same code as a validation error. Keep the existing retry budget
                    // for an interrupted session. Always stop after a trust prompt.
                    retryable = true;
                }
                if !reconnect || !retryable || worker.is_stopped() || attempt == delays.len() {
                    break result;
                }
                let delay = delays[attempt];
                attempt += 1;
                let _ = events.send(Event::Reconnecting {
                    attempt,
                    total: delays.len(),
                });
                if let Ok(mut frame) = worker.frame.lock() {
                    frame.take();
                }
                for _ in 0..delay * 10 {
                    if worker.is_stopped() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                if worker.is_stopped() {
                    break result;
                }
                while input.try_recv().is_ok() {}
                if let Ok(mut motion) = worker.motion.lock() {
                    motion.take();
                }
            };
            let cancelled =
                worker.stopped.load(Ordering::Acquire) && !worker.overflow.load(Ordering::Acquire);
            let (code, message) = if worker.overflow.load(Ordering::Acquire) {
                (
                    0xFFFF_FFFE,
                    tr!(
                        "Сеанс остановлен: переполнена очередь ввода.",
                        "Session stopped: the input queue is full."
                    )
                    .into(),
                )
            } else {
                match result {
                    Ok(code) => (
                        code,
                        if code == 0 {
                            tr!("Сеанс завершён", "Session ended").into()
                        } else {
                            tr_format!(
                                "RDP завершён с кодом 0x{code:08X}",
                                "RDP ended with code 0x{code:08X}"
                            )
                        },
                    ),
                    Err(error) => (error.code, error.message),
                }
            };
            // FreeRDP has released its decoder buffers. Return unused glibc
            // arena pages only after the last session, never on a frame or retry.
            #[cfg(target_env = "gnu")]
            if ACTIVE.fetch_sub(1, Ordering::Relaxed) == 1 {
                extern "C" {
                    fn malloc_trim(pad: usize) -> c_int;
                }
                // SAFETY: glibc malloc_trim is thread-safe and takes no pointers.
                unsafe {
                    malloc_trim(0);
                }
            }
            let _ = events.send(Event::Ended {
                code,
                message,
                cancelled,
                server_ended,
            });
        })
        .map_err(|_| {
            tr!(
                "Не удалось запустить поток RDP.",
                "Could not start the RDP worker."
            )
            .to_string()
        })?;
    let mut workers = WORKERS.lock().unwrap();
    workers.retain(|(_, handle)| !handle.is_finished());
    workers.push((Arc::downgrade(&control), handle));
    Ok((control, rx))
}

struct RunFailure {
    code: u32,
    message: String,
}
impl From<&str> for RunFailure {
    fn from(message: &str) -> Self {
        Self {
            code: 0,
            message: message.into(),
        }
    }
}

// FreeRDP aborts PostConnect when the Pulse backend cannot start. Avoid
// registering it on desktops without the default Pulse/PipeWire socket.
// Leave explicit server, runtime and client configurations to libpulse.
fn playback_available() -> bool {
    if ["PULSE_SERVER", "PULSE_RUNTIME_PATH", "PULSE_CLIENTCONFIG"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
    {
        return true;
    }
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return true;
    };
    let socket = std::path::Path::new(&runtime).join("pulse/native");
    if !matches!(socket.try_exists(), Ok(false)) {
        return true;
    }
    let config = gtk::glib::user_config_dir().join("pulse/client.conf");
    if config.exists() || gtk::glib::home_dir().join(".pulse/client.conf").exists() {
        return true;
    }
    // A system-wide default-server may point to a network audio service.
    if std::fs::read_to_string("/etc/pulse/client.conf").is_ok_and(|text| {
        text.lines()
            .any(|line| line.trim_start().starts_with("default-server"))
    }) {
        return true;
    }
    eprintln!("[rdp-audio] No default PulseAudio socket. Continuing without playback.");
    false
}

fn run(
    config: &mut Config,
    control: &Control,
    input: &Receiver<PendingInput>,
    callbacks: &mut Callbacks,
    was_connected: &mut Option<std::time::Instant>,
    retryable: &mut bool,
) -> Result<u32, RunFailure> {
    static INITIALIZED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*INITIALIZED.get_or_init(|| unsafe { rdp_manager_initialize() != 0 }) {
        return Err(tr!(
            "Не удалось инициализировать FreeRDP/WinPR SSL.",
            "Could not initialize FreeRDP/WinPR SSL."
        )
        .into());
    }
    let host = CString::new(config.host.as_str())
        .map_err(|_| tr!("Некорректный адрес сервера.", "Invalid server address."))?;
    let user = CString::new(config.username.as_str())
        .map_err(|_| tr!("Некорректный пользователь.", "Invalid username."))?;
    let domain = CString::new(config.domain.as_str())
        .map_err(|_| tr!("Некорректный домен.", "Invalid domain."))?;
    let shared_folder = CString::new(config.shared_folder.as_str())
        .map_err(|_| tr!("Некорректная общая папка.", "Invalid shared folder."))?;
    let gateway_host = CString::new(config.gateway_host.as_str())
        .map_err(|_| tr!("Некорректный адрес шлюза.", "Invalid gateway address."))?;
    let pass = CString::new(config.password.as_str()).map_err(|_| {
        tr!(
            "Пароль содержит недопустимый символ.",
            "The password contains an invalid character."
        )
    })?;
    let (domain_name, user_name) = config
        .gateway_username
        .split_once('\\')
        .unwrap_or(("", config.gateway_username.as_str()));
    let gateway_user = CString::new(user_name)
        .map_err(|_| tr!("Некорректный логин шлюза.", "Invalid gateway username."))?;
    let gateway_domain = CString::new(domain_name)
        .map_err(|_| tr!("Некорректный домен шлюза.", "Invalid gateway domain."))?;
    let gateway_password = Zeroizing::new(
        config
            .gateway_password
            .as_bytes()
            .iter()
            .copied()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>(),
    );
    if gateway_password[..gateway_password.len() - 1].contains(&0) {
        return Err(tr!(
            "Пароль шлюза содержит недопустимый символ.",
            "The gateway password contains an invalid character."
        )
        .into());
    }
    let gpu = crate::gpu::acquire(config.quality);
    let native = unsafe {
        rdp_manager_new(
            host.as_ptr(),
            config.port,
            user.as_ptr(),
            pass.as_ptr(),
            domain.as_ptr(),
            shared_folder.as_ptr(),
            i32::from(config.smartcards),
            i32::from(config.printers),
            i32::from(config.audio_playback && playback_available()),
            i32::from(config.microphone),
            i32::from(config.legacy_rdp),
            gateway_host.as_ptr(),
            config.gateway_port,
            gateway_user.as_ptr(),
            gateway_domain.as_ptr(),
            gateway_password.as_ptr().cast(),
            config.width,
            config.height,
            u32::from(config.desktop_scale),
            config.keyboard_layout,
            config.quality,
            i32::from(gpu.is_some()),
            callbacks as *mut _ as *mut c_void,
            frame_callback,
            certificate_callback,
            clipboard_callback,
        )
    };
    drop(gateway_password);
    let mut temporary = pass.into_bytes_with_nul();
    temporary.zeroize();
    if native.is_null() {
        return Err(tr!(
            "Не удалось подготовить native FreeRDP frontend.",
            "Could not initialize the FreeRDP client."
        )
        .into());
    }
    {
        let mut handle = control
            .native
            .lock()
            .map_err(|_| tr!("Ошибка состояния RDP.", "Invalid RDP state."))?;
        *handle = Some(native as usize);
        if control.stopped.load(Ordering::Acquire) {
            unsafe {
                rdp_manager_cancel(native);
            }
        }
    }
    let connected = unsafe {
        rdp_manager_clipboard_receive_files(native, clipboard_files_callback, guard_mount);
        rdp_manager_connect(native)
    } != 0;
    *was_connected = connected.then(std::time::Instant::now);
    if connected {
        control.unix_peer.store(
            unsafe { rdp_manager_unix_peer(native) != 0 },
            Ordering::Release,
        );
        let _ = callbacks.events.send(Event::Connected);
        let trace = std::env::var_os("RDP_MANAGER_TRACE_GRAPHICS").is_some();
        let mut last_trace = std::time::Instant::now() - Duration::from_secs(3);
        let mut text = Vec::new().into_iter();
        'session: while !control.stopped.load(Ordering::Acquire) {
            unsafe {
                rdp_manager_prepare_input(native);
            }
            if trace && last_trace.elapsed() >= Duration::from_secs(3) {
                let mut output = [0i8; 512];
                unsafe {
                    rdp_manager_graphics_stats(native, output.as_mut_ptr(), output.len());
                }
                eprintln!(
                    "[rdp-graphics] {}",
                    unsafe { CStr::from_ptr(output.as_ptr()) }.to_string_lossy()
                );
                last_trace = std::time::Instant::now();
            }
            let deliver = |event: Input| unsafe {
                rdp_manager_input(native, event.kind, event.flags, event.a, event.b) != 0
            };
            for _ in 0..64 {
                if let Some(code) = text.next() {
                    if !unicode_pair(code).into_iter().all(deliver) {
                        break 'session;
                    }
                    continue;
                }
                match input.try_recv() {
                    Ok(PendingInput::Text(chunk)) => text = chunk.into_iter(),
                    Ok(PendingInput::Event(event)) => {
                        if !deliver(event) {
                            break 'session;
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break 'session,
                }
            }
            if text.len() != 0 {
                control.wake_input();
            }
            if let Some(event) = control
                .motion
                .lock()
                .ok()
                .and_then(|mut motion| motion.take())
            {
                if unsafe { rdp_manager_input(native, event.kind, event.flags, event.a, event.b) }
                    == 0
                {
                    break;
                }
            }
            if let Some((w, h, scale)) = control
                .resize
                .lock()
                .ok()
                .and_then(|mut pending| pending.take())
            {
                config.width = u32::from(w);
                config.height = u32::from(h);
                config.desktop_scale = scale;
                unsafe {
                    rdp_manager_input(native, 6, scale, w, h);
                }
            }
            if let Some(offer) = control
                .clipboard
                .lock()
                .ok()
                .and_then(|mut pending| pending.take())
            {
                match offer {
                    ClipboardOffer::Text(text) => {
                        if let Ok(text) = CString::new(text) {
                            unsafe {
                                rdp_manager_clipboard_set_text(native, text.as_ptr());
                            }
                        }
                    }
                    ClipboardOffer::Files(files) => {
                        let paths = files
                            .iter()
                            .map(|f| CString::new(f.source.as_os_str().as_bytes()))
                            .collect::<Result<Vec<_>, _>>();
                        let names = files
                            .iter()
                            .map(|f| CString::new(f.remote_name.as_bytes()))
                            .collect::<Result<Vec<_>, _>>();
                        if let (Ok(paths), Ok(names)) = (paths, names) {
                            let native_files: Vec<_> = files
                                .iter()
                                .zip(paths.iter().zip(names.iter()))
                                .map(|(f, (path, name))| NativeClipboardFile {
                                    source: path.as_ptr(),
                                    remote_name: name.as_ptr(),
                                    size: f.size,
                                    directory: i32::from(f.directory),
                                    identity: f.identity,
                                })
                                .collect();
                            unsafe {
                                rdp_manager_clipboard_set_files(
                                    native,
                                    native_files.as_ptr(),
                                    native_files.len() as u32,
                                );
                            }
                        }
                    }
                }
            }
            if unsafe { rdp_manager_poll(native) } <= 0 {
                break;
            }
        }
    }
    *retryable = unsafe { rdp_manager_retryable(native, i32::from(connected)) } != 0;
    let code = unsafe { rdp_manager_error(native) };
    let name = unsafe { text(rdp_manager_error_name(native)) };
    // Clearing under the same lock as stop() prevents a use-after-free during cancellation.
    if let Ok(mut handle) = control.native.lock() {
        *handle = None;
    }
    unsafe {
        rdp_manager_free(native);
    }
    drop(gpu);
    if let Ok(mut guard) = callbacks.mount.lock() {
        guard.take();
    }
    if !connected && !control.stopped.load(Ordering::Acquire) {
        return Err(RunFailure {
            code,
            message: connection_error(code, &name, !config.gateway_host.is_empty()),
        });
    }
    Ok(code)
}

/// GTK logical coordinates -> fixed remote desktop, accounting for letterboxing.
pub fn remote_point(
    x: f64,
    y: f64,
    view_w: f64,
    view_h: f64,
    width: u32,
    height: u32,
    stretch: bool,
) -> Option<(u16, u16)> {
    if ![x, y, view_w, view_h].iter().all(|v| v.is_finite())
        || view_w <= 0.0
        || view_h <= 0.0
        || width == 0
        || height == 0
    {
        return None;
    }
    let (sx, sy) = (view_w / width as f64, view_h / height as f64);
    let (sx, sy) = if stretch {
        (sx, sy)
    } else {
        (sx.min(sy), sx.min(sy))
    };
    let left = (view_w - width as f64 * sx) / 2.0;
    let top = (view_h - height as f64 * sy) / 2.0;
    let x = (x - left) / sx;
    let y = (y - top) / sy;
    if x < 0.0 || y < 0.0 || x >= width as f64 || y >= height as f64 {
        return None;
    }
    Some((x.floor() as u16, y.floor() as u16))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn stalled_input_preserves_long_ime_and_key_release_order() {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut control = Control::test_control();
        Arc::get_mut(&mut control).unwrap().tx = tx;
        let message = "Я🙂".repeat(3000);
        control.send_text(&message);
        control.send(Input::scan(42, false, false));
        assert!(!control.stopped.load(Ordering::Acquire));
        let mut units = Vec::new();
        for _ in 0..3 {
            let PendingInput::Text(chunk) = rx.try_recv().unwrap() else {
                panic!()
            };
            units.extend(chunk);
        }
        assert_eq!(String::from_utf16(&units).unwrap(), message);
        assert_eq!(unicode_pair(42).map(|event| event.flags), [0, 0x8000]);
        let PendingInput::Event(event) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!((event.a, event.flags), (42, 0x8000));
    }

    #[test]
    fn presentation_backpressure_retains_latest_native_update() {
        let control = Control::test_control();
        let (events, _rx) = mpsc::channel();
        let mut callbacks = Callbacks {
            certificate_prompted: AtomicBool::new(false),
            mount: Mutex::new(None),
            control: control.clone(),
            events,
        };
        let opaque = &mut callbacks as *mut Callbacks as *mut c_void;
        let first = [1, 2, 3, 0];
        let last = [4, 5, 6, 0];
        unsafe {
            assert_eq!(frame_callback(opaque, first.as_ptr(), 1, 1, 4), 1);
            assert_eq!(frame_callback(opaque, last.as_ptr(), 1, 1, 4), 2);
            assert_eq!(control.take_frame().unwrap().data, [1, 2, 3, 255]);
            // Native retries its still-dirty buffer, even with no further EndPaint.
            assert_eq!(frame_callback(opaque, last.as_ptr(), 1, 1, 4), 1);
            assert_eq!(control.take_frame().unwrap().data, [4, 5, 6, 255]);
        }
    }

    #[test]
    fn frames_are_bounded_packed_and_opaque() {
        let frame = copy_frame(
            &[1, 2, 3, 0, 99, 99, 99, 99, 4, 5, 6, 0, 99, 99, 99, 99],
            1,
            2,
            8,
        )
        .unwrap();
        assert_eq!(frame.data, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(copy_frame(&[0; 4], 2, 1, 4).is_none());
        assert!(frame_size(8192, 8192, 32768).is_none());
        assert!(frame_size(0, 1, 0).is_none());
    }
    #[test]
    fn desktop_dimensions_match_window_scale_and_protocol_limits() {
        assert_eq!(desktop_size(1281, 721, 100), Some((1280, 720)));
        assert_eq!(desktop_size(800, 600, 150), Some((1200, 900)));
        assert_eq!(desktop_size(800, 600, 175), Some((1400, 1050)));
        assert_eq!(desktop_size(800, 600, 125), Some((1000, 750)));
        assert_eq!(desktop_size(800, 600, 200), Some((1600, 1200)));
        assert_eq!(desktop_size(8192, 8192, 100), Some((4096, 4096)));
        assert_eq!(desktop_size(1, 1, 100), Some((200, 200)));
        assert_eq!(desktop_size(0, 720, 100), None);
    }

    #[test]
    fn pointer_coordinates_include_scale_and_letterbox() {
        assert_eq!(
            remote_point(500.0, 400.0, 1000.0, 800.0, 1280, 720, false),
            Some((640, 360))
        );
        assert_eq!(
            remote_point(500.0, 10.0, 1000.0, 800.0, 1280, 720, true),
            Some((640, 9))
        );
        assert!(remote_point(500.0, 10.0, 1000.0, 800.0, 1280, 720, false).is_none());
        assert!(remote_point(f64::NAN, 0.0, 100.0, 100.0, 10, 10, false).is_none());
        assert_eq!(Input::scan(0x11d, false, false).flags, 0x8100);
    }
    #[test]
    fn failure_diagnostics_preserve_protocol_details() {
        assert!(connection_error(0x8007_59db, "NAP", true).contains("CAP"));
        assert!(connection_error(0x8007_59da, "denied", true).contains("RAP"));
        assert_ne!(
            connection_error(0x20016, "denied", true),
            connection_error(0x20016, "denied", false)
        );
        let tls = connection_error(0x20008, "ERRCONNECT_TLS_CONNECT_FAILED", false);
        assert!(tls.contains("TLS") && tls.contains("ERRCONNECT_TLS_CONNECT_FAILED (0x00020008)"));
        assert_ne!(
            connection_error(0x20005, "dns", false).split('—').next(),
            connection_error(0x20009, "auth", false).split('—').next()
        );
    }

    pub(crate) fn fixture_config(port: u16) -> Config {
        Config {
            host: "127.0.0.1".into(),
            port,
            username: "fixture".into(),
            domain: String::new(),
            password: Zeroizing::new("fixture-password".into()),
            shared_folder: String::new(),
            smartcards: false,
            printers: false,
            audio_playback: false,
            microphone: false,
            legacy_rdp: false,
            gateway_host: String::new(),
            gateway_port: 443,
            gateway_username: String::new(),
            gateway_password: Zeroizing::new(String::new()),
            width: 640,
            height: 480,
            desktop_scale: 125,
            keyboard_layout: 0x419,
            quality: 0,
        }
    }

    #[test]
    #[ignore = "Run scripts/test-clipboard-files.sh with FUSE"]
    fn clipboard_round_trip() {
        use std::{fs, os::unix::fs::FileExt, time::Instant};
        let port = std::env::var("RDP_MANAGER_NATIVE_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let root =
            tempfile::tempdir_in(std::env::var("RDP_MANAGER_NATIVE_FIXTURE").unwrap()).unwrap();
        let timeout = Duration::from_secs(30);
        let connect = |port| {
            let (ctrl, rx) = start_session(fixture_config(port), false).unwrap();
            loop {
                match rx.recv_timeout(timeout).unwrap() {
                    Event::Certificate(_, tx) => tx.send(CertificateDecision::Session).unwrap(),
                    Event::Connected => return (ctrl, rx),
                    Event::Ended { .. } => panic!("connection lost"),
                    _ => {}
                }
            }
        };
        let send = |ctrl: &Control, rx: &Receiver<Event>, path: &std::path::Path| {
            let items = clipboard_files::snapshot(&[path.into()]).unwrap();
            ctrl.clipboard_files(items);
            loop {
                match rx.recv_timeout(timeout).unwrap() {
                    Event::ClipboardFiles(paths) if !paths.is_empty() => return paths,
                    Event::Ended { .. } => panic!("connection lost"),
                    _ => {}
                }
            }
        };
        let (ctrl, rx) = connect(port);
        let offer = |path: &std::path::Path| send(&ctrl, &rx, path);
        let mib = 1u64 << 20;
        for case in std::env::var("RDP_MANAGER_TEST_FILES").unwrap().split(',') {
            let start = Instant::now();
            let src = root.path().join(format!("Каталог {case} 🐈"));
            if case == "relay" {
                let second = std::env::var("RDP_MANAGER_SECOND_PORT")
                    .unwrap()
                    .parse()
                    .unwrap();
                let (other, events) = connect(second);
                let payload = vec![42; 8 << 20];
                fs::write(&src, &payload).unwrap();
                let a = offer(&src);
                let a = std::path::Path::new(a.trim_end());
                let b = send(&other, &events, a);
                let b = std::path::Path::new(b.trim_end());
                assert_ne!(a, b);
                assert_eq!(fs::read(b).unwrap(), payload);
                assert!(
                    ctrl.clipboard_progress().complete() && other.clipboard_progress().complete()
                );
                other.stop();
                while !matches!(events.recv_timeout(timeout).unwrap(), Event::Ended { .. }) {}
                assert!(!b.exists());
                assert!(a.exists());
            } else if case == "change" {
                fs::write(&src, b"original").unwrap();
                let a = offer(&src);
                fs::remove_file(&src).unwrap();
                fs::write(&src, b"modified").unwrap();
                assert!(fs::read(a.trim_end()).is_err());
                assert!(ctrl.clipboard_progress().failed);
                let other = root.path().join("replacement");
                fs::write(&other, b"new").unwrap();
                let b = offer(&other);
                assert!(!std::path::Path::new(a.trim_end()).exists());
                assert_eq!(fs::read(b.trim_end()).unwrap(), b"new");
            } else if matches!(case, "disconnect" | "close" | "crash" | "cancel") {
                fs::File::create(&src).unwrap().set_len(1 << 30).unwrap();
                let a = offer(&src);
                let mut reader = fs::File::open(a.trim_end()).unwrap();
                let mut data = [0; 8192];
                std::io::Read::read_exact(&mut reader, &mut data).unwrap();
                let copy =
                    std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
                if case == "crash" {
                    eprintln!(
                        "crash mount {}",
                        std::path::Path::new(a.trim_end())
                            .ancestors()
                            .nth(2)
                            .unwrap()
                            .display()
                    );
                    std::process::exit(86);
                } else if case == "disconnect" {
                    // The loopback server closes its socket after the first few blocks.
                } else if case == "cancel" {
                    ctrl.clipboard_text(String::new());
                } else {
                    ctrl.stop();
                }
                assert!(copy.join().unwrap().is_err());
                if case != "cancel" {
                    while !matches!(rx.recv_timeout(timeout).unwrap(), Event::Ended { .. }) {}
                    assert!(!std::path::Path::new(a.trim_end()).exists());
                    return;
                }
            } else if case == "tree" {
                fs::create_dir(&src).unwrap();
                fs::create_dir(src.join("empty")).unwrap();
                fs::write(src.join("zero"), []).unwrap();
                for i in 0..100 {
                    let dir = src.join(i.to_string());
                    fs::create_dir(&dir).unwrap();
                    for j in 0..100 {
                        fs::write(dir.join(j.to_string()), [i as u8, j as u8]).unwrap();
                    }
                }
                let a = offer(&src);
                let a = std::path::Path::new(a.trim_end());
                assert_eq!(fs::read_dir(a.join("empty")).unwrap().count(), 0);
                assert!(fs::read(a.join("zero")).unwrap().is_empty());
                for i in 0..100 {
                    for j in 0..100 {
                        assert_eq!(
                            fs::read(a.join(format!("{i}/{j}"))).unwrap(),
                            [i as u8, j as u8]
                        );
                    }
                }
                assert!(ctrl.clipboard_progress().complete());
            } else if case == "markers" || case == "legacy" || case == "full" {
                let file = fs::File::create(&src).unwrap();
                for size in [1, 100, 1024, 2048, 4096, 5120, 10240] {
                    let pos = size * mib;
                    file.set_len(pos).unwrap();
                    file.write_all_at(&pos.to_le_bytes(), pos - 8).unwrap();
                    if case == "legacy" && size == 2048 {
                        assert_eq!(offer(&src), "!huge");
                        break;
                    }
                    if case == "full" && size != 10240 {
                        continue;
                    }
                    let path = offer(&src);
                    let path = std::path::Path::new(path.trim_end());
                    let received = fs::File::open(path).unwrap();
                    assert_eq!(received.metadata().unwrap().len(), pos);
                    let mut buf = [0; 8];
                    received.read_exact_at(&mut buf, pos - 8).unwrap();
                    assert_eq!(buf, pos.to_le_bytes());
                    eprintln!("marker {size} MiB OK");
                    if case == "full" {
                        let dest = root.path().join("received");
                        let mut out = fs::File::create(&dest).unwrap();
                        let mut input = std::io::BufReader::with_capacity(
                            1 << 20,
                            fs::File::open(path).unwrap(),
                        );
                        assert_eq!(std::io::copy(&mut input, &mut out).unwrap(), pos);
                        eprintln!("full copy {:?} ", start.elapsed());
                        let hash = |path: &std::path::Path| {
                            let result = std::process::Command::new("sha256sum")
                                .arg(path)
                                .output()
                                .unwrap();
                            assert!(result.status.success());
                            String::from_utf8(result.stdout).unwrap()[..64].to_owned()
                        };
                        let digest = hash(&dest);
                        assert_eq!(hash(&src), digest);
                        eprintln!("SHA-256 {digest}");
                        assert!(ctrl.clipboard_progress().complete());
                    }
                }
            } else {
                let count: usize = case.parse().unwrap();
                fs::create_dir(&src).unwrap();
                for i in 0..count {
                    fs::write(src.join(i.to_string()), i.to_le_bytes()).unwrap();
                }
                let transfer = Instant::now();
                let path = offer(&src);
                let path = std::path::Path::new(path.trim_end());
                eprintln!("offer {count} {:?}", transfer.elapsed());
                let mut seen = std::collections::HashSet::new();
                for entry in fs::read_dir(path).unwrap() {
                    let entry = entry.unwrap();
                    let n = entry
                        .file_name()
                        .to_str()
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    assert!(n < count && seen.insert(n));
                    assert_eq!(fs::read(entry.path()).unwrap(), n.to_le_bytes());
                }
                assert_eq!(seen.len(), count);
                assert!(ctrl.clipboard_progress().complete());
                eprintln!("transfer {count} {:?}", transfer.elapsed());
            }
            eprintln!("case {case} {:?}", start.elapsed());
        }
        ctrl.stop();
        while !matches!(rx.recv_timeout(timeout).unwrap(), Event::Ended { .. }) {}
    }

    #[test]
    #[ignore = "Run RDP_STRESS=1 sh scripts/test-rdp.sh"]
    fn concurrent_sessions() {
        let ports = std::env::var("RDP_TEST_PORTS").unwrap();
        let ports: Vec<u16> = ports.split(',').map(|s| s.parse().unwrap()).collect();
        assert_eq!(ports.len(), 15);
        let rounds = std::env::var("RDP_STRESS_ROUNDS").map_or(5, |value| {
            value.parse::<u32>().expect("Invalid RDP_STRESS_ROUNDS")
        });
        assert!(rounds > 0);
        for round in 1..=rounds {
            let sessions: Vec<_> = ports
                .iter()
                .map(|&port| start(fixture_config(port)).unwrap())
                .collect();
            let limit = std::time::Instant::now() + Duration::from_secs(12);
            let mut painted = vec![false; sessions.len()];
            while painted.contains(&false) {
                for (i, (ctrl, rx)) in sessions.iter().enumerate() {
                    for event in rx.try_iter() {
                        match event {
                            Event::Certificate(cert, tx) => {
                                assert!(!cert.changed);
                                tx.send(CertificateDecision::Session).unwrap();
                            }
                            Event::Reconnecting { .. } | Event::Ended { .. } => {
                                panic!("Lost session {i}")
                            }
                            _ => {}
                        }
                    }
                    if let Some(frame) = ctrl.take_frame() {
                        assert_eq!((frame.width, frame.height), (640, 480));
                        painted[i] = true;
                    }
                }
                assert!(std::time::Instant::now() < limit, "Frames: {painted:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
            for (ctrl, _) in &sessions {
                ctrl.stop();
            }
            for (_, rx) in sessions {
                loop {
                    match rx.recv_timeout(Duration::from_secs(4)).unwrap() {
                        Event::Ended {
                            cancelled: true, ..
                        } => break,
                        Event::Ended { .. } | Event::Reconnecting { .. } => {
                            panic!("Unexpected disconnect")
                        }
                        _ => {}
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let rss = status
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .unwrap();
            let fds = std::fs::read_dir("/proc/self/fd").unwrap().count();
            eprintln!("round {round}: 15 sessions, {rss}, fds={fds}");
        }
    }

    #[test]
    #[ignore = "Run scripts/test-rdp.sh: synthetic loopback RDP peer, no desktop capture"]
    fn rdp_live_certificate_frame_input_and_cancellation() {
        let root = std::path::PathBuf::from(
            std::env::var("RDP_MANAGER_NATIVE_FIXTURE").expect("Use scripts/test-rdp.sh"),
        );
        assert!(root
            .to_string_lossy()
            .starts_with("/tmp/rdp-manager-native."));
        let port = std::env::var("RDP_MANAGER_NATIVE_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let config = || fixture_config(port);
        let (control, events) = start(config()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut prompted = false;
        while std::time::Instant::now() < deadline {
            match events.recv_timeout(Duration::from_secs(2)).unwrap() {
                Event::Certificate(cert, reply) => {
                    assert!(!cert.changed);
                    assert!(!cert.fingerprint.is_empty());
                    prompted = true;
                    reply.send(CertificateDecision::Reject).unwrap();
                }
                Event::Connected => panic!("Rejected certificate connected"),
                Event::Clipboard(_) | Event::ClipboardFiles(_) | Event::Reconnecting { .. } => {}
                Event::Ended { .. } => break,
            }
        }
        assert!(prompted);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut probe = fixture_config(listener.local_addr().unwrap().port());
        assert!(!server_went_offline(&probe, &control));
        listener.set_nonblocking(true).unwrap();
        drop(listener.accept().unwrap());
        probe.gateway_host = "gateway.test".into();
        assert!(!server_went_offline(&probe, &control));
        assert!(listener.accept().is_err());
        control.stop();
        probe.gateway_host.clear();
        assert!(!server_went_offline(&probe, &control));
        assert!(listener.accept().is_err());
        let mut bad = config();
        bad.password = Zeroizing::new("wrong-password".into());
        let (bad_control, bad_events) = start(bad).unwrap();
        loop {
            match bad_events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Certificate(_, reply) => {
                    reply.send(CertificateDecision::Session).unwrap();
                }
                Event::Connected => panic!("Wrong NLA password connected"),
                Event::Clipboard(_) | Event::ClipboardFiles(_) | Event::Reconnecting { .. } => {}
                Event::Ended { code, .. } => {
                    assert_ne!(code, 0);
                    break;
                }
            }
        }
        bad_control.stop();
        let (control, events) = start(config()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut connected = false;
        let mut painted = false;
        while std::time::Instant::now() < deadline {
            match events.try_recv() {
                Ok(Event::Certificate(cert, reply)) => {
                    assert!(!cert.changed);
                    reply.send(CertificateDecision::Session).unwrap();
                }
                Ok(Event::Connected) => {
                    connected = true;
                    control.send_text("Привет");
                    control.send(Input::scan(0x1e, true, false));
                    control.send(Input::scan(0x1e, false, false));
                    control.send(Input {
                        kind: 1,
                        flags: 0,
                        a: 0x41,
                        b: 0,
                    });
                    control.send(Input::mouse(0x9000, 10, 12));
                    control.send(Input::mouse(0x1000, 10, 12));
                }
                Ok(Event::Clipboard(_) | Event::ClipboardFiles(_)) => {}
                Ok(Event::Reconnecting { .. }) => panic!("Unexpected reconnect"),
                Ok(Event::Ended { message, .. }) => panic!("Unexpected disconnect: {message}"),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
            if let Some(frame) = control.take_frame() {
                assert!(
                    std::fs::read_to_string(root.join("input.log"))
                        .unwrap()
                        .contains("FRAME_END"),
                    "Published an unfinished server frame"
                );
                assert_eq!((frame.width, frame.height), (640, 480));
                assert_eq!(&frame.data[..4], &[0x11, 0x22, 0xCC, 255]);
                painted = true;
            }
            if painted
                && std::fs::read_to_string(root.join("input.log"))
                    .unwrap_or_default()
                    .contains("M:36864:10:12")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(connected && painted);
        let log = std::fs::read_to_string(root.join("input.log")).unwrap();
        assert!(
            log.contains("U:0:1055") && log.contains("U:32768:1090"),
            "Cyrillic UTF-16 did not reach the server"
        );
        assert!(
            log.contains("LAYOUT:1049") && log.contains("INITIAL_SCALE:125"),
            "Russian RDP keyboard layout was not advertised"
        );
        let log = std::fs::read_to_string(root.join("input.log")).unwrap();
        assert!(log.contains("K:0:30"));
        assert!(log.contains("U:0:65"));
        assert!(log.contains("M:36864:10:12"));
        control.send(Input::scan(29, true, false));
        control.send(Input::mouse(0xA000, 10, 12));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let log = std::fs::read_to_string(root.join("input.log")).unwrap();
            if log.contains("K:0:29") && log.contains("M:40960:10:12") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        control.stop();
        let mut ended = false;
        while let Ok(event) = events.recv_timeout(Duration::from_secs(3)) {
            if let Event::Ended { cancelled, .. } = event {
                assert!(cancelled);
                ended = true;
                break;
            }
        }
        assert!(ended);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut released = false;
        while std::time::Instant::now() < deadline {
            let log = std::fs::read_to_string(root.join("input.log")).unwrap();
            if log.contains("K:32768:29") && log.contains("M:8192:10:12") {
                released = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(released);
        // Session-only acceptance must prompt again; stopping while it is pending must not hang.
        let (control, events) = start(config()).unwrap();
        match events.recv_timeout(Duration::from_secs(3)).unwrap() {
            Event::Certificate(_, reply) => {
                control.stop();
                drop(reply);
            }
            Event::Ended { message, .. } => panic!("No prompt: {message}"),
            Event::Connected => panic!("Certificate was persisted unexpectedly"),
            Event::Reconnecting { .. } => panic!("Unexpected reconnect"),
            Event::Clipboard(_) | Event::ClipboardFiles(_) => {
                panic!("Unexpected clipboard event before connection")
            }
        }
        loop {
            if matches!(
                events.recv_timeout(Duration::from_secs(3)).unwrap(),
                Event::Ended { .. }
            ) {
                break;
            }
        }
        // Remembered trust survives a new context. Replacing it requires explicit approval.
        for attempt in 0..4 {
            let (control, events) = start(config()).unwrap();
            let mut prompted = false;
            let mut connected = false;
            let mut changed = false;
            loop {
                match events.recv_timeout(Duration::from_secs(5)).unwrap() {
                    Event::Certificate(cert, reply) => {
                        prompted = true;
                        changed = cert.changed;
                        if attempt == 0 {
                            assert!(!changed);
                            reply.send(CertificateDecision::Remember).unwrap();
                        } else if attempt == 1 {
                            panic!("Remembered certificate prompted again");
                        } else {
                            assert!(changed);
                            assert_ne!(cert.old_fingerprint, cert.fingerprint);
                            reply
                                .send(if attempt == 2 {
                                    CertificateDecision::Reject
                                } else {
                                    CertificateDecision::Remember
                                })
                                .unwrap();
                        }
                    }
                    Event::Connected => {
                        connected = true;
                        control.stop();
                    }
                    Event::Clipboard(_) | Event::ClipboardFiles(_) | Event::Reconnecting { .. } => {
                    }
                    Event::Ended { .. } => break,
                }
            }
            if attempt == 0 {
                assert!(prompted && connected);
            }
            if attempt == 1 {
                assert!(!prompted && connected);
            }
            if attempt == 2 {
                assert!(prompted && changed && !connected);
            }
            if attempt == 3 {
                assert!(prompted && changed && connected);
            }
        }
        // Real network drdynvc + rdpgfx negotiation, not just direct GDI callbacks.
        let (control, events) = start(config()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut received = false;
        while std::time::Instant::now() < deadline {
            while let Ok(event) = events.try_recv() {
                match event {
                    Event::Certificate(_, _) => panic!("Saved certificate was not reused"),
                    Event::Ended { message, .. } => panic!("EGFX ended early: {message}"),
                    Event::Connected => {}
                    Event::Clipboard(_) | Event::ClipboardFiles(_) | Event::Reconnecting { .. } => {
                    }
                }
            }
            if let Some(frame) = control.take_frame() {
                assert!(std::fs::read_to_string(root.join("input.log"))
                    .unwrap()
                    .contains("GFX_END"));
                assert_eq!((frame.width, frame.height), (640, 480));
                assert_eq!(&frame.data[..4], &[0x11, 0x22, 0xCC, 255]);
                assert_eq!(
                    &frame.data[frame.data.len() - 4..],
                    &[0x11, 0x22, 0xCC, 255]
                );
                let handle = control.native.lock().unwrap();
                let mut stats = [0i8; 512];
                unsafe {
                    rdp_manager_graphics_stats(
                        handle.unwrap() as *mut Native,
                        stats.as_mut_ptr(),
                        stats.len(),
                    );
                }
                let stats = unsafe { CStr::from_ptr(stats.as_ptr()) }.to_string_lossy();
                assert!(
                    stats.contains("mode=EGFX")
                        && stats.contains("channel_loads=1")
                        && stats.contains("frames=1"),
                    "{stats}"
                );
                received = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            received,
            "No negotiated EGFX frame (check LoadChannels callback)"
        );
        // The peer advertises 2 × 1024 × 1024 pixels of total display area.
        for (width, height, scale, expected) in [
            (1600, 900, 150, "DISP:1600:900:150"),
            (1600, 900, 175, "DISP:1600:900:175"),
            (1600, 900, 200, "DISP:1600:900:200"),
            (4096, 2048, 200, "DISP:2048:1024:200"),
            (1280, 720, 125, "DISP:1280:720:125"),
        ] {
            control.resize(width, height, scale);
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !std::fs::read_to_string(root.join("input.log"))
                .unwrap()
                .lines()
                .any(|line| line == expected)
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "Missing server layout {expected}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        control.stop();
        loop {
            if matches!(
                events.recv_timeout(Duration::from_secs(3)).unwrap(),
                Event::Ended { .. }
            ) {
                break;
            }
        }
        let (control, events) = start(config()).unwrap();
        let mut connections = 0;
        let mut retry_seen = false;
        while connections < 2 {
            match events.recv_timeout(Duration::from_secs(8)).unwrap() {
                Event::Connected => connections += 1,
                Event::Reconnecting { attempt: 1, .. } => retry_seen = true,
                Event::Ended { message, .. } => panic!("Recovery failed: {message}"),
                Event::Certificate(..) => panic!("Saved certificate was not reused"),
                _ => {}
            }
        }
        assert!(retry_seen, "No reconnect event after losing the transport");
        // The recovered peer immediately drops again. A short-lived session must not
        // reset the retry budget. Cancelling backoff must not start another handshake.
        loop {
            match events.recv_timeout(Duration::from_secs(3)).unwrap() {
                Event::Reconnecting { attempt: 2, .. } => break,
                Event::Clipboard(_) | Event::ClipboardFiles(_) => continue,
                _ => panic!("Expected a second retry"),
            }
        }
        control.stop();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(1)).unwrap(),
            Event::Ended {
                cancelled: true,
                ..
            }
        ));
        // A new session with automatic recovery disabled must stop on the same drop.
        let (_control, events) = start_session(config(), false).unwrap();
        let mut connected = false;
        loop {
            match events.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Connected => connected = true,
                Event::Ended { .. } => break,
                Event::Reconnecting { .. } => {
                    panic!("Reconnect started despite disabled preference")
                }
                Event::Certificate(..) => panic!("Unexpected certificate prompt"),
                _ => {}
            }
        }
        assert!(connected);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stalled_port = listener.local_addr().unwrap().port();
        let (accepted, wait) = mpsc::channel();
        let (release, done) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            accepted.send(()).unwrap();
            let _ = done.recv_timeout(Duration::from_secs(10));
            drop(socket);
        });
        let mut stalled = config();
        stalled.port = stalled_port;
        let (control, events) = start(stalled).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        control.stop();
        let ended = matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Ended {
                cancelled: true,
                ..
            }
        );
        let _ = release.send(());
        server.join().unwrap();
        assert!(ended);
    }
}

#[cfg(test)]
impl Control {
    pub fn test_control() -> std::sync::Arc<Self> {
        let (tx, _) = mpsc::sync_channel(1);
        Arc::new(Control {
            stopped: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            native: Mutex::new(None),
            unix_peer: AtomicBool::new(false),
            tx,
            motion: Mutex::new(None),
            frame: Mutex::new(None),
            resize: Mutex::new(None),
            clipboard: Mutex::new(None),
        })
    }
    pub fn pending_text(&self) -> Option<String> {
        match self.clipboard.lock().unwrap().as_ref() {
            Some(ClipboardOffer::Text(t)) => Some(t.clone()),
            _ => None,
        }
    }
}

#[test]
fn shutdown_cancels_all_sessions_before_joining() {
    let a = Control::test_control();
    let b = Control::test_control();
    let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let workers = [&a, &b]
        .into_iter()
        .map(|c| {
            let (a, b) = (a.clone(), b.clone());
            let done = completed.clone();
            (
                Arc::downgrade(c),
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        if a.is_stopped() && b.is_stopped() {
                            done.fetch_add(1, Ordering::Relaxed);
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }),
            )
        })
        .collect();
    stop_and_join(workers);
    assert_eq!(completed.load(Ordering::Relaxed), 2);
}

#[test]
fn oversized_text_replaces_previous_offer() {
    let c = Control::test_control();
    c.clipboard_text("x".repeat(MAX_CLIPBOARD_TEXT));
    assert_eq!(c.pending_text().unwrap().len(), MAX_CLIPBOARD_TEXT);
    c.clipboard_text("x".repeat(MAX_CLIPBOARD_TEXT + 1));
    assert_eq!(c.pending_text().as_deref(), Some(""));
}
