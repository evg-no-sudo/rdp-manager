//! A bounded snapshot of local files offered to the RDP clipboard.
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

include!(concat!(env!("OUT_DIR"), "/clipboard_limits.rs"));
pub fn limit_error() -> &'static str {
    tr!(
        "В буфере RDP может быть до 16 384 объектов, включая вложенные папки. Разделите выборку.",
        "The RDP clipboard accepts up to 16,384 items including subfolders. Split the selection."
    )
}
pub fn path_error() -> &'static str {
    tr!(
        "Список путей превышает 16 МиБ. Разделите выборку.",
        "The path list exceeds 16 MiB. Split the selection."
    )
}
pub fn read_error() -> &'static str {
    tr!(
        "Не удалось прочитать все файлы. Копирование отменено.",
        "Could not read all files. Copy cancelled."
    )
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub source: PathBuf,
    pub remote_name: String,
    pub size: u64,
    pub identity: [u64; 6],
    pub directory: bool,
}

pub fn snapshot(paths: &[PathBuf]) -> Result<Vec<Entry>, &'static str> {
    if paths.is_empty() {
        return Err(read_error());
    }
    if paths.len() > MAX_ENTRIES {
        return Err(limit_error());
    }
    let mut remaining = MAX_PATH_BYTES;
    let mut available = MAX_ENTRIES - paths.len();
    let mut names = HashSet::new();
    let mut entries = Vec::new();
    let mut parents = HashSet::new();
    for path in paths {
        // Check shared ancestors once per selection. The native reader also
        // walks every component with O_NOFOLLOW when actually opening it.
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(read_error());
        }
        for parent in path.ancestors().skip(1) {
            if !parents.insert(parent) {
                break;
            }
            if !fs::symlink_metadata(parent).is_ok_and(|meta| meta.is_dir()) {
                return Err(read_error());
            }
        }
        let name = path.file_name().and_then(|name| name.to_str()).ok_or(tr!(
            "Имя файла должно быть текстом UTF-8.",
            "File names must use UTF-8."
        ))?;
        visit(
            path,
            name.to_owned(),
            0,
            &mut entries,
            &mut remaining,
            &mut available,
        )?;
    }
    for entry in &entries {
        if !names.insert(entry.remote_name.to_uppercase()) {
            return Err(tr!(
                "Имена совпадают в Windows. Переименуйте файлы.",
                "Names collide on Windows. Rename the files."
            ));
        }
    }
    Ok(entries)
}

fn visit(
    path: &Path,
    remote_name: String,
    depth: usize,
    entries: &mut Vec<Entry>,
    remaining: &mut usize,
    available: &mut usize,
) -> Result<(), &'static str> {
    *remaining = remaining
        .checked_sub(path.as_os_str().len() + 1)
        .ok_or_else(path_error)?;
    if depth > 64 || remote_name.encode_utf16().count() > 259 {
        return Err(tr!(
            "Слишком много файлов или слишком длинное имя для RDP.",
            "Too many files or a name is too long for RDP."
        ));
    }
    let component = path.file_name().and_then(|name| name.to_str()).ok_or(tr!(
        "Имя файла должно быть текстом UTF-8.",
        "File names must use UTF-8."
    ))?;
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase()
        .replace('¹', "1")
        .replace('²', "2")
        .replace('³', "3");
    let reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if component.is_empty()
        || reserved
        || component == "."
        || component == ".."
        || component.ends_with([' ', '.'])
        || component
            .chars()
            .any(|ch| ch < ' ' || "<>:\"/\\|?*".contains(ch))
    {
        return Err(tr!(
            "Имя файла содержит символы, недопустимые в Windows.",
            "A file name contains characters Windows does not allow."
        ));
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| tr!("Не удалось прочитать файл.", "Could not read the file."))?;
    if metadata.file_type().is_symlink() {
        return Err(tr!(
            "Символические ссылки нельзя копировать через буфер RDP.",
            "The RDP clipboard cannot copy symbolic links."
        ));
    }
    let directory = metadata.is_dir();
    if !directory && !metadata.is_file() {
        return Err(tr!(
            "Через буфер RDP можно копировать только обычные файлы и папки.",
            "The RDP clipboard supports regular files and folders only."
        ));
    }
    entries.push(Entry {
        source: path.to_path_buf(),
        remote_name: remote_name.clone(),
        size: if directory { 0 } else { metadata.len() },
        directory,
        identity: [
            metadata.dev(),
            metadata.ino(),
            metadata.mtime() as u64,
            metadata.mtime_nsec() as u64,
            metadata.ctime() as u64,
            metadata.ctime_nsec() as u64,
        ],
    });
    if directory {
        let mut children = Vec::new();
        for child in fs::read_dir(path).map_err(|_| read_error())? {
            *available = available.checked_sub(1).ok_or_else(limit_error)?;
            children.push(child.map_err(|_| read_error())?.file_name());
        }
        children.sort_unstable();
        for child in children {
            let name = child.into_string().map_err(|_| {
                tr!(
                    "Имя файла должно быть текстом UTF-8.",
                    "File names must use UTF-8."
                )
            })?;
            visit(
                &path.join(&name),
                format!("{remote_name}\\{name}"),
                depth + 1,
                entries,
                remaining,
                available,
            )?;
        }
    }
    Ok(())
}

