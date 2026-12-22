use crate::ui::State;
use adw::prelude::*;
use gtk::gio;
use std::rc::Rc;

fn choice(group: &adw::PreferencesGroup, title: &str, name: &str, options: &[(&str, &str)]) {
    let Some(action) = gio::Application::default().and_then(|a| a.lookup_action(name)) else {
        return;
    };
    let keys: Vec<String> = options.iter().map(|(key, _)| key.to_string()).collect();
    let labels: Vec<_> = options.iter().map(|(_, label)| *label).collect();
    let selected = action
        .state()
        .and_then(|s| keys.iter().position(|k| Some(k.as_str()) == s.str()))
        .unwrap_or(0);
    let row = adw::ComboRow::builder()
        .title(title)
        .model(&gtk::StringList::new(&labels))
        .selected(selected as u32)
        .build();
    let keys = Rc::new(keys);
    let weak = row.downgrade();
    let values = keys.clone();
    let handler = action.connect_notify_local(Some("state"), move |a, _| {
        if let Some(row) = weak.upgrade() {
            if let Some(i) = a
                .state()
                .and_then(|s| values.iter().position(|k| Some(k.as_str()) == s.str()))
            {
                row.set_selected(i as u32);
            }
        }
    });
    let cleanup = action.clone();
    let handler = std::cell::Cell::new(Some(handler));
    row.connect_destroy(move |_| {
        if let Some(id) = handler.take() {
            cleanup.disconnect(id);
        }
    });
    row.connect_selected_notify(move |row| {
        if let Some(value) = keys.get(row.selected() as usize) {
            let new_state = value.to_variant();
            if action.state().as_ref() != Some(&new_state) {
                action.change_state(&new_state);
                if action.state().as_ref() != Some(&new_state) {
                    if let Some(i) = action
                        .state()
                        .and_then(|s| keys.iter().position(|k| Some(k.as_str()) == s.str()))
                    {
                        row.set_selected(i as u32);
                    }
                }
            }
        }
    });
    group.add(&row);
}

pub fn show(parent: &adw::ApplicationWindow, state: Rc<State>) {
    let dialog = adw::Dialog::builder()
        .title(tr!("Настройки", "Settings"))
        .content_width(500)
        .content_height(620)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&adw::HeaderBar::new());
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_start(16);
    page.set_margin_end(16);
    page.set_margin_top(8);
    page.set_margin_bottom(16);
    let group = |name: &str| {
        let g = adw::PreferencesGroup::builder().title(name).build();
        page.append(&g);
        g
    };
    let appearance = group(tr!("Внешний вид", "Appearance"));
    choice(
        &appearance,
        tr!("Тема", "Theme"),
        "theme",
        &[
            ("system", tr!("Системная", "System")),
            ("light", tr!("Светлая", "Light")),
            ("dark", tr!("Тёмная", "Dark")),
        ],
    );
    choice(
        &appearance,
        tr!("Язык", "Language"),
        "language",
        &[
            ("system", tr!("Системный", "System")),
            ("ru", "Русский"),
            ("en", "English"),
        ],
    );
    let updates = group(tr!("Обновления", "Updates"));
    choice(
        &updates,
        tr!("Канал обновлений", "Update channel"),
        "update-channel",
        &[("stable", "Stable"), ("beta", "Beta")],
    );
    let connections = group(tr!("Новые сеансы", "New sessions"));
    for (group, title, flag) in [
        (
            &updates,
            tr!("Проверять при запуске", "Check at startup"),
            State::updates_enabled as fn(&State) -> &std::cell::Cell<bool>,
        ),
        (
            &connections,
            tr!("Захват клавиатуры", "Capture keyboard"),
            State::capture_enabled,
        ),
        (
            &connections,
            tr!("Автопереподключение", "Automatic reconnection"),
            State::reconnect_enabled,
        ),
        (
            &connections,
            tr!(
                "Закрывать вкладку при отключении",
                "Close tab on disconnect"
            ),
            State::close_on_disconnect,
        ),
    ] {
        let row = adw::SwitchRow::builder()
            .title(title)
            .active(flag(&state).get())
            .build();
        let state = state.clone();
        row.connect_active_notify(move |row| {
            flag(&state).set(row.is_active());
            state.save_view_preferences();
        });
        group.add(&row);
    }
    let sync = group("");
    let row = adw::ActionRow::builder()
        .title(tr!("Синхронизация подключений", "Profile sync"))
        .activatable(true)
        .build();
    row.set_use_markup(false);
    let update = |row: &adw::ActionRow, state: &State| {
        row.set_subtitle(&crate::sync_ui::summary(&state.store))
    };
    update(&row, &state);
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let weak = parent.downgrade();
    row.connect_activated(move |row| {
        if let Some(parent) = weak.upgrade() {
            let dialog = crate::sync_ui::present(&parent, state.clone());
            let weak = row.downgrade();
            let state = state.clone();
            dialog.connect_closed(move |_| {
                if let Some(row) = weak.upgrade() {
                    update(&row, &state);
                }
            });
        }
    });
    sync.add(&row);
    body.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&page)
            .build(),
    );
    dialog.set_child(Some(&body));
    dialog.present(Some(parent));
}
