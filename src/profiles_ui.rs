use crate::secrets;
use crate::{
    store::{Profile, SessionOptions},
    ui::State,
};
use adw::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use zeroize::Zeroizing;

fn update_folder_arrow(toggle: &gtk::Button, collapsed: bool) {
    toggle.set_icon_name(if collapsed {
        "pan-end-symbolic"
    } else {
        "pan-down-symbolic"
    });
    toggle.set_tooltip_text(Some(if collapsed {
        tr!("Развернуть папку", "Expand Folder")
    } else {
        tr!("Свернуть папку", "Collapse Folder")
    }));
}

pub(crate) fn update_folder_visibility(state: &Rc<State>, folder: &str) {
    let collapsed = !state.expanded_folders.borrow().contains(folder);
    for list in state
        .lists
        .borrow()
        .iter()
        .filter_map(|view| view.list.upgrade())
    {
        let mut child = list.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if widget.is::<adw::ActionRow>() || widget.widget_name() != folder {
                continue;
            }
            if let Some(button) = widget
                .first_child()
                .and_then(|heading| heading.first_child())
                .and_downcast::<gtk::Button>()
            {
                update_folder_arrow(&button, collapsed);
            }
            break;
        }
        list.invalidate_filter();
    }
    let state = state.clone();
    gtk::glib::idle_add_local_once(move || state.save_view_preferences());
}

fn folder_header(state: &Rc<State>, folder: &str) -> gtk::ListBoxRow {
    let heading = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let title = if folder.is_empty() {
        tr!("Без папки", "Ungrouped")
    } else {
        folder
    };
    let toggle = gtk::Button::new();
    update_folder_arrow(&toggle, !state.expanded_folders.borrow().contains(folder));
    toggle.add_css_class("flat");
    let toggle_state = state.clone();
    let toggle_folder = folder.to_owned();
    toggle.connect_clicked(move |_| {
        let mut expanded = toggle_state.expanded_folders.borrow_mut();
        if !expanded.remove(&toggle_folder) {
            expanded.insert(toggle_folder.clone());
        }
        drop(expanded);
        update_folder_visibility(&toggle_state, &toggle_folder);
    });
    heading.append(&toggle);
    let title = gtk::Label::builder()
        .label(title)
        .hexpand(true)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    title.add_css_class("heading");
    heading.append(&title);
    if !folder.is_empty() {
        let rename = gtk::Button::from_icon_name("rdpm-document-edit-symbolic");
        rename.set_tooltip_text(Some(tr!("Переименовать папку", "Rename Folder")));
        rename.add_css_class("flat");
        let state = state.clone();
        let folder = folder.to_owned();
        rename.connect_clicked(move |button| {
            let Some(window) = button.root().and_downcast::<gtk::Window>() else {
                return;
            };
            rename_folder(&window, state.clone(), folder.clone());
        });
        heading.append(&rename);
    }
    let row = gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .child(&heading)
        .build();
    row.set_widget_name(folder);
    row
}

fn rename_folder(window: &gtk::Window, state: Rc<State>, old: String) {
    let dialog = adw::AlertDialog::builder()
        .heading(tr!("Переименовать папку", "Rename Folder"))
        .build();
    let entry = gtk::Entry::builder()
        .text(&old)
        .max_length(80)
        .activates_default(true)
        .build();
    dialog.set_extra_child(Some(&entry));
    dialog.add_responses(&[
        ("cancel", tr!("Отмена", "Cancel")),
        ("rename", tr!("Переименовать", "Rename")),
    ]);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("rename"));
    dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
    let weak_window = window.downgrade();
    dialog.connect_response(None, move |_, response| {
        if response != "rename" {
            return;
        }
        let value = entry.text();
        let new = value.trim();
        match state.store.rename_folder(&old, new) {
            Ok(()) => {
                let mut expanded = state.expanded_folders.borrow_mut();
                if expanded.remove(&old) {
                    expanded.insert(new.to_owned());
                }
                drop(expanded);
                if state.fullscreen_folder.borrow().as_deref() == Some(old.as_str()) {
                    state.fullscreen_folder.replace(Some(new.to_owned()));
                }
                state.save_view_preferences();
                refresh(&state);
            }
            Err(error) => {
                if let Some(window) = weak_window.upgrade() {
                    let alert = adw::AlertDialog::builder()
                        .heading(tr!(
                            "Не удалось переименовать папку",
                            "Could not rename the folder"
                        ))
                        .body(error.to_string())
                        .build();
                    alert.add_response("close", tr!("Закрыть", "Close"));
                    alert.present(Some(&window));
                }
            }
        }
    });
    dialog.present(Some(window));
}