/// Some fusermount3 builds leave a disconnected mount after process exit.
/// A pipe signals loss of the owner even when Rust destructors do not run.
/// Only the exact mount originally created by our bundled FreeRDP is eligible.
pub struct MountGuard(std::process::Child);

impl MountGuard {
    pub fn watch(paths: &str) -> Option<Self> {
        let mount = Path::new(paths.lines().next()?)
            .parent()?
            .parent()?
            .to_str()?;
        Self::watch_mount(mount)
    }

    pub fn watch_mount(mount: &str) -> Option<Self> {
        use std::process::{Command, Stdio};
        let suffix = mount.strip_prefix("/tmp/rdp-manager-cliprdr-")?;
        if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let info = fs::read_to_string("/proc/self/mountinfo").ok()?;
        let line = info.lines().find(|line| {
            line.split_ascii_whitespace().nth(4) == Some(mount)
                && line.contains(" - fuse /dev/fuse ")
        })?;
        let child = Command::new("/bin/sh")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args([
                "-c",
                r#"
                IFS= read -r done && exit 0
                if grep -Fqx -- "$1" /proc/self/mountinfo; then
                    fusermount3 -u -z -- "$2" || exit 1
                fi
                rmdir -- "$2" 2>/dev/null || :
            "#,
                "rdp-clipboard-cleanup",
                line,
                mount,
            ])
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self(child))
    }
}
impl Drop for MountGuard {
    fn drop(&mut self) {
        use std::io::Write;
        if let Some(mut pipe) = self.0.stdin.take() {
            let _ = pipe.write_all(b"done\n");
        }
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collects_nested_folders_and_rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file.txt"), b"abc").unwrap();
        let items = snapshot(&[folder]).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].remote_name, "folder\\file.txt");
        assert_eq!(items[1].size, 3);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&items[1].source, dir.path().join("link")).unwrap();
            assert!(snapshot(&[dir.path().join("link")]).is_err());
        }
    }

    #[test]
    fn exact_limits_include_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("tree");
        fs::create_dir(&folder).unwrap();
        let mut files = Vec::new();
        for count in [1, 100, 4096, 4097, 10000, MAX_ENTRIES - 1, MAX_ENTRIES] {
            while files.len() < count {
                let name = folder.join(files.len().to_string());
                fs::write(&name, b"x").unwrap();
                files.push(name);
            }
            assert_eq!(snapshot(&files).unwrap().len(), count);
        }
        assert_eq!(
            snapshot(std::slice::from_ref(&folder)).unwrap_err(),
            limit_error()
        );
        fs::remove_file(files.pop().unwrap()).unwrap();
        assert_eq!(snapshot(&[folder]).unwrap().len(), MAX_ENTRIES);
    }

    #[test]
    fn unicode_empty_and_wide_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        let tree = tmp.path().join("Тест с пробелами 😺");
        for name in ["a", "b", "empty"] {
            let folder = tree.join(name);
            fs::create_dir_all(&folder).unwrap();
            if name != "empty" {
                fs::write(folder.join("данные"), []).unwrap();
            }
        }
        let items = snapshot(&[tree]).unwrap();
        assert_eq!(items.len(), 6);
        assert!(items.iter().all(|e| e.size == 0));
        let big = tmp.path().join("large");
        let file = fs::File::create(&big).unwrap();
        for size in [1, 100, 1024, 2048, 4096, 5120, 10240] {
            let len = (size as u64) << 20;
            file.set_len(len).unwrap();
            assert_eq!(snapshot(std::slice::from_ref(&big)).unwrap()[0].size, len);
        }
    }

    #[test]
    fn rejects_entire_selection_on_unsafe_names_and_devices() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("ok");
        fs::write(&good, []).unwrap();
        for name in [
            "con.txt",
            "LPT9",
            "COM¹.txt",
            "question?",
            "name.",
            "back\\slash",
            "file:stream",
            "OK",
        ] {
            let bad = tmp.path().join(name);
            fs::write(&bad, []).unwrap();
            assert!(snapshot(&[good.clone(), bad]).is_err());
        }
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(tmp.path(), &alias).unwrap();
        assert!(snapshot(&[alias.join("ok")]).is_err());
        assert!(snapshot(&["/dev/null".into()]).is_err());
        let folder = tmp.path().join("a".repeat(220));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("b".repeat(40)), []).unwrap();
        assert!(snapshot(&[folder]).is_err());
    }
}
