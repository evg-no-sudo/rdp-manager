use crate::{
    clipboard_files, display,
    rdp::{self, CertificateDecision, Config, Event},
    rdp_input, secrets,
    store::Profile,
    ui::State,
};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};
use zeroize::Zeroizing;

fn legacy_scale((w, h): (i32, i32), (pw, ph): (i32, i32), reported: u16) -> u16 {
    if w <= 0 || h <= 0 || pw <= 0 || ph <= 0 {
        return reported;
    }
    let ratio = f64::from(pw) / f64::from(w);
    let scale = (100. * ratio).round() as u16;
    if (100..=reported).contains(&scale) && (ratio * f64::from(h) - f64::from(ph)).abs() <= 3.0 {
        scale
    } else {
        reported
    }
}

#[test]
fn legacy_fractional_outputs() {
    for (logical, expected) in [
        ((2304, 1440), 125),
        ((1920, 1200), 150),
        ((1646, 1029), 175),
        ((1440, 900), 200),
        ((2304, 900), 200),
    ] {
        assert_eq!(legacy_scale(logical, (2880, 1800), 200), expected);
    }
    assert_eq!(legacy_scale((1920, 1080), (0, 0), 200), 200);
}

fn desktop_scale(widget: &impl IsA<gtk::Widget>) -> u16 {
    let Some(surface) = widget.native().and_then(|native| native.surface()) else {
        return widget.scale_factor().clamp(1, 5) as u16 * 100;
    };
    let reported = (surface.scale() * 100.).round().clamp(100., 500.) as u16;
    let display = surface.display();
    if reported < 200 || reported % 100 != 0 || display.type_().name() != "GdkWaylandDisplay" {
        return reported;
    }
    let Some(monitor) = display.monitor_at_surface(&surface) else {
        return reported;
    };
    let Some(connector) = monitor.connector() else {
        return reported;
    };
    let rect = monitor.geometry();
    let logical = (rect.width(), rect.height());
    // Avoid a Wayland roundtrip on the GTK thread or on every frame.
    type Key = (glib::GString, (i32, i32), u16);
    thread_local! {
        static MODES: RefCell<std::collections::HashMap<Key,u16>>=RefCell::default();
    }
    let key = (connector, logical, reported);
    MODES.with_borrow_mut(|cache|{
        if let Some(scale)=cache.get(&key) {return *scale;}
        cache.insert(key.clone(),reported);
        let name=std::ffi::CString::new(key.0.as_bytes()).unwrap();
        glib::MainContext::default().spawn_local(async move {
            let mode=gtk::gio::spawn_blocking(move||{
                unsafe extern "C" {fn rdpm_legacy_mode(name:*const std::ffi::c_char,w:*mut i32,h:*mut i32);}
                let (mut width,mut height)=(0,0);
                // SAFETY: name and both writable integers remain valid for this call.
                unsafe {rdpm_legacy_mode(name.as_ptr(),&mut width,&mut height);}
                (width,height)
            }).await.unwrap_or_default();
            let scale=legacy_scale(logical,mode,reported);
            if std::env::var_os("RDP_MANAGER_TRACE_GRAPHICS").is_some() {
                eprintln!("[rdp-scale] logical={logical:?} mode={mode:?} reported={reported} scale={scale}");
            }
            MODES.with_borrow_mut(|cache|cache.insert(key,scale));
        });
        reported
    })
}

fn message(label: &gtk::Label, text: &str, success: bool) {
    label.remove_css_class("success");
    label.remove_css_class("error");
    label.add_css_class(if success { "success" } else { "error" });
    label.set_text(text);
    label.set_tooltip_text(Some(text));
    label.set_visible(true);
}
enum ConnectionIndicator {
    Pending,
    Connected,
    Ended,
    Failed,
}

fn indicate_connection(page: &adw::TabPage, state: ConnectionIndicator, detail: &str) {
    let circle = match state {
        ConnectionIndicator::Pending => {
            r##"<circle cx="8" cy="8" r="4" fill="none" stroke="#b48120" stroke-width="2"/>"##
        }
        ConnectionIndicator::Connected => r##"<circle cx="8" cy="8" r="4.5" fill="#2f9e58"/>"##,
        ConnectionIndicator::Ended => r##"<circle cx="8" cy="8" r="4" fill="#85858b"/>"##,
        ConnectionIndicator::Failed => {
            r##"<path fill="#d44545" d="M8 2 15 14H1Z"/><path stroke="white" stroke-width="1.5" d="M8 6v4m0 1v1"/>"##
        }
    };
    let svg =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">{circle}</svg>"#);
    let icon = gtk::gio::BytesIcon::new(&glib::Bytes::from_owned(svg.into_bytes()));
    page.set_icon(Some(&icon));
    page.set_tooltip(&format!(
        "{}\n{}",
        glib::markup_escape_text(&page.title()),
        glib::markup_escape_text(detail)
    ));
}

fn find_tab(widget: &gtk::Widget, page: &adw::TabPage) -> Option<gtk::Widget> {
    // TabBar owns the tab widgets. Check the property type so an older or
    // different libadwaita can still show the progress in the page tooltip.
    if widget.css_name() == "tab"
        && widget
            .find_property("page")
            .is_some_and(|property| property.value_type() == adw::TabPage::static_type())
        && widget.property::<Option<adw::TabPage>>("page").as_ref() == Some(page)
    {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(tab) = find_tab(&widget, page) {
            return Some(tab);
        }
        child = widget.next_sibling();
    }
    None
}

#[derive(Default)]
struct TabTransfer {
    tab: glib::WeakRef<gtk::Widget>,
    css: gtk::CssProvider,
    appearance: Option<(u32, bool)>,
}

impl TabTransfer {
    // A widget-local provider keeps the progress style scoped to this tab.
    #[allow(deprecated)]
    fn show(&mut self, page: &adw::TabPage, appearance: Option<(u32, bool)>, detail: &str) {
        let tooltip = if detail.is_empty() {
            glib::markup_escape_text(&page.title()).to_string()
        } else {
            format!(
                "{}\n{}",
                glib::markup_escape_text(&page.title()),
                glib::markup_escape_text(detail)
            )
        };
        if page.tooltip().as_deref() != Some(tooltip.as_str()) {
            page.set_tooltip(&tooltip);
        }
        let tab = appearance.and_then(|_| {
            let window = page.child().root()?.downcast::<gtk::Window>().ok()?;
            find_tab(window.upcast_ref(), page)
        });
        if self.tab.upgrade() != tab {
            if let Some(previous) = self.tab.upgrade() {
                previous.style_context().remove_provider(&self.css);
            }
            if let Some(tab) = &tab {
                tab.style_context()
                    .add_provider(&self.css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
            self.tab.set(tab.as_ref());
        }
        if appearance != self.appearance {
            let failed = appearance.is_some_and(|(_, failed)| failed);
            if failed != self.appearance.is_some_and(|(_, failed)| failed) {
                let warning = failed.then(|| gtk::gio::ThemedIcon::new("dialog-warning-symbolic"));
                page.set_indicator_icon(warning.as_ref());
                page.set_indicator_tooltip(if failed { detail } else { "" });
            }
            match appearance {
                Some((percent, failed)) => {
                    let color = if failed {
                        "@error_color"
                    } else {
                        "@success_color"
                    };
                    self.css.load_from_string(&format!(
                        "tab {{ background-image: linear-gradient({color}, {color}); \
                         background-size: {percent}% 2px; background-repeat: no-repeat; \
                         background-position: left bottom; }}"
                    ));
                }
                None => self.css.load_from_string(""),
            }
            self.appearance = appearance;
        }
    }
}

fn clipboard_has_text(clipboard: &gdk::Clipboard) -> bool {
    let formats = clipboard.formats();
    if [
        "text/uri-list",
        "x-special/gnome-copied-files",
        "application/x-gtk-file-list",
    ]
    .iter()
    .any(|mime| formats.contain_mime_type(mime))
    {
        return false;
    }
    formats.contains_type(glib::Type::STRING)
        || ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]
            .iter()
            .any(|mime| formats.contain_mime_type(mime))
}
const REMOTE_FILES_MIME: &str = "application/x-rdp-manager-remote-files";
const FILE_TYPES: [&str; 3] = [
    "x-special/gnome-copied-files",
    "x-special/mate-copied-files",
    "text/uri-list",
];

#[derive(Clone)]
struct FileRelay {
    generation: Rc<Cell<u64>>,
    remote_generation: Rc<Cell<u64>>,
    offered: Rc<Cell<bool>>,
    status: glib::WeakRef<gtk::Label>,
    marker: String,
    sender: std::sync::Weak<rdp::Control>,
    text_offered: Rc<Cell<bool>>,
}

fn clipboard_active(picture: &gtk::Picture) -> bool {
    picture.has_focus()
        && picture.is_mapped()
        && picture.is_sensitive()
        && picture
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok())
            .is_some_and(|window| window.is_active())
}

