//! Three-way merge against the last committed common state, independent of clocks.
use crate::{
    store::{SessionOptions, Store},
    transfer::{self, PortableProfile, Result},
    webdav::{Dav, Settings},
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"RDPMSYN1";

pub fn source(settings: &Settings) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{}\0{}", settings.directory, settings.username))
    )
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub profile: PortableProfile,
    pub keyboard_layout: u32,
    pub quality: u32,
    pub resolution: u32,
    #[serde(
        default,
        skip_serializing_if = "crate::display::DisplayOptions::is_default"
    )]
    pub display: crate::display::DisplayOptions,
    pub gateway_host: String,
    pub gateway_port: u16,
    pub gateway_username: String,
    pub audio_playback: bool,
}

impl Item {
    fn options(&self, local: SessionOptions) -> SessionOptions {
        SessionOptions {
            keyboard_layout: self.keyboard_layout,
            quality: self.quality,
            resolution: self.resolution,
            display: self.display,
            gateway_host: self.gateway_host.clone(),
            gateway_port: self.gateway_port,
            gateway_username: self.gateway_username.clone(),
            audio_playback: self.audio_playback,
            ..local
        }
    }

    fn destination(&self) -> (&str, u16, &str, &str, &str, u16, &str) {
        (
            &self.profile.host,
            self.profile.port,
            &self.profile.domain,
            &self.profile.username,
            &self.gateway_host,
            self.gateway_port,
            &self.gateway_username,
        )
    }
}

// None is an explicit tombstone. An absent key has never been synchronized.
type Records = BTreeMap<String, Option<Item>>;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    id: String,
    revision: u64,
    records: Records,
}

fn invalid() -> String {
    tr!("Некорректный файл синхронизации.", "Invalid sync file.").into()
}
fn stale() -> String {
    tr!(
        "Данные изменились. Повторите синхронизацию.",
        "Data changed. Sync again."
    )
    .into()
}
impl Document {
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || !gtk::glib::uuid_string_is_valid(&self.id)
            || self.records.len() > 10000
        {
            return Err(invalid());
        }
        let mut profiles = Vec::new();
        for (uid, value) in &self.records {
            if !gtk::glib::uuid_string_is_valid(uid) {
                return Err(invalid());
            }
            if let Some(item) = value {
                if uid != &item.profile.uid
                    || item.profile.folder.is_none()
                    || item.gateway_username.len() > 4096
                    || item.gateway_username.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                item.options(SessionOptions::default())
                    .validate()
                    .map_err(|_| invalid())?;
                profiles.push(item.profile.clone());
            }
        }
        transfer::validate(&profiles)
    }
}

// Local-only metadata: cloud UID -> original local UID. Never put this in the
// encrypted document. An older client must fail closed on a linked baseline.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Links {
    aliases: BTreeMap<String, String>,
    held: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Baseline {
    Plain(Document),
    Linked { document: Document, links: Links },
}

fn identity(item: &Item) -> Result<Vec<u8>> {
    let mut portable = item.clone();
    portable.profile.uid.clear();
    serde_json::to_vec(&portable).map_err(db_error)
}

#[derive(Clone, PartialEq)]
pub struct Local {
    source: String,
    base: Option<Document>,
    links: Links,
    records: Records,
}
pub fn db_error(_: impl std::fmt::Display) -> String {
    tr!(
        "Не удалось прочитать или сохранить данные синхронизации в SQLite.",
        "Could not read or save sync data in SQLite."
    )
    .into()
}

