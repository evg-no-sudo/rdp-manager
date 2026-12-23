use crate::{
    profiles_ui, secrets, sftp, sftp_ui,
    store::Store,
    sync::{self, db_error, Direction, Item, Pending, Transport},
    transfer::Result,
    ui::State,
    webdav::{Dav, Settings as WebDav},
};
use adw::prelude::*;
use gtk::{gio, glib};
use rusqlite::{params, OptionalExtension};
use std::{collections::BTreeMap, rc::Rc};
use zeroize::Zeroizing;

// Keep existing WebDAV rows readable.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Settings {
    Dav(WebDav),
    Ssh(sftp::Settings),
}

impl Settings {
    fn name(&self) -> &'static str {
        match self {
            Self::Dav(_) => "Nextcloud / WebDAV",
            Self::Ssh(_) => "SFTP / SSH",
        }
    }
    fn show_summary(&self, row: &adw::ActionRow) {
        row.set_title(self.name());
        let address = match self {
            Self::Dav(d) => d.directory.clone(),
            Self::Ssh(s) => format!("{}@{}:{} · {}", s.username, s.host, s.port, s.directory),
        };
        row.set_subtitle(&address);
        row.set_tooltip_text(Some(&address));
    }

    fn source(&self) -> String {
        match self {
            Self::Dav(d) => sync::source(d),
            Self::Ssh(s) => {
                use sha2::{Digest, Sha256};
                format!(
                    "ssh:{:x}",
                    Sha256::digest(format!(
                        "{}\0{}\0{}\0{}",
                        s.host, s.port, s.username, s.directory
                    ))
                )
            }
        }
    }

    fn same_credentials(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ssh(a), Self::Ssh(b)) => a.same_location(b),
            (Self::Dav(a), Self::Dav(b)) => sync::source(a) == sync::source(b),
            _ => false,
        }
    }

    fn has_secret(&self) -> bool {
        match self {
            Self::Dav(_) => true,
            Self::Ssh(s) => s.secret_saved,
        }
    }
}

struct SyncConfig {
    settings: Settings,
    on_start: bool,
    last: i64,
    status: String,
}