impl FileRelay {
    fn receive_text(&self, clipboard: &gdk::Clipboard, picture: &gtk::Picture, text: String) {
        if !clipboard_active(picture) {
            return;
        }
        // Mark the owner instead of comparing clipboard contents. A later
        // local copy of identical text is a new selection.
        self.text_offered.set(false);
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_value(&text.to_value()),
            gdk::ContentProvider::for_bytes(&self.text_marker(), &glib::Bytes::from_static(b"")),
        ]);
        let _ = clipboard.set_content(Some(&provider));
    }

    fn text_marker(&self) -> String {
        format!("{}-text", self.marker)
    }

    fn invalidate(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        let files = self.offered.replace(false);
        if self.text_offered.replace(false) || files {
            if let Some(ctrl) = self.sender.upgrade() {
                ctrl.clipboard_text(String::new());
            }
        }
    }

    fn clear_remote(&self, clipboard: &gdk::Clipboard) {
        self.remote_generation
            .set(self.remote_generation.get().wrapping_add(1));
        if clipboard.content().is_some() && clipboard.formats().contain_mime_type(&self.marker) {
            let _ = clipboard.set_content(None::<&gdk::ContentProvider>);
        }
    }

    fn publish(&self, clipboard: &gdk::Clipboard, picture: &gtk::Picture, paths: String) {
        let view = picture.downgrade();
        let generation = self.generation.get();
        let remote_generation = self.remote_generation.get();
        let relay = self.clone();
        let clipboard = clipboard.clone();
        glib::MainContext::default().spawn_local(async move {
            let prepared = gtk::gio::spawn_blocking(move || {
                let files: Vec<_> = paths.lines().map(gtk::gio::File::for_path).collect();
                let mut uri_list = String::new();
                let mut copied_files = String::from("copy");
                for file in &files {
                    let uri = file.uri();
                    uri_list.push_str(&uri);
                    uri_list.push_str("\r\n");
                    copied_files.push('\n');
                    copied_files.push_str(&uri);
                }
                (files, uri_list, copied_files)
            })
            .await;
            if !view.upgrade().is_some_and(|p| clipboard_active(&p))
                || generation != relay.generation.get()
                || remote_generation != relay.remote_generation.get()
                || !relay
                    .sender
                    .upgrade()
                    .is_some_and(|ctrl| !ctrl.is_stopped())
            {
                return;
            }
            let Ok((files, uri_list, copied_files)) = prepared else {
                if let Some(status) = relay.status.upgrade() {
                    message(&status, clipboard_files::read_error(), false);
                }
                return;
            };
            let copied_files = glib::Bytes::from_owned(copied_files);
            let provider = gdk::ContentProvider::new_union(&[
                gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()),
                gdk::ContentProvider::for_bytes(
                    "text/uri-list",
                    &glib::Bytes::from_owned(uri_list),
                ),
                gdk::ContentProvider::for_bytes("x-special/gnome-copied-files", &copied_files),
                gdk::ContentProvider::for_bytes("x-special/mate-copied-files", &copied_files),
                gdk::ContentProvider::for_bytes(REMOTE_FILES_MIME, &glib::Bytes::from_static(b"")),
                gdk::ContentProvider::for_bytes(&relay.marker, &glib::Bytes::from_static(b"")),
            ]);

            if clipboard.set_content(Some(&provider)).is_err() {
                if let Some(status) = relay.status.upgrade() {
                    message(&status, clipboard_files::read_error(), false);
                }
            }
        });
    }

    fn offer(&self, clipboard: &gdk::Clipboard, picture: &gtk::Picture) {
        let formats = clipboard.formats();
        if !clipboard_active(picture)
            || formats.contain_mime_type(&self.marker)
            || formats.contain_mime_type(&self.text_marker())
        {
            return;
        }
        let stream = FILE_TYPES
            .iter()
            .any(|mime| formats.contain_mime_type(mime));
        let generation = self.generation.get();
        let relay = self.clone();
        if stream || formats.contains_type(gdk::FileList::static_type()) {
            if self.offered.get() {
                return;
            }
            // Publish only to the focused destination. A focus change alone does
            // not invalidate an ongoing transfer in another tab.
            self.offered.set(true);
            let clipboard = clipboard.clone();
            glib::MainContext::default().spawn_local(async move {
                let result = relay.prepare(&clipboard, stream, generation).await;
                if relay.generation.get() != generation {
                    return;
                }
                if let (Some(ctrl), Some(status)) = (
                    relay.sender.upgrade().filter(|c| !c.is_stopped()),
                    relay.status.upgrade(),
                ) {
                    match result {
                        Ok(items) => {
                            status.set_visible(false);
                            ctrl.clipboard_files(items);
                        }
                        Err(error) => message(&status, error, false),
                    }
                }
            });
        } else if !self.text_offered.get() && clipboard_has_text(clipboard) {
            let view = picture.downgrade();
            clipboard.read_text_async(None::<&gtk::gio::Cancellable>, move |result| {
                if generation != relay.generation.get()
                    || relay.text_offered.get()
                    || !view.upgrade().is_some_and(|p| clipboard_active(&p))
                {
                    return;
                }
                let Some(ctrl) = relay.sender.upgrade() else {
                    return;
                };
                match result {
                    Ok(Some(text)) if text.len() <= rdp::MAX_CLIPBOARD_TEXT => {
                        relay.text_offered.set(true);
                        ctrl.clipboard_text(text.to_string());
                    }
                    other => {
                        ctrl.clipboard_text(String::new());
                        if let Some(label) = relay.status.upgrade() {
                            let error = if matches!(other, Ok(Some(_))) {
                                tr!(
                                    "Текст больше 1 МиБ. Скопируйте его по частям.",
                                    "Text exceeds 1 MiB. Copy it in smaller sections."
                                )
                            } else {
                                tr!(
                                    "Не удалось прочитать текст из буфера обмена.",
                                    "Could not read clipboard text."
                                )
                            };
                            message(&label, error, false);
                        }
                    }
                }
            });
        }
    }

    async fn prepare(
        &self,
        clipboard: &gdk::Clipboard,
        stream: bool,
        generation: u64,
    ) -> Result<Vec<clipboard_files::Entry>, &'static str> {
        use clipboard_files::{
            limit_error, path_error, read_error, snapshot, MAX_ENTRIES, MAX_PATH_BYTES,
        };
        if stream {
            let (input, _) = clipboard
                .read_future(&FILE_TYPES, glib::Priority::DEFAULT)
                .await
                .map_err(|_| read_error())?;
            let mut bytes = Vec::new();
            loop {
                let chunk = input
                    .read_bytes_future(65536, glib::Priority::DEFAULT)
                    .await
                    .map_err(|_| read_error())?;
                if generation != self.generation.get() {
                    return Err(read_error());
                }
                if chunk.is_empty() {
                    break;
                }
                if chunk.len() > MAX_PATH_BYTES - bytes.len() {
                    return Err(path_error());
                }
                bytes.extend_from_slice(&chunk);
            }
            gtk::gio::spawn_blocking(move || {
                let uris = std::str::from_utf8(&bytes).map_err(|_| read_error())?;
                let mut paths = Vec::new();
                for (i, line) in uris.lines().enumerate() {
                    if line.is_empty()
                        || line.starts_with('#')
                        || (i == 0 && matches!(line, "copy" | "cut"))
                    {
                        continue;
                    }
                    if paths.len() == MAX_ENTRIES {
                        return Err(limit_error());
                    }
                    if !(line.starts_with("file:///") || line.starts_with("file://localhost/"))
                        || line.contains('\0')
                    {
                        return Err(read_error());
                    }
                    paths.push(
                        gtk::gio::File::for_uri(line)
                            .path()
                            .ok_or_else(read_error)?,
                    );
                }
                snapshot(&paths)
            })
            .await
            .map_err(|_| read_error())?
        } else {
            let value = clipboard
                .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                .await
                .map_err(|_| read_error())?;
            let files = value
                .get::<gdk::FileList>()
                .map_err(|_| read_error())?
                .files();
            if files.len() > MAX_ENTRIES {
                return Err(limit_error());
            }
            let paths = files
                .iter()
                .map(|f| f.path().ok_or_else(read_error))
                .collect::<Result<Vec<_>, _>>()?;
            gtk::gio::spawn_blocking(move || snapshot(&paths))
                .await
                .map_err(|_| read_error())?
        }
    }
}

