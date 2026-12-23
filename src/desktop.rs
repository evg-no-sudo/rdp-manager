use crate::APP_ID;
use adw::prelude::*;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub fn resources() {
    gtk::gio::resources_register_include!("icons.gresource").expect("embedded icons");
    // GdkPixbuf needs absolute module paths, but AppImage mounts change on every run.
    if let Some(dir) =
        std::env::var_os("APPDIR").filter(|_| crate::update_install::image_path().is_ok())
    {
        let lib = Path::new(&dir).join("usr/lib/rdp-manager/lib");
        if let (Ok(cache), Ok(tmp)) = (
            fs::read_to_string(lib.join("svg.cache")),
            tempfile::tempdir(),
        ) {
            let info = format!("{:?}\n{cache}", lib.join("libpixbufloader-svg.so"));
            if fs::write(tmp.path().join("loaders.cache"), info).is_ok() {
                if let Some(path) = tmp.path().to_str() {
                    if let Err(e) = gdk_pixbuf::Pixbuf::init_modules(path) {
                        eprintln!("[icons] {e}");
                    }
                }
            }
        }
    }
}

fn launcher(image: &Path) -> io::Result<String> {
    let path = image
        .to_str()
        .filter(|s| image.is_absolute() && !s.chars().any(char::is_control))
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    // Desktop Entry escaping is decoded before Exec quoting and field codes.
    let mut quoted = String::new();
    for c in path.chars() {
        if matches!(c, '\\' | '"' | '$' | '`') {
            quoted.push_str("\\\\");
        }
        if c == '%' {
            quoted.push('%');
        }
        if c == '\\' {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    Ok(
        include_str!("../data/io.github.rdpmanager.RdpManager.desktop")
            .lines()
            .map(|line| {
                if line.starts_with("Exec=") {
                    format!("Exec=\"{quoted}\"")
                } else if line.starts_with("Icon=") {
                    format!("Icon={APP_ID}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\nX-RDPManager-AppImage=true\n",
    )
}

fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(data)?;
    tmp.persist(path)?;
    Ok(())
}

fn install(data: &Path, image: &Path) -> io::Result<()> {
    let desktop = launcher(image)?;
    let entry = data.join(format!("applications/{APP_ID}.desktop"));
    if entry.exists()
        && !fs::read_to_string(&entry)?
            .lines()
            .any(|s| s == "X-RDPManager-AppImage=true")
    {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let icons = data.join("icons/hicolor");
    write(
        &icons.join(format!("scalable/apps/{APP_ID}.svg")),
        include_bytes!("../data/icons/hicolor/scalable/apps/io.github.rdpmanager.RdpManager.svg"),
    )?;
    write(
        &icons.join(format!("128x128/apps/{APP_ID}.png")),
        include_bytes!("../data/icons/hicolor/128x128/apps/io.github.rdpmanager.RdpManager.png"),
    )?;
    write(&entry, desktop.as_bytes())
}

pub fn offer(parent: &adw::ApplicationWindow) {
    let Ok(image) = crate::update_install::image_path() else {
        return;
    };
    let data = gtk::glib::user_data_dir();
    let skip = gtk::glib::user_config_dir().join("rdp-manager/skip-integration");
    let file = format!("applications/{APP_ID}.desktop");
    if skip.exists() || Path::new("/usr/share").join(&file).exists() {
        return;
    }
    if let Ok(existing) = fs::read_to_string(data.join(&file)) {
        if !existing.lines().any(|s| s == "X-RDPManager-AppImage=true")
            || launcher(&image).ok().as_ref() == Some(&existing)
        {
            return;
        }
    }
    let never = gtk::CheckButton::with_label(tr!("Больше не спрашивать", "Don't ask again"));
    let dialog=adw::AlertDialog::builder()
        .heading(tr!("Добавить Linux RDP Manager в меню приложений?","Add Linux RDP Manager to the applications menu?"))
        .body(tr!("Ярлык откроет AppImage из текущей папки. Если переместите файл, запустите его ещё раз, чтобы обновить ярлык.","The shortcut will open this AppImage from its current folder. If you move the file, launch it again to update the shortcut."))
        .extra_child(&never).build();
    dialog.add_response("later", tr!("Не сейчас", "Not now"));
    dialog.add_response("add", tr!("Добавить", "Add"));
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("later");
    let weak = parent.downgrade();
    dialog.connect_response(None, move |_, id| {
        let result = if id == "add" {
            install(&data, &image)
        } else if never.is_active() {
            write(&skip, b"1")
        } else {
            Ok(())
        };
        if let (Err(error), Some(parent)) = (result, weak.upgrade()) {
            let alert = adw::AlertDialog::builder()
                .heading(tr!(
                    "Не удалось сохранить настройки ярлыка",
                    "Could not save shortcut settings"
                ))
                .body(error.to_string())
                .build();
            alert.add_response("close", tr!("Закрыть", "Close"));
            alert.present(Some(&parent));
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcut_handles_spaces_moves_and_existing_launchers() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let entry = data.join(format!("applications/{APP_ID}.desktop"));
        install(data, Path::new("/tmp/100% RDP.AppImage")).unwrap();
        assert!(fs::read_to_string(&entry)
            .unwrap()
            .contains("Exec=\"/tmp/100%% RDP.AppImage\""));
        install(data, Path::new("/tmp/moved")).unwrap();
        assert!(fs::read_to_string(&entry)
            .unwrap()
            .contains("Exec=\"/tmp/moved\""));
        assert!(launcher(Path::new("/app\nExec=unexpected")).is_err());
        fs::write(&entry, "custom").unwrap();
        assert!(install(data, Path::new("/tmp/test")).is_err());
        assert_eq!(fs::read_to_string(entry).unwrap(), "custom");
    }
}