impl Store {
    fn sync_config(&self) -> Result<Option<SyncConfig>> {
        let row = self
            .0
            .query_row(
                "SELECT source,on_start,last_run,status FROM sync_config WHERE id=1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(db_error)?;
        let Some((json, on_start, last, status)) = row else {
            return Ok(None);
        };
        let mut settings: Settings = serde_json::from_str(&json).map_err(db_error)?;
        match &mut settings {
            Settings::Dav(d) => {
                WebDav::new(&d.directory, &d.username)?;
                if !glib::uuid_string_is_valid(&d.uid) {
                    return Err(db_error("config"));
                }
            }
            Settings::Ssh(s) => s.validate()?,
        }
        Ok(Some(SyncConfig {
            settings,
            on_start,
            last,
            status,
        }))
    }
    fn configure(&self, settings: &Settings, on_start: bool) -> Result<()> {
        self.0
            .execute(
                "INSERT OR REPLACE INTO sync_config(id,source,on_start) VALUES(1,?1,?2)",
                params![serde_json::to_string(settings).map_err(db_error)?, on_start],
            )
            .map_err(db_error)?;
        Ok(())
    }
    fn reset_sync(&self, settings: &Settings) -> Result<()> {
        let tx = self.0.unchecked_transaction().map_err(db_error)?;
        let current = self.sync_config()?.ok_or_else(busy)?;
        if current.settings.source() != settings.source()
            || key(&current.settings, "master") != key(settings, "master")
        {
            return Err(busy());
        }
        tx.execute(
            "DELETE FROM sync_baselines WHERE source=?1",
            [settings.source()],
        )
        .map_err(db_error)?;
        tx.execute("DELETE FROM sync_config WHERE id=1", [])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }
    fn record_sync(&self, status: &str) {
        if let Err(e) = self.0.execute(
            "UPDATE sync_config SET last_run=unixepoch(),status=?1 WHERE id=1",
            [status],
        ) {
            eprintln!("[sync] {e}");
        }
    }
}

fn key(settings: &Settings, kind: &str) -> String {
    match settings {
        Settings::Dav(d) => format!("sync:{}:{}:{kind}", d.uid, settings.source()),
        Settings::Ssh(s) => format!(
            "sync:{}:{}:{:?}:{}:{kind}",
            s.uid,
            settings.source(),
            s.auth,
            s.key_file
        ),
    }
}
async fn forget(settings: &Settings) -> Result<()> {
    for kind in ["master", "app"] {
        let id = key(settings, kind);
        match settings {
            Settings::Dav(_) => secrets::clear_webdav(&id).await?,
            Settings::Ssh(_) => secrets::clear_sftp(&id).await?,
        }
    }
    Ok(())
}
async fn save_secret(settings: &Settings, kind: &str, value: &str) -> Result<()> {
    let id = key(settings, kind);
    match settings {
        Settings::Dav(_) => secrets::store_webdav(&id, value).await?,
        Settings::Ssh(_) => secrets::store_sftp(&id, value).await?,
    }
    Ok(())
}
async fn credentials(settings: &Settings, kind: &str) -> Result<Zeroizing<String>> {
    if kind == "app" && !settings.has_secret() {
        return Ok(Zeroizing::new(String::new()));
    }
    let id = key(settings, kind);
    match settings {
        Settings::Dav(_) => secrets::lookup_webdav(&id).await?,
        Settings::Ssh(_) => secrets::lookup_sftp(&id).await?,
    }
    .ok_or_else(|| {
        tr!(
            "Введите пароли для синхронизации.",
            "Enter your sync passwords."
        )
        .into()
    })
}

fn busy() -> String {
    tr!(
        "Синхронизация уже выполняется.",
        "Sync already in progress."
    )
    .into()
}
fn interrupted() -> String {
    tr!("Синхронизация прервана.", "Sync interrupted.").into()
}
async fn prepare(
    store: &Store,
    parent: Option<&adw::Dialog>,
    settings: Settings,
    token: Zeroizing<String>,
    master: Zeroizing<String>,
) -> Result<Pending> {
    if master.chars().count() < 12 || master.len() > 1024 || token == master {
        return Err(tr!(
            "Задайте отдельный мастер-пароль от 12 символов до 1024 байт.",
            "Choose a separate master password of at least 12 characters and at most 1024 bytes."
        )
        .into());
    }
    let local = store.sync_local(&settings.source())?;
    let transport = match settings {
        Settings::Dav(d) => gio::spawn_blocking(move || Dav::new(d, token).map(Transport::WebDav))
            .await
            .map_err(|_| interrupted())??,
        Settings::Ssh(s) => {
            let pinned = store.sftp_host_key(&s.host, s.port).map_err(db_error)?;
            let connect = |pin| {
                let s = s.clone();
                let secret = token.clone();
                gio::spawn_blocking(move || sftp::Remote::connect(s, secret, pin))
            };
            let remote = match connect(pinned).await.map_err(|_| interrupted())? {
                Ok(remote) => remote,
                Err(sftp::Failure::UnknownHost(identity)) => {
                    let Some(parent) = parent else {
                        return Err(sftp::Failure::UnknownHost(identity).into());
                    };
                    let alert = sftp_ui::trust_dialog(&identity);
                    if alert.choose_future(parent).await != "trust" {
                        return Err(
                            tr!("Ключ SSH не подтверждён.", "SSH host key not confirmed.").into(),
                        );
                    }
                    store
                        .trust_sftp_host(&identity.host, identity.port, &identity.key)
                        .map_err(db_error)?;
                    connect(Some(identity.key))
                        .await
                        .map_err(|_| interrupted())??
                }
                Err(e) => return Err(e.into()),
            };
            Transport::Sftp(remote)
        }
    };
    gio::spawn_blocking(move || Pending::prepare(local, transport, master))
        .await
        .map_err(|_| interrupted())?
}

async fn apply(
    state: &Rc<State>,
    pending: Pending,
    choices: BTreeMap<String, bool>,
) -> Result<String> {
    pending.check(&state.store)?;
    let count = pending.plan.changes().len();
    let result = gio::spawn_blocking(move || pending.publish(choices))
        .await
        .map_err(|_| interrupted())??;
    result.commit(&state.store)?;
    if count > 0 {
        profiles_ui::refresh(state);
    }
    let mut deferred = false;
    for uid in state.store.pending_secret_cleanup()? {
        let Some(_lock) = state.operation(&uid) else {
            deferred = true;
            continue;
        };
        let rdp = secrets::clear(&uid).await;
        let gateway = secrets::clear_gateway(&uid).await;
        if rdp.is_err() || gateway.is_err() {
            deferred = true;
            break;
        }
        state.store.finish_secret_cleanup(&uid)?;
    }
    if deferred {
        return Ok(tr!("Синхронизация завершена. Повторим удаление оставшихся паролей при следующей синхронизации.", "Sync complete. Remaining passwords will be removed on the next sync attempt.").into());
    }
    if count == 0 {
        return Ok(tr!(
            "Синхронизация завершена. Изменений нет.",
            "Sync complete. No changes."
        )
        .into());
    }
    Ok(tr_format!(
        "Синхронизация завершена. Изменений: {count}.",
        "Sync complete. Changes: {count}."
    ))
}

pub fn start(state: &Rc<State>) {
    let Ok(Some(config)) = state.store.sync_config() else {
        return;
    };
    if !config.on_start {
        return;
    }
    let state = state.clone();
    let Some(lock) = state.operation("profile-sync") else {
        return;
    };
    glib::MainContext::default().spawn_local(async move {
        let _lock = lock;
        let result = async {
            let settings = config.settings;
            let token = credentials(&settings, "app").await?;
            let master = credentials(&settings, "master").await?;
            let pending = prepare(&state.store, None, settings, token, master).await?;
            if pending.plan.missing() {
                return Err(tr!("Файл синхронизации не найден. Запустите синхронизацию вручную для восстановления.", "Sync file missing. Run sync manually to recover.").into());
            }
            if pending.plan.needs_review() {
                return Err(tr!(
                    "Требуется просмотр изменений в меню синхронизации.",
                    "Review changes in the sync menu."
                )
                .to_owned());
            }
            apply(&state, pending, BTreeMap::new()).await
        }
        .await;
        state.store.record_sync(&result.unwrap_or_else(|e| e));
    });
}
fn label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.)
        .build()
}
fn describe(value: Option<&Item>) -> String {
    let Some(v) = value else {
        return tr!("Нет профиля", "Absent").into();
    };
    let p = &v.profile;
    let mut line = format!(
        "{} / {} · {}:{} · {}{}{}",
        p.folder
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(tr!("Без папки", "Ungrouped")),
        p.name,
        p.host,
        p.port,
        p.domain,
        if p.domain.is_empty() { "" } else { "\\" },
        p.username
    );
    if !v.gateway_host.is_empty() {
        line.push_str(&format!(
            " · RD Gateway {}:{} {}",
            v.gateway_host, v.gateway_port, v.gateway_username
        ));
    }
    line.push_str(&tr_format!(
        " · звук {} · {} · {} · {}",
        " · sound {} · {} · {} · {}",
        if v.audio_playback {
            tr!("вкл", "on")
        } else {
            tr!("выкл", "off")
        },
        if v.keyboard_layout == 0x419 {
            "RU"
        } else {
            "US"
        },
        match v.quality {
            1 => tr!("Чёткость", "Sharpness"),
            2 => "H.264 CPU",
            3 => tr!("Без потерь", "Lossless"),
            4 => "AVC444",
            _ => tr!("Автографика", "Auto graphics"),
        },
        v.display.summary(v.resolution)
    ));
    line
}

