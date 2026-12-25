#[macro_use]
mod i18n;
mod changelog;
mod clipboard_files;
mod desktop;
mod display;
mod gpu;
mod import_ui;
mod monitors;
mod profiles_ui;
mod rdp;
mod rdp_input;
mod rdp_ui;
mod remmina;
mod secrets;
mod settings_ui;
mod sftp;
mod sftp_ui;
mod store;
mod sync;
mod sync_ui;
mod transfer;
mod transfer_ui;
mod ui;
mod update_install;
mod updates;
mod webdav;
mod webdav_ui;

use adw::prelude::*;

const APP_ID: &str = "io.github.rdpmanager.RdpManager";

fn build_version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match include_str!("../data/deb-revision").trim() {
        "" => version.to_owned(),
        revision => format!("{version}-{revision}"),
    }
}

fn theme_scheme(theme: &str) -> Option<adw::ColorScheme> {
    match theme {
        "system" => Some(adw::ColorScheme::Default),
        "light" => Some(adw::ColorScheme::ForceLight),
        "dark" => Some(adw::ColorScheme::ForceDark),
        _ => None,
    }
}

fn install_theme_action(app: &adw::Application) {
    use gtk::{gio, glib};
    use std::io::Write;

    let config = glib::user_config_dir().join("rdp-manager");
    let path = config.join("theme");
    let saved = std::fs::read_to_string(&path).unwrap_or_default();
    let (theme, scheme) = theme_scheme(saved.trim())
        .map(|scheme| (saved.trim(), scheme))
        .unwrap_or(("system", adw::ColorScheme::Default));
    adw::StyleManager::default().set_color_scheme(scheme);
    let action = gio::SimpleAction::new_stateful(
        "theme",
        Some(glib::VariantTy::STRING),
        &theme.to_variant(),
    );
    action.connect_change_state(move |action, value| {
        let Some(theme) = value.and_then(glib::Variant::str) else {
            return;
        };
        let Some(scheme) = theme_scheme(theme) else {
            return;
        };
        adw::StyleManager::default().set_color_scheme(scheme);
        action.set_state(&theme.to_variant());
        let save = || -> std::io::Result<()> {
            std::fs::create_dir_all(&config)?;
            let mut file = tempfile::NamedTempFile::new_in(&config)?;
            writeln!(file, "{theme}")?;
            file.persist(&path)?;
            Ok(())
        };
        if let Err(error) = save() {
            eprintln!(
                "{}",
                tr_format!(
                    "Не удалось сохранить тему: {error}",
                    "Could not save theme: {error}"
                )
            );
        }
    });
    app.add_action(&action);
}

fn main() -> gtk::glib::ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--probe-h264")) {
        return gpu::child();
    }
    if std::env::args().skip(1).any(|arg| arg == "--diagnostics") {
        println!("{}", rdp::diagnostics());
        return gtk::glib::ExitCode::SUCCESS;
    }
    desktop::resources();
    let app = adw::Application::builder().application_id(APP_ID).build();
    let restart_requested = std::rc::Rc::new(std::cell::Cell::new(false));
    let restart = gtk::gio::SimpleAction::new("restart-after-update", None);
    let restart_flag = restart_requested.clone();
    let weak_app = app.downgrade();
    restart.connect_activate(move |_, _| {
        if let Some(app) = weak_app.upgrade() {
            for window in app.windows() {
                window.close();
            }
            if app.windows().is_empty() {
                restart_flag.set(true);
                app.quit();
            }
        }
    });
    app.add_action(&restart);
    app.connect_startup(|app| {
        install_theme_action(app);
        updates::install_channel_action(app);
        i18n::install_action(app);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::IconTheme::for_display(&display).add_resource_path("/io/github/rdpmanager/RdpManager/icons");
            let css = gtk::CssProvider::new();
            css.load_from_string("button.fullscreen-server { min-height: 0; padding: 3px 8px; }
                progressbar.update-line trough, progressbar.update-line progress { min-height: 3px; min-width: 0; }
                progressbar.update-bar trough, progressbar.update-bar progress { min-height: 7px; border-radius: 4px; }
                progressbar.update-bar trough { background-color: alpha(currentColor, 0.16); }
                progressbar.update-line progress, progressbar.update-bar progress { background-color: #26a269; background-image: none; }");
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        if let (Some(display), Some(path)) = (
            gtk::gdk::Display::default(),
            std::env::var_os("RDP_MANAGER_ICON_PATH"),
        ) {
            gtk::IconTheme::for_display(&display).add_search_path(std::path::PathBuf::from(path));
        }
        gtk::Window::set_default_icon_name(APP_ID);
    });
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            match store::Store::open_default() {
                Ok(store) => {
                    let state = ui::State::new(store);
                    let (window, _) = ui::create_window(app, state.clone());
                    window.present();
                    desktop::offer(&window);
                    sync_ui::start(&state);
                    gtk::glib::timeout_add_local_once(
                        std::time::Duration::from_millis(80),
                        move || {
                            if state.store.has_gpu_profile() {
                                gpu::start();
                            }
                        },
                    );
                }
                Err(error) => {
                    let window = adw::ApplicationWindow::builder()
                        .application(app)
                        .title("Linux RDP Manager")
                        .default_width(600)
                        .default_height(300)
                        .build();
                    let status = adw::StatusPage::builder()
                        .title(tr!(
                            "Не удалось открыть базу данных",
                            "Could not open the database"
                        ))
                        .description(error.to_string())
                        .build();
                    window.set_content(Some(&status));
                    window.present();
                }
            }
        }
    });
    let status = app.run();
    rdp::shutdown();
    gpu::shutdown();
    if restart_requested.get() {
        use std::os::unix::process::CommandExt;
        drop(app);
        let error = match update_install::restart_command() {
            Ok(mut command) => command.exec().to_string(),
            Err(err) => err.to_string(),
        };
        eprintln!("[rdp-update] restart failed: {error}");
        return gtk::glib::ExitCode::FAILURE;
    }
    status
}
