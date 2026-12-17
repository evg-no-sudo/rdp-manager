//! Immutable encrypted snapshots over WebDAV. Credentials never enter sync payloads.
use crate::transfer::{self, Result};
use reqwest::{
    blocking::{Client, Response},
    Method, StatusCode, Url,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub uid: String,
    pub directory: String,
    pub username: String,
}

impl Settings {
    pub fn new(directory: &str, username: &str) -> Result<Self> {
        let url = directory_url(directory)?;
        let username = username.trim();
        if username.is_empty() || username.contains(':') || username.chars().any(char::is_control) {
            return Err(tr!(
                "Введите имя пользователя WebDAV без двоеточия и управляющих символов.",
                "Enter a WebDAV username without colons or control characters."
            )
            .into());
        }
        Ok(Self {
            uid: gtk::glib::uuid_string_random().into(),
            directory: url.to_string(),
            username: username.into(),
        })
    }

    pub fn browse_root(&self) -> Result<Url> {
        let mut url = directory_url(&self.directory)?;
        if url.path() == "/" {
            if matches!(self.username.as_str(), "." | "..") || self.username.contains(['/', '\\']) {
                return Err(tr!(
                    "Проверьте имя пользователя Nextcloud.",
                    "Check the Nextcloud username."
                )
                .into());
            }
            url.path_segments_mut().unwrap().extend([
                "remote.php",
                "dav",
                "files",
                &self.username,
                "",
            ]);
        } else if let Some((_, rest)) = url.path().split_once("/remote.php/dav/files/") {
            if let Some((_, tail)) = rest.split_once('/') {
                let end = url.as_str().len() - tail.len();
                url = Url::parse(&url.as_str()[..end]).unwrap();
            }
        }
        Ok(url)
    }

    pub fn load() -> Result<Option<Self>> {
        let path = gtk::glib::user_config_dir().join("rdp-manager/webdav.json");
        if !path.exists() {
            return Ok(None);
        }
        let file = std::fs::File::open(path).map_err(|_| {
            tr!(
                "Не удалось открыть настройки WebDAV.",
                "Could not open WebDAV settings."
            )
        })?;
        let mut bytes = Vec::new();
        file.take(16385).read_to_end(&mut bytes).map_err(|_| {
            tr!(
                "Ошибка чтения настроек WebDAV.",
                "Could not read WebDAV settings."
            )
        })?;
        if bytes.len() > 16384 {
            return Err(tr!(
                "Файл настроек WebDAV слишком большой.",
                "The WebDAV settings file is too large."
            )
            .into());
        }
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|_| tr!("Некорректные настройки WebDAV.", "Invalid WebDAV settings."))?;
        directory_url(&settings.directory)?;
        if !gtk::glib::uuid_string_is_valid(&settings.uid) {
            return Err(tr!(
                "Некорректный идентификатор настроек WebDAV.",
                "Invalid WebDAV settings identifier."
            )
            .into());
        }
        Self::new(&settings.directory, &settings.username)?;
        Ok(Some(settings))
    }

    pub fn save(&self) -> Result<()> {
        let directory = gtk::glib::user_config_dir().join("rdp-manager");
        std::fs::create_dir_all(&directory).map_err(|_| {
            tr!(
                "Не удалось создать каталог настроек.",
                "Could not create the settings directory."
            )
        })?;
        let mut file = tempfile::NamedTempFile::new_in(&directory).map_err(|_| {
            tr!(
                "Не удалось создать файл настроек.",
                "Could not create the settings file."
            )
        })?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|_| {
            tr!(
                "Не удалось подготовить настройки.",
                "Could not prepare settings."
            )
        })?;
        file.write_all(&bytes)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| {
                tr!(
                    "Не удалось сохранить настройки.",
                    "Could not save settings."
                )
            })?;
        file.persist(directory.join("webdav.json")).map_err(|_| {
            tr!(
                "Не удалось заменить файл настроек.",
                "Could not replace the settings file."
            )
        })?;
        Ok(())
    }
}