async fn review(parent: &adw::Dialog, pending: &Pending) -> Result<Option<BTreeMap<String, bool>>> {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let mut conflicts = Vec::new();
    let linked = pending.plan.linked();
    let skipped = pending.plan.skipped();
    let duplicates = pending.plan.existing_duplicates();
    if linked > 0 {
        content.append(&label(&tr_format!("Совпадений с разными UUID: {linked}. Свяжем их без копирования. Локальные пароли и история сохранятся.", "Matching profiles with different IDs: {linked}. They will be linked without copying. Local passwords and history will be preserved.")));
    }
    if skipped > 0 {
        content.append(&label(&tr_format!("Лишних копий в облаке: {skipped}. Они останутся в облаке, но не будут добавлены на этот ПК.", "Extra copies in the cloud: {skipped}. They will stay in the cloud without being added to this PC.")));
    }
    if duplicates > 0 {
        content.append(&label(&tr_format!("Повторяющихся профилей на этом ПК: {duplicates}. Автоматически они не удаляются.", "Duplicate profiles already on this PC: {duplicates}. They will not be removed automatically.")));
    }
    let changes = pending.plan.changes();
    for change in &changes {
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let title = match change.direction {
            Direction::Upload if change.local.is_none() => {
                tr!("Удалить в облаке", "Delete in cloud")
            }
            Direction::Download if change.remote.is_none() => {
                tr!("Удалить на этом ПК", "Delete on this PC")
            }
            Direction::Upload if change.remote.is_none() => {
                tr!("Добавить в облако", "Add to cloud")
            }
            Direction::Download if change.local.is_none() => {
                tr!("Добавить на этот ПК", "Add to this PC")
            }
            Direction::Upload => tr!("Обновить в облаке", "Update in cloud"),
            Direction::Download => tr!("Обновить на этом ПК", "Update on this PC"),
            Direction::Conflict => tr!("Конфликт", "Conflict"),
        };
        let heading = label(title);
        heading.add_css_class("heading");
        content.append(&heading);
        if change.direction == Direction::Conflict {
            if let Some(item) = change.previous {
                content.append(&label(&tr_format!(
                    "Было: {}",
                    "Previous: {}",
                    describe(Some(item))
                )))
            }
        }
        content.append(&label(&tr_format!(
            "На ПК: {}",
            "Local: {}",
            describe(change.local)
        )));
        content.append(&label(&tr_format!(
            "В облаке: {}",
            "Cloud: {}",
            describe(change.remote)
        )));
        if change.direction == Direction::Conflict {
            let select = gtk::DropDown::from_strings(&[
                tr!("Выберите версию…", "Choose a version…"),
                if change.local.is_some() {
                    tr!("Оставить локальную", "Keep local")
                } else {
                    tr!("Удалить везде", "Delete everywhere")
                },
                if change.remote.is_some() {
                    tr!("Оставить облачную", "Keep cloud")
                } else {
                    tr!("Удалить везде", "Delete everywhere")
                },
            ]);
            content.append(&select);
            conflicts.push((change.uid.to_string(), select));
        }
    }
    if changes.is_empty() && linked == 0 && skipped == 0 {
        content.append(&label(if pending.plan.initial() {
            tr!("Создать связь с этим хранилищем.", "Link this storage.")
        } else {
            tr!("Изменений нет.", "No changes.")
        }));
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(220)
        .child(&content)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(tr!("Проверка изменений", "Review changes"))
        .body(tr!(
            "Проверьте адреса и логины. Пароли на этом ПК не меняются.",
            "Check addresses and logins. Local passwords are unchanged."
        ))
        .extra_child(&scroll)
        .build();
    dialog.add_responses(&[
        ("cancel", tr!("Отмена", "Cancel")),
        ("apply", tr!("Применить", "Apply")),
    ]);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("cancel"));
    dialog.set_response_enabled("apply", conflicts.is_empty());
    let conflicts = Rc::new(conflicts);
    for (_, select) in conflicts.iter() {
        let weak = Rc::downgrade(&conflicts);
        let dlg = dialog.downgrade();
        select.connect_selected_notify(move |_| {
            if let (Some(c), Some(d)) = (weak.upgrade(), dlg.upgrade()) {
                d.set_response_enabled("apply", c.iter().all(|(_, s)| s.selected() != 0))
            }
        });
    }
    if dialog.choose_future(parent).await != "apply" {
        return Ok(None);
    }
    Ok(Some(
        conflicts
            .iter()
            .map(|(uid, s)| (uid.clone(), s.selected() == 1))
            .collect(),
    ))
}