async fn connect_saved(
    parent: &adw::ApplicationWindow,
    tabs: &adw::TabView,
    state: Rc<State>,
    uid: &str,
    key: &str,
    secret: Zeroizing<String>,
) {
    let result = async {
        let profile = state
            .store
            .profiles()?
            .into_iter()
            .find(|p| p.uid == uid)
            .ok_or(tr!(
                "Подключение удалено",
                "The connection profile was deleted"
            ))?;
        let check_key = || -> crate::store::Result<()> {
            if state.store.secret_id(uid)? != key {
                return Err(tr!(
                    "Профиль изменён. Подключитесь заново.",
                    "The profile changed. Please reconnect."
                )
                .into());
            }
            Ok(())
        };
        check_key()?;
        let options = state.store.session_options(uid)?;
        let gateway_password = if options.gateway_username.is_empty() {
            Zeroizing::new(String::new())
        } else {
            let gateway = secrets::gateway_identity(
                &options.gateway_host,
                options.gateway_port,
                &options.gateway_username,
            );
            secrets::lookup_gateway(key, &gateway).await?.ok_or(tr!(
                "Укажите пароль шлюза в настройках профиля.",
                "Enter the gateway password in the connection profile."
            ))?
        };
        check_key()?;
        let shared_folder = if options.shared_folder.is_empty() {
            String::new()
        } else {
            let path = std::fs::canonicalize(&options.shared_folder).map_err(|_| {
                tr!(
                    "Общая папка недоступна. Проверьте путь в настройках профиля.",
                    "The shared folder is unavailable. Check its path in the profile."
                )
            })?;
            if !path.is_dir() {
                return Err(tr!(
                    "Общая папка должна быть каталогом.",
                    "The shared folder must be a directory."
                )
                .into());
            }
            path.to_string_lossy().into_owned()
        };
        let local_scale = desktop_scale(tabs);
        let (w, h, scale) = options
            .display
            .dimensions(options.resolution, tabs, local_scale)
            .unwrap_or((1280, 720, options.display.initial_scale(local_scale)));
        let (width, height) = (u32::from(w), u32::from(h));
        let config = Config {
            host: profile.host.clone(),
            port: profile.port,
            username: profile.username.clone(),
            domain: profile.domain.clone(),
            password: secret,
            shared_folder,
            smartcards: options.smartcards,
            printers: options.printers,
            audio_playback: options.audio_playback,
            microphone: options.microphone,
            legacy_rdp: options.legacy_rdp,
            gateway_host: options.gateway_host,
            gateway_port: options.gateway_port,
            gateway_username: options.gateway_username,
            gateway_password,
            width,
            height,
            desktop_scale: scale,
            keyboard_layout: options.keyboard_layout,
            quality: options.quality,
        };
        Ok::<_, Box<dyn std::error::Error>>((
            profile,
            config,
            (options.resolution, options.display),
        ))
    }
    .await;
    match result {
        Ok((profile, config, screen)) => open(tabs, state, profile, config, screen),
        Err(error) => {
            let alert = adw::AlertDialog::builder()
                .heading(tr!("Не удалось подключиться", "Could not connect"))
                .body(error.to_string())
                .build();
            alert.add_response("close", tr!("Закрыть", "Close"));
            alert.present(Some(parent));
        }
    }
}

pub fn connect(
    parent: &adw::ApplicationWindow,
    tabs: &adw::TabView,
    state: Rc<State>,
    profile: Profile,
) {
    let Some(operation) = state.operation(&profile.uid) else {
        return;
    };
    let weak_parent = parent.downgrade();
    let weak_tabs = tabs.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(key) = state.store.secret_id(&profile.uid) else {
            return;
        };
        let result = secrets::lookup_rdp(&key).await;
        drop(operation);
        let (Some(parent), Some(tabs)) = (weak_parent.upgrade(), weak_tabs.upgrade()) else {
            return;
        };
        if let Ok(Some(secret)) = result {
            connect_saved(&parent, &tabs, state, &profile.uid, &key, secret).await;
            return;
        }
        let account = if profile.username.is_empty() {
            tr!("Не указан в профиле", "Not set in the profile").to_owned()
        } else if profile.domain.is_empty() {
            profile.username.clone()
        } else {
            format!("{}\\{}", profile.domain, profile.username)
        };
        let prompt = adw::AlertDialog::builder()
            .heading(tr_format!("Пароль: {}", "Password: {}", profile.name))
            .body(tr_format!(
                "Пользователь: {account}\nВведите пароль для подключения.",
                "Username: {account}\nEnter the connection password."
            ))
            .build();
        let fields = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let password = gtk::PasswordEntry::builder()
            .show_peek_icon(true)
            .activates_default(true)
            .build();
        let remember = gtk::CheckButton::with_label(tr!(
            "Сохранить пароль на этом ПК",
            "Save password on this computer"
        ));
        fields.append(&password);
        fields.append(&remember);
        prompt.set_extra_child(Some(&fields));
        prompt.add_responses(&[
            ("cancel", tr!("Отмена", "Cancel")),
            ("connect", tr!("Подключиться", "Connect")),
        ]);
        prompt.set_close_response("cancel");
        prompt.set_default_response(Some("connect"));
        let weak_parent = parent.downgrade();
        let weak_tabs = tabs.downgrade();
        let focus_password = password.clone();
        let trace = std::env::var_os("RDP_MANAGER_TRACE_CONNECT").is_some();
        prompt.connect_response(None, move |_, response| {
            if trace {
                eprintln!("[rdp-connect] password dialog response={response}");
            }
            if response != "connect" {
                password.set_text("");
                return;
            }
            let secret = Zeroizing::new(password.text().to_string());
            password.set_text("");
            let remember = remember.is_active();
            let state = state.clone();
            let uid = profile.uid.clone();
            let key = key.clone();
            let weak_parent = weak_parent.clone();
            let weak_tabs = weak_tabs.clone();
            glib::MainContext::default().spawn_local(async move {
                let Some(operation) = state.operation(&uid) else {
                    return;
                };
                if !state
                    .store
                    .profiles()
                    .ok()
                    .is_some_and(|profiles| profiles.iter().any(|p| p.uid == uid))
                {
                    return;
                }
                let (Some(parent), Some(tabs)) = (weak_parent.upgrade(), weak_tabs.upgrade())
                else {
                    return;
                };
                let save_password = remember.then(|| secret.clone());
                if trace {
                    eprintln!("[rdp-connect] starting session; save_password={remember}");
                }
                connect_saved(&parent, &tabs, state.clone(), &uid, &key, secret).await;
                drop(parent);
                drop(tabs);
                if state.store.secret_id(&uid).ok().as_ref() != Some(&key) {
                    return;
                }
                if let Some(secret) = save_password {
                    if let Err(error) = secrets::store(&key, &secret).await {
                        if let Some(parent) = weak_parent.upgrade() {
                            let alert = adw::AlertDialog::builder()
                                .heading(tr!("Пароль не сохранён", "Password was not saved"))
                                .body(error)
                                .build();
                            alert.add_response("close", tr!("Закрыть", "Close"));
                            alert.present(Some(&parent));
                        }
                    }
                }
                drop(operation);
            });
        });
        prompt.present(Some(&parent));
        focus_password.grab_focus();
    });
}

fn toggle_fullscreen(widget: &impl IsA<gtk::Widget>) {
    if let Some(window) = widget.root().and_downcast::<gtk::Window>() {
        if window.is_fullscreen() {
            window.unfullscreen();
        } else {
            window.fullscreen();
        }
    }
}

pub(crate) const SESSION_TOOLBAR: &str = "rdp-session-toolbar";