impl Store {
    fn sync_backup(&self, dir: &std::path::Path) -> Result<std::path::PathBuf> {
        let error = |_| {
            tr!(
                "Не удалось создать резервную копию. Восстановление отменено.",
                "Backup failed. Recovery canceled."
            )
            .to_owned()
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        let file = tempfile::Builder::new()
            .prefix("before-sync-")
            .suffix(".sqlite3")
            .tempfile_in(dir)
            .map_err(error)?;
        self.0
            .execute(
                "VACUUM INTO ?1",
                [file.path().to_str().ok_or_else(invalid)?],
            )
            .map_err(|_| error(std::io::Error::other("SQLite")))?;
        file.as_file().sync_all().map_err(error)?;
        Ok(file.keep().map_err(|e| error(e.error))?.1)
    }

    pub fn sync_local(&self, source: &str) -> Result<Local> {
        let base: Option<String> = self
            .0
            .query_row(
                "SELECT document FROM sync_baselines WHERE source=?1",
                [source],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        let (base, links) = match base
            .map(|s| serde_json::from_str::<Baseline>(&s))
            .transpose()
            .map_err(db_error)?
        {
            Some(Baseline::Plain(doc)) => (Some(doc), Links::default()),
            Some(Baseline::Linked { document, links }) => (Some(document), links),
            None => (None, Links::default()),
        };
        let folders = self.profile_folders().map_err(db_error)?;
        let mut records = Records::new();
        for p in self.profiles().map_err(db_error)? {
            let o = self.session_options(&p.uid).map_err(db_error)?;
            let mut profile = PortableProfile::from(&p);
            profile.folder = Some(folders.get(&p.uid).cloned().unwrap_or_default());
            records.insert(
                p.uid,
                Some(Item {
                    profile,
                    keyboard_layout: o.keyboard_layout,
                    quality: o.quality,
                    resolution: o.resolution,
                    display: o.display,
                    gateway_host: o.gateway_host,
                    gateway_port: o.gateway_port,
                    gateway_username: o.gateway_username,
                    audio_playback: o.audio_playback,
                }),
            );
        }
        Ok(Local {
            source: source.into(),
            base,
            links,
            records,
        })
    }

    #[cfg(test)]
    fn apply_sync(&self, local: &Local, doc: &Document) -> Result<()> {
        self.commit_sync(local, doc, &local.links)
    }

    pub fn pending_secret_cleanup(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .0
            .prepare("SELECT uid FROM pending_secret_cleanup")
            .map_err(db_error)?;
        let rows = stmt.query_map([], |row| row.get(0)).map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    pub fn finish_secret_cleanup(&self, uid: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM pending_secret_cleanup WHERE uid=?1", [uid])
            .map_err(db_error)?;
        Ok(())
    }

    fn commit_sync(&self, local: &Local, doc: &Document, links: &Links) -> Result<()> {
        let tx = self.0.unchecked_transaction().map_err(db_error)?;
        if self.sync_local(&local.source)? != *local {
            return Err(stale());
        }
        let ids: BTreeMap<_, _> = self
            .profiles()
            .map_err(db_error)?
            .into_iter()
            .map(|p| (p.uid, p.id))
            .collect();
        for (cloud, value) in &doc.records {
            if links.held.contains(cloud) {
                continue;
            }
            let uid = links.aliases.get(cloud).unwrap_or(cloud);
            let mut value = value.clone();
            if let Some(item) = &mut value {
                item.profile.uid.clone_from(uid);
            }
            if local.records.get(uid).and_then(Option::as_ref) == value.as_ref() {
                continue;
            }
            if let Some(item) = value {
                let mut p = item.profile.profile();
                p.id = ids.get(uid).copied().flatten();
                let options = item.options(self.session_options(uid).map_err(db_error)?);
                self.write_profile(&p, &options, item.profile.folder.as_deref())
                    .map_err(db_error)?;
            } else if ids.contains_key(uid) {
                let key = self.secret_id(uid).map_err(db_error)?;
                tx.execute("DELETE FROM profiles WHERE uid=?1", [uid])
                    .map_err(db_error)?;
                tx.execute(
                    "INSERT OR IGNORE INTO pending_secret_cleanup(uid) VALUES(?1)",
                    [key],
                )
                .map_err(db_error)?;
            }
        }
        let stored = if links == &Links::default() {
            serde_json::to_string(doc)
        } else {
            serde_json::to_string(&Baseline::Linked {
                document: doc.clone(),
                links: links.clone(),
            })
        }
        .map_err(db_error)?;
        tx.execute("INSERT INTO sync_baselines(source,document) VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET document=excluded.document",
            params![local.source,stored]).map_err(db_error)?;
        tx.commit().map_err(db_error)
    }
}

#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Direction {
    Upload,
    Download,
    Conflict,
}
pub struct Change<'a> {
    pub uid: &'a str,
    pub local: Option<&'a Item>,
    pub remote: Option<&'a Item>,
    pub previous: Option<&'a Item>,
    pub direction: Direction,
}

pub struct Plan {
    local: Local,
    mapped: Records,
    links: Links,
    existing_duplicates: usize,
    remote: Document,
    tag: Option<String>,
}
impl Plan {
    fn new_file(local: Local) -> Result<Self> {
        // Keep the old baseline for the optimistic commit, never as input to a fresh lineage.
        let mut plan = Self::merge(
            Local {
                base: None,
                links: Links::default(),
                ..local.clone()
            },
            Document {
                version: 1,
                id: gtk::glib::uuid_string_random().into(),
                revision: 0,
                records: Records::new(),
            },
            None,
        )?;
        plan.local = local;
        Ok(plan)
    }
    pub fn missing(&self) -> bool {
        self.tag.is_none() && self.local.base.is_some()
    }
    pub fn profile_count(&self) -> usize {
        self.mapped.len()
    }

