mod panel;
use adw::prelude::*;
use gtk::{gio, glib};
pub use panel::Panel;
use std::io::Read;
use std::rc::Rc;
use std::time::Duration;

pub const REPOSITORY: &str = "https://github.com/evg-no-sudo/rdp-manager";
const RELEASES_API: &str =
    "https://api.github.com/repos/evg-no-sudo/rdp-manager/releases?per_page=100";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Channel {
    Stable,
    Beta,
}

impl Channel {
    fn parse(value: &str) -> Self {
        if value == "beta" {
            Self::Beta
        } else {
            Self::Stable
        }
    }

    fn current() -> Self {
        gio::Application::default()
            .and_then(|app| app.action_state("update-channel"))
            .and_then(|value| value.get::<String>())
            .map_or(Self::Stable, |value| Self::parse(&value))
    }
}

pub fn install_channel_action(app: &adw::Application) {
    let dir = glib::user_config_dir().join("rdp-manager");
    let path = dir.join("update-channel");
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    let initial = if Channel::parse(saved.trim()) == Channel::Beta {
        "beta"
    } else {
        "stable"
    };
    let action = gio::SimpleAction::new_stateful(
        "update-channel",
        Some(glib::VariantTy::STRING),
        &initial.to_variant(),
    );
    action.connect_change_state(move |action, value| {
        let Some(channel @ ("stable" | "beta")) = value.and_then(glib::Variant::str) else {
            return;
        };
        let save = || -> std::io::Result<()> {
            use std::io::Write;
            std::fs::create_dir_all(&dir)?;
            let mut file = tempfile::NamedTempFile::new_in(&dir)?;
            writeln!(file, "{channel}")?;
            file.persist(&path)?;
            Ok(())
        };
        if let Err(error) = save() {
            eprintln!("[rdp-update] {error}");
            return;
        }
        action.set_state(&channel.to_variant());
    });
    app.add_action(&action);
}

#[derive(PartialOrd, Ord, PartialEq, Eq, Debug)]
enum Stage {
    Beta(u32),
    Rc(u32),
    Stable,
}

fn version_parts(tag: &str) -> Option<(u32, u32, u32, Stage)> {
    fn number(s: &str) -> Option<u32> {
        if s.len() > 1 && s.starts_with('0') || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }
    let (version, stage) = match tag.split_once('-') {
        None => (tag, Stage::Stable),
        Some((base, suffix)) => (
            base,
            if let Some(n) = suffix.strip_prefix("rc.") {
                Stage::Rc(number(n)?)
            } else if let Some(n) = suffix.strip_prefix("beta.") {
                Stage::Beta(number(n)?)
            } else {
                // Historical packages omit the trailing -beta in the installed version.
                Stage::Beta(number(suffix.strip_suffix("-beta").unwrap_or(suffix))?)
            },
        ),
    };
    let mut parts = version.split('.');
    let result = (
        number(parts.next()?)?,
        number(parts.next()?)?,
        number(parts.next()?)?,
        stage,
    );
    parts.next().is_none().then_some(result)
}

pub fn asset_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix('v')?;
    version_parts(version)?;
    Some(version.strip_suffix("-beta").unwrap_or(version))
}

fn find_update(releases: Vec<Release>, installed: &str, channel: Channel) -> Option<String> {
    let installed = version_parts(installed)?;
    releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = version_parts(r.tag_name.strip_prefix('v')?)?;
            if channel == Channel::Stable && (r.prerelease || version.3 != Stage::Stable) {
                return None;
            }
            (version > installed).then_some((version, r.tag_name))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, tag)| tag)
}

fn fetch_update(channel: Channel) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("Linux-RDP-Manager")
        .build()?
        .get(RELEASES_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()?
        .error_for_status()?;
    let mut body = Vec::new();
    response.take(MAX_RESPONSE + 1).read_to_end(&mut body)?;
    if body.len() as u64 > MAX_RESPONSE {
        return Err("GitHub release list is too large".into());
    }
    Ok(find_update(
        serde_json::from_slice(&body)?,
        &crate::build_version(),
        channel,
    ))
}