enum Action {
    Sync,
    Disable,
    Reset,
}
struct Form {
    backend: gtk::DropDown,
    ssh: sftp_ui::SshFields,
    state: Rc<State>,
    dialog: glib::WeakRef<adw::Dialog>,
    root: glib::WeakRef<gtk::Box>,
    directory: adw::EntryRow,
    user: adw::EntryRow,
    token: adw::PasswordEntryRow,
    master: adw::PasswordEntryRow,
    repeat: adw::PasswordEntryRow,
    startup: adw::SwitchRow,
    details: gtk::Box,
    summary: adw::ActionRow,
    edit: gtk::Button,
    reset: gtk::Button,
    status: gtk::Label,
}

struct FolderPicker {
    dialog: glib::WeakRef<adw::AlertDialog>,
    folders: gtk::ListBox,
    create: gtk::Button,
    path: gtk::Label,
    root: reqwest::Url,
    selected: std::cell::RefCell<Option<reqwest::Url>>,
    settings: WebDav,
    token: Zeroizing<String>,
}

impl FolderPicker {
    fn open(self: &Rc<Self>, url: reqwest::Url) {
        let Some(dialog) = self.dialog.upgrade() else {
            return;
        };
        dialog.set_response_enabled("select", false);
        self.create.set_sensitive(false);
        self.folders.set_sensitive(false);
        let previous_path = self.path.text();
        self.path
            .set_text(tr!("Загрузка папок…", "Loading folders…"));
        let mut settings = self.settings.clone();
        settings.directory = url.to_string();
        let token = self.token.clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || Dav::new(settings, token)?.folders())
                .await
                .unwrap_or_else(|_| Err(interrupted()));
            let Some(picker) = weak.upgrade() else { return };
            let Some(dialog) = picker.dialog.upgrade() else {
                return;
            };
            picker.folders.set_sensitive(true);
            match result {
                Err(error) => {
                    if picker.selected.borrow().is_some() {
                        picker.path.set_text(&previous_path);
                        picker.create.set_sensitive(true);
                        dialog.set_response_enabled("select", true);
                        let notice = adw::AlertDialog::builder()
                            .heading(tr!("Не удалось открыть папку", "Could not open folder"))
                            .body(error)
                            .build();
                        notice.add_response("ok", tr!("Закрыть", "Close"));
                        notice.present(Some(&dialog));
                    } else {
                        picker.path.set_lines(-1);
                        picker.path.set_ellipsize(gtk::pango::EllipsizeMode::None);
                        picker.path.set_text(&error);
                        picker.path.add_css_class("error");
                    }
                }
                Ok(children) => {
                    picker.create.set_sensitive(true);
                    picker.path.remove_css_class("error");
                    let relative = url
                        .path()
                        .strip_prefix(picker.root.path())
                        .unwrap_or(url.path());
                    picker.path.set_text(&format!(
                        "/{}",
                        percent_encoding::percent_decode_str(relative).decode_utf8_lossy()
                    ));
                    picker.folders.remove_all();
                    if url != picker.root {
                        let mut parent = url.clone();
                        parent
                            .path_segments_mut()
                            .unwrap()
                            .pop_if_empty()
                            .pop()
                            .push("");
                        picker.row(
                            tr!("На уровень выше", "Parent folder"),
                            "go-up-symbolic",
                            parent,
                        );
                    }
                    if children.is_empty() {
                        picker
                            .folders
                            .append(&label(tr!("Нет вложенных папок", "No subfolders")));
                    }
                    for (name, child) in children {
                        picker.row(&name, "rdpm-folder-symbolic", child);
                    }
                    *picker.selected.borrow_mut() = Some(url);
                    dialog.set_response_enabled("select", true);
                }
            }
        });
    }

    async fn new_folder(self: Rc<Self>) {
        let Some(parent) = self.dialog.upgrade() else {
            return;
        };
        let Some(url) = self.selected.borrow().clone() else {
            return;
        };
        let name = gtk::Entry::builder()
            .placeholder_text(tr!("Имя папки", "Folder name"))
            .activates_default(true)
            .build();
        let dialog = adw::AlertDialog::builder()
            .heading(tr!("Новая папка", "New folder"))
            .extra_child(&name)
            .build();
        dialog.add_responses(&[
            ("cancel", tr!("Отмена", "Cancel")),
            ("create", tr!("Создать", "Create")),
        ]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("create"));
        if dialog.choose_future(&parent).await != "create" {
            return;
        }
        let mut settings = self.settings.clone();
        settings.directory = url.to_string();
        let token = self.token.clone();
        let name = name.text().to_string();
        self.create.set_sensitive(false);
        self.folders.set_sensitive(false);
        parent.set_response_enabled("select", false);

        let result = gio::spawn_blocking(move || Dav::new(settings, token)?.create_folder(&name))
            .await
            .unwrap_or_else(|_| Err(interrupted()));
        if !parent.is_visible() {
            return;
        }
        match result {
            Ok(child) => self.open(child),
            Err(error) => {
                self.create.set_sensitive(true);
                self.folders.set_sensitive(true);
                parent.set_response_enabled("select", true);
                let notice = adw::AlertDialog::builder()
                    .heading(tr!("Не удалось создать папку", "Could not create folder"))
                    .body(error)
                    .build();
                notice.add_response("ok", tr!("Закрыть", "Close"));
                notice.present(Some(&parent));
            }
        }
    }

    fn row(self: &Rc<Self>, name: &str, icon: &str, url: reqwest::Url) {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(name)
            .activatable(true)
            .build();
        row.add_prefix(&gtk::Image::from_icon_name(icon));
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let weak = Rc::downgrade(self);
        row.connect_activated(move |_| {
            if let Some(picker) = weak.upgrade() {
                picker.open(url.clone());
            }
        });
        self.folders.append(&row);
    }
}