    fn merge(local: Local, remote: Document, tag: Option<String>) -> Result<Self> {
        remote.validate()?;
        if let Some(base) = &local.base {
            if base.id != remote.id
                || remote.revision < base.revision
                || (remote.revision == base.revision && base != &remote)
                || base
                    .records
                    .keys()
                    .any(|id| !remote.records.contains_key(id))
            {
                return Err(tr!("Файл синхронизации заменён или восстановлен из старой версии. Изменения не применены.","Sync file replaced or rolled back. No changes applied.").into());
            }
        }
        // Preserve the unmodified snapshot for the optimistic SQLite check.
        let mut mapped = local.records.clone();
        let mut links = local.links.clone();
        for (cloud, uid) in &links.aliases {
            if remote.records.contains_key(uid) || mapped.contains_key(cloud) {
                return Err(tr!(
                    "Конфликт идентификаторов связанных профилей. Синхронизация остановлена.",
                    "Linked profile ID collision. Sync stopped."
                )
                .into());
            }
            if let Some(Some(mut item)) = mapped.remove(uid) {
                item.profile.uid.clone_from(cloud);
                mapped.insert(cloud.clone(), Some(item));
            }
        }
        let previous = |uid: &str| local.base.as_ref().and_then(|b| b.records.get(uid));
        // A held duplicate may become a distinct profile if edited elsewhere.
        links
            .held
            .retain(|uid| !mapped.contains_key(uid) && previous(uid) == remote.records.get(uid));
        let mut active = BTreeSet::new();
        let mut unmatched = BTreeMap::new();
        let mut existing_duplicates = 0;
        for (uid, item) in &mapped {
            let Some(item) = item else { continue };
            let key = identity(item)?;
            if !active.insert(key.clone()) {
                existing_duplicates += 1;
            }
            if !remote.records.contains_key(uid) && previous(uid).is_none() {
                unmatched
                    .entry(key)
                    .or_insert_with(Vec::new)
                    .push(uid.clone());
            }
        }
        for (uid, remote_item) in &remote.records {
            let Some(item) = remote_item else { continue };
            if mapped.contains_key(uid) || links.held.contains(uid) || previous(uid).is_some() {
                continue;
            }
            let key = identity(item)?;
            if let Some(ids) = unmatched.get_mut(&key).filter(|ids| ids.len() == 1) {
                let local_id = ids.pop().unwrap();
                mapped.remove(&local_id);
                mapped.insert(uid.clone(), Some(item.clone()));
                links.aliases.insert(uid.clone(), local_id);
            } else if !active.insert(key) {
                // Do not turn a skipped cloud copy into an outbound deletion.
                links.held.insert(uid.clone());
            }
        }
        Ok(Self {
            local,
            remote,
            tag,
            mapped,
            links,
            existing_duplicates,
        })
    }

    pub fn linked(&self) -> usize {
        self.links
            .aliases
            .len()
            .saturating_sub(self.local.links.aliases.len())
    }
    pub fn skipped(&self) -> usize {
        self.links.held.difference(&self.local.links.held).count()
    }
    pub fn existing_duplicates(&self) -> usize {
        self.existing_duplicates
    }

    pub fn initial(&self) -> bool {
        self.local.base.is_none()
    }
    pub fn changes(&self) -> Vec<Change<'_>> {
        let mut changes = Vec::new();
        let keys: BTreeSet<_> = self
            .mapped
            .keys()
            .chain(self.remote.records.keys())
            .collect();
        for uid in keys {
            if self.links.held.contains(uid) {
                continue;
            }
            let base = self
                .local
                .base
                .as_ref()
                .filter(|_| !self.missing())
                .and_then(|b| b.records.get(uid));
            let previous = base.and_then(Option::as_ref);
            let local = self.mapped.get(uid).and_then(Option::as_ref);
            let remote = self.remote.records.get(uid).and_then(Option::as_ref);
            if local == remote {
                continue;
            }
            // Skipped entries never existed locally. Their absence is not a deletion.
            let direction =
                if local == previous || (local.is_none() && self.local.links.held.contains(uid)) {
                    Direction::Download
                } else if remote == previous
                    && (previous.is_some() || !self.remote.records.contains_key(uid))
                {
                    Direction::Upload
                } else {
                    Direction::Conflict
                };
            changes.push(Change {
                uid,
                local,
                remote,
                previous,
                direction,
            });
        }
        changes
    }

    pub fn needs_review(&self) -> bool {
        self.initial()
            || self.missing()
            || self.links != self.local.links
            || self.changes().iter().any(|c| match c.direction {
                Direction::Conflict => true,
                Direction::Download => match (c.local, c.remote) {
                    (Some(a), Some(b)) => a.destination() != b.destination(),
                    (_, None) => true,
                    (None, Some(_)) => self
                        .local
                        .base
                        .as_ref()
                        .is_some_and(|b| b.records.contains_key(c.uid)),
                },
                Direction::Upload => false,
            })
    }

    fn resolve(&self, choices: &BTreeMap<String, bool>) -> Result<Document> {
        let mut doc = self.remote.clone();
        for c in self.changes() {
            let upload = match c.direction {
                Direction::Upload => true,
                Direction::Download => false,
                Direction::Conflict => *choices
                    .get(c.uid)
                    .ok_or(tr!("Разрешите каждый конфликт.", "Resolve each conflict."))?,
            };
            if upload {
                doc.records.insert(c.uid.into(), c.local.cloned());
            }
        }
        if doc != self.remote || self.tag.is_none() {
            doc.revision = doc.revision.checked_add(1).ok_or_else(invalid)?;
        }
        doc.validate()?;
        Ok(doc)
    }
}

