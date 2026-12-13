use adw::prelude::*;
use gtk::{gio, glib};
use std::io::Read;
use std::time::Duration;

pub const REPOSITORY: &str = "https://github.com/evg-no-sudo/rdp-manager";
const RELEASES_API: &str =
    "https://api.github.com/repos/evg-no-sudo/rdp-manager/releases?per_page=30";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
}

fn version_parts(tag: &str) -> Option<(u32, u32, u32, u32)> {
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let version = version.strip_suffix("-beta").unwrap_or(version);
    let (version, revision) = version.split_once('-')?;
    let mut parts = version.split('.');
    let result = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        revision.parse().ok()?,
    );
    parts.next().is_none().then_some(result)
}

fn find_update(releases: Vec<Release>, installed: &str) -> Option<String> {
    let installed = version_parts(installed)?;
    releases
        .into_iter()
        .filter(|release| !release.draft && release.tag_name.starts_with('v'))
        .filter_map(|release| {
            let version = version_parts(&release.tag_name)?;
            (version > installed).then_some((version, release.tag_name))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, tag)| tag)
}

fn fetch_update() -> Result<Option<String>, Box<dyn std::error::Error>> {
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
    ))
}

async fn request_update() -> Result<Option<String>, String> {
    gio::spawn_blocking(|| fetch_update().map_err(|error| error.to_string()))
        .await
        .map_err(|_| "Update check interrupted".to_owned())?
}

fn open_release(tag: &str) {
    let url = format!("{REPOSITORY}/releases/tag/{tag}");
    let _ = gio::AppInfo::launch_default_for_uri(&url, None::<&gio::AppLaunchContext>);
}

fn offer_update(parent: &impl IsA<gtk::Widget>, tag: &str) {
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
    dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
    let parent_ref = parent.as_ref().downgrade();
    let tag = tag.to_owned();
    dialog.connect_response(None, move |_, response| match response {
        "release" => open_release(&tag),
        "install" => {
            if let Some(parent) = parent_ref.upgrade() {
                install_update(&parent, tag.clone(), target);
            }
        }
        _ => {}
    });
    dialog.present(Some(parent));
}

fn install_update(parent: &gtk::Widget, tag: String, target: crate::update_install::Target) {
    let progress = adw::AlertDialog::builder()
        .heading(tr!("Установка обновления", "Installing Update"))
        .body(if target == crate::update_install::Target::AppImage {
            tr!("Скачиваем и проверяем AppImage…", "Downloading and verifying the AppImage…")
        } else {
            tr!(
            "Скачиваем и проверяем пакет. Когда появится системный запрос, подтвердите установку.",
            "Downloading and verifying the package. Confirm installation when the system prompts you."
            )
        })
        .can_close(false)
        .build();
    progress.present(Some(parent));
    let parent = parent.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let install_tag = tag.clone();
        let result = gio::spawn_blocking(move || {
            crate::update_install::install(&install_tag, target)
                .map_err(|error| error.to_string())
        })
        .await;
        progress.force_close();
        let Some(parent) = parent.upgrade() else {
            return;
        };
        let installed = matches!(&result, Ok(Ok(true)));
        let text = match result {
            Ok(Ok(true)) => tr!(
                "Обновление установлено. При перезапуске открытые RDP-подключения закроются.",
                "The update is installed. Restarting will close open RDP connections."
            ),
            Ok(Ok(false)) => tr!("Установка отменена.", "Installation was canceled."),
            Ok(Err(error)) => {
                eprintln!("[rdp-update] {error}");
                tr!(
                    "Не удалось проверить или установить пакет. Его можно скачать со страницы релиза.",
                    "Could not verify or install the package. You can download it from the release page."
                )
            }
            Err(_) => tr!("Установка прервана.", "Installation was interrupted."),
        };
        let result_dialog = adw::AlertDialog::builder()
            .heading(tr!("Обновление", "Update"))
            .body(text)
            .build();
        result_dialog.add_responses(&[
            ("close", tr!("Закрыть", "Close")),
            ("release", tr!("Открыть релиз", "Open Release")),
        ]);
        result_dialog.set_close_response("close");
        result_dialog.connect_response(Some("release"), move |_, _| open_release(&tag));
        if installed {
            result_dialog.add_response("restart", tr!("Перезапустить", "Restart"));
            result_dialog.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
            result_dialog.connect_response(Some("restart"), |_, _| {
                if let Some(app) = gio::Application::default() {
                    app.activate_action("restart-after-update", None);
                }
            });
        }
        result_dialog.present(Some(&parent));
    });
}

pub fn check_on_startup() -> gtk::Button {
    let button = gtk::Button::with_label(tr!("↑ Обновление", "↑ Update"));
    button.set_visible(false);
    button.set_tooltip_text(Some(tr!("Доступно обновление", "Update available")));
    let weak_button = button.downgrade();
    glib::MainContext::default().spawn_local(async move {
        if let (Ok(Some(tag)), Some(button)) = (request_update().await, weak_button.upgrade()) {
            button.connect_clicked(move |button| offer_update(button, &tag));
            button.set_visible(true);
        }
    });
    button
}

pub fn check(parent: &adw::AboutDialog) {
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
        let result = request_update().await;
        let Some(dialog) = weak_dialog.upgrade() else {
            return;
        };
        match result {
            Ok(Some(tag)) if crate::update_install::target() != crate::update_install::Target::Manual => {
                if dialog.is_visible() {
                    dialog.close();
                    if let Some(parent) = about.upgrade() {
                        offer_update(&parent, &tag);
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
            {"tag_name":"v0.1.0-99-beta","draft":true},
            {"tag_name":"v0.1.0-9-beta","draft":false},
            {"tag_name":"v0.1.0-100-beta","draft":false},
            {"tag_name":"v0.1.0-42-beta","draft":false},
            {"tag_name":"unrelated","draft":false}
        ]"#,
            )
            .unwrap()
        };
        assert_eq!(
            find_update(releases(), "0.1.0-42").as_deref(),
            Some("v0.1.0-100-beta")
        );
        assert_eq!(find_update(releases(), "0.1.0-100"), None);
    }
}