impl Form {
    async fn browse(&self, parent: &adw::Dialog) -> Result<()> {
        let settings = WebDav::new(&self.directory.text(), &self.user.text())?;
        let root = settings.browse_root()?;
        let mut token = Zeroizing::new(self.token.text().to_string());
        if token.is_empty() {
            if let Some(old) = self.state.store.sync_config()?.filter(|s| {
                s.on_start
                    && s.settings
                        .same_credentials(&Settings::Dav(settings.clone()))
            }) {
                token = credentials(&old.settings, "app").await?;
            } else if let Some(old) =
                WebDav::load()?.filter(|d| sync::source(d) == sync::source(&settings))
            {
                if let Some(saved) = secrets::lookup_webdav(&old.uid).await? {
                    token = saved;
                }
            }
        }
        if token.is_empty() {
            return Err(tr!(
                "Введите пароль приложения WebDAV.",
                "Enter the WebDAV app password."
            )
            .into());
        }
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let path = label("");
        path.set_selectable(false);
        path.set_lines(3);
        path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        content.append(&path);
        let folders = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        content.append(
            &gtk::ScrolledWindow::builder()
                .min_content_height(250)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&folders)
                .build(),
        );
        let create = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("rdpm-folder-new-symbolic")
                    .label(tr!("Новая папка…", "New folder…"))
                    .build(),
            )
            .build();
        content.append(&create);
        let dialog = adw::AlertDialog::builder()
            .heading(tr!("Папка синхронизации", "Sync folder"))
            .extra_child(&content)
            .build();
        dialog.add_responses(&[
            ("cancel", tr!("Отмена", "Cancel")),
            ("select", tr!("Выбрать эту папку", "Select this folder")),
        ]);
        dialog.set_close_response("cancel");
        let picker = Rc::new(FolderPicker {
            dialog: dialog.downgrade(),
            folders,
            create: create.clone(),
            path,
            root: root.clone(),
            selected: Default::default(),
            settings,
            token,
        });
        let weak = Rc::downgrade(&picker);
        create.connect_clicked(move |_| {
            if let Some(picker) = weak.upgrade() {
                glib::MainContext::default().spawn_local(picker.new_folder());
            }
        });
        picker.open(root);
        if dialog.choose_future(parent).await == "select" {
            if let Some(url) = picker.selected.borrow().as_ref() {
                self.directory.set_text(url.as_str());
            }
        }
        Ok(())
    }

    fn choose_folder(self: Rc<Self>) {
        let (Some(dialog), Some(root)) = (self.dialog.upgrade(), self.root.upgrade()) else {
            return;
        };
        self.status.remove_css_class("error");
        self.status.set_text("");
        root.set_sensitive(false);
        glib::MainContext::default().spawn_local(async move {
            if let Err(message) = self.browse(&dialog).await {
                self.status.set_text(&message);
                self.status.add_css_class("error");
            }
            root.set_sensitive(true);
        });
    }
}