pub(crate) fn sort_profiles(
    profiles: &mut [&Profile],
    folders: &std::collections::HashMap<String, String>,
    counts: &std::collections::HashMap<String, u64>,
    frequently: bool,
) {
    profiles.sort_by_cached_key(|profile| {
        let count = if frequently {
            counts.get(&profile.uid).copied().unwrap_or(0)
        } else {
            0
        };
        (
            folders.get(&profile.uid),
            std::cmp::Reverse(count),
            profile.name.to_lowercase(),
        )
    });
}

pub fn refresh(state: &Rc<State>) {
    state
        .lists
        .borrow_mut()
        .retain(|view| view.list.upgrade().is_some());
    let folders = state.store.profile_folders().unwrap_or_default();
    let profiles = state.store.profiles();
    let counts = state.store.connection_counts().unwrap_or_default();
    for view in state.lists.borrow().iter() {
        let Some(list) = view.list.upgrade() else {
            continue;
        };
        let frequently = view.frequently();
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        match &profiles {
            Err(error) => {
                let label = gtk::Label::new(Some(&tr_format!(
                    "Ошибка чтения профилей: {error}",
                    "Could not load profiles: {error}"
                )));
                label.set_wrap(true);
                list.append(&label);
            }
            Ok(profiles) if profiles.is_empty() => {
                list.append(&gtk::Label::new(Some(tr!(
                    "Нет сохранённых профилей",
                    "No saved profiles"
                ))));
            }
            Ok(profiles) => {
                let mut profiles: Vec<_> = profiles.iter().collect();
                sort_profiles(&mut profiles, &folders, &counts, frequently);
                let mut previous = None;
                for profile in profiles {
                    let folder = folders.get(&profile.uid).map(String::as_str).unwrap_or("");
                    if previous != Some(folder) {
                        list.append(&folder_header(state, folder));
                        previous = Some(folder);
                    }
                    let row = adw::ActionRow::builder()
                        .title(&profile.name)
                        .subtitle(tr_format!(
                            "{} · порт {}",
                            "{} · port {}",
                            profile.host,
                            profile.port
                        ))
                        .title_lines(1)
                        .subtitle_lines(1)
                        .activatable(true)
                        .build();
                    row.set_use_markup(false);
                    row.set_widget_name(
                        folders.get(&profile.uid).map(String::as_str).unwrap_or(""),
                    );

                    row.set_tooltip_text(Some(tr!(
                        "Открыть настройки профиля",
                        "Open profile settings"
                    )));
                    let connect = gtk::Button::builder()
                        .icon_name("rdpm-media-playback-start-symbolic")
                        .tooltip_text(tr!("Подключиться", "Connect"))
                        .valign(gtk::Align::Center)
                        .build();
                    row.add_suffix(&connect);
                    let more = gtk::MenuButton::builder()
                        .icon_name("rdpm-view-more-symbolic")
                        .valign(gtk::Align::Center)
                        .tooltip_text(tr!("Действия с подключением", "Connection Actions"))
                        .build();
                    let popover = gtk::Popover::new();
                    let clone_button = gtk::Button::with_label(tr!("Клонировать…", "Duplicate…"));
                    let actions = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    clone_button.add_css_class("flat");
                    actions.append(&clone_button);
                    let delete = gtk::Button::with_label(tr!("Удалить…", "Delete…"));
                    delete.add_css_class("flat");
                    delete.add_css_class("error");
                    actions.append(&delete);
                    popover.set_child(Some(&actions));
                    let delete_state = state.clone();
                    let selected = profile.clone();
                    let menu = popover.downgrade();
                    delete.connect_clicked(move |button| {
                        if let Some(window) = button.root().and_downcast::<adw::ApplicationWindow>()
                        {
                            if let Some(menu) = menu.upgrade() {
                                menu.popdown();
                            }
                            confirm_delete(&window, delete_state.clone(), selected.clone());
                        }
                    });
                    more.set_popover(Some(&popover));
                    row.add_suffix(&more);
                    let weak_popover = popover.downgrade();
                    let clone_state = state.clone();
                    let source = profile.clone();
                    clone_button.connect_clicked(move |button| {
                        if let Some(window) = button.root().and_downcast::<adw::ApplicationWindow>()
                        {
                            if let Some(popover) = weak_popover.upgrade() {
                                popover.popdown();
                            }
                            let uid = source.uid.clone();
                            let mut draft = source.clone();
                            draft.id = None;
                            draft.uid = gtk::glib::uuid_string_random().into();
                            let profiles = clone_state.store.profiles().unwrap_or_default();
                            draft.name = tr_format!("{} (копия)", "{} (copy)", source.name);
                            for index in 2..=profiles.len() + 2 {
                                if !profiles.iter().any(|p| p.name == draft.name) {
                                    break;
                                }
                                draft.name = tr_format!(
                                    "{} (копия {index})",
                                    "{} (copy {index})",
                                    source.name
                                );
                            }
                            edit_draft(&window, clone_state.clone(), draft, Some(uid));
                        }
                    });

                    let connection_state = state.clone();
                    let connection_profile = profile.clone();
                    connect.connect_clicked(move |button| {
                        if let Some(window) = button.root().and_downcast::<adw::ApplicationWindow>()
                        {
                            if let Some(tabs) = connection_state.tabs_for(&window) {
                                crate::rdp_ui::connect(
                                    &window,
                                    &tabs,
                                    connection_state.clone(),
                                    connection_profile.clone(),
                                );
                            }
                        }
                    });
                    let state = state.clone();
                    let profile = profile.clone();
                    row.connect_activated(move |row| {
                        if let Some(window) = row.root().and_downcast::<adw::ApplicationWindow>() {
                            edit(&window, state.clone(), profile.clone());
                        }
                    });
                    list.append(&row);
                }
            }
        }
        list.invalidate_filter();
    }
}