fn directory_url(input: &str) -> Result<Url> {
    let mut url = Url::parse(input.trim()).map_err(|_| {
        tr!(
            "Некорректный URL каталога WebDAV.",
            "Invalid WebDAV folder URL."
        )
    })?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(tr!("Нужен HTTPS URL каталога без пароля, параметров и фрагмента. Имя пользователя указывается отдельно.", "Enter an HTTPS folder URL without a password, query or fragment. Enter the username separately.").into());
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

use crate::transfer::snapshot_name;
pub use crate::transfer::Snapshot;

pub struct Dav {
    client: Client,
    base: Url,
    username: String,
    password: Zeroizing<String>,
}

impl Dav {
    pub fn new(settings: Settings, password: Zeroizing<String>) -> Result<Self> {
        if password.is_empty() {
            return Err(tr!(
                "Введите пароль приложения WebDAV либо сохраните его в Secret Service.",
                "Enter the WebDAV app password or save it in Secret Service."
            )
            .into());
        }
        let base = directory_url(&settings.directory)?;
        let client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .user_agent("Linux-RDP-Manager/0.1")
            .build()
            .map_err(|_| {
                tr!(
                    "Не удалось создать HTTPS-клиент.",
                    "Could not initialize the HTTPS client."
                )
            })?;
        Ok(Self {
            client,
            base,
            username: settings.username,
            password,
        })
    }

    fn request(&self, method: Method, url: Url) -> reqwest::blocking::RequestBuilder {
        self.client
            .request(method, url)
            .basic_auth(&self.username, Some(self.password.as_str()))
    }

    fn propfind(&self) -> Result<Vec<u8>> {
        let response = self.request(Method::from_bytes(b"PROPFIND").unwrap(), self.base.clone())
            .header("Depth", "1").header("Content-Type", "application/xml; charset=utf-8")
            .body(r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getlastmodified/></d:prop></d:propfind>"#)
            .send().map_err(network_error)?;
        if response.status() != StatusCode::MULTI_STATUS {
            return Err(status_error(response.status()));
        }
        bounded(response, 2 * 1024 * 1024)
    }

    pub fn list(&self) -> Result<Vec<Snapshot>> {
        parse_listing(&self.base, &self.propfind()?)
    }

    pub fn folders(&self) -> Result<Vec<(String, Url)>> {
        parse_folders(&self.base, &self.propfind()?)
    }

    pub fn create_folder(&self, name: &str) -> Result<Url> {
        let target = child_folder(&self.base, name.trim()).ok_or_else(|| {
            tr!(
                "Введите имя одной папки без разделителей пути.",
                "Enter a single folder name without path separators."
            )
            .to_string()
        })?;
        let response = self
            .request(Method::from_bytes(b"MKCOL").unwrap(), target.clone())
            .send()
            .map_err(network_error)?;
        match response.status() {
            StatusCode::CREATED => Ok(target),
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::PRECONDITION_FAILED => Err(tr!(
                "Такое имя уже занято или сервер не разрешает создание папок.",
                "The name is taken or the server does not allow creating folders."
            )
            .into()),
            status => Err(status_error(status)),
        }
    }

    pub fn upload(&self, bytes: Vec<u8>) -> Result<String> {
        if bytes.len() > transfer::MAX_BYTES {
            return Err(tr!("Набор превышает 4 МиБ.", "The bundle exceeds 4 MiB.").into());
        }
        let name = transfer::new_snapshot_name()?;
        self.put(&name, bytes)?;
        Ok(name)
    }

    fn put(&self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let response = self
            .request(Method::PUT, self.target(name)?)
            .header("If-None-Match", "*")
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
            .send()
            .map_err(network_error)?;
        if !matches!(
            response.status(),
            StatusCode::CREATED | StatusCode::NO_CONTENT | StatusCode::OK
        ) {
            return Err(status_error(response.status()));
        }
        Ok(())
    }

    pub fn download(&self, name: &str) -> Result<Vec<u8>> {
        let response = self
            .request(Method::GET, self.target(name)?)
            .send()
            .map_err(network_error)?;
        if response.status() != StatusCode::OK {
            return Err(status_error(response.status()));
        }
        bounded(response, transfer::MAX_BYTES)
    }

    fn target(&self, name: &str) -> Result<Url> {
        if !snapshot_name(name) {
            return Err(tr!("Некорректное имя набора.", "Invalid bundle name.").into());
        }
        self.base
            .join(name)
            .map_err(|_| tr!("Некорректный адрес набора.", "Invalid bundle URL.").into())
    }
}

fn bounded(response: Response, limit: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(tr!(
            "Ответ сервера превышает допустимый размер.",
            "The server response exceeds the size limit."
        )
        .into());
    }
    let mut bytes = Vec::new();
    response
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            tr!(
                "Не удалось полностью прочитать ответ WebDAV.",
                "Could not read the complete WebDAV response."
            )
        })?;
    if bytes.len() > limit {
        return Err(tr!(
            "Ответ сервера превышает допустимый размер.",
            "The server response exceeds the size limit."
        )
        .into());
    }
    Ok(bytes)
}