impl Form {
    async fn run(&self, parent: &adw::Dialog, disable: bool) -> Result<String> {
        let state = &self.state;
        let _lock = state.operation("profile-sync").ok_or_else(busy)?;
        let old = state.store.sync_config()?;
        if disable {
            if let Some(old) = old {
                state.store.configure(&old.settings, false)?;
                forget(&old.settings).await?;
            }
            return Ok(tr!("Автосинхронизация выключена.", "Automatic sync disabled.").into());
        }
        let (mut settings, mut token) = if self.backend.selected() == 1 {
            (Settings::Ssh(self.ssh.settings()?), self.ssh.secret())
        } else {
            (
                Settings::Dav(WebDav::new(&self.directory.text(), &self.user.text())?),
                Zeroizing::new(self.token.text().to_string()),
            )
        };
        let empty_token = token.is_empty();
        let same = old
            .as_ref()
            .filter(|s| s.on_start && s.settings.same_credentials(&settings));
        let mut master = Zeroizing::new(self.master.text().to_string());
        if let Some(current) = same {
            if token.is_empty() {
                token = credentials(&current.settings, "app").await?;
            }
            if master.is_empty() {
                master = credentials(&current.settings, "master").await?;
            }
        }
        if token.is_empty() && same.is_none() {
            match &settings {
                Settings::Dav(d) => {
                    if let Ok(Some(existing)) = WebDav::load() {
                        if sync::source(&existing) == sync::source(d) {
                            if let Some(saved) = secrets::lookup_webdav(&existing.uid).await? {
                                token = saved;
                            }
                        }
                    }
                }
                Settings::Ssh(s) => {
                    if let Ok(Some(existing)) = sftp::Settings::load() {
                        if existing.secret_saved && existing.same_login(s) {
                            if let Some(saved) = secrets::lookup_sftp(&existing.uid).await? {
                                token = saved;
                            }
                        }
                    }
                }
            }
        }
        if let Settings::Ssh(s) = &mut settings {
            s.secret_saved = self.startup.is_active() && !token.is_empty();
        }
        if !self.master.text().is_empty() && master.as_str() != self.repeat.text().as_str() {
            return Err(tr!(
                "Мастер-пароли не совпадают.",
                "Master passwords do not match."
            )
            .into());
        }
        let on_start = self.startup.is_active();
        let mut pending = prepare(
            &state.store,
            Some(parent),
            settings.clone(),
            token.clone(),
            master.clone(),
        )
        .await?;
        if pending.plan.missing() {
            let count = pending.plan.profile_count();
            let address = match &settings {
                Settings::Dav(d) => d.directory.clone(),
                Settings::Ssh(s) => format!("{} · {}", s.host, s.directory),
            };
            let dialog=adw::AlertDialog::builder()
                .heading(tr!("Файл синхронизации не найден", "Sync file not found"))
                .body(tr_format!("{address}\n\nПосле проверки клиент сохранит резервную копию базы и создаст файл из всех подключений этого ПК ({count}), включая дубли. На других устройствах потребуется сбросить синхронизацию и подключиться заново.",
                "{address}\n\nAfter review, the app will back up the database and create a file from all profiles on this computer ({count}), including duplicates. Reset sync and reconnect on other devices."))
                .build();
            dialog.add_responses(&[
                ("cancel", tr!("Отмена", "Cancel")),
                (
                    "folder",
                    if matches!(settings, Settings::Dav(_)) {
                        tr!("Выбрать другую папку…", "Choose another folder…")
                    } else {
                        tr!("Изменить путь…", "Change path…")
                    },
                ),
                ("create", tr!("Создать заново…", "Recreate…")),
            ]);
            dialog.set_close_response("cancel");
            dialog.set_default_response(Some("cancel"));
            match dialog.choose_future(parent).await.as_str() {
                "create" => (),
                "folder" => {
                    self.expand();
                    if matches!(settings, Settings::Dav(_)) {
                        self.browse(parent).await?;
                    }
                    return Ok(tr!(
                        "Проверьте путь и запустите синхронизацию вручную.",
                        "Check the path and run sync manually."
                    )
                    .into());
                }
                _ => return Ok(tr!("Синхронизация отменена.", "Sync canceled.").into()),
            }
        }
        let choices = if !self.details.is_visible()
            && same.is_some()
            && !pending.plan.needs_review()
            && pending.plan.existing_duplicates() == 0
            && pending.plan.changes().is_empty()
        {
            BTreeMap::new()
        } else {
            let Some(choices) = review(parent, &pending).await? else {
                return Ok(tr!("Синхронизация отменена.", "Sync canceled.").into());
            };
            choices
        };
        let backup = if pending.plan.missing() {
            Some(pending.back_up_before_recovery(&state.store)?)
        } else {
            None
        };
        let mut result = apply(state, pending, choices).await?;
        if let Some(path) = backup {
            let path = path.display();
            result = tr_format!(
                "{result} Резервная копия базы — {path}",
                "{result} Database backup — {path}"
            );
        }
        if on_start && same.is_some() && empty_token && self.master.text().is_empty() {
            state.store.record_sync(&result);
            self.repeat.set_text("");
            self.collapse(&settings);
            return Ok(result);
        }
        if on_start {
            // Rotate the local keyring identifiers only after a successful exchange.
            let saved = async {
                if settings.has_secret() {
                    save_secret(&settings, "app", &token).await?;
                }
                save_secret(&settings, "master", &master).await?;
                state.store.configure(&settings, on_start)
            }
            .await;
            if let Err(e) = saved {
                let _ = forget(&settings).await;
                return Err(tr_format!(
                    "{result} Не удалось сохранить настройки: {e}",
                    "{result} Could not save sync settings: {e}"
                ));
            }
        } else {
            state.store.configure(&settings, false)?;
        }
        state.store.record_sync(&result);
        self.ssh.clear();
        self.token.set_text("");
        self.master.set_text("");
        self.repeat.set_text("");
        self.collapse(&settings);
        if let Some(previous) = old.filter(|s| s.on_start) {
            forget(&previous.settings).await?;
        }
        Ok(result)
    }