pub fn edit(parent: &adw::ApplicationWindow, state: Rc<State>, profile: Profile) {
    edit_draft(parent, state, profile, None);
}
fn edit_draft(
    parent: &adw::ApplicationWindow,
    state: Rc<State>,
    profile: Profile,
    clone_source: Option<String>,
) {
    let options = match state
        .store
        .session_options(clone_source.as_deref().unwrap_or(&profile.uid))
    {
        Ok(options) => options,
        Err(error) => {
            let alert = adw::AlertDialog::builder()
                .heading(tr!(
                    "Не удалось открыть настройки",
                    "Could not open settings"
                ))
                .body(error.to_string())
                .build();
            alert.add_response("close", tr!("Закрыть", "Close"));
            alert.present(Some(parent));
            return;
        }
    };

    let dialog = adw::Dialog::builder()
        .title(if profile.id.is_some() {
            tr!("Профиль подключения", "Connection Profile")
        } else {
            tr!("Новое подключение", "New Connection")
        })
        .content_width(520)
        .content_height(620)
        .build();
    let layout = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let header = adw::HeaderBar::new();
    layout.append(&header);
    let form = gtk::Box::new(gtk::Orientation::Vertical, 12);
    form.set_margin_top(12);
    form.set_margin_bottom(12);
    form.set_margin_start(12);
    form.set_margin_end(12);
    let group = adw::PreferencesGroup::new();
    let entry = |title: &str, value: &str| {
        let row = adw::EntryRow::builder().title(title).text(value).build();
        group.add(&row);
        row
    };
    let name = entry(tr!("Название", "Name"), &profile.name);
    let host = entry(
        tr!("Сервер (DNS или IP)", "Server (DNS or IP)"),
        &profile.host,
    );
    let port = gtk::Entry::builder()
        .text(profile.port.to_string())
        .width_chars(5)
        .max_width_chars(5)
        .input_purpose(gtk::InputPurpose::Digits)
        .valign(gtk::Align::Center)
        .tooltip_text(tr!("Порт RDP", "RDP port"))
        .build();
    let port_label = gtk::Label::new(Some(tr!("Порт", "Port")));
    port_label.add_css_class("dim-label");
    host.add_suffix(&port_label);
    host.add_suffix(&port);
    let username = entry(tr!("Пользователь", "Username"), &profile.username);
    let password = adw::PasswordEntryRow::builder()
        .title(tr!("Пароль (только на этом ПК)", "Password (this PC only)"))
        .build();
    group.add(&password);
    let clear_password =
        gtk::CheckButton::with_label(tr!("Удалить сохранённый пароль", "Remove saved password"));
    clear_password.set_visible(false);
    if profile.id.is_some() {
        let Ok(uid) = state.store.secret_id(&profile.uid) else {
            return;
        };
        let weak = password.downgrade();
        let clear = clear_password.downgrade();
        gtk::glib::MainContext::default().spawn_local(async move {
            let result = secrets::exists(&uid).await;
            if let (Some(row), Some(clear)) = (weak.upgrade(), clear.upgrade()) {
                match result {
                    Ok(true) => {
                        row.set_title(tr!(
                            "Пароль сохранён · пусто — оставить",
                            "Password saved · leave blank to keep"
                        ));
                        clear.set_visible(true);
                    }
                    Ok(false) => row.set_title(tr!("Пароль не сохранён", "No saved password")),
                    Err(message) => {
                        row.set_title(tr!(
                            "Не удалось проверить пароль",
                            "Could not check saved password"
                        ));
                        row.set_tooltip_text(Some(message));
                    }
                }
            }
        });
    }
    let domain = entry(
        tr!("Домен (необязательно)", "Domain (optional)"),
        &profile.domain,
    );
    let folders = state.store.profile_folders().unwrap_or_default();
    let folder_key = clone_source.as_deref().unwrap_or(&profile.uid);
    let initial_folder = folders.get(folder_key).cloned().unwrap_or_default();
    let folder = entry(
        tr!("Папка (необязательно)", "Folder (optional)"),
        &initial_folder,
    );
    let new_profile = profile.id.is_none();
    let known: std::collections::BTreeSet<_> = folders.values().map(String::as_str).collect();
    if !known.is_empty() {
        let choices = gtk::MenuButton::builder()
            .icon_name("rdpm-folder-open-symbolic")
            .tooltip_text(tr!(
                "Выбрать существующую папку",
                "Choose an existing folder"
            ))
            .valign(gtk::Align::Center)
            .build();
        let popover = gtk::Popover::new();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.set_width_request(310);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(tr!("Найти папку", "Find a folder"))
            .build();
        content.append(&search);
        let items = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let mut filtered = Vec::new();
        for name in known {
            let title = gtk::Label::builder()
                .label(name)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .xalign(0.0)
                .build();
            let button = gtk::Button::builder().child(&title).build();
            button.add_css_class("flat");
            filtered.push((button.downgrade(), name.to_lowercase()));
            let folder = folder.downgrade();
            let popover = popover.downgrade();
            let name = name.to_owned();
            button.connect_clicked(move |_| {
                if let Some(folder) = folder.upgrade() {
                    folder.set_text(&name);
                }
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
            items.append(&button);
        }
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .child(&items)
            .build();
        content.append(&scroll);
        search.connect_search_changed(move |search| {
            let query = search.text().trim().to_lowercase();
            for (button, name) in &filtered {
                if let Some(button) = button.upgrade() {
                    button.set_visible(name.contains(&query));
                }
            }
        });
        popover.set_child(Some(&content));
        choices.set_popover(Some(&popover));
        folder.add_suffix(&choices);
    }

    form.append(&group);
    let section = |title: &str| adw::ExpanderRow::builder().title(title).build();
    let display = section(tr!("Экран и графика", "Display and graphics"));
    let keyboard = section(tr!("Клавиатура", "Keyboard"));
    let devices = section(tr!("Звук и устройства", "Audio and devices"));
    let sharing = section(tr!("Общая папка", "Shared folder"));
    let compatibility = section(tr!("Совместимость", "Compatibility"));
    if options.legacy_rdp && clone_source.is_none() {
        compatibility.set_expanded(true);
    }
    let combo = |title: &str, items: &[(&str, &'static str)], selected: u32| {
        let (labels, descriptions): (Vec<_>, Vec<_>) = items.iter().copied().unzip();
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(&labels))
            .selected(selected)
            .build();
        let update_hint = move |row: &adw::ComboRow| {
            row.set_tooltip_text(descriptions.get(row.selected() as usize).copied());
        };
        update_hint(&row);
        row.connect_selected_notify(update_hint);
        row
    };
    let keyboard_layout = combo(
        tr!("Раскладка RDP", "RDP Keyboard Layout"),
        &[
            (
                tr!("Русская", "Russian"),
                tr!("Русская (ЙЦУКЕН)", "Russian (ЙЦУКЕН)"),
            ),
            (
                tr!("Английская (US)", "English (US)"),
                tr!("Английская (США, QWERTY)", "English (US, QWERTY)"),
            ),
        ],
        u32::from(options.keyboard_layout != 0x419),
    );
    let quality = combo(
        tr!("Графика", "Graphics"),
        &[
            (
                tr!("Авто", "Auto"),
                tr!(
                    "Автоматический баланс скорости и качества",
                    "Automatic balance of speed and quality"
                ),
            ),
            (
                tr!("Чёткость", "Sharpness"),
                tr!("Приоритет чёткости", "Prioritize sharpness"),
            ),
            (
                tr!("H.264 без GPU", "H.264 (CPU)"),
                tr!(
                    "H.264 без GPU (совместимость)",
                    "H.264 without GPU (compatibility)"
                ),
            ),
            (
                tr!("Без потерь", "Lossless"),
                tr!(
                    "Точная передача изображения без потерь",
                    "Lossless image transmission"
                ),
            ),
            (
                "AVC444",
                tr!(
                    "AVC444 — скорость и чёткий текст",
                    "AVC444 — fast with sharp text"
                ),
            ),
        ],
        options.quality,
    );
    let screen = crate::display::Controls::new(options.resolution, options.display);
    display.add_row(&quality);
    for row in screen.rows() {
        display.add_row(row);
    }
    keyboard.add_row(&keyboard_layout);
    let shared_folder = adw::EntryRow::builder()
        .title(tr!(
            "Общая папка на этом ПК (необязательно)",
            "Shared folder on this computer (optional)"
        ))
        .text(&options.shared_folder)
        .build();
    let browse_folder = gtk::Button::builder()
        .icon_name("rdpm-folder-open-symbolic")
        .tooltip_text(tr!("Выбрать папку", "Choose Folder"))
        .valign(gtk::Align::Center)
        .build();
    shared_folder.add_suffix(&browse_folder);
    let clear_folder = gtk::Button::builder()
        .icon_name("rdpm-edit-clear-symbolic")
        .tooltip_text(tr!("Отключить общую папку", "Disable Shared Folder"))
        .valign(gtk::Align::Center)
        .build();
    shared_folder.add_suffix(&clear_folder);
    let folder_to_clear = shared_folder.downgrade();
    clear_folder.connect_clicked(move |_| {
        if let Some(folder) = folder_to_clear.upgrade() {
            folder.set_text("");
        }
    });
    let weak_window = parent.downgrade();
    let folder_to_choose = shared_folder.downgrade();
    browse_folder.connect_clicked(move |_| {
        let (Some(window), Some(folder)) = (weak_window.upgrade(), folder_to_choose.upgrade())
        else {
            return;
        };
        gtk::glib::MainContext::default().spawn_local(async move {
            let chooser = gtk::FileDialog::new();
            chooser.set_title(tr!(
                "Папка для передачи файлов по RDP",
                "Folder for RDP file transfer"
            ));
            if let Ok(file) = chooser.select_folder_future(Some(&window)).await {
                if let Some(path) = file.path() {
                    folder.set_text(&path.to_string_lossy());
                }
            }
        });
    });
    sharing.add_row(&shared_folder);
    let smartcards = adw::SwitchRow::builder()
        .title(tr!("Смарт-карты и токены", "Smart Cards and Tokens"))
        .subtitle(tr!("Перенаправление через PC/SC", "Redirect through PC/SC"))
        .active(options.smartcards)
        .build();
    devices.add_row(&smartcards);
    let printers = adw::SwitchRow::builder()
        .title(tr!("Принтеры", "Printers"))
        .subtitle(tr!(
            "Перенаправлять принтеры из CUPS",
            "Redirect printers from CUPS"
        ))
        .active(options.printers)
        .build();
    devices.add_row(&printers);
    let audio_playback = adw::SwitchRow::builder()
        .title(tr!("Звук", "Audio playback"))
        .subtitle(tr!(
            "Воспроизводить звук удалённого рабочего стола на этом ПК",
            "Play remote desktop audio on this computer"
        ))
        .active(options.audio_playback)
        .build();
    devices.add_row(&audio_playback);
    let microphone = adw::SwitchRow::builder()
        .title(tr!("Микрофон", "Microphone"))
        .subtitle(tr!(
            "Передавать звук с этого ПК в удалённый сеанс",
            "Send microphone audio to the remote session"
        ))
        .active(options.microphone)
        .build();
    devices.add_row(&microphone);
    let legacy_rdp = adw::SwitchRow::builder()
        .title(tr!("Совместимость со старыми RDP-серверами", "Legacy RDP compatibility"))
        .subtitle(tr!("Без TLS, NLA и проверки личности сервера. Включайте только в доверенной сети для старых систем, например Windows Server 2003.", "Disables TLS, NLA and server identity verification. Use only on trusted networks for older systems such as Windows Server 2003."))
        .active(options.legacy_rdp && clone_source.is_none())
        .build();
    compatibility.add_row(&legacy_rdp);
    let gateway_host = adw::EntryRow::builder()
        .title(tr!(
            "Шлюз RD Gateway (DNS или IP)",
            "RD Gateway (DNS name or IP)"
        ))
        .text(&options.gateway_host)
        .build();
    let gateway_port = adw::EntryRow::builder()
        .title(tr!("Порт шлюза HTTPS", "Gateway HTTPS port"))
        .text(options.gateway_port.to_string())
        .build();
    let gateway = adw::ExpanderRow::builder()
        .title(tr!(
            "Шлюз удалённых рабочих столов",
            "Remote Desktop Gateway"
        ))
        .subtitle(&options.gateway_host)
        .use_markup(false)
        .build();
    gateway.add_row(&gateway_host);
    gateway.add_row(&gateway_port);
    let gateway_same = adw::SwitchRow::builder()
        .title(tr!(
            "Использовать данные входа рабочего стола",
            "Use desktop sign-in credentials"
        ))
        .active(options.gateway_username.is_empty())
        .build();
    let gateway_login = adw::EntryRow::builder()
        .title(tr!("Логин шлюза", "Gateway username"))
        .text(&options.gateway_username)
        .build();
    let gateway_password = adw::PasswordEntryRow::builder()
        .title(tr!(
            "Новый пароль шлюза (только на этом ПК)",
            "New gateway password (this computer only)"
        ))
        .build();
    for row in [
        gateway_login.upcast_ref::<gtk::Widget>(),
        gateway_password.upcast_ref(),
    ] {
        gateway_same
            .bind_property("active", row, "visible")
            .invert_boolean()
            .sync_create()
            .build();
    }
    gateway.add_row(&gateway_same);
    gateway.add_row(&gateway_login);
    gateway.add_row(&gateway_password);
    let advanced_group = adw::PreferencesGroup::new();
    for row in [
        &display,
        &keyboard,
        &devices,
        &sharing,
        &gateway,
        &compatibility,
    ] {
        advanced_group.add(row);
    }
    form.append(&advanced_group);
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    actions.set_margin_top(8);
    actions.set_margin_bottom(8);
    actions.set_margin_start(8);
    actions.set_margin_end(8);
    actions.append(&clear_password);
    // Keep actions and status visible while the taller form can scroll.
    let footer = gtk::Box::new(gtk::Orientation::Vertical, 8);
    footer.set_margin_top(8);
    footer.set_margin_bottom(12);
    footer.set_margin_start(12);
    footer.set_margin_end(12);
    let error = gtk::Label::new(None);
    error.set_wrap(true);
    error.set_visible(false);
    footer.append(&error);
    let save = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("rdpm-document-save-symbolic")
                .label(tr!("Сохранить", "Save"))
                .build(),
        )
        .build();
    footer.append(&save);
    let current_id = Rc::new(Cell::new(profile.id));
    let uid = profile.uid.clone();
    let weak_dialog = dialog.downgrade();
    let save_state = state.clone();
    let save_error = error.clone();
    let save_form = layout.downgrade();
    let save_id = current_id.clone();
    let saved_key = Rc::new(RefCell::new(state.store.secret_id(&uid).ok()));
    let clone_password = password.downgrade();
    let clear_for_menu = clear_password.clone();
    let weak_for_menu = password.downgrade();
    let weak_clear = clear_password.downgrade();
    password.connect_changed(move |row| {
        if let Some(clear) = weak_clear.upgrade() {
            clear.set_sensitive(row.text().is_empty());
        }
    });
    save.connect_clicked(move |_| {
        let Some(dialog) = weak_dialog.upgrade() else { return; };
        let Some(operation) = save_state.operation(&uid) else {
            show_error(&save_error, tr!("В другом окне выполняется операция с этим профилем.", "This profile is being updated in another window."));
            save_error.set_visible(true);
            return;
        };
        if clear_password.is_active() && !password.text().is_empty() {
            show_error(&save_error, tr!("Выберите одно действие: ввести новый пароль или удалить сохранённый.", "Enter a new password or remove the saved one."));
            save_error.set_visible(true);
            return;
        }
        if save_id.get().is_some() && save_state.store.secret_id(&uid).ok() != *saved_key.borrow() {
            show_error(&save_error, tr!("Профиль изменён. Откройте настройки заново.", "The profile changed. Reopen its settings."));
            save_error.set_visible(true);
            return;
        }
        let gateway_value = Zeroizing::new(gateway_password.text().to_string());
        let result = (|| {
            let port = port.text().trim().parse::<u16>()
                .map_err(|_| tr!("Порт должен быть от 1 до 65535.", "Enter a port from 1 to 65535."))?;
            let gateway_host = gateway_host.text().trim().to_owned();
            let gateway_port = if gateway_host.is_empty() || gateway_port.text().trim().is_empty() {
                443
            } else {
                gateway_port.text().trim().parse::<u16>().ok().filter(|port| *port != 0)
                    .ok_or_else(|| tr!("Порт шлюза должен быть от 1 до 65535.", "Enter a gateway port from 1 to 65535."))?
            };
            let gateway_username = if gateway_host.is_empty() || gateway_same.is_active() {
                String::new()
            } else {
                let login = gateway_login.text().trim().to_owned();
                if login.is_empty() || login.chars().any(char::is_control) ||
                    login.split_once('\\').is_some_and(|(domain, user)| domain.is_empty() || user.is_empty() || user.contains('\\')) {
                    return Err(tr!("Укажите логин шлюза.", "Enter a valid gateway username.").into());
                }
                login
            };
            let identity = (!gateway_username.is_empty())
                .then(|| secrets::gateway_identity(&gateway_host, gateway_port, &gateway_username));
            let folder_text = folder.text();
            let selected_folder = folder_text.trim();
            let folder_update = (new_profile || selected_folder != initial_folder).then_some(selected_folder);
            let (resolution,display)=screen.read()?;
            save_state.store.save_with_folder(&Profile {
                id: save_id.get(),
                uid: uid.clone(),
                name: name.text().trim().into(),
                host: host.text().trim().into(),
                port,
                username: username.text().trim().into(),
                domain: domain.text().trim().into(),
            }, &SessionOptions { keyboard_layout:if keyboard_layout.selected()==0 {0x419}else{0x409},
                quality:quality.selected(), resolution,display, shared_folder:shared_folder.text().trim().into(), smartcards:smartcards.is_active(), printers:printers.is_active(), audio_playback:audio_playback.is_active(), microphone:microphone.is_active(), legacy_rdp:legacy_rdp.is_active(), gateway_host, gateway_port, gateway_username }, folder_update)
                .map(|id| (id, identity))
        })();
        let (id, gateway_identity) = match result {
            Ok(saved) => saved,
            Err(message) => {
                show_error(&save_error, &message.to_string());
                save_error.set_visible(true);
                return;
            }
        };
        let key = match save_state.store.secret_id(&uid) {
            Ok(key) => key,
            Err(error) => { show_error(&save_error,&error.to_string()); save_error.set_visible(true); return; }
        };
        if saved_key.borrow().as_ref().is_some_and(|old| old != &key) {
            shared_folder.set_text("");
            for switch in [&smartcards,&printers,&microphone,&legacy_rdp] { switch.set_active(false); }
            let alert = adw::AlertDialog::builder()
                .heading(tr!("Изменены параметры входа", "Connection identity changed"))
                .body(tr!("Прежние пароли больше не используются. Доступ к устройствам и общей папке, а также режим совместимости можно снова включить в профиле.", "Previous passwords are no longer used. You can re-enable devices, shared folder access and compatibility mode in the profile."))
                .build();
            alert.add_response("ok","OK");
            if let Some(window) = dialog.root().and_downcast::<gtk::Window>() { alert.present(Some(&window)); }
            let old = saved_key.borrow().clone().unwrap();
            let state = save_state.clone();
            gtk::glib::MainContext::default().spawn_local(async move {
                if secrets::clear(&old).await.is_ok() && secrets::clear_gateway(&old).await.is_ok() {
                    let _ = state.store.finish_secret_cleanup(&old);
                }
            });
        }
        *saved_key.borrow_mut() = Some(key.clone());
        save_id.set(Some(id));
        refresh(&save_state);
        let value = Zeroizing::new(password.text().to_string());
        let clear = clear_password.is_active();
        let save_gateway = gateway_identity.filter(|_| !gateway_value.is_empty());
        if value.is_empty() && !clear && save_gateway.is_none() {
            dialog.close();
            return;
        }
        dialog.set_can_close(false);
        let Some(form) = save_form.upgrade() else { return; };
        form.set_sensitive(false);
        let error = save_error.clone();
        let password = password.clone();
        let gateway_password = gateway_password.clone();
        let uid = key;
        gtk::glib::MainContext::default().spawn_local(async move {
            let result = async {
                if let Some(identity) = save_gateway {
                    secrets::store_gateway(&uid, &identity, &gateway_value).await?;
                    gateway_password.set_text("");
                }
                if clear {
                    secrets::clear(&uid).await?;
                } else if !value.is_empty() {
                    secrets::store(&uid, &value).await?;
                }
                Ok::<_, &'static str>(())
            }.await;
            drop(value);
            drop(operation);
            form.set_sensitive(true);
            dialog.set_can_close(true);
            match result {
                Ok(()) => {
                    password.set_text("");
                    dialog.close();
                }
                Err(message) => {
                    show_error(&error, &tr_format!("Параметры профиля сохранены. Операция с паролем не выполнена. {message} Повторите сохранение после разблокировки хранилища.", "Profile settings were saved. The password operation failed. {message} Unlock the keyring and try saving again."));
                    error.set_visible(true);
                }
            }
        });
    });
    if profile.id.is_some() {
        let delete = gtk::Button::with_label(tr!("Удалить профиль…", "Delete Profile…"));
        delete.add_css_class("error");
        delete.add_css_class("flat");
        actions.append(&delete);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&actions));
        let more = gtk::MenuButton::builder()
            .icon_name("rdpm-view-more-symbolic")
            .popover(&popover)
            .tooltip_text(tr!("Действия с профилем", "Profile actions"))
            .build();
        header.pack_end(&more);
        let weak_password = weak_for_menu;
        clear_for_menu.connect_toggled(move |check| {
            if let Some(password) = weak_password.upgrade() {
                password.set_sensitive(!check.is_active());
                password.set_title(if check.is_active() {
                    tr!(
                        "Пароль будет удалён при сохранении",
                        "Save to remove password"
                    )
                } else {
                    tr!(
                        "Пароль сохранён · пусто — оставить",
                        "Password saved · leave blank to keep"
                    )
                });
            }
        });
        let weak_parent = dialog.downgrade();
        let menu = popover.downgrade();
        let state = state.clone();
        delete.connect_clicked(move |_| {
            if let Some(parent) = weak_parent.upgrade() {
                if let Some(menu) = menu.upgrade() {
                    menu.popdown();
                }
                confirm_delete(&parent, state.clone(), profile.clone());
            }
        });
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&form)
        .build();
    layout.append(&scroll);
    layout.append(&footer);
    dialog.set_child(Some(&layout));
    if let Some(source_uid) = clone_source {
        let Ok(source_uid) = state.store.secret_id(&source_uid) else {
            return;
        };
        layout.set_sensitive(false);
        let weak_layout = layout.downgrade();
        let weak_dialog = dialog.downgrade();
        let weak_password = clone_password;
        let error = error.clone();
        gtk::glib::MainContext::default().spawn_local(async move {
            let result = secrets::lookup_rdp(&source_uid).await;
            if let (Some(layout), Some(_dialog), Some(password)) = (
                weak_layout.upgrade(),
                weak_dialog.upgrade(),
                weak_password.upgrade(),
            ) {
                match result {
                    Ok(Some(secret)) => password.set_text(&secret),
                    Ok(None) => {}
                    Err(message) => {
                        show_error(
                            &error,
                            &tr_format!(
                                "Пароль не скопирован. {message}",
                                "Password copy failed. {message}"
                            ),
                        );
                        error.set_visible(true);
                    }
                }
                layout.set_sensitive(true);
            }
        });
    }
    dialog.present(Some(parent));
}