fn network_error(error: reqwest::Error) -> String {
    // reqwest errors may include a private URL; never display/debug the raw error.
    if error.is_timeout() {
        tr!(
            "Сервер WebDAV не ответил за отведённое время.",
            "The WebDAV request timed out."
        )
        .into()
    } else {
        tr!("Не удалось подключиться к WebDAV. Проверьте адрес, сеть и доверенный HTTPS-сертификат. Перенаправления не выполняются.", "Could not connect to WebDAV. Check the URL, network and HTTPS certificate. Redirects are disabled.").into()
    }
}

fn status_error(status: StatusCode) -> String {
    match status.as_u16() {
        401 => tr!(
            "WebDAV: неверное имя пользователя или пароль приложения.",
            "WebDAV: incorrect username or app password."
        )
        .into(),
        403 => tr!(
            "WebDAV: недостаточно прав на выбранный каталог.",
            "WebDAV: access denied to the selected folder."
        )
        .into(),
        405 => tr!("WebDAV (405). Проверьте адрес папки. В настройках синхронизации Nextcloud нажмите «Подключиться и выбрать папку…».", "WebDAV (405). Check the folder URL. In Nextcloud sync settings, click Connect and choose folder.").into(),
        404 | 409 => tr!(
            "Каталог WebDAV не найден. Создайте папку в Nextcloud и укажите её точный WebDAV URL.",
            "WebDAV folder not found. Create it in Nextcloud and enter its exact WebDAV URL."
        )
        .into(),
        412 => tr!(
            "Набор с таким именем уже существует. Он не перезаписан; повторите отправку.",
            "A bundle with that name already exists. Retry the upload."
        )
        .into(),
        423 => tr!(
            "Каталог WebDAV временно заблокирован. Повторите позже.",
            "The WebDAV folder is locked. Try again later."
        )
        .into(),
        507 => tr!(
            "В хранилище недостаточно свободного места.",
            "Not enough space on the storage server."
        )
        .into(),
        _ if status.is_redirection() => tr!(
            "WebDAV вернул перенаправление. Укажите конечный HTTPS URL каталога.",
            "WebDAV returned a redirect. Enter the final HTTPS folder URL."
        )
        .into(),
        _ => tr_format!(
            "Ошибка WebDAV: HTTP {}.",
            "WebDAV error: HTTP {}.",
            status.as_u16()
        ),
    }
}

fn child_folder(base: &Url, name: &str) -> Option<Url> {
    if name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || matches!(name, "" | "." | "..")
    {
        return None;
    }
    let mut child = base.clone();
    child
        .path_segments_mut()
        .ok()?
        .pop_if_empty()
        .push(name)
        .push("");
    Some(child)
}