    fn collapse(&self, settings: &Settings) {
        settings.show_summary(&self.summary);
        self.details.set_visible(false);
        self.summary.set_visible(true);
        self.edit.set_visible(true);
        self.reset.set_visible(true);
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_content_height(320);
        }
    }

    fn expand(&self) {
        self.details.set_visible(true);
        self.summary.set_visible(false);
        self.edit.set_visible(false);
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.set_content_height(680);
        }
    }

    async fn unlink(&self, parent: &adw::Dialog) -> Result<String> {
        let _lock = self.state.operation("profile-sync").ok_or_else(busy)?;
        let old = self.state.store.sync_config()?.ok_or_else(busy)?;
        let prompt=adw::AlertDialog::builder().heading(tr!("Сбросить синхронизацию?","Reset sync?"))
            .body(tr!("Этот ПК забудет настройки и пароли синхронизации для текущего хранилища. Подключения, пароли RDP, история и файлы на сервере сохранятся.","This computer will forget sync settings and credentials for the current storage. Profiles, RDP passwords, history and server files will be kept.")).build();
        prompt.add_responses(&[
            ("cancel", tr!("Отмена", "Cancel")),
            ("reset", tr!("Сбросить", "Reset")),
        ]);
        prompt.set_default_response(Some("cancel"));
        prompt.set_close_response("cancel");
        prompt.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        if prompt.choose_future(parent).await != "reset" {
            return Ok(String::new());
        }
        self.state.store.reset_sync(&old.settings)?;
        self.reset.set_visible(false);
        self.startup.set_active(false);
        self.ssh.clear();
        self.token.set_text("");
        self.master.set_text("");
        self.repeat.set_text("");
        if old.on_start && forget(&old.settings).await.is_err() {
            return Err(tr!("Синхронизация сброшена. Не удалось удалить пароли синхронизации из Secret Service.","Sync reset. Could not clear sync credentials from Secret Service.").into());
        }
        Ok(tr!(
            "Синхронизация сброшена на этом ПК.",
            "Sync reset on this computer."
        )
        .into())
    }

    fn launch(self: Rc<Self>, action: Action) {
        let (Some(dialog), Some(root)) = (self.dialog.upgrade(), self.root.upgrade()) else {
            return;
        };
        root.set_sensitive(false);
        dialog.set_can_close(false);
        self.status.remove_css_class("error");
        self.status
            .set_text(tr!("Проверяем настройки…", "Checking settings…"));
        glib::MainContext::default().spawn_local(async move {
            let disable = matches!(action, Action::Disable);
            let result = match action {
                Action::Reset => self.unlink(&dialog).await,
                _ => self.run(&dialog, disable).await,
            };
            match result {
                Ok(message) => self.status.set_text(&message),
                Err(message) => {
                    self.status.set_text(&message);
                    self.status.add_css_class("error");
                }
            }
            if let Ok(Some(c)) = self.state.store.sync_config() {
                if !self.details.is_visible() || disable {
                    self.startup.set_active(c.on_start);
                }
            }
            root.set_sensitive(true);
            dialog.set_can_close(true);
        });
    }
}

pub fn summary(store: &Store) -> String {
    match store.sync_config() {
        Ok(Some(c)) => c.settings.name().into(),
        Ok(None) => tr!("Не настроена", "Not configured").into(),
        Err(e) => e,
    }
}
pub fn show(parent: &adw::ApplicationWindow, state: Rc<State>) {
    present(parent, state);
}