pub enum Transport {
    WebDav(Dav),
    Sftp(crate::sftp::Remote),
}

impl Transport {
    fn read_sync(&self) -> Result<Option<(String, Vec<u8>)>> {
        match self {
            Self::WebDav(d) => d.read_sync(),
            Self::Sftp(s) => s.read_sync(),
        }
    }

    fn write_sync(&self, tag: Option<&str>, revision: u64, bytes: Vec<u8>) -> Result<()> {
        match self {
            Self::WebDav(d) => d.write_sync(tag, bytes),
            Self::Sftp(s) => s.write_sync(tag, revision, bytes),
        }
    }
}

pub struct Pending {
    pub plan: Plan,
    transport: Transport,
    master: Zeroizing<String>,
    backed_up: bool,
}
pub struct Published(Local, Document, Links);
impl Published {
    pub fn commit(self, store: &Store) -> Result<()> {
        store.commit_sync(&self.0, &self.1, &self.2)
    }
}
impl Pending {
    pub fn prepare(local: Local, transport: Transport, master: Zeroizing<String>) -> Result<Self> {
        if master.chars().count() < 12 || master.len() > 1024 {
            return Err(tr!(
                "Мастер-пароль должен содержать не менее 12 символов и не более 1024 байт.",
                "Use at least 12 characters and at most 1024 bytes for the master password."
            )
            .into());
        }
        let plan = match transport.read_sync()? {
            Some((tag, bytes)) => {
                let doc: Document = transfer::unseal(&bytes, &master, MAGIC)?;
                if matches!(transport, Transport::Sftp(_))
                    && !tag.starts_with(&format!("{}:", doc.revision))
                {
                    return Err(invalid());
                }
                Plan::merge(local, doc, Some(tag))?
            }
            None => Plan::new_file(local)?,
        };
        Ok(Self {
            plan,
            transport,
            master,
            backed_up: false,
        })
    }
    pub fn back_up_before_recovery(&mut self, store: &Store) -> Result<std::path::PathBuf> {
        self.check(store)?;
        let path = store.sync_backup(&gtk::glib::user_data_dir().join("rdp-manager/backups"))?;
        self.backed_up = true;
        Ok(path)
    }
    pub fn check(&self, store: &Store) -> Result<()> {
        if store.sync_local(&self.plan.local.source)? != self.plan.local {
            return Err(stale());
        }
        Ok(())
    }
    pub fn publish(self, choices: BTreeMap<String, bool>) -> Result<Published> {
        if self.plan.missing() && !self.backed_up {
            return Err(stale());
        }
        let doc = self.plan.resolve(&choices)?;
        if doc != self.plan.remote {
            let bytes = transfer::seal(&doc, &self.master, MAGIC)?;
            self.transport
                .write_sync(self.plan.tag.as_deref(), doc.revision, bytes)?;
        } else if self.transport.read_sync()?.map(|(tag, _)| tag) != self.plan.tag {
            return Err(stale());
        }
        Ok(Published(self.plan.local, doc, self.plan.links))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Profile;
    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).unwrap()
    }
    fn add(s: &Store, name: &str) -> Profile {
        let mut p = Profile {
            name: name.into(),
            host: "rdp.example".into(),
            ..Profile::default()
        };
        let opts = SessionOptions {
            gateway_host: "gw.example".into(),
            gateway_username: "alice".into(),
            shared_folder: "/private/location".into(),
            legacy_rdp: true,
            microphone: true,
            smartcards: true,
            printers: true,
            audio_playback: false,
            ..Default::default()
        };
        p.id = Some(s.save_with_folder(&p, &opts, Some("Ops")).unwrap());
        p
    }

    fn snapshot(db: &Store) -> Document {
        Document {
            version: 1,
            id: gtk::glib::uuid_string_random().into(),
            revision: 1,
            records: db.sync_local("qa").unwrap().records,
        }
    }
    fn plan(db: &Store, doc: &Document) -> Plan {
        Plan::merge(
            db.sync_local("qa").unwrap(),
            doc.clone(),
            Some("tag".into()),
        )
        .unwrap()
    }
    fn commit(db: &Store, p: Plan) -> Document {
        let doc = p.resolve(&BTreeMap::new()).unwrap();
        db.commit_sync(&p.local, &doc, &p.links).unwrap();
        doc
    }

    #[test]
    fn changed_destination_revokes_device_grants_and_secrets() {
        for field in 0..7 {
            let db = store();
            let p = add(&db, "Example");
            let key = db.secret_id(&p.uid).unwrap();
            let mut doc = snapshot(&db);
            commit(&db, plan(&db, &doc));
            doc.revision += 1;
            let item = doc.records.get_mut(&p.uid).unwrap().as_mut().unwrap();
            match field {
                0 => item.profile.host = "new.example".into(),
                1 => item.profile.port += 1,
                2 => item.profile.username = "new".into(),
                3 => item.profile.domain = "new".into(),
                4 => item.gateway_host = "new.example".into(),
                5 => item.gateway_port += 1,
                _ => item.gateway_username = "new".into(),
            }
            let change = plan(&db, &doc);
            assert!(change.needs_review());
            commit(&db, change);
            let opts = db.session_options(&p.uid).unwrap();
            assert!(
                !opts.microphone
                    && !opts.printers
                    && !opts.smartcards
                    && !opts.legacy_rdp
                    && opts.shared_folder.is_empty()
            );
            assert_ne!(key, db.secret_id(&p.uid).unwrap());
            assert_eq!(db.pending_secret_cleanup().unwrap(), vec![key]);
        }
    }

    #[test]
    fn synced_deletion_queues_local_secrets_only_after_commit() {
        let a = store();
        let b = store();
        let local = add(&a, "Server");
        let key = a.secret_id(&local.uid).unwrap();
        let remote = add(&b, "Server");
        let mut doc = snapshot(&b);
        commit(&a, plan(&a, &doc));
        doc.revision += 1;
        doc.records.insert(remote.uid, None);
        let p = plan(&a, &doc);
        let resolved = p.resolve(&BTreeMap::new()).unwrap();
        a.0.execute_batch("CREATE TEMP TRIGGER fail BEFORE UPDATE ON sync_baselines BEGIN SELECT RAISE(ABORT,'rollback'); END;").unwrap();
        assert!(a.commit_sync(&p.local, &resolved, &p.links).is_err());
        assert!(a.pending_secret_cleanup().unwrap().is_empty());
        a.0.execute_batch("DROP TRIGGER fail").unwrap();
        commit(&a, p);
        assert_eq!(a.pending_secret_cleanup().unwrap(), vec![key.clone()]);
        a.finish_secret_cleanup(&key).unwrap();
        assert!(a.pending_secret_cleanup().unwrap().is_empty());
    }

    #[test]
    fn recovery_uses_local_ids_and_preserves_backup() {
        use std::os::unix::fs::PermissionsExt;
        let db = store();
        let p = add(&db, "same");
        let cloud = store();
        add(&cloud, "same");
        let doc = snapshot(&cloud);
        commit(&db, plan(&db, &doc));
        let local = db.sync_local("qa").unwrap();
        let x = Plan::new_file(local.clone()).unwrap();
        assert!(x.missing() && x.needs_review());
        assert_eq!(x.changes().len(), 1);
        assert!(x.changes().iter().all(|c| c.direction == Direction::Upload));
        assert_eq!(x.linked(), 0);
        let dir = tempfile::tempdir().unwrap();
        let path = db.sync_backup(dir.path()).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        assert!(db.sync_backup(&path).is_err());
        let fresh = commit(&db, x);
        assert_ne!(fresh.id, doc.id);
        assert!(fresh.records.contains_key(&p.uid));
        assert!(plan(&db, &fresh).changes().is_empty());
        assert!(Store::open(&path).unwrap().sync_local("qa").unwrap() == local);
    }
    #[test]
    fn exact_matches_keep_local_credentials_and_follow_future_edits() {
        let a = store();
        let b = store();
        let local = add(&a, "Server");
        let remote = add(&b, "Server");
        let mut doc = snapshot(&b);
        let first = plan(&a, &doc);
        assert!(first.needs_review());
        assert_eq!(first.linked(), 1);
        assert!(first.changes().is_empty());
        assert_eq!(commit(&a, first), doc);
        assert!(!plan(&a, &doc).needs_review());
        assert_eq!(a.profiles().unwrap(), vec![local.clone()]);
        doc.revision += 1;
        doc.records
            .get_mut(&remote.uid)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile
            .name = "Edited".into();
        assert_eq!(commit(&a, plan(&a, &doc)), doc);
        let mut edited = a.profiles().unwrap().remove(0);
        assert_eq!(edited.uid, local.uid);
        assert_eq!(edited.name, "Edited");
        assert!(a.session_options(&local.uid).unwrap().microphone);
        edited.name = "Local rename".into();
        a.save(&edited).unwrap();
        let next = commit(&a, plan(&a, &doc));
        assert_eq!(next.records.len(), 1);
        assert_eq!(
            next.records[&remote.uid].as_ref().unwrap().profile.name,
            "Local rename"
        );
        a.delete(&local.uid).unwrap();
        let deleted = commit(&a, plan(&a, &next));
        assert_eq!(deleted.records[&remote.uid], None);
    }

    #[test]
    fn eighty_cloud_records_with_36_pairs_converge_without_writes() {
        let cloud = store();
        let db = store();
        for index in 0..44 {
            let name = format!("Server {index}");
            add(&cloud, &name);
            if index < 36 {
                add(&cloud, &name);
                add(&db, &name);
            }
        }
        let doc = snapshot(&cloud);
        let first = plan(&db, &doc);
        assert_eq!(first.linked(), 36);
        assert_eq!(first.skipped(), 36);
        assert_eq!(first.changes().len(), 8);
        assert_eq!(commit(&db, first), doc);
        assert_eq!(db.profiles().unwrap().len(), 44);
        assert_eq!(cloud.profiles().unwrap().len(), 80);
        let next = plan(&db, &doc);
        assert!(next.changes().is_empty());
        assert!(!next.needs_review());
        assert_eq!(commit(&db, next), doc);
        let empty = store();
        assert_eq!(commit(&empty, plan(&empty, &doc)), doc);
        assert_eq!(empty.profiles().unwrap().len(), 44);
    }

    #[test]
    fn duplicate_cloud_copies_are_not_imported_or_deleted() {
        let a = store();
        let b = store();
        add(&b, "Same");
        add(&b, "Same");
        let mut doc = snapshot(&b);
        let first = plan(&a, &doc);
        assert_eq!(first.skipped(), 1);
        let skipped = first.links.held.iter().next().unwrap().clone();
        assert_eq!(commit(&a, first), doc);
        assert_eq!(a.profiles().unwrap().len(), 1);
        assert_eq!(commit(&a, plan(&a, &doc)), doc);
        doc.revision += 1;
        doc.records
            .get_mut(&skipped)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile
            .username = "other".into();
        let changed = plan(&a, &doc);
        assert!(changed.needs_review());
        assert_eq!(commit(&a, changed), doc);
        assert_eq!(a.profiles().unwrap().len(), 2);
    }

    #[test]
    fn existing_duplicates_are_preserved_and_settings_must_match() {
        let a = store();
        let b = store();
        add(&a, "Same");
        let other = add(&b, "Same");
        let mut doc = snapshot(&b);
        doc.records
            .get_mut(&other.uid)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile
            .folder = Some("Other".into());
        let p = plan(&a, &doc);
        assert_eq!(p.linked(), 0);
        let merged = commit(&a, p);
        assert_eq!(merged.records.len(), 2);
        let mut exact = merged.clone();
        exact.revision += 1;
        exact
            .records
            .get_mut(&other.uid)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile
            .folder = Some("Ops".into());
        commit(&a, plan(&a, &exact));
        let next = plan(&a, &exact);
        assert_eq!(next.existing_duplicates(), 1);
        assert_eq!(commit(&a, next), exact);
        assert_eq!(a.profiles().unwrap().len(), 2);
    }

    #[test]
    fn sync_custom_display_and_read_old_profiles() {
        let a = store();
        let b = store();
        let p = add(&a, "Test");
        let old = serde_json::to_string(&snapshot(&a)).unwrap();
        assert!(!old.contains("\"display\""));
        let doc: Document = serde_json::from_str(&old).unwrap();
        doc.validate().unwrap();
        let mut opts = a.session_options(&p.uid).unwrap();
        opts.resolution = crate::display::CUSTOM;
        opts.display = crate::display::DisplayOptions {
            scaling: crate::display::Scaling::Auto,
            scale: 150,
            mode: 2,
            custom: Some((2400, 1600)),
        };
        a.save_with_options(&p, &opts).unwrap();
        let doc: Document =
            serde_json::from_slice(&serde_json::to_vec(&snapshot(&a)).unwrap()).unwrap();
        commit(&b, plan(&b, &doc));
        let copy = b.session_options(&p.uid).unwrap();
        assert_eq!(copy.display, opts.display);
        assert_eq!(copy.resolution, opts.resolution);
        assert!(plan(&b, &doc).changes().is_empty());
    }

    #[test]
    fn encrypted_sync_is_separate_and_device_settings_stay_local() {
        let a = store();
        let b = store();
        let p = add(&a, "First");
        let doc = Document {
            version: 1,
            id: gtk::glib::uuid_string_random().into(),
            revision: 1,
            records: a.sync_local("a").unwrap().records,
        };
        let json = serde_json::to_string(&doc).unwrap();
        for key in [
            "password",
            "shared_folder",
            "/private",
            "microphone",
            "smartcards",
            "legacy_rdp",
            "printers",
        ] {
            assert!(!json.contains(key))
        }
        let bytes = transfer::seal(&doc, "test-password", MAGIC).unwrap();
        assert!(transfer::decrypt(&bytes, "test-password").is_err());
        assert!(transfer::unseal::<Document>(&bytes, "bad", MAGIC).is_err());
        let doc: Document = transfer::unseal(&bytes, "test-password", MAGIC).unwrap();
        b.apply_sync(&b.sync_local("a").unwrap(), &doc).unwrap();
        let o = b.session_options(&p.uid).unwrap();
        assert!(
            o.shared_folder.is_empty()
                && !o.microphone
                && !o.smartcards
                && !o.legacy_rdp
                && !o.audio_playback
        );
        assert_eq!(o.gateway_host, "gw.example");
        assert!(Plan::merge(
            b.sync_local("a").unwrap(),
            Document {
                revision: 0,
                ..doc.clone()
            },
            Some("t".into())
        )
        .is_err());
        let local = b.sync_local("a").unwrap();
        add(&b, "Another");
        assert!(b.apply_sync(&local, &doc).is_err());
        assert_eq!(b.profiles().unwrap().len(), 2);
    }

    #[test]
    fn startup_blocks_redirects_and_resurrection_but_merges_independent_edits() {
        let db = store();
        let p = add(&db, "One");
        let q = add(&db, "Two");
        let local = db.sync_local("qa").unwrap();
        let mut doc = Document {
            version: 1,
            id: gtk::glib::uuid_string_random().into(),
            revision: 1,
            records: local.records.clone(),
        };
        db.apply_sync(&local, &doc).unwrap();
        db.save_with_folder(&p, &db.session_options(&p.uid).unwrap(), Some("Edited"))
            .unwrap();
        doc.revision += 1;
        doc.records
            .get_mut(&q.uid)
            .unwrap()
            .as_mut()
            .unwrap()
            .profile
            .name = "Renamed".into();
        let plan =
            |doc| Plan::merge(db.sync_local("qa").unwrap(), doc, Some("tag".into())).unwrap();
        let clean = plan(doc.clone());
        assert!(!clean.needs_review());
        let merged = clean.resolve(&BTreeMap::new()).unwrap();
        assert_eq!(
            merged.records[&p.uid]
                .as_ref()
                .unwrap()
                .profile
                .folder
                .as_deref(),
            Some("Edited")
        );
        assert_eq!(
            merged.records[&q.uid].as_ref().unwrap().profile.name,
            "Renamed"
        );
        doc.records
            .get_mut(&q.uid)
            .unwrap()
            .as_mut()
            .unwrap()
            .gateway_host = "changed.example".into();
        assert!(plan(doc.clone()).needs_review());
        let old_key = db.secret_id(&q.uid).unwrap();
        doc.records.insert(q.uid.clone(), None);
        let deleted = plan(doc.clone()).resolve(&BTreeMap::new()).unwrap();
        db.apply_sync(&db.sync_local("qa").unwrap(), &deleted)
            .unwrap();
        let mut restored = q;
        restored.id = None;
        assert_eq!(db.pending_secret_cleanup().unwrap(), vec![old_key.clone()]);
        db.save(&restored).unwrap();
        assert_ne!(db.secret_id(&restored.uid).unwrap(), old_key);
        assert_eq!(db.pending_secret_cleanup().unwrap(), vec![old_key]);
        assert_eq!(plan(deleted).changes()[0].direction, Direction::Conflict);
    }

    #[test]
    #[ignore = "Requires dedicated empty Nextcloud test folder and test credentials"]
    fn nextcloud_two_devices() {
        let settings = Settings::new(&std::env::var("RDPM_QA_DAV").unwrap(), "qa").unwrap();
        let source = source(&settings);
        let dav = || {
            Transport::WebDav({
                Dav::new(
                    settings.clone(),
                    Zeroizing::new(
                        std::fs::read_to_string(std::env::var("RDPM_QA_TOKEN_FILE").unwrap())
                            .unwrap()
                            .trim()
                            .into(),
                    ),
                )
                .unwrap()
            })
        };
        two_devices(source, dav);
    }

    #[test]
    #[ignore = "Run scripts/test-sftp.sh"]
    fn sftp_live_two_devices() {
        use crate::sftp::{Auth, Remote, Settings};
        use base64::Engine;
        let root = std::path::PathBuf::from(std::env::var("RDP_MANAGER_SFTP_FIXTURE").unwrap());
        assert!(root.to_string_lossy().starts_with("/tmp/rdp-manager-sftp."));
        let folder = root.join("sync");
        std::fs::create_dir(&folder).unwrap();
        let public = std::fs::read_to_string(root.join("host.pub")).unwrap();
        let pin = base64::engine::general_purpose::STANDARD
            .decode(public.split_whitespace().nth(1).unwrap())
            .unwrap();
        let config = Settings {
            uid: gtk::glib::uuid_string_random().into(),
            host: "127.0.0.1".into(),
            port: std::env::var("RDP_MANAGER_SFTP_PORT")
                .unwrap()
                .parse()
                .unwrap(),
            username: std::env::var("RDP_MANAGER_SFTP_USER").unwrap(),
            directory: folder.to_string_lossy().into(),
            auth: Auth::KeyFile,
            key_file: root.join("client").to_string_lossy().into(),
            secret_saved: false,
        };
        let open = || {
            Remote::connect(
                config.clone(),
                Zeroizing::new(String::new()),
                Some(pin.clone()),
            )
            .unwrap()
        };
        two_devices("ssh-qa".into(), || Transport::Sftp(open()));
        let remote = open();
        assert!(remote.list().unwrap().is_empty());
        let before = remote.read_sync().unwrap().unwrap();
        std::fs::write(folder.join(".rdp-manager-incomplete.tmp"), b"partial").unwrap();
        assert_eq!(remote.read_sync().unwrap().unwrap().0, before.0);
        // Even a writer that passed its check cannot overwrite an existing revision.
        let n = before.0.split_once(':').unwrap().0.parse().unwrap();
        assert!(remote.write_sync(Some(&before.0), n, vec![0]).is_err());
        assert_eq!(remote.read_sync().unwrap().unwrap().0, before.0);
    }

    fn two_devices(source: String, open: impl Fn() -> Transport) {
        let master = "isolated sync test key";
        let fetch = |s: &Store| {
            Pending::prepare(
                s.sync_local(&source).unwrap(),
                open(),
                Zeroizing::new(master.into()),
            )
            .unwrap()
        };
        let apply = |s: &Store, p: Pending| {
            p.check(s).unwrap();
            p.publish(BTreeMap::new()).unwrap().commit(s).unwrap()
        };
        let a = store();
        let b = store();
        let mut profile = add(&a, "Alpha");
        add(&b, "Beta");
        let first = fetch(&a);
        assert!(first.plan.tag.is_none());
        let race = fetch(&b);
        apply(&a, first);
        assert!(race.publish(BTreeMap::new()).is_err());
        assert_eq!(b.profiles().unwrap().len(), 1);
        assert!(Pending::prepare(
            b.sync_local(&source).unwrap(),
            open(),
            Zeroizing::new("incorrect testing key".into())
        )
        .is_err());
        apply(&b, fetch(&b));
        apply(&a, fetch(&a));
        assert_eq!(a.profiles().unwrap().len(), 2);
        assert!(fetch(&a).plan.changes().is_empty());
        a.rename_folder("Ops", "Servers").unwrap();
        b.rename_folder("Ops", "Team").unwrap();
        let race = fetch(&b);
        apply(&a, fetch(&a));
        assert!(race.publish(BTreeMap::new()).is_err());
        let pending = fetch(&b);
        assert!(pending.plan.needs_review());
        assert!(pending.plan.resolve(&BTreeMap::new()).is_err());
        let choices = pending
            .plan
            .changes()
            .iter()
            .map(|c| (c.uid.into(), false))
            .collect();
        pending.publish(choices).unwrap().commit(&b).unwrap();
        assert_eq!(b.profile_folders().unwrap()[&profile.uid], "Servers");
        profile.name = "Edited".into();
        a.save(&profile).unwrap();
        b.delete(&profile.uid).unwrap();
        apply(&b, fetch(&b));
        let conflict = fetch(&a);
        assert_eq!(conflict.plan.changes()[0].direction, Direction::Conflict);
        conflict
            .publish(BTreeMap::from([(profile.uid.clone(), true)]))
            .unwrap()
            .commit(&a)
            .unwrap();
        apply(&b, fetch(&b));
        assert_eq!(b.profiles().unwrap().len(), 2);
        a.delete(&profile.uid).unwrap();
        apply(&a, fetch(&a));
        let removal = fetch(&b);
        assert!(removal.plan.needs_review());
        apply(&b, removal);
        assert_eq!(b.profiles().unwrap().len(), 1);
        assert!(fetch(&a).plan.changes().is_empty());
        assert!(fetch(&b).plan.changes().is_empty());
        if let (Transport::WebDav(dav), Some(signal)) =
            (open(), std::env::var_os("RDPM_QA_INTERRUPT_FILE"))
        {
            for stage in ["partial", "lost_reply", "lost_claim", "lost_move"] {
                let uid = add(&a, stage).uid;
                let pending = fetch(&a);
                let before = a.sync_local(&source).unwrap();
                let original = dav.read_sync().unwrap().unwrap();
                std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&signal)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, stage.as_bytes()))
                    .unwrap();
                assert!(pending.publish(BTreeMap::new()).is_err());
                assert!(before == a.sync_local(&source).unwrap());
                std::thread::sleep(std::time::Duration::from_secs(2));
                assert!(!std::path::Path::new(&signal).exists());
                let current = dav.read_sync().unwrap().unwrap();
                if stage == "lost_move" {
                    assert!(current.1 != original.1);
                } else {
                    assert!(
                        current == original,
                        "previous WebDAV file changed at {stage}"
                    );
                }
                println!("{} interrupted. Local and remote state verified.", stage);
                apply(&a, fetch(&a));
                apply(&b, fetch(&b));
                assert_eq!(
                    b.profiles()
                        .unwrap()
                        .iter()
                        .filter(|p| p.uid == uid)
                        .count(),
                    1
                );
                assert!(fetch(&a).plan.changes().is_empty());
                assert!(fetch(&b).plan.changes().is_empty());
                println!("{} recovered without duplication.", stage);
            }
        }
    }
}