fn open(
    tabs: &adw::TabView,
    state: Rc<State>,
    profile: Profile,
    config: Config,
    screen: (u32, display::DisplayOptions),
) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    toolbar.set_widget_name(SESSION_TOOLBAR);
    toolbar.set_margin_start(12);
    toolbar.set_margin_end(12);
    let status = gtk::Label::builder()
        .visible(false)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(18)
        .build();
    toolbar.append(&status);
    let cad = gtk::Button::with_label("Ctrl+Alt+Del");
    cad.set_sensitive(false);
    let capture = gtk::ToggleButton::with_label(tr!("Захват клавиш", "Capture Keyboard"));
    capture.set_tooltip_text(Some(tr!("Системные сочетания — удалённому ПК. Правый Ctrl освобождает клавиатуру. В Wayland требуется поддержка композитора.", "Send system shortcuts to the remote desktop. Right Ctrl releases the keyboard. On Wayland this requires compositor support.")));
    capture.set_focus_on_click(false);
    capture.set_sensitive(false);
    toolbar.append(&capture);
    let fullscreen = gtk::Button::from_icon_name("rdpm-view-fullscreen-symbolic");
    fullscreen.set_tooltip_text(Some(tr!(
        "Полный экран / выход (Ctrl+Shift+F11)",
        "Toggle Full Screen (Ctrl+Shift+F11)"
    )));
    fullscreen.set_focus_on_click(false);
    fullscreen.connect_clicked(toggle_fullscreen);
    toolbar.append(&fullscreen);
    let window_handler = RefCell::new(None::<(glib::WeakRef<gtk::Window>, glib::SignalHandlerId)>);
    let weak_button = fullscreen.downgrade();
    root.connect_root_notify(move |root| {
        if let Some((window, handler)) = window_handler.borrow_mut().take() {
            if let Some(window) = window.upgrade() {
                window.disconnect(handler);
            }
        }
        if let (Some(window), Some(button)) = (
            root.root().and_downcast::<gtk::Window>(),
            weak_button.upgrade(),
        ) {
            let update = |window: &gtk::Window, button: &gtk::Button| {
                let (icon, tooltip) = if window.is_fullscreen() {
                    (
                        "rdpm-view-restore-symbolic",
                        tr!(
                            "Выйти из полного экрана (Ctrl+Shift+F11)",
                            "Exit Full Screen (Ctrl+Shift+F11)"
                        ),
                    )
                } else {
                    (
                        "rdpm-view-fullscreen-symbolic",
                        tr!(
                            "Полный экран (Ctrl+Shift+F11)",
                            "Full Screen (Ctrl+Shift+F11)"
                        ),
                    )
                };
                button.set_icon_name(icon);
                button.set_tooltip_text(Some(tooltip));
            };
            update(&window, &button);
            let weak_button = button.downgrade();
            let handler = window.connect_fullscreened_notify(move |window| {
                if let Some(button) = weak_button.upgrade() {
                    update(window, &button);
                }
            });
            window_handler.replace(Some((window.downgrade(), handler)));
        }
    });

    let fullscreen_keys = gtk::EventControllerKey::new();
    fullscreen_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let fullscreen_down = Rc::new(Cell::new(false));
    let pressed = fullscreen_down.clone();
    fullscreen_keys.connect_key_pressed(move |controller, key, _, modifiers| {
        let chord = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
        if key == gdk::Key::F11 && (pressed.get() || modifiers.contains(chord)) {
            if !pressed.replace(true) {
                if let Some(widget) = controller.widget() {
                    toggle_fullscreen(&widget);
                }
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    fullscreen_keys.connect_key_released(move |_, key, _, _| {
        if key == gdk::Key::F11 {
            fullscreen_down.set(false);
        }
    });
    root.add_controller(fullscreen_keys);

    let text_mode = gtk::CheckButton::with_label(tr!(
        "Текст Unicode по локальной раскладке",
        "Unicode input from the local layout"
    ));
    let keyboard_mode = gtk::Label::new(Some(tr!("Раскладка: сервер", "Layout: Remote")));
    keyboard_mode.add_css_class("dim-label");
    let layout_label = keyboard_mode.clone();
    text_mode.connect_toggled(move |button| {
        keyboard_mode.set_label(if button.is_active() {
            tr!("Раскладка: локальная", "Layout: Local")
        } else {
            tr!("Раскладка: сервер", "Layout: Remote")
        });
    });
    text_mode.set_tooltip_text(Some(tr!("Передача текста по локальной раскладке. Для xrdp оставьте выключенным и переключайте раскладку на удалённом ПК.", "Send text based on the local layout. For xrdp, switch layouts on the remote desktop with this option off.")));
    let options = gtk::MenuButton::builder()
        .icon_name("rdpm-open-menu-symbolic")
        .tooltip_text(tr!("Действия сеанса", "Session Actions"))
        .build();
    let popover = gtk::Popover::new();
    let options_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    options_box.set_margin_top(12);
    options_box.set_margin_bottom(12);
    options_box.set_margin_start(12);
    options_box.set_margin_end(12);
    let move_tab = gtk::Button::with_label(tr!("В отдельное окно", "Move to New Window"));
    move_tab.set_action_name(Some("win.move-tab"));
    for button in [&cad, &move_tab] {
        let menu = popover.downgrade();
        button.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                menu.popdown();
            }
        });
        options_box.append(button);
    }
    crate::monitors::add_picker(&options_box, &options);
    options_box.append(&layout_label);
    options_box.append(&text_mode);
    popover.set_child(Some(&options_box));
    options.set_popover(Some(&popover));
    toolbar.append(&options);
    let disconnect = gtk::Button::with_label(tr!("Отключить", "Disconnect"));
    toolbar.append(&disconnect);
    root.append(&toolbar);
    let picture = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Contain)
        .can_shrink(true)
        .hexpand(true)
        .vexpand(true)
        .focusable(true)
        .can_target(true)
        .sensitive(false)
        .build();
    let scroll = display::canvas(&picture);
    root.append(&scroll);
    let current = Rc::new(Cell::new(screen));
    let change = gtk::Button::with_label(tr!("Экран сеанса…", "Session display…"));
    options_box.insert_child_after(&change, Some(&cad));
    let menu = popover.downgrade();
    let target = picture.downgrade();
    let selection = current.clone();
    change.connect_clicked(move |_| {
        if let Some(menu) = menu.upgrade() {
            menu.popdown();
        }
        if let Some(picture) = target.upgrade() {
            display::edit_session(&picture, selection.clone());
        }
    });
    picture
        .bind_property("sensitive", &change, "sensitive")
        .sync_create()
        .build();
    let page = tabs.append(&root);
    // Older libadwaita can leave an orphaned AdwBin holding the entire
    // session. Wait until TabPage finalization and unparenting have finished.
    // Moving a page between windows keeps the same TabPage alive.
    let content = root.downgrade();
    page.add_weak_ref_notify_local(move || {
        glib::idle_add_local_once(move || {
            let Some(content) = content.upgrade() else {
                return;
            };
            if let Some(bin) = content.parent().and_downcast::<adw::Bin>() {
                if bin.parent().is_none() && bin.child().as_ref() == Some(content.upcast_ref()) {
                    bin.set_child(None::<&gtk::Widget>);
                }
            }
        });
    });
    page.set_title(&profile.name);
    indicate_connection(
        &page,
        ConnectionIndicator::Pending,
        tr!("Подключение…", "Connecting…"),
    );
    tabs.set_selected_page(&page);
    state.replace_session_page(&profile.uid, &page);
    let history = match state.store.history_start(&profile) {
        Ok(id) => Some(id),
        Err(_) => {
            message(
                &status,
                tr!(
                    "Подключение… (историю записать не удалось)",
                    "Connecting… (could not write history)"
                ),
                false,
            );
            None
        }
    };
    let initial_size = (config.width, config.height);
    let initial_layout = (
        config.width as u16,
        config.height as u16,
        config.desktop_scale,
    );
    let capture_preference = Rc::new(Cell::new(state.capture_enabled().get()));
    let preference = capture_preference.clone();
    capture.connect_toggled(move |button| {
        if button.is_sensitive() {
            preference.set(button.is_active());
        }
    });
    let (control, events) = match rdp::start_session(config, state.reconnect_enabled().get()) {
        Ok(session) => session,
        Err(error) => {
            status.set_visible(false);
            indicate_connection(&page, ConnectionIndicator::Failed, &error);
            disconnect.set_sensitive(false);
            if let Some(id) = history {
                let _ = state.store.history_finish(id, &error, 0);
            }
            return;
        }
    };
    let size = Rc::new(Cell::new(initial_size));
    let pending_certificate: Rc<RefCell<Option<adw::AlertDialog>>> = Rc::new(RefCell::new(None));
    let weak_control = std::sync::Arc::downgrade(&control);
    let weak_prompt = Rc::downgrade(&pending_certificate);
    let weak_state = Rc::downgrade(&state);
    state.register_session(
        &root,
        Rc::new(move || {
            if let Some(control) = weak_control.upgrade() {
                control.stop();
            }
            if let Some(prompt) = weak_prompt.upgrade() {
                let alert = prompt.borrow_mut().take();
                if let Some(alert) = alert {
                    alert.close();
                }
            }
            if let (Some(state), Some(id)) = (weak_state.upgrade(), history) {
                let _ = state.store.history_finish(
                    id,
                    tr!("Закрыто пользователем", "Closed by user"),
                    0,
                );
            }
        }),
    );
    rdp_input::attach(
        &picture,
        control.clone(),
        size.clone(),
        &capture,
        &text_mode,
    );
    let clipboard = picture.display().clipboard();
    let weak_sender = std::sync::Arc::downgrade(&control);
    let source_marker = format!("{REMOTE_FILES_MIME}-{}", glib::uuid_string_random());
    let relay = FileRelay {
        generation: Rc::new(Cell::new(0)),
        remote_generation: Rc::new(Cell::new(0)),
        offered: Rc::new(Cell::new(false)),
        sender: weak_sender.clone(),
        marker: source_marker.clone(),
        status: status.downgrade(),
        text_offered: Rc::new(Cell::new(false)),
    };
    let changed = relay.clone();
    let view = picture.downgrade();
    let clipboard_handler = clipboard.connect_changed(move |clipboard| {
        changed.invalidate();
        if let Some(pic) = view.upgrade() {
            changed.offer(clipboard, &pic);
        }
    });
    let focus = relay.clone();
    let clipboard_on_focus = clipboard.clone();
    picture.connect_has_focus_notify(move |picture| focus.offer(&clipboard_on_focus, picture));
    let cancel_transfer = gtk::Button::with_label(tr!("Отменить передачу", "Cancel transfer"));
    cancel_transfer.set_visible(false);
    toolbar.insert_child_after(&cancel_transfer, Some(&status));
    let cancel = relay.clone();
    cancel_transfer.connect_clicked(move |button| {
        cancel.invalidate();
        cancel.offered.set(true);
        button.set_visible(false);
        if let Some(label) = cancel.status.upgrade() {
            message(
                &label,
                tr!("Передача отменена", "Transfer cancelled"),
                false,
            );
        }
    });
    let cancel_transfer = cancel_transfer.downgrade();
    let clipboard_on_close = clipboard.clone();
    let clipboard_handler = RefCell::new(Some(clipboard_handler));
    let closing = relay.clone();
    root.connect_destroy(move |_| {
        closing.clear_remote(&clipboard_on_close);
        if let Some(handler) = clipboard_handler.borrow_mut().take() {
            clipboard_on_close.disconnect(handler);
        }
    });
    options_box.append(&gtk::Label::new(Some(tr!(
        "Переключить раскладку на сервере",
        "Switch the remote keyboard layout"
    ))));
    for (label, codes) in [
        ("Alt+Shift", vec![56, 42]),
        ("Ctrl+Shift", vec![29, 42]),
        ("Win+Space", vec![0x15b, 57]),
    ] {
        let button = gtk::Button::with_label(label);
        button.set_tooltip_text(Some(tr!(
            "Сработает, если это сочетание настроено на удалённом ПК",
            "Requires this shortcut to be configured on the remote desktop"
        )));
        let sender = control.clone();
        let weak_picture = picture.downgrade();
        let weak_popover = popover.downgrade();
        button.connect_clicked(move |_| {
            if let Some(popover) = weak_popover.upgrade() {
                popover.popdown();
            }
            if let Some(picture) = weak_picture.upgrade() {
                picture.grab_focus();
            }
            sender.chord(&codes);
        });
        options_box.append(&button);
    }
    let test_text = gtk::Button::with_label(tr!("Отправить «Привет»", "Send “Hello”"));
    test_text.set_tooltip_text(Some(tr!(
        "Проверка Unicode: заранее откройте текстовый редактор на удалённом ПК",
        "Open a text editor on the remote desktop to test Unicode input"
    )));
    let sender = control.clone();
    let weak_picture = picture.downgrade();
    let weak_popover = popover.downgrade();
    test_text.connect_clicked(move |_| {
        if let Some(popover) = weak_popover.upgrade() {
            popover.popdown();
        }
        if let Some(picture) = weak_picture.upgrade() {
            picture.grab_focus();
        }
        sender.send_text(tr!("Привет", "Hello"));
    });
    options_box.append(&test_text);
    let sender = control.clone();
    let rendering = Rc::new(Cell::new(true));
    let rendering_on_disconnect = rendering.clone();
    let picture_on_disconnect = picture.downgrade();
    let auto_close = state.close_on_disconnect().get();
    let manual_disconnect = Rc::new(Cell::new(false));
    let manual = manual_disconnect.clone();
    disconnect.connect_clicked(move |button| {
        manual.set(true);
        rendering_on_disconnect.set(false);
        if let Some(picture) = picture_on_disconnect.upgrade() {
            picture.set_paintable(None::<&gdk::Paintable>);
            picture.set_sensitive(false);
            if let Some(window) = picture.root().and_downcast::<gtk::Window>() {
                if !auto_close && window.is_fullscreen() {
                    window.unfullscreen();
                }
            }
        }
        sender.stop();
        button.set_sensitive(false);
    });
    let sender = control.clone();
    cad.connect_clicked(move |_| {
        sender.chord(&[29, 56, 0x153]);
    });
    let sender = control.clone();
    let state_on_close = state.clone();
    root.connect_destroy(move |_| {
        sender.stop();
        if let Some(id) = history {
            let _ = state_on_close.store.history_finish(
                id,
                tr!("Закрыто пользователем", "Closed by user"),
                0,
            );
        }
    });
    let weak_root = root.downgrade();
    let weak_picture = picture.downgrade();
    let weak_status = status.downgrade();
    let weak_disconnect = disconnect.downgrade();
    let weak_cad = cad.downgrade();
    let weak_capture = capture.downgrade();
    let weak_page = page.downgrade();

    let session_clipboard = clipboard.clone();

    let rejected_certificate_change = Rc::new(Cell::new(None));
    let frame_control = control.clone();
    let trace_graphics = std::env::var_os("RDP_MANAGER_TRACE_GRAPHICS").is_some();
    let shown = Cell::new(0u64);
    let last_trace = Cell::new(std::time::Instant::now());
    let measured = Cell::new(None);
    let requested = Cell::new(Some(initial_layout));
    let last_view = Cell::new(None);
    let view = scroll.downgrade();
    let changed_at = Cell::new(std::time::Instant::now());
    let rendering_on_tick = rendering.clone();
    picture.add_tick_callback(move |picture, _| {
        if !rendering_on_tick.get() {
            return glib::ControlFlow::Break;
        }
        let Some(view) = view.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let (id, settings) = current.get();
        let local_scale = desktop_scale(&view);
        let effective = settings.for_peer(
            frame_control
                .unix_peer
                .load(std::sync::atomic::Ordering::Acquire),
        );
        let dimensions = effective.dimensions(id, &view, local_scale);
        if dimensions != measured.get() {
            measured.set(dimensions);
            changed_at.set(std::time::Instant::now());
        }
        if let Some((w, h, scale)) = dimensions.filter(|value| {
            Some(*value) != requested.get()
                && changed_at.get().elapsed() >= Duration::from_millis(200)
        }) {
            frame_control.resize(w, h, scale);
            requested.set(dimensions);
        }
        let control = &frame_control;
        if let Some(frame) = control.take_frame() {
            size.set((frame.width, frame.height));
            let bytes = glib::Bytes::from_owned(frame.data);
            let texture = gdk::MemoryTexture::new(
                frame.width as i32,
                frame.height as i32,
                gdk::MemoryFormat::B8g8r8a8Premultiplied,
                &bytes,
                frame.width as usize * 4,
            );
            picture.set_paintable(Some(&texture));
            shown.set(shown.get() + 1);
        }
        let layout = (settings.mode, size.get(), local_scale);
        if last_view.replace(Some(layout)) != Some(layout) {
            display::layout(&view, picture, settings.mode, size.get(), local_scale);
        }
        if trace_graphics && last_trace.get().elapsed() >= Duration::from_secs(3) {
            let elapsed = last_trace.get().elapsed().as_secs_f64();
            let renderer = picture
                .native()
                .and_then(|native| native.renderer())
                .map(|renderer| renderer.type_().name().to_string())
                .unwrap_or_else(|| "unavailable".into());
            eprintln!(
                "[rdp-present] renderer={renderer} texture_updates_per_sec={:.1}",
                shown.get() as f64 / elapsed
            );
            shown.set(0);
            last_trace.set(std::time::Instant::now());
        }
        glib::ControlFlow::Continue
    });
    let last_clipboard_sample = Cell::new(std::time::Instant::now());
    let mut tab_transfer = TabTransfer::default();
    let mut clipboard_progress = rdp::ClipboardProgress::default();
    let mut transfer_started = None;
    let mut transfer_finished = None;
    glib::timeout_add_local(Duration::from_millis(16), move || {
        let (Some(root), Some(picture), Some(status), Some(disconnect), Some(cad), Some(capture)) = (
            weak_root.upgrade(),
            weak_picture.upgrade(),
            weak_status.upgrade(),
            weak_disconnect.upgrade(),
            weak_cad.upgrade(),
            weak_capture.upgrade(),
        ) else {
            control.stop();
            return glib::ControlFlow::Break;
        };
        if last_clipboard_sample.get().elapsed() >= Duration::from_millis(250) {
            last_clipboard_sample.set(std::time::Instant::now());
            let current = control
                .try_clipboard_progress()
                .unwrap_or(clipboard_progress);
            let previous = std::mem::replace(&mut clipboard_progress, current);
            if let Some(btn) = cancel_transfer.upgrade() {
                btn.set_visible(
                    current.started
                        && !current.failed
                        && !current.complete()
                        && picture.is_sensitive(),
                );
            }
            if let Some(page) = weak_page.upgrade() {
                if !current.started || current.total == 0 || !picture.is_sensitive() {
                    transfer_started = None;
                    transfer_finished = None;
                    if tab_transfer.appearance.is_some() {
                        tab_transfer.show(&page, None, tr!("Подключено", "Connected"));
                    }
                } else {
                    if current.generation != previous.generation
                        || !previous.started
                        || current.sent < previous.sent
                    {
                        transfer_started = Some(std::time::Instant::now());
                        transfer_finished = None;
                    }
                    if current.complete() {
                        let finished =
                            transfer_finished.get_or_insert_with(std::time::Instant::now);
                        if finished.elapsed() < Duration::from_secs(2) {
                            tab_transfer.show(
                                &page,
                                Some((100, false)),
                                tr!("Файлы переданы", "Files transferred"),
                            );
                        } else if tab_transfer.appearance.is_some() {
                            tab_transfer.show(&page, None, tr!("Подключено", "Connected"));
                        }
                    } else if current.failed {
                        tab_transfer.show(
                            &page,
                            Some((100, true)),
                            tr!("Ошибка передачи файлов", "File transfer failed"),
                        );
                    } else {
                        let percent = ((100u128 * u128::from(current.sent))
                            / u128::from(current.total))
                            as u32;
                        let sent = current.sent as f64 / 1_048_576.0;
                        let total = current.total as f64 / 1_048_576.0;
                        let elapsed = transfer_started
                            .map_or(0.25, |start| start.elapsed().as_secs_f64().max(0.25));
                        let count = current.count;
                        let detail = tr_format!(
                            "Объектов: {count} · {percent}% · {sent:.2} из {total:.2} МиБ · {:.2} МиБ/с",
                            "{count} items · {percent}% · {sent:.2} of {total:.2} MiB · {:.2} MiB/s",
                            sent / elapsed
                        );
                        tab_transfer.show(&page, Some((percent.clamp(1, 99), false)), &detail);
                    }
                }
            }
        }
        while let Ok(event) = events.try_recv() {
            match event {
                Event::Reconnecting { attempt, total } => {
                    relay.invalidate();
                    relay.clear_remote(&session_clipboard);
                    // Wait for a clipboard change before offering files to a new transport.
                    relay.offered.set(true);
                    picture.set_paintable(None::<&gdk::Paintable>);
                    picture.set_sensitive(false);
                    cad.set_sensitive(false);
                    capture.set_sensitive(false);
                    capture.set_active(false);
                    status.set_visible(false);
                    if let Some(page) = weak_page.upgrade() {
                        tab_transfer.show(&page, None, "");
                        indicate_connection(
                            &page,
                            ConnectionIndicator::Pending,
                            &tr_format!(
                                "Переподключение: {attempt}/{total}",
                                "Reconnecting: {attempt}/{total}"
                            ),
                        );
                    }
                }
                Event::Connected => {
                    status.set_visible(false);
                    if let Some(page) = weak_page.upgrade() {
                        indicate_connection(
                            &page,
                            ConnectionIndicator::Connected,
                            tr!("Подключено", "Connected"),
                        );
                    }
                    picture.set_sensitive(true);
                    cad.set_sensitive(true);
                    picture.grab_focus();
                    capture.set_sensitive(true);
                    capture.set_active(capture_preference.get());
                    rdp_input::sync_locks(&picture, &control);
                    // xrdp can reset the initial toggle state during desktop login.
                    // Read the current keyboard again, never replay a stale value.
                    let view = picture.downgrade();
                    let sender = std::sync::Arc::downgrade(&control);
                    glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                        if let (Some(picture), Some(control)) = (view.upgrade(), sender.upgrade()) {
                            rdp_input::sync_locks(&picture, &control);
                        }
                    });
                    relay.offer(&session_clipboard, &picture);
                    if let Some(id) = history {
                        if state.store.history_connected(id).is_ok()
                            && state.lists.borrow().iter().any(|view| view.frequently())
                        {
                            crate::profiles_ui::refresh(&state);
                        }
                    }
                }
                Event::Clipboard(text) => {
                    relay.receive_text(&session_clipboard, &picture, text);
                }
                Event::ClipboardFiles(paths) => {
                    if !paths.is_empty() && !paths.lines().all(|p| p.starts_with('/')) {
                        let error = match paths.as_str() {
                            "!huge" => tr!(
                                "Сервер не согласовал передачу файлов от 2 ГиБ. Используйте перенаправление диска или общей папки.",
                                "The server did not negotiate clipboard transfers of 2 GiB or more. Use drive or folder redirection."
                            ),
                            "!limit" => clipboard_files::limit_error(),
                            "!fuse" => tr!("Не удалось подключить FUSE. Проверьте доступ к /dev/fuse.","Could not mount FUSE. Check access to /dev/fuse."),
                            _ => clipboard_files::read_error(),
                        };
                        message(&status, error, false);
                        continue;
                    }
                    if paths.is_empty() {
                        relay.clear_remote(&session_clipboard);
                    } else if clipboard_active(&picture) {
                        relay.publish(&session_clipboard, &picture, paths);
                    }
                }
                Event::Certificate(cert, reply) => {
                    let gateway = cert.gateway;
                    let pending = Rc::downgrade(&pending_certificate);
                    let responded = move || {
                        if let Some(dialog) = pending.upgrade() {
                            dialog.borrow_mut().take();
                        }
                    };
                    if cert.changed {
                        let title = if gateway {
                            tr!(
                                "Сертификат RD Gateway изменился",
                                "RD Gateway Certificate Changed"
                            )
                        } else {
                            tr!("Сертификат сервера изменился", "Server Certificate Changed")
                        };
                        let alert = adw::AlertDialog::builder()
                            .heading(title)
                            .body(tr_format!(
                                "{}:{}\nПредыдущий отпечаток: {}\nНовый отпечаток: {}\n\nСверьте новый отпечаток с администратором перед заменой. Доверие к предыдущему сертификату будет заменено.",
                                "{}:{}\nPrevious fingerprint: {}\nNew fingerprint: {}\n\nVerify the new fingerprint with your administrator before replacing the previously trusted certificate.",
                                cert.host, cert.port, cert.old_fingerprint, cert.fingerprint
                            ))
                            .build();
                        alert.add_responses(&[
                            ("cancel", tr!("Отмена", "Cancel")),
                            (
                                "replace",
                                tr!(
                                    "Заменить сертификат и подключиться",
                                    "Replace Certificate and Connect"
                                ),
                            ),
                        ]);
                        alert.set_default_response(Some("cancel"));
                        alert.set_close_response("cancel");
                        alert.set_response_appearance(
                            "replace",
                            adw::ResponseAppearance::Destructive,
                        );
                        let rejected = rejected_certificate_change.clone();
                        alert.connect_response(None, move |_, response| {
                            responded();
                            let replace = response == "replace";
                            rejected.set((!replace).then_some(gateway));
                            let _ = reply.send(if replace {
                                CertificateDecision::Remember
                            } else {
                                CertificateDecision::Reject
                            });
                        });
                        pending_certificate.replace(Some(alert.clone()));
                        alert.present(Some(&root));
                    } else {
                        let title = if gateway {
                            tr!(
                                "Проверьте сертификат RD Gateway",
                                "Verify the RD Gateway Certificate"
                            )
                        } else {
                            tr!(
                                "Проверьте сертификат RDP-сервера",
                                "Verify the RDP Server Certificate"
                            )
                        };
                        let alert = adw::AlertDialog::builder().heading(title)
                        .body(tr_format!("{}:{}\nИмя: {}\nСубъект: {}\nИздатель: {}\nSHA256: {}\n\nСверьте отпечаток с администратором. Разрешить подключение?", "{}:{}\nName: {}\nSubject: {}\nIssuer: {}\nSHA256: {}\n\nVerify the fingerprint with your administrator. Allow the connection?",cert.host,cert.port,cert.common,cert.subject,cert.issuer,cert.fingerprint)).build();
                        alert.add_responses(&[
                            ("cancel", tr!("Отмена", "Cancel")),
                            ("accept", tr!("Подключиться", "Connect")),
                        ]);
                        alert.set_default_response(Some("cancel"));
                        alert.set_close_response("cancel");
                        let remember = gtk::CheckButton::with_label(if gateway {
                            tr!(
                                "Запомнить сертификат шлюза",
                                "Remember this gateway certificate"
                            )
                        } else {
                            tr!(
                                "Запомнить сертификат для этого сервера",
                                "Remember this server certificate"
                            )
                        });
                        alert.set_extra_child(Some(&remember));
                        alert.connect_response(None, move |_, response| {
                            responded();
                            let decision = if response != "accept" {
                                CertificateDecision::Reject
                            } else if remember.is_active() {
                                CertificateDecision::Remember
                            } else {
                                CertificateDecision::Session
                            };
                            let _ = reply.send(decision);
                        });
                        pending_certificate.replace(Some(alert.clone()));
                        alert.present(Some(&root));
                    }
                }
                Event::Ended {
                    code,
                    message: text,
                    cancelled,
                    server_ended,
                } => {
                    relay.invalidate();
                    relay.clear_remote(&session_clipboard);
                    if let Some(btn) = cancel_transfer.upgrade() {
                        btn.set_visible(false);
                    }
                    let pending = pending_certificate.borrow_mut().take();
                    if let Some(alert) = pending {
                        alert.close();
                    }
                    let text = if let Some(gateway) = rejected_certificate_change.get() {
                        if gateway {
                            tr!(
                                "Подключение отклонено: сертификат RD Gateway изменился",
                                "Connection rejected: the RD Gateway certificate changed"
                            )
                        } else {
                            tr!(
                                "Подключение отклонено: сертификат RDP-сервера изменился",
                                "Connection rejected: the RDP server certificate changed"
                            )
                        }
                        .to_string()
                    } else if cancelled {
                        tr!("Отключено пользователем", "Disconnected by user").to_string()
                    } else {
                        text
                    };
                    let ended_normally =
                        cancelled || (code == 0 && text == tr!("Сеанс завершён", "Session ended"));
                    status.set_visible(false);
                    disconnect.set_sensitive(false);
                    cad.set_sensitive(false);
                    capture.set_sensitive(false);
                    capture.set_active(false);
                    rendering.set(false);
                    picture.set_paintable(None::<&gdk::Paintable>);
                    picture.set_sensitive(false);
                    if let Some(page) = weak_page.upgrade() {
                        page.set_title(&tr_format!("{} — завершён", "{} — ended", profile.name));
                        let interrupted = clipboard_progress.started
                            && clipboard_progress.total > 0
                            && !clipboard_progress.complete();
                        tab_transfer.show(&page, interrupted.then_some((100, true)), &text);
                        let indicator = if ended_normally {
                            ConnectionIndicator::Ended
                        } else {
                            ConnectionIndicator::Failed
                        };
                        indicate_connection(&page, indicator, &text);
                    }
                    if let Some(id) = history {
                        let _ = state.store.history_finish(id, &text, code);
                    }
                    if should_close_tab(
                        auto_close,
                        manual_disconnect.get(),
                        server_ended,
                        rejected_certificate_change.get().is_some(),
                    ) {
                        if let Some(page) = weak_page.upgrade() {
                            close_current_tab(&page);
                        }
                    }
                    return glib::ControlFlow::Break;
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

fn should_close_tab(enabled: bool, manual: bool, server_ended: bool, rejected: bool) -> bool {
    enabled && !rejected && (manual || server_ended)
}

fn close_current_tab(page: &adw::TabPage) {
    // The tab may have moved to another window since the connection started.
    if let Some(tabs) = page
        .child()
        .ancestor(adw::TabView::static_type())
        .and_downcast::<adw::TabView>()
    {
        tabs.close_page(page);
    }
}

#[test]
fn close_only_on_explicit_disconnect_or_server_logoff() {
    assert!(should_close_tab(true, true, false, false));
    assert!(should_close_tab(true, false, true, false));
    assert!(!should_close_tab(false, true, true, false));
    assert!(!should_close_tab(true, false, false, false));
    assert!(!should_close_tab(true, false, true, true));
}

pub fn history(parent: &adw::ApplicationWindow, state: Rc<State>) {
    let dialog = adw::Dialog::builder()
        .title(tr!("История подключений", "Connection History"))
        .content_width(700)
        .content_height(600)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.append(&adw::HeaderBar::new());
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.set_valign(gtk::Align::Start);
    list.add_css_class("boxed-list");
    match state.store.history() {
        Ok(entries) if entries.is_empty() => list.append(&gtk::Label::new(Some(tr!(
            "История пока пуста",
            "No connection history yet"
        )))),
        Ok(entries) => {
            for entry in entries {
                let time = glib::DateTime::from_unix_utc(entry.started)
                    .and_then(|time| time.to_local())
                    .and_then(|time| time.format("%d.%m.%Y %H:%M:%S"))
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let outcome = if entry.ended.is_none() {
                    if entry.connected {
                        tr!("Подключено", "Connected")
                    } else {
                        tr!("Подключение…", "Connecting…")
                    }
                } else {
                    &entry.outcome
                };
                let row = adw::ActionRow::builder()
                    .title(&entry.name)
                    .subtitle(tr_format!(
                        "{} · порт {} · {}\n{time} · {outcome}",
                        "{} · port {} · {}\n{time} · {outcome}",
                        entry.host,
                        entry.port,
                        entry.username
                    ))
                    .build();
                row.set_use_markup(false);
                list.append(&row);
            }
        }
        Err(_) => list.append(&gtk::Label::new(Some(tr!(
            "Не удалось прочитать историю",
            "Could not read history"
        )))),
    }
    root.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build(),
    );
    dialog.set_child(Some(&root));
    dialog.present(Some(parent));
}

#[cfg(test)]
#[test]
#[ignore = "Run with a private X11 or Wayland display"]
fn gtk_clipboard_large_uri_stream() {
    use std::{fs, time::Instant};
    adw::init().unwrap();
    let clipboard = gdk::Display::default().unwrap().clipboard();
    let tmp = tempfile::tempdir().unwrap();
    let mut uris = String::new();
    for i in 0..10000 {
        let path = tmp.path().join(format!("{}-{i}", "x".repeat(90)));
        fs::write(&path, []).unwrap();
        uris.push_str(&gtk::gio::File::for_path(path).uri());
        uris.push_str("\r\n");
    }
    assert!(uris.len() > 1024 * 1024);
    let provider = gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(uris));
    clipboard.set_content(Some(&provider)).unwrap();
    let relay = FileRelay {
        generation: Rc::new(Cell::new(0)),
        remote_generation: Rc::new(Cell::new(0)),
        offered: Rc::new(Cell::new(false)),
        sender: std::sync::Weak::new(),
        marker: String::new(),
        status: glib::WeakRef::new(),
        text_offered: Rc::new(Cell::new(false)),
    };
    let ticks = Rc::new(Cell::new(0));
    let count = ticks.clone();
    let timer = glib::timeout_add_local(Duration::from_millis(5), move || {
        count.set(count.get() + 1);
        glib::ControlFlow::Continue
    });
    let start = Instant::now();
    let items = glib::MainContext::default()
        .block_on(relay.prepare(&clipboard, true, 0))
        .unwrap();
    timer.remove();
    assert_eq!(items.len(), 10000);
    eprintln!(
        "GTK 10000 entries {:?}, 5 ms timer ticks {}",
        start.elapsed(),
        ticks.get()
    );
    assert!(ticks.get() > 0);
    relay.invalidate();
    assert!(glib::MainContext::default()
        .block_on(relay.prepare(&clipboard, true, 0))
        .is_err());
    clipboard
        .set_content(None::<&gdk::ContentProvider>)
        .unwrap();
}

#[test]
#[ignore = "Requires a private display and clipboard"]
fn gtk_clipboard_isolation() {
    adw::init().unwrap();
    let wait =
        || glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(150)));
    let clip = gdk::Display::default().unwrap().clipboard();
    let win = gtk::Window::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    win.set_child(Some(&row));
    let session = |i| {
        let pic = gtk::Picture::new();
        pic.set_focusable(true);
        row.append(&pic);
        let ctrl = rdp::Control::test_control();
        let relay = FileRelay {
            generation: Rc::new(Cell::new(0)),
            remote_generation: Rc::new(Cell::new(0)),
            offered: Rc::new(Cell::new(false)),
            sender: std::sync::Arc::downgrade(&ctrl),
            marker: format!("{REMOTE_FILES_MIME}-{i}"),
            status: glib::WeakRef::new(),
            text_offered: Rc::new(Cell::new(false)),
        };
        (pic, ctrl, relay)
    };
    let (a, first, one) = session(1);
    let (b, second, two) = session(2);
    win.present();
    a.grab_focus();
    wait();
    assert!(clipboard_active(&a));
    clip.set_text("local");
    one.offer(&clip, &a);
    two.offer(&clip, &b);
    wait();
    assert_eq!(first.pending_text().as_deref(), Some("local"));
    assert_eq!(second.pending_text(), None);
    two.receive_text(&clip, &b, "background".into());
    assert_eq!(
        glib::MainContext::default()
            .block_on(clip.read_text_future())
            .unwrap()
            .as_deref(),
        Some("local")
    );
    one.invalidate();
    one.receive_text(&clip, &a, "remote".into());
    one.offer(&clip, &a);
    wait();
    assert_eq!(first.pending_text().as_deref(), Some(""));
    b.grab_focus();
    two.offer(&clip, &b);
    wait();
    assert_eq!(second.pending_text().as_deref(), Some("remote"));
    two.invalidate();
    clip.set_text("late");
    two.offer(&clip, &b);
    a.grab_focus();
    wait();
    assert_eq!(second.pending_text().as_deref(), Some(""));
    win.close();
}