pub fn present(parent: &adw::ApplicationWindow, state: Rc<State>) -> adw::Dialog {
    let dialog = adw::Dialog::builder()
        .title(tr!("Синхронизация подключений", "Profile Sync"))
        .content_width(590)
        .content_height(680)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.set_margin_bottom(16);
    body.set_margin_top(8);
    let status = label("");
    let sync_config = match state.store.sync_config() {
        Ok(s) => s,
        Err(e) => {
            status.set_text(&e);
            None
        }
    };
    let mut initial = WebDav::load().ok().flatten();
    let mut ssh_config = sftp::Settings::load().ok().flatten();
    let backend = gtk::DropDown::from_strings(&["Nextcloud / WebDAV", "SFTP / SSH"]);
    if let Some(c) = &sync_config {
        match &c.settings {
            Settings::Dav(d) => initial = Some(d.clone()),
            Settings::Ssh(s) => {
                ssh_config = Some(s.clone());
                backend.set_selected(1);
            }
        }
    }
    let details = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let summary = adw::ActionRow::builder()
        .use_markup(false)
        .subtitle_lines(2)
        .build();
    summary.add_prefix(&gtk::Image::from_icon_name("rdpm-folder-remote-symbolic"));
    let overview = adw::PreferencesGroup::new();
    if let Some(c) = &sync_config {
        c.settings.show_summary(&summary);
        dialog.set_content_height(320);
    }
    let configured = sync_config.is_some();
    summary.set_visible(configured);
    details.set_visible(!configured);
    overview.add(&summary);
    let startup = adw::SwitchRow::builder()
        .title(tr!("При запуске программы", "Sync at startup"))
        .build();
    overview.add(&startup);
    body.append(&overview);
    let edit = gtk::Button::with_label(tr!("Настройки хранилища…", "Storage settings…"));
    edit.set_visible(configured);
    body.append(&edit);
    body.append(&details);
    details.append(&backend);
    details.append(&label(tr!(
        "Синхронизируются все группы и подключения. Пароли RDP остаются на этом ПК.",
        "All groups and profiles sync. RDP passwords stay on this PC."
    )));
    let group = adw::PreferencesGroup::new();
    let directory = adw::EntryRow::builder()
        .title(tr!(
            "Сервер Nextcloud или URL папки WebDAV",
            "Nextcloud server or WebDAV folder URL"
        ))
        .build();
    directory.set_tooltip_text(Some("https://cloud.example/remote.php/dav/files/USER/RDP/"));
    let user = adw::EntryRow::builder()
        .title(tr!("Пользователь WebDAV", "WebDAV user"))
        .build();
    let token = adw::PasswordEntryRow::builder()
        .title(tr!("Пароль приложения WebDAV", "WebDAV app password"))
        .build();
    if let Some(s) = initial {
        directory.set_text(&s.directory);
        user.set_text(&s.username);
    }
    group.add(&directory);
    group.add(&user);
    group.add(&token);
    group.set_description(Some(tr!("Для Nextcloud введите адрес сервера (https://cloud.example), логин и пароль приложения, затем выберите папку. Для других серверов укажите полный URL WebDAV.", "For Nextcloud, enter the server address (https://cloud.example), username and app password, then choose a folder. For other servers, enter the full WebDAV URL.")));
    let browse = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("rdpm-folder-open-symbolic")
                .label(tr!(
                    "Подключиться и выбрать папку…",
                    "Connect and choose folder…"
                ))
                .build(),
        )
        .build();
    group.add(&browse);
    details.append(&group);
    let ssh_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let ssh = sftp_ui::SshFields::new(parent, &ssh_box, ssh_config.as_ref(), false);
    details.append(&ssh_box);
    let switch = move |dropdown: &gtk::DropDown| {
        group.set_visible(dropdown.selected() == 0);
        ssh_box.set_visible(dropdown.selected() == 1);
    };
    switch(&backend);
    backend.connect_selected_notify(switch);
    let encryption = adw::PreferencesGroup::builder()
        .title(tr!("Шифрование", "Encryption"))
        .description(tr!(
            "Один мастер-пароль для всех ПК, от 12 символов. Сохранённые пароли можно не вводить.",
            "Use a separate master password of at least 12 characters on all devices. Leave saved passwords blank."
        ))
        .build();
    let master = adw::PasswordEntryRow::builder()
        .title(tr!("Мастер-пароль", "Master password"))
        .build();
    let repeat = adw::PasswordEntryRow::builder()
        .title(tr!("Повторите мастер-пароль", "Repeat master password"))
        .build();
    encryption.add(&master);
    encryption.add(&repeat);
    details.append(&encryption);
    let reset = gtk::Button::with_label(tr!("Сбросить синхронизацию…", "Reset sync…"));
    reset.set_visible(sync_config.is_some());
    details.append(&reset);
    let enabled = sync_config.as_ref().is_some_and(|s| s.on_start);
    startup.set_active(enabled || sync_config.is_none());
    if let Some(s) = &sync_config {
        if s.last > 0 {
            let time = glib::DateTime::from_unix_local(s.last)
                .and_then(|d| d.format("%x %X"))
                .map(|d| d.to_string())
                .unwrap_or_default();
            status.set_text(&format!("{time} · {}", s.status));
        }
    }
    details.append(&label(tr!(
        "Для запуска без ввода паролей используется Secret Service.",
        "Startup sync saves credentials in Secret Service on this computer."
    )));
    root.append(
        &gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build(),
    );
    let go = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("rdpm-view-refresh-symbolic")
                .label(tr!("Синхронизировать сейчас", "Sync now"))
                .build(),
        )
        .build();
    for widget in [status.upcast_ref::<gtk::Widget>(), go.upcast_ref()] {
        widget.set_margin_start(16);
        widget.set_margin_end(16);
        widget.set_margin_bottom(10);
        root.append(widget);
    }
    let form = Rc::new(Form {
        backend,
        ssh,
        state,
        dialog: dialog.downgrade(),
        root: root.downgrade(),
        directory,
        user,
        token,
        master,
        repeat,
        startup: startup.clone(),
        details,
        summary,
        edit: edit.clone(),
        reset: reset.clone(),
        status,
    });
    let weak = Rc::downgrade(&form);
    reset.connect_clicked(move |_| {
        if let Some(form) = weak.upgrade() {
            form.launch(Action::Reset);
        }
    });
    let weak = Rc::downgrade(&form);
    browse.connect_clicked(move |_| {
        if let Some(form) = weak.upgrade() {
            form.choose_folder();
        }
    });
    let weak = Rc::downgrade(&form);
    edit.connect_clicked(move |_| {
        if let Some(form) = weak.upgrade() {
            form.expand();
        }
    });
    let weak = Rc::downgrade(&form);
    startup.connect_active_notify(move |row| {
        let Some(form) = weak.upgrade() else { return };
        if !form.root.upgrade().is_some_and(|root| root.is_sensitive()) {
            return;
        }
        let enabled = form
            .state
            .store
            .sync_config()
            .ok()
            .flatten()
            .is_some_and(|s| s.on_start);
        if !row.is_active() && enabled {
            form.launch(Action::Disable);
        } else if row.is_active() && !enabled {
            form.expand();
        }
    });
    go.connect_clicked(move |_| {
        if !form.details.is_visible() && !form.startup.is_active() {
            form.expand();
            form.status.set_text(tr!(
                "Введите пароли для синхронизации.",
                "Enter your sync passwords."
            ));
            return;
        }
        form.clone().launch(Action::Sync);
    });
    dialog.set_child(Some(&root));
    dialog.present(Some(parent));
    dialog
}

#[cfg(test)]
mod reset_tests {
    use super::*;
    #[test]
    fn reset_only_unlinks_current_storage() {
        let db = Store::open(std::path::Path::new(":memory:")).unwrap();
        let settings = Settings::Dav(WebDav::new("https://example.org/a/", "demo").unwrap());
        db.configure(&settings, true).unwrap();
        db.0.execute(
            "INSERT INTO sync_baselines(source,document) VALUES(?1,'{}'),('other','{}')",
            [settings.source()],
        )
        .unwrap();
        assert!(db
            .reset_sync(&Settings::Dav(
                WebDav::new("https://example.org/b/", "demo").unwrap()
            ))
            .is_err());
        assert!(db.sync_config().unwrap().unwrap().on_start);
        db.reset_sync(&settings).unwrap();
        assert!(db.sync_config().unwrap().is_none());
        assert_eq!(
            db.0.query_row(
                "SELECT group_concat(source) FROM sync_baselines",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "other"
        );
    }
}