fn show_status(label: &gtk::Label, message: &str, class: &str) {
    for previous in ["success", "error", "dim-label"] {
        label.remove_css_class(previous);
    }
    label.add_css_class(class);
    label.set_text(message);
    label.set_visible(true);
}

fn confirm_delete(parent: &impl IsA<gtk::Widget>, state: Rc<State>, profile: Profile) {
    let parent = parent.as_ref().clone();
    let name = &profile.name;
    let host = &profile.host;
    let port = profile.port;
    let confirm = adw::AlertDialog::builder()
        .heading(tr!("Удалить подключение?", "Delete connection?"))
        .body(tr_format!(
            "«{name}» ({host}:{port})\n\nПрофиль и сохранённые на этом ПК пароли подключения и шлюза будут удалены. Это действие нельзя отменить.",
            "“{name}” ({host}:{port})\n\nThis will delete the profile and its connection and gateway passwords saved on this computer. This cannot be undone."
        ))
        .build();
    confirm.add_responses(&[
        ("cancel", tr!("Отмена", "Cancel")),
        ("delete", tr!("Удалить", "Delete")),
    ]);
    confirm.set_default_response(Some("cancel"));
    confirm.set_close_response("cancel");
    confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let task = async move {
        if confirm.choose_future(&parent).await != "delete" {
            return;
        }
        let editor = parent.downcast_ref::<adw::Dialog>();
        if let Some(dialog) = editor {
            dialog.set_can_close(false);
            if let Some(child) = dialog.child() {
                child.set_sensitive(false);
            }
        }
        let result = delete_profile(&state, &profile.uid).await;
        if let Some(dialog) = editor {
            dialog.set_can_close(true);
            if let Some(child) = dialog.child() {
                child.set_sensitive(true);
            }
        }
        match result {
            Ok(()) => {
                refresh(&state);
                if let Some(dialog) = editor {
                    dialog.close();
                }
            }
            Err(error) if parent.root().is_some() => {
                let notice = adw::AlertDialog::builder()
                    .heading(tr!(
                        "Не удалось удалить подключение",
                        "Could not delete connection"
                    ))
                    .body(error.to_string())
                    .build();
                notice.add_response("close", tr!("Закрыть", "Close"));
                notice.present(Some(&parent));
            }
            Err(_) => {}
        }
    };
    gtk::glib::MainContext::default().spawn_local(task);
}

async fn delete_profile(state: &Rc<State>, uid: &str) -> crate::store::Result<()> {
    let _operation = state.operation(uid).ok_or(tr!(
        "В другом окне выполняется операция с этим профилем.",
        "This profile is being updated in another window."
    ))?;
    let key = state.store.secret_id(uid)?;
    secrets::clear(&key).await?;
    secrets::clear_gateway(&key).await?;
    if state.store.secret_id(uid)? != key {
        return Err(tr!("Профиль изменён.", "Profile changed.").into());
    }
    state.store.delete(uid)
}

fn show_error(label: &gtk::Label, message: &str) {
    show_status(label, message, "error");
}