async fn request_update(channel: Channel) -> Result<Option<String>, String> {
    gio::spawn_blocking(move || fetch_update(channel).map_err(|error| error.to_string()))
        .await
        .map_err(|_| "Update check interrupted".to_owned())?
}

fn open_release(tag: &str) {
    let url = format!("{REPOSITORY}/releases/tag/{tag}");
    let _ = gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>);
}

fn offer_update(parent: &impl IsA<gtk::Widget>, tag: &str, panel: &Rc<Panel>) {
    if panel.busy() {
        return;
    }
    use crate::update_install::{self, Target};

    let target = update_install::target();
    if target == Target::Manual {
        open_release(tag);
        return;
    };
    let version = tag.trim_start_matches('v');
    let dialog = adw::AlertDialog::builder()
        .heading(tr_format!("Доступна версия {version}", "Version {version} is available"))
        .body(if target == Target::AppImage {
            tr!("Клиент проверит подпись и заменит текущий файл AppImage. Имя файла и профили сохранятся.", "The app will verify the signature and replace the current AppImage, keeping the filename and profiles.")
        } else {
            tr!(
            "Клиент скачает и проверит пакет. Для установки может потребоваться системная авторизация.",
            "The app will download and verify the package. Installation may require system authorization."
            )
        })
        .build();
    dialog.add_responses(&[
        ("close", tr!("Закрыть", "Close")),
        ("release", tr!("Открыть релиз", "Open Release")),
        ("install", tr!("Установить", "Install")),
    ]);
    dialog.set_default_response(Some("close"));
    dialog.set_close_response("close");
    let panel = panel.clone();
    let about = parent
        .as_ref()
        .downcast_ref::<adw::AboutDialog>()
        .map(|a| a.downgrade());
    let tag = tag.to_owned();
    dialog.connect_response(None, move |_, response| match response {
        "release" => open_release(&tag),
        "install" => {
            if let Some(about) = about.as_ref().and_then(|a| a.upgrade()) {
                about.close();
            }
            panel.start(tag.clone(), target);
        }
        _ => {}
    });
    dialog.present(Some(parent));
}

pub fn check_on_startup(panel: &Rc<Panel>) {
    let weak = Rc::downgrade(panel);
    let button = &panel.root;
    let generation = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let refresh = move || {
        let Some(panel) = weak.upgrade() else { return };
        panel.available(None);
        let id = generation.get() + 1;
        generation.set(id);
        let (generation, weak) = (generation.clone(), weak.clone());
        let channel = Channel::current();
        glib::MainContext::default().spawn_local(async move {
            if let (Ok(Some(new)), Some(panel)) = (request_update(channel).await, weak.upgrade()) {
                if id == generation.get() && channel == Channel::current() {
                    panel.available(Some(new));
                }
            }
        });
    };
    refresh();
    if let Some(action) =
        gio::Application::default().and_then(|app| app.lookup_action("update-channel"))
    {
        let handler = std::cell::Cell::new(Some(
            action.connect_notify_local(Some("state"), move |_, _| refresh()),
        ));
        button.connect_destroy(move |_| {
            if let Some(id) = handler.take() {
                action.disconnect(id);
            }
        });
    }
}