fn parse_folders(base: &Url, bytes: &[u8]) -> Result<Vec<(String, Url)>> {
    let mut folders = parse_entries(base, bytes, |name, collection, _| {
        let segment = name.strip_suffix('/').unwrap_or(name);
        if !collection || segment.is_empty() || segment.contains('/') {
            return None;
        }
        let decoded = percent_encoding::percent_decode_str(segment)
            .decode_utf8()
            .ok()?;
        let child = child_folder(base, &decoded)?;
        Some((decoded.into_owned(), child))
    })?;
    folders.sort_by_cached_key(|(name, _)| name.to_lowercase());
    Ok(folders)
}

fn parse_listing(base: &Url, bytes: &[u8]) -> Result<Vec<Snapshot>> {
    let mut result = parse_entries(base, bytes, |name, collection, modified| {
        (!collection && snapshot_name(name)).then(|| Snapshot {
            name: name.into(),
            modified: modified.chars().take(100).collect(),
        })
    })?;
    result.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(result)
}

fn parse_entries<T>(
    base: &Url,
    bytes: &[u8],
    entry: impl Fn(&str, bool, &str) -> Option<T>,
) -> Result<Vec<T>> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        tr!(
            "Ответ WebDAV не в UTF-8.",
            "The WebDAV response is not UTF-8."
        )
    })?;
    let document = roxmltree::Document::parse(text).map_err(|_| {
        tr!(
            "Некорректный XML-ответ WebDAV.",
            "Invalid WebDAV XML response."
        )
    })?;
    if !document
        .root_element()
        .has_tag_name(("DAV:", "multistatus"))
    {
        return Err(tr!(
            "Ответ не является списком WebDAV.",
            "The response is not a WebDAV listing."
        )
        .into());
    }
    let mut result = Vec::new();
    let mut names = std::collections::HashSet::new();
    for response in document
        .root_element()
        .children()
        .filter(|node| node.has_tag_name(("DAV:", "response")))
    {
        let Some(href) = response
            .children()
            .find(|node| node.has_tag_name(("DAV:", "href")))
            .and_then(|node| node.text())
        else {
            continue;
        };
        let Ok(url) = base.join(href.trim()) else {
            continue;
        };
        if url.origin() != base.origin()
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            continue;
        }
        let Some(name) = url.path().strip_prefix(base.path()) else {
            continue;
        };
        if names.contains(name) {
            continue;
        }
        for propstat in response
            .children()
            .filter(|node| node.has_tag_name(("DAV:", "propstat")))
        {
            let status = propstat
                .children()
                .find(|node| node.has_tag_name(("DAV:", "status")))
                .and_then(|node| node.text())
                .unwrap_or("");
            if status.split_whitespace().nth(1) != Some("200") {
                continue;
            }
            let Some(prop) = propstat
                .children()
                .find(|node| node.has_tag_name(("DAV:", "prop")))
            else {
                continue;
            };
            let collection = prop
                .descendants()
                .any(|node| node.has_tag_name(("DAV:", "collection")));
            let modified = prop
                .children()
                .find(|node| node.has_tag_name(("DAV:", "getlastmodified")))
                .and_then(|node| node.text())
                .unwrap_or(tr!("Время не указано", "Time unavailable"));
            if let Some(item) = entry(name, collection, modified) {
                names.insert(name.to_owned());
                result.push(item);
                break;
            }
        }
        if result.len() > 2000 {
            return Err(tr!(
                "В каталоге более 2000 записей. Используйте отдельную папку.",
                "The folder contains more than 2,000 entries. Use a separate folder."
            )
            .into());
        }
    }
    Ok(result)
}

fn sync_conflict() -> String {
    tr!(
        "Другой клиент обновляет или уже изменил файл. Повторите синхронизацию.",
        "Another client is updating the file or has changed it. Retry sync."
    )
    .into()
}