#[test]
#[ignore = "Requires an isolated display and loopback RDP fixture"]
fn gtk_disconnect_tabs() {
    adw::init().unwrap();
    let app = adw::Application::builder()
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let state = State::new(crate::store::Store::open(std::path::Path::new(":memory:")).unwrap());
    let fixture = std::path::PathBuf::from(
        std::env::var("RDP_MANAGER_NATIVE_FIXTURE")
            .expect("Run scripts/test-rdp.sh on a private display"),
    );
    assert!(fixture
        .to_string_lossy()
        .starts_with("/tmp/rdp-manager-native."));
    state.updates_enabled().set(false);
    let (window, tabs) = crate::ui::create_window(&app, state.clone());
    let port = std::env::var("RDP_MANAGER_NATIVE_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let wait =
        || glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(100)));
    window.present();
    let other = tabs.append(&gtk::Box::new(gtk::Orientation::Vertical, 0));
    let connect = |port| {
        let config = rdp::tests::fixture_config(port);
        let profile = Profile {
            name: "Test".into(),
            host: config.host.clone(),
            port,
            ..Default::default()
        };
        open(
            &tabs,
            state.clone(),
            profile,
            config,
            (0, Default::default()),
        );
    };
    // Optional long run on the private test display. Measure after each
    // disconnect, at the same point in the GTK lifecycle.
    if let Ok(seconds) = std::env::var("RDPM_GTK_SOAK_SECONDS") {
        let duration = Duration::from_secs(seconds.parse().unwrap());
        let start = std::time::Instant::now();
        let mut cycle = 0;
        state.close_on_disconnect().set(false);
        while start.elapsed() < duration {
            cycle += 1;
            connect(port);
            for _ in 0..100 {
                wait();
                if let Some(alert) = window.visible_dialog().and_downcast::<adw::AlertDialog>() {
                    assert!(alert.has_response("accept"));
                    alert.set_close_response("accept");
                    alert.close();
                }
                if state.store.history().unwrap()[0].connected {
                    break;
                }
            }
            assert!(state.store.history().unwrap()[0].connected);
            let page = tabs.selected_page().unwrap();
            assert_ne!(page, other);
            for _ in 0..3 {
                tabs.set_selected_page(&other);
                wait();
                tabs.set_selected_page(&page);
                wait();
            }
            let weak = page.downgrade();
            let content = page.child().downgrade();
            let image = display::session_picture(page.child().last_child().unwrap())
                .unwrap()
                .downgrade();
            close_current_tab(&page);
            drop(page);
            for _ in 0..30 {
                wait();
                if weak.upgrade().is_none() && state.store.history().unwrap()[0].ended.is_some() {
                    break;
                }
            }
            assert_eq!(tabs.n_pages(), 1);
            assert!(state.store.history().unwrap()[0].ended.is_some());
            for _ in 0..if cycle % 60 == 0 { 100 } else { 10 } {
                wait();
            }
            assert!(content.upgrade().is_none(), "retained session container");
            assert!(image.upgrade().is_none(), "retained session picture");
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let metric = |k: &str| {
                status
                    .lines()
                    .find(|line| line.starts_with(k))
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned()
            };
            eprintln!(
                "SOAK {} {} {} {} {} {} {}",
                start.elapsed().as_secs(),
                cycle,
                metric("VmRSS:"),
                metric("RssAnon:"),
                metric("Threads:"),
                std::fs::read_dir("/proc/self/fd").unwrap().count(),
                weak.upgrade().is_some()
            );
        }
        window.close();
        return;
    }
    for (enabled, logoff) in [(false, false), (true, false), (true, true)] {
        state.reconnect_enabled().set(true);
        state.capture_enabled().set(enabled);
        state.close_on_disconnect().set(enabled);
        connect(port);
        for _ in 0..80 {
            wait();
            if let Some(alert) = window.visible_dialog().and_downcast::<adw::AlertDialog>() {
                assert!(alert.has_response("accept"));
                alert.set_close_response("accept");
                alert.close();
            }
            if state.store.history().unwrap()[0].connected {
                break;
            }
        }
        assert!(state.store.history().unwrap()[0].connected);
        window.fullscreen();
        for _ in 0..5 {
            wait();
        }
        assert!(window.is_fullscreen());
        fn find(w: &gtk::Widget) -> Option<gtk::Button> {
            if w.widget_name() == SESSION_TOOLBAR {
                return w.last_child()?.downcast().ok();
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                if let Some(btn) = find(&c) {
                    return Some(btn);
                }
                child = c.next_sibling();
            }
            None
        }
        if !logoff && std::env::var_os("RDP_MANAGER_TEST_DROP").is_some() {
            let bar = find(window.upcast_ref()).unwrap().parent().unwrap();
            let capture = bar
                .observe_children()
                .iter::<glib::Object>()
                .filter_map(|child| child.ok()?.downcast::<gtk::ToggleButton>().ok())
                .next()
                .unwrap();
            assert_eq!(capture.is_active(), enabled);
            capture.set_active(!enabled);
            let signal = fixture.join("fixture-drop");
            std::fs::File::create_new(&signal).unwrap();
            for _ in 0..50 {
                wait();
                if !capture.is_sensitive() {
                    break;
                }
            }
            assert!(!capture.is_sensitive());
            std::fs::remove_file(signal).unwrap();
            for _ in 0..100 {
                wait();
                if let Some(alert) = window.visible_dialog().and_downcast::<adw::AlertDialog>() {
                    assert!(alert.has_response("accept"));
                    alert.set_close_response("accept");
                    alert.close();
                }
                if capture.is_sensitive() {
                    break;
                }
            }
            assert!(capture.is_sensitive());
            assert_eq!(capture.is_active(), !enabled);
            eprintln!("Restored capture={} after link failure", !enabled);
        }
        if !logoff && std::env::var("RDPM_TEST_DRAG").as_deref() == Ok("isolated") {
            let bar = find(window.upcast_ref())
                .unwrap()
                .ancestor(adw::TabBar::static_type())
                .and_downcast::<adw::TabBar>()
                .unwrap();
            let pin = bar
                .start_action_widget()
                .and_downcast::<gtk::ToggleButton>()
                .unwrap();
            pin.set_active(!enabled);
            crate::monitors::test_drag(window.upcast_ref());
            assert_eq!(pin.is_active(), !enabled);
            assert_eq!(tabs.n_pages(), 2);
            assert!(state.store.history().unwrap()[0].ended.is_none());
        }
        if logoff {
            close_current_tab(&other);
            for _ in 0..4 {
                wait();
            }
            assert_eq!(tabs.n_pages(), 1);
            let path = fixture.join("fixture-logoff");
            std::fs::File::create_new(path).unwrap();
        } else {
            find(window.upcast_ref()).unwrap().emit_clicked();
        }
        for _ in 0..50 {
            wait();
            if state.store.history().unwrap()[0].ended.is_some() {
                break;
            }
        }
        for _ in 0..3 {
            wait();
        }
        assert!(state.store.history().unwrap()[0].ended.is_some());
        if logoff {
            assert_eq!(tabs.n_pages(), 0);
            assert!(!window.is_fullscreen());
        } else if enabled {
            assert_eq!(tabs.n_pages(), 1);
            assert_eq!(tabs.selected_page(), Some(other.clone()));
            assert!(window.is_fullscreen());
        } else {
            assert_eq!(tabs.n_pages(), 2);
            assert!(!window.is_fullscreen());
            close_current_tab(&tabs.selected_page().unwrap());
        }
    }
    let unused = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    connect(unused);
    for _ in 0..25 {
        wait();
        if state.store.history().unwrap()[0].ended.is_some() {
            break;
        }
    }
    assert!(state.store.history().unwrap()[0].ended.is_some());
    assert_eq!(tabs.n_pages(), 1);
    assert!(!state.store.history().unwrap()[0].connected);
    window.close();
}