pub fn check(parent: &adw::AboutDialog, panel: Rc<Panel>) {
    if panel.busy() {
        parent.close();
        return;
    }

    let dialog = adw::AlertDialog::builder()
        .heading(tr!("Проверка обновлений", "Check for Updates"))
        .body(tr!(
            "Запрашиваем список релизов GitHub…",
            "Checking GitHub releases…"
        ))
        .build();
    dialog.add_response("close", tr!("Закрыть", "Close"));
    dialog.set_close_response("close");
    dialog.set_default_response(Some("close"));
    dialog.present(Some(parent));

    let weak_dialog = dialog.downgrade();
    let about = parent.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let channel = Channel::current();
        let result = request_update(channel).await;
        if channel != Channel::current() { if let Some(dialog) = weak_dialog.upgrade() {dialog.close();} return; }
        let Some(dialog) = weak_dialog.upgrade() else {
            return;
        };
        match result {
            Ok(Some(tag)) if crate::update_install::target() != crate::update_install::Target::Manual => {
                if dialog.is_visible() {
                    dialog.close();
                    if let Some(parent) = about.upgrade() {
                        offer_update(&parent, &tag,&panel);
                    }
                }
            }
            Ok(Some(tag)) => {
                let version = tag.trim_start_matches('v');
                dialog.set_body(&tr_format!(
                    "Доступна версия {version}. На странице релиза можно скачать пакет для своей системы.",
                    "Version {version} is available. You can download the package for your system from the release page."
                ));
                dialog.add_response("release", tr!("Открыть релиз", "Open Release"));
                dialog.connect_response(Some("release"), move |_, _| open_release(&tag));
            }
            Ok(None) => dialog.set_body(tr!(
                "Новых версий нет.",
                "No newer version is available."
            )),
            _ => dialog.set_body(tr!(
                "Не удалось проверить обновления. Проверьте подключение к интернету и повторите попытку.",
                "Could not check for updates. Check your internet connection and try again."
            )),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_newest_published_build_including_betas() {
        let releases = || {
            serde_json::from_str(
                r#"[
            {"tag_name":"v0.1.0-99-beta","prerelease":true,"draft":true},
            {"tag_name":"v0.1.0-9-beta","prerelease":true,"draft":false},
            {"tag_name":"v0.1.0-100-beta","prerelease":true,"draft":false},
            {"tag_name":"v0.1.0-42-beta","prerelease":true,"draft":false},
            {"tag_name":"unrelated","prerelease":true,"draft":false}
        ]"#,
            )
            .unwrap()
        };
        assert_eq!(
            find_update(releases(), "0.1.0-42", Channel::Beta).as_deref(),
            Some("v0.1.0-100-beta")
        );
        assert_eq!(find_update(releases(), "0.1.0-100", Channel::Beta), None);
    }

    #[test]
    fn channels_and_upgrade_order() {
        let check = |installed, channel| {
            find_update(
                serde_json::from_str(
                    r#"[
            {"tag_name":"v1.0.0","draft":false,"prerelease":false},
            {"tag_name":"v1.1.0-rc.2","draft":false,"prerelease":false},
            {"tag_name":"v1.1.0-rc.10","draft":false,"prerelease":true},
            {"tag_name":"v1.2.0","draft":true,"prerelease":false},
            {"tag_name":"v1.0.1","draft":false,"prerelease":true}
        ]"#,
                )
                .unwrap(),
                installed,
                channel,
            )
        };
        assert_eq!(Channel::parse("invalid"), Channel::Stable);
        assert_eq!(
            check("0.1.0-62", Channel::Stable).as_deref(),
            Some("v1.0.0")
        );
        assert_eq!(
            check("1.0.0-rc.1", Channel::Stable).as_deref(),
            Some("v1.0.0")
        );
        assert_eq!(
            check("1.0.0", Channel::Beta).as_deref(),
            Some("v1.1.0-rc.10")
        );
        assert_eq!(check("1.1.0-rc.1", Channel::Stable), None);
        assert_eq!(check("1.1.0", Channel::Beta), None);
        assert!(version_parts("1.0.0-beta.2") < version_parts("1.0.0-rc.1"));
    }
    #[test]
    fn validates_release_names() {
        for tag in [
            "v../",
            "v1.0.0-rc.",
            "v1.0.0+1",
            "v1.0.0-rc.1-beta",
            "v1.0.0/foo",
            "v1.0",
            "vv1.0.0",
        ] {
            assert_eq!(asset_version(tag), None);
        }
        assert_eq!(asset_version("v0.1.0-63-beta"), Some("0.1.0-63"));
        assert_eq!(asset_version("v1.0.0-rc.1"), Some("1.0.0-rc.1"));
        assert_eq!(asset_version("v1.0.0"), Some("1.0.0"));
    }
}