impl Dav {
    fn sync_url(&self) -> Url {
        self.base
            .join("rdp-sync-v1.rdpm")
            .expect("validated HTTPS base URL")
    }

    pub fn read_sync(&self) -> Result<Option<(String, Vec<u8>)>> {
        self.read_at(self.sync_url())
    }

    fn read_at(&self, url: Url) -> Result<Option<(String, Vec<u8>)>> {
        let response = self
            .request(Method::GET, url)
            .header("Cache-Control", "no-cache")
            .send()
            .map_err(network_error)?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::OK => {
                let tag = response
                    .headers()
                    .get("ETag")
                    .and_then(|v| v.to_str().ok())
                    .filter(|s| {
                        s.len() > 2
                            && s.starts_with('"')
                            && s.ends_with('"')
                            && !s[1..s.len() - 1].contains('"')
                    })
                    .ok_or(tr!(
                        "WebDAV не вернул надёжный ETag. Синхронизация остановлена.",
                        "WebDAV did not return a strong ETag. Sync stopped."
                    ))?
                    .to_owned();
                Ok(Some((tag, bounded(response, transfer::MAX_BYTES)?)))
            }
            status => Err(status_error(status)),
        }
    }

    fn move_sync(&self, from: Url, to: &Url, replace: Option<&str>) -> Result<()> {
        let mut req = self
            .request(Method::from_bytes(b"MOVE").unwrap(), from)
            .header("Destination", to.as_str())
            .header("Overwrite", if replace.is_some() { "T" } else { "F" });
        if let Some(tag) = replace {
            // If-Match on MOVE would refer to the source, not the destination.
            req = req.header("If", format!("<{to}> ([{tag}])"));
        }
        let status = req.send().map_err(network_error)?.status();
        match status {
            StatusCode::CREATED | StatusCode::NO_CONTENT => Ok(()),
            StatusCode::PRECONDITION_FAILED | StatusCode::LOCKED | StatusCode::CONFLICT => {
                Err(sync_conflict())
            }
            _ => Err(status_error(status)),
        }
    }

    pub fn write_sync(&self, tag: Option<&str>, bytes: Vec<u8>) -> Result<()> {
        let tmp = self
            .base
            .join(&format!(
                "rdp-upload-{}.tmp",
                gtk::glib::uuid_string_random()
            ))
            .unwrap();
        let pending = self.base.join("rdp-sync-v1.pending").unwrap();
        let uploaded = self
            .request(Method::PUT, tmp.clone())
            .header("Content-Type", "application/octet-stream")
            .header("If-None-Match", "*")
            .body(bytes.clone())
            .send()
            .map_err(network_error);
        if matches!(&uploaded,Ok(r) if r.status()==StatusCode::PRECONDITION_FAILED) {
            return Err(sync_conflict());
        }
        let acquired = (|| {
            let status = uploaded?.status();
            if !matches!(
                status,
                StatusCode::CREATED | StatusCode::OK | StatusCode::NO_CONTENT
            ) {
                return Err(status_error(status));
            }
            let (_, staged) = self.read_at(tmp.clone())?.ok_or_else(sync_conflict)?;
            if staged != bytes {
                return Err(tr!(
                    "Не удалось проверить загруженный файл. Синхронизация остановлена.",
                    "Could not verify the uploaded file. Sync stopped."
                )
                .into());
            }
            // Only one writer can claim this name. Moving it to the final name
            // releases the reservation in the same server operation.
            self.move_sync(tmp.clone(), &pending, None)
        })();
        if let Err(e) = acquired {
            let _ = self.request(Method::DELETE, tmp).send();
            self.remove_own_pending(pending, &bytes);
            return Err(e);
        }
        let result = (|| {
            let current = self.read_sync()?;
            if current.as_ref().map(|(etag, _)| etag.as_str()) != tag {
                return Err(sync_conflict());
            }
            self.move_sync(pending.clone(), &self.sync_url(), tag)
        })();
        if result.is_err() {
            self.remove_own_pending(pending, &bytes);
        }
        result
    }

    fn remove_own_pending(&self, pending: reqwest::Url, bytes: &[u8]) {
        // A reply may be lost after the MOVE. Never delete another writer's upload.
        if let Ok(Some((etag, data))) = self.read_at(pending.clone()) {
            if data == bytes {
                let _ = self
                    .request(Method::DELETE, pending)
                    .header("If-Match", etag)
                    .send();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_and_schema_never_accept_inline_credentials_or_insecure_urls() {
        for input in [
            "http://example.test/dav/",
            "https://u:p@example.test/dav",
            "https://example.test/dav?token=secret",
            "https://example.test/#x",
            "file:///tmp/dav",
        ] {
            assert!(Settings::new(input, "alice").is_err());
        }
        let config = Settings::new(
            "https://example.test/remote.php/dav/files/alice/RdpManager",
            "alice",
        )
        .unwrap();
        assert!(config.directory.ends_with('/'));
        let json = serde_json::to_value(config).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 3);
        assert!(json.get("password").is_none());
        for name in [
            "../rdp-profiles-a.rdpm",
            "rdp-profiles-a/b.rdpm",
            "rdp-profiles-%2f.rdpm",
            "rdp-profiles-a.rdpm?x",
            "secret.txt",
        ] {
            assert!(!snapshot_name(name));
        }
    }

    #[test]
    fn folder_picker_uses_nextcloud_root_and_safe_children() {
        let root = Settings::new("https://cloud.example:65443/", "john smith")
            .unwrap()
            .browse_root()
            .unwrap();
        assert_eq!(
            root.as_str(),
            "https://cloud.example:65443/remote.php/dav/files/john%20smith/"
        );
        let child = child_folder(&root, "Папка #1").unwrap();
        assert_eq!(
            Settings::new(child.as_str(), "john smith")
                .unwrap()
                .browse_root()
                .unwrap(),
            root
        );
        assert!(child.as_str().ends_with("%20%231/"));
        let base = Settings::new("https://example.org/dav", "test")
            .unwrap()
            .browse_root()
            .unwrap();
        assert_eq!(base.as_str(), "https://example.org/dav/");
        for name in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(child_folder(&base, name).is_none());
        }
        let mut xml = String::from(r#"<multistatus xmlns="DAV:">"#);
        for href in [
            "/dav/",
            "/dav/hello%20world/",
            "/dav/a/b/",
            "/dav/a%2Fb/",
            "/dav/%5C/",
            "https://other.example/dav/t/",
            "/outside/",
        ] {
            xml.push_str(&format!("<response><href>{href}</href><propstat><prop><resourcetype><collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response>"));
        }
        xml.push_str("</multistatus>");
        assert_eq!(
            parse_folders(&base, xml.as_bytes()).unwrap(),
            vec![(
                "hello world".to_owned(),
                base.join("hello%20world/").unwrap()
            )]
        );
    }

    #[test]
    fn listing_filters_untrusted_origins_paths_and_failed_properties() {
        let base = Url::parse("https://example.test/dav/folder/").unwrap();
        let xml = br#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/dav/folder/rdp-profiles-good.rdpm</d:href><d:propstat><d:prop><d:getlastmodified>today</d:getlastmodified></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
            <d:response><d:href>https://other.test/dav/folder/rdp-profiles-other.rdpm</d:href></d:response>
            <d:response><d:href>/else/rdp-profiles-secret.rdpm</d:href></d:response>
            <d:response><d:href>/dav/folder/rdp-profiles-sub/rdp-profiles-a.rdpm</d:href></d:response>
            <d:response><d:href>/dav/folder/rdp-profiles-bad.rdpm</d:href><d:propstat><d:prop/><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
            </d:multistatus>"#;
        let list = parse_listing(&base, xml).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "rdp-profiles-good.rdpm");
        assert!(parse_listing(&base, b"<html/>").is_err());
        assert!(parse_listing(&base, br#"<!DOCTYPE x [<!ENTITY x "secret">]><x>&x;</x>"#).is_err());
    }

    #[test]
    #[ignore = "Requires loopback sockets; run cargo test webdav_http -- --ignored"]
    fn webdav_http_transport_roundtrip_and_errors() {
        use std::net::TcpListener;
        let payload = transfer::encrypt(
            vec![crate::transfer::PortableProfile::from(
                &crate::store::Profile {
                    name: "Test".into(),
                    host: "server.test".into(),
                    ..Default::default()
                },
            )],
            "synthetic-master-password",
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = Url::parse(&format!("http://{}/dav/", listener.local_addr().unwrap())).unwrap();
        let expected = payload.clone();
        let server = std::thread::spawn(move || {
            for (method, status, headers, body) in [
                ("PROPFIND", 207, "", br#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/rdp-profiles-test.rdpm</d:href><d:propstat><d:prop/><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#.to_vec()),
                ("MKCOL /dav/My%20RDP/ ", 201, "", Vec::new()),
                ("MKCOL /dav/My%20RDP/ ", 405, "", Vec::new()),
                ("PROPFIND /dav/ ", 207, "", br#"<multistatus xmlns="DAV:"><response><href>/dav/My%20RDP/</href><propstat><prop><resourcetype><collection/></resourcetype></prop><status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"#.to_vec()),
                ("PUT", 201, "", Vec::new()),
                ("GET", 200, "", expected.clone()),
                ("PUT", 412, "", Vec::new()),
                ("PROPFIND", 401, "", Vec::new()),
                ("PROPFIND", 302, "Location: https://untrusted.example/\r\n", Vec::new()),
                ("GET", 200, "X-Test: oversized\r\n", Vec::new()),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0]; stream.read_exact(&mut byte).unwrap(); request.push(byte[0]);
                    assert!(request.len() < 32768);
                }
                let request = String::from_utf8(request).unwrap();
                assert!(request.starts_with(method));
                let lower = request.to_ascii_lowercase();
                assert!(lower.contains("authorization: basic "));
                let length = lower.lines().find_map(|line| line.strip_prefix("content-length: ")).map(|s| s.trim().parse::<usize>().unwrap()).unwrap_or(0);
                let mut uploaded = vec![0; length]; stream.read_exact(&mut uploaded).unwrap();
                if method == "PUT" {
                    assert!(lower.contains("if-none-match: *"));
                    assert!(uploaded == expected);
                }
                let length = if headers.contains("oversized") { transfer::MAX_BYTES + 1 } else { body.len() };
                write!(stream, "HTTP/1.1 {status} Test\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n").unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        // HTTP bypass exists only inside this test fixture; Dav::new always requires HTTPS.
        let dav = Dav {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            base,
            username: "test-user".into(),
            password: Zeroizing::new("synthetic-test-token".into()),
        };
        assert_eq!(dav.list().unwrap().len(), 1);
        assert!(dav.create_folder("../bad").is_err());
        let created = dav.create_folder("My RDP").unwrap();
        assert!(dav.create_folder("My RDP").is_err());
        assert_eq!(dav.folders().unwrap(), vec![("My RDP".to_owned(), created)]);
        dav.put("rdp-profiles-test.rdpm", payload.clone()).unwrap();
        assert!(dav.download("rdp-profiles-test.rdpm").unwrap() == payload);
        assert!(dav
            .put("rdp-profiles-test.rdpm", payload)
            .unwrap_err()
            .contains(tr!("не перезаписан", "already exists")));
        assert!(dav
            .list()
            .unwrap_err()
            .contains(tr!("пароль приложения", "app password")));
        assert!(dav
            .list()
            .unwrap_err()
            .contains(tr!("перенаправление", "redirect")));
        assert!(dav
            .download("rdp-profiles-test.rdpm")
            .unwrap_err()
            .contains(tr!("размер", "size limit")));
        server.join().unwrap();
    }
}
