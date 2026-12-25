use crate::rdp;
use adw::prelude::*;
use serde::{Deserialize, Serialize};

// IDs are persisted in SQLite and sync documents. UI order is independent.
pub const WINDOW: u32 = 0;
const MONITOR: u32 = 4;
pub const CUSTOM: u32 = 13;
const PRESETS: &[(u32, u16, u16)] = &[
    (5, 1024, 768),
    (1, 1280, 720),
    (6, 1366, 768),
    (7, 1440, 900),
    (2, 1600, 900),
    (3, 1920, 1080),
    (8, 1920, 1200),
    (9, 2560, 1440),
    (10, 2560, 1600),
    (11, 3440, 1440),
    (12, 3840, 2160),
];
const SCALES: [u16; 6] = [0, 100, 125, 150, 175, 200];

#[derive(Default, Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayOptions {
    pub scale: u16,
    #[serde(default, skip_serializing_if = "Scaling::is_auto")]
    pub scaling: Scaling,
    pub custom: Option<(u16, u16)>,
    pub mode: u8,
}
#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Scaling {
    #[default]
    Auto,
    Server,
    Client,
}
impl Scaling {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}
pub const NATIVE: u8 = 1;
pub const STRETCH: u8 = 2;

fn preset(id: u32) -> Option<(u16, u16)> {
    PRESETS.iter().find(|p| p.0 == id).map(|&(_, w, h)| (w, h))
}
fn size_label((w, h): (u16, u16)) -> String {
    format!("{w} × {h}")
}
fn label(id: u32) -> String {
    match id {
        WINDOW => tr!("По размеру окна", "Fit window").into(),
        MONITOR => tr!("По монитору", "Monitor size").into(),
        CUSTOM => tr!("Своё разрешение", "Custom").into(),
        _ => preset(id).map(size_label).unwrap_or_default(),
    }
}
impl DisplayOptions {
    pub fn for_peer(mut self, unix: bool) -> Self {
        if self.scaling == Scaling::Auto && unix {
            self.scaling = Scaling::Client;
        }
        self
    }
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(self, id: u32) -> Result<(), &'static str> {
        if !SCALES.contains(&self.scale)
            || (id != WINDOW && self.scaling != Scaling::Auto)
            || self.mode > STRETCH
            || (id == WINDOW && self.mode != 0)
            || (id == CUSTOM) != self.custom.is_some()
            || (!matches!(id, WINDOW | MONITOR | CUSTOM) && preset(id).is_none())
        {
            return Err(tr!(
                "Проверьте параметры экрана.",
                "Check display settings."
            ));
        }
        if let Some((w, h)) = self.custom {
            if !(200..=8192).contains(&w)
                || !(200..=8192).contains(&h)
                || w % 2 != 0
                || h % 2 != 0
                || u32::from(w) * u32::from(h) > 16_777_216
            {
                return Err(tr!("Укажите чётные размеры от 200 до 8192 пикселей. Всего не более 16 777 216 пикселей.","Use even dimensions from 200 to 8192 pixels, up to 16,777,216 pixels total."));
            }
        }
        Ok(())
    }
    pub fn summary(self, id: u32) -> String {
        let mut value = self.custom.map(size_label).unwrap_or_else(|| label(id));
        if self.scale > 0 {
            value.push_str(&format!(" · {}%", self.scale));
        }
        match self.scaling {
            Scaling::Client => value.push_str(tr!(" · на клиенте", " · client")),
            Scaling::Server => value.push_str(tr!(" · на сервере", " · server")),
            Scaling::Auto => (),
        }
        match self.mode {
            NATIVE => value.push_str(" · 1:1"),
            STRETCH => value.push_str(tr!(" · растянуть", " · stretch")),
            _ => (),
        }
        value
    }
    pub fn initial_scale(self, local_scale: u16) -> u16 {
        if self.scaling == Scaling::Client {
            100
        } else {
            self.remote_scale(local_scale)
        }
    }
    fn remote_scale(self, local_scale: u16) -> u16 {
        if self.scale == 0 {
            local_scale
        } else {
            self.scale
        }
    }
    fn target(
        self,
        id: u32,
        window: (i32, i32),
        monitor: Option<(i32, i32)>,
        local_scale: u16,
    ) -> Option<(u16, u16, u16)> {
        if id == WINDOW && self.scaling == Scaling::Client {
            let (w, h) = rdp::scaled_size(
                window.0,
                window.1,
                local_scale,
                self.remote_scale(local_scale),
            )?;
            return Some((w, h, 100));
        }
        let (w, h) = match id {
            WINDOW => rdp::desktop_size(window.0, window.1, local_scale),
            MONITOR => {
                let (w, h) = monitor.unwrap_or(window);
                rdp::desktop_size(w, h, local_scale)
            }
            CUSTOM => self.custom,
            _ => preset(id),
        }?;
        Some((w, h, self.remote_scale(local_scale)))
    }
    pub fn dimensions(
        self,
        id: u32,
        widget: &impl IsA<gtk::Widget>,
        local_scale: u16,
    ) -> Option<(u16, u16, u16)> {
        let monitor = if id == MONITOR {
            widget
                .native()
                .and_then(|n| n.surface())
                .and_then(|s| s.display().monitor_at_surface(&s))
                .map(|m| {
                    let r = m.geometry();
                    (r.width(), r.height())
                })
        } else {
            None
        };
        self.target(id, (widget.width(), widget.height()), monitor, local_scale)
    }
}

pub struct Controls {
    resolution: adw::ComboRow,
    width: adw::EntryRow,
    height: adw::EntryRow,
    scale: adw::ComboRow,
    mode: adw::ComboRow,
    scaling: adw::ComboRow,
}
fn ids() -> impl Iterator<Item = u32> {
    [WINDOW, MONITOR]
        .into_iter()
        .chain(PRESETS.iter().map(|p| p.0))
        .chain([CUSTOM])
}
impl Controls {
    pub fn new(id: u32, opts: DisplayOptions) -> Self {
        let names: Vec<_> = ids().map(label).collect();
        let labels: Vec<_> = names.iter().map(String::as_str).collect();
        let resolution = adw::ComboRow::builder()
            .title(tr!("Разрешение", "Resolution"))
            .model(&gtk::StringList::new(&labels))
            .selected(ids().position(|v| v == id).unwrap_or(0) as u32)
            .build();
        let field = |title: &str, value: u16| {
            adw::EntryRow::builder()
                .title(title)
                .input_purpose(gtk::InputPurpose::Digits)
                .text(value.to_string())
                .build()
        };
        let (w, h) = opts.custom.unwrap_or((1920, 1080));
        let width = field(tr!("Ширина, пикс.", "Width (px)"), w);
        let height = field(tr!("Высота, пикс.", "Height (px)"), h);
        let scale = adw::ComboRow::builder()
            .title(tr!("Масштаб", "Scale"))
            .model(&gtk::StringList::new(&[
                tr!("Авто", "Auto"),
                "100%",
                "125%",
                "150%",
                "175%",
                "200%",
            ]))
            .selected(SCALES.iter().position(|&s| s == opts.scale).unwrap_or(0) as u32)
            .tooltip_text(tr!(
                "В режиме «Авто» используется масштаб местного монитора.",
                "Auto follows the local display scale."
            ))
            .build();
        let scaling = adw::ComboRow::builder()
            .title(tr!("Масштабирование", "Scaling"))
            .model(&gtk::StringList::new(&[tr!("Авто","Auto"),tr!("На сервере","Server"),tr!("На клиенте","Client")]))
            .selected(opts.scaling as u32)
            .tooltip_text(tr!("Если на Linux всё мелкое, выберите «На клиенте». В режиме «Авто» клиент увеличивает изображение только для серверов, которые указали Unix.","If controls look too small on Linux, choose Client. Auto scales locally only when the server reports Unix."))
            .build();
        let mode = adw::ComboRow::builder()
            .title(tr!("Отображение", "View mode"))
            .model(&gtk::StringList::new(&[
                tr!("Вписать в окно", "Fit to window"),
                tr!("Исходный (1:1)", "Actual size (1:1)"),
                tr!("Растянуть", "Stretch"),
            ]))
            .selected(opts.mode.into())
            .build();
        let hint = |row: &adw::ComboRow| {
            row.set_tooltip_text(Some(match row.selected() {
                1 => tr!("Исходный размер с прокруткой", "Actual size with scrolling"),
                2 => tr!(
                    "Заполнить окно без сохранения пропорций",
                    "Fill the window without preserving aspect ratio"
                ),
                _ => tr!(
                    "Вписать в окно с сохранением пропорций",
                    "Fit to window and preserve aspect ratio"
                ),
            }))
        };
        hint(&mode);
        mode.connect_selected_notify(hint);
        let update = {
            let scaling = scaling.clone();
            let (width, height, mode) = (width.clone(), height.clone(), mode.clone());
            move |row: &adw::ComboRow| {
                let selected = ids().nth(row.selected() as usize).unwrap_or(WINDOW);
                width.set_visible(selected == CUSTOM);
                height.set_visible(selected == CUSTOM);
                mode.set_visible(selected != WINDOW);
                scaling.set_visible(selected == WINDOW);
                let text = match selected {
                    WINDOW => tr!(
                        "Автоматически — по размеру окна",
                        "Automatic — match window size"
                    )
                    .to_owned(),
                    MONITOR => tr!(
                        "Разрешение текущего монитора",
                        "Use the current monitor resolution"
                    )
                    .to_owned(),
                    CUSTOM => tr!(
                        "Указать ширину и высоту вручную",
                        "Enter width and height manually"
                    )
                    .to_owned(),
                    _ => {
                        let size = label(selected);
                        tr_format!("Фиксированное разрешение {size}", "Fixed resolution {size}")
                    }
                };
                row.set_tooltip_text(Some(&text));
            }
        };
        update(&resolution);
        resolution.connect_selected_notify(update);
        Self {
            resolution,
            width,
            height,
            scale,
            scaling,
            mode,
        }
    }
    pub fn rows(&self) -> [&gtk::Widget; 6] {
        [
            self.resolution.upcast_ref(),
            self.width.upcast_ref(),
            self.height.upcast_ref(),
            self.scale.upcast_ref(),
            self.mode.upcast_ref(),
            self.scaling.upcast_ref(),
        ]
    }
    pub fn read(&self) -> Result<(u32, DisplayOptions), &'static str> {
        let error = tr!("Проверьте ширину и высоту.", "Check width and height.");
        let id = ids()
            .nth(self.resolution.selected() as usize)
            .ok_or(error)?;
        let parse = |r: &adw::EntryRow| r.text().trim().parse::<u16>().map_err(|_| error);
        let opts = DisplayOptions {
            scaling: if id != WINDOW {
                Scaling::Auto
            } else {
                match self.scaling.selected() {
                    1 => Scaling::Server,
                    2 => Scaling::Client,
                    _ => Scaling::Auto,
                }
            },
            scale: *SCALES.get(self.scale.selected() as usize).ok_or(error)?,
            custom: if id == CUSTOM {
                Some((parse(&self.width)?, parse(&self.height)?))
            } else {
                None
            },
            mode: if id == WINDOW {
                0
            } else {
                self.mode.selected() as u8
            },
        };
        opts.validate(id)?;
        Ok((id, opts))
    }
}

pub type Selection = std::rc::Rc<std::cell::Cell<(u32, DisplayOptions)>>;

pub fn edit_session(picture: &gtk::Picture, current: Selection) {
    let (id, opts) = current.get();
    let fields = Controls::new(id, opts);
    let dialog = adw::Dialog::builder()
        .title(tr!("Экран сеанса", "Session display"))
        .content_width(480)
        .follows_content_size(true)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(16);
    body.set_margin_end(16);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    let group = adw::PreferencesGroup::new();
    for row in fields.rows() {
        group.add(row);
    }
    body.append(&group);
    let note=gtk::Label::builder().wrap(true).xalign(0.0).label(tr!(
        "Только для этого сеанса. Изменение разрешения и масштаба без переподключения зависит от сервера.",
        "For this session only. Live resolution and scale changes require server support."
    )).build();
    note.add_css_class("dim-label");
    body.append(&note);
    root.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .vexpand(true)
            .child(&body)
            .build(),
    );
    let error = gtk::Label::builder()
        .wrap(true)
        .visible(false)
        .margin_start(16)
        .margin_end(16)
        .build();
    error.add_css_class("error");
    root.append(&error);
    let apply = gtk::Button::builder()
        .label(tr!("Применить", "Apply"))
        .margin_start(16)
        .margin_end(16)
        .margin_top(8)
        .margin_bottom(12)
        .build();
    apply.add_css_class("suggested-action");
    let weak = dialog.downgrade();
    apply.connect_clicked(move |_| match fields.read() {
        Ok(pair) => {
            current.set(pair);
            if let Some(dialog) = weak.upgrade() {
                dialog.close();
            }
        }
        Err(e) => {
            error.set_text(e);
            error.set_visible(true);
        }
    });
    root.append(&apply);
    dialog.set_child(Some(&root));
    let focus = picture.downgrade();
    dialog.connect_closed(move |_| {
        if let Some(p) = focus.upgrade() {
            p.grab_focus();
        }
    });
    dialog.present(Some(picture));
}

// The sizing widget keeps the texture's natural size out of window minimums.
pub fn canvas(picture: &gtk::Picture) -> gtk::ScrolledWindow {
    let area = gtk::Overlay::new();
    area.set_child(Some(&gtk::DrawingArea::new()));
    area.add_overlay(picture);
    let viewport = gtk::Viewport::builder()
        .child(&area)
        .scroll_to_focus(false)
        .build();
    gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .child(&viewport)
        .build()
}
pub fn session_picture(widget: gtk::Widget) -> Option<gtk::Picture> {
    widget
        .downcast::<gtk::ScrolledWindow>()
        .ok()?
        .child()?
        .downcast::<gtk::Viewport>()
        .ok()?
        .child()?
        .last_child()?
        .downcast()
        .ok()
}
pub fn layout(
    scroll: &gtk::ScrolledWindow,
    picture: &gtk::Picture,
    mode: u8,
    size: (u32, u32),
    local_scale: u16,
) {
    let Some(area) = scroll
        .child()
        .and_downcast::<gtk::Viewport>()
        .and_then(|v| v.child())
    else {
        return;
    };
    let native = mode == NATIVE;
    let policy = if native {
        gtk::PolicyType::Automatic
    } else {
        gtk::PolicyType::Never
    };
    let align = if native {
        gtk::Align::Center
    } else {
        gtk::Align::Fill
    };
    let logical = |n: u32| {
        if native {
            ((n * 100 + u32::from(local_scale) / 2) / u32::from(local_scale)) as i32
        } else {
            -1
        }
    };
    area.set_size_request(logical(size.0), logical(size.1));
    area.set_halign(align);
    area.set_valign(align);
    scroll.set_policy(policy, policy);
    picture.set_content_fit(if mode == STRETCH || native {
        gtk::ContentFit::Fill
    } else {
        gtk::ContentFit::Contain
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_sizes_and_scaling_are_independent() {
        let auto = DisplayOptions::default();
        let window = (800, 600);
        let monitor = Some((1920, 1080));
        assert_eq!(
            auto.target(WINDOW, window, monitor, 150),
            Some((1200, 900, 150))
        );
        assert_eq!(
            auto.target(MONITOR, window, monitor, 200),
            Some((3840, 2160, 200))
        );
        for (id, size) in [(1, (1280, 720)), (2, (1600, 900)), (3, (1920, 1080))] {
            assert_eq!(preset(id), Some(size));
        }
        for scale in SCALES {
            let settings = DisplayOptions { scale, ..auto };
            for id in ids().filter(|&id| id != CUSTOM) {
                settings.validate(id).unwrap();
                let (w, h, dpi) = settings.target(id, window, monitor, 125).unwrap();
                assert_eq!(dpi, if scale == 0 { 125 } else { scale });
                assert_eq!(
                    (w, h),
                    auto.target(id, window, monitor, 125)
                        .map(|(w, h, _)| (w, h))
                        .unwrap()
                );
            }
        }
    }
    #[test]
    fn client_zoom_uses_display_pixels_once() {
        let auto = DisplayOptions::default();
        for local in [100, 125, 150, 175, 200] {
            let client = auto.for_peer(true);
            assert_eq!(
                client.target(WINDOW, (1280, 672), None, local),
                Some((1280, 672, 100))
            );
            assert_eq!(client.initial_scale(local), 100);
            let server = DisplayOptions {
                scaling: Scaling::Server,
                ..auto
            };
            assert_eq!(
                server
                    .for_peer(true)
                    .target(WINDOW, (1280, 672), None, local),
                auto.for_peer(false)
                    .target(WINDOW, (1280, 672), None, local)
            );
        }
        let manual = DisplayOptions {
            scaling: Scaling::Client,
            scale: 150,
            ..auto
        };
        assert_eq!(
            manual
                .for_peer(false)
                .target(WINDOW, (1920, 1080), None, 100),
            Some((1280, 720, 100))
        );
        assert_eq!(manual.target(WINDOW, (0, 600), None, 150), None);
        assert!(manual.validate(1).is_err());
        assert_eq!(
            auto.for_peer(true).target(3, (800, 600), None, 150),
            Some((1920, 1080, 150))
        );
        let legacy = r#"{"scale":0,"custom":null,"mode":0}"#;
        assert_eq!(
            serde_json::from_str::<DisplayOptions>(legacy).unwrap(),
            auto
        );
        assert_eq!(serde_json::to_string(&auto).unwrap(), legacy);
        assert_eq!(
            serde_json::from_str::<DisplayOptions>(&serde_json::to_string(&manual).unwrap())
                .unwrap(),
            manual
        );
    }

    #[test]
    fn custom_dimensions_and_invalid_selections() {
        let mut d = DisplayOptions {
            scaling: Scaling::Auto,
            custom: Some((3000, 2000)),
            mode: NATIVE,
            scale: 175,
        };
        assert!(d.validate(CUSTOM).is_ok());
        assert_eq!(
            d.target(CUSTOM, (800, 600), None, 100),
            Some((3000, 2000, 175))
        );
        assert!(d.validate(WINDOW).is_err());
        for pair in [
            (0, 200),
            (1921, 1080),
            (800, 801),
            (8194, 200),
            (8192, 4096),
        ] {
            d.custom = Some(pair);
            assert!(d.validate(CUSTOM).is_err());
        }
        assert!(DisplayOptions::default().validate(CUSTOM).is_err());
        assert!(DisplayOptions::default().validate(999).is_err());
    }
    #[test]
    #[ignore = "Needs a GTK display"]
    fn gtk_display_controls_and_scrolling() {
        adw::init().unwrap();
        let controls = Controls::new(WINDOW, DisplayOptions::default());
        assert!(controls.scaling.is_visible());
        controls.scaling.set_selected(2);
        assert_eq!(controls.read().unwrap().1.scaling, Scaling::Client);
        assert!(!controls.mode.is_visible());
        assert!(!controls.width.is_visible());
        for (i, id) in ids().enumerate() {
            controls.resolution.set_selected(i as u32);
            assert_eq!(controls.width.is_visible(), id == CUSTOM);
            assert_eq!(controls.mode.is_visible(), id != WINDOW);
            assert_eq!(controls.scaling.is_visible(), id == WINDOW);
            assert_eq!(controls.read().unwrap().0, id);
        }
        controls.width.set_text("broken");
        assert!(controls.read().is_err());
        controls.width.set_text("3200");
        controls.height.set_text("1800");
        controls.mode.set_selected(1);
        controls.scale.set_selected(4);
        assert_eq!(
            controls.read().unwrap(),
            (
                CUSTOM,
                DisplayOptions {
                    scaling: Scaling::Auto,
                    custom: Some((3200, 1800)),
                    mode: NATIVE,
                    scale: 175
                }
            )
        );
        let picture = gtk::Picture::builder()
            .hexpand(true)
            .vexpand(true)
            .can_shrink(true)
            .build();
        let scroll = canvas(&picture);
        let window = adw::Window::builder()
            .default_width(800)
            .default_height(500)
            .content(&scroll)
            .build();
        window.present();
        let wait = || {
            let context = gtk::glib::MainContext::default();
            for _ in 0..50 {
                while context.iteration(false) {}
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        wait();
        assert_eq!(
            session_picture(scroll.clone().upcast()),
            Some(picture.clone())
        );
        let initial = (scroll.width(), scroll.height());
        assert!(initial.0 > 0);
        for (mode, scale, expected) in [
            (NATIVE, 100, (3840, 2160)),
            (NATIVE, 200, (1920, 1080)),
            (STRETCH, 100, initial),
            (0, 100, initial),
        ] {
            layout(&scroll, &picture, mode, (3840, 2160), scale);
            wait();
            assert_eq!((picture.width(), picture.height()), expected);
            assert_eq!(picture.content_fit() == gtk::ContentFit::Contain, mode == 0);
            let adj = scroll.hadjustment();
            if expected.0 > initial.0 {
                adj.set_value(120.);
                assert_eq!(adj.value(), 120.);
            } else {
                assert_eq!(adj.value(), 0.);
            }
        }
        layout(&scroll, &picture, NATIVE, (320, 200), 100);
        wait();
        assert_eq!((picture.width(), picture.height()), (320, 200));
        let current = Selection::default();
        edit_session(&picture, current.clone());
        wait();
        let dialog = window.visible_dialog().unwrap();
        let compact = dialog.child().unwrap().height();
        assert!(compact > 0);
        fn combos(w: &gtk::Widget, rows: &mut Vec<adw::ComboRow>) {
            if let Some(row) = w.downcast_ref::<adw::ComboRow>() {
                rows.push(row.clone());
                return;
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                combos(&c, rows);
                child = c.next_sibling();
            }
        }
        let mut rows = vec![];
        let root = dialog.child().unwrap();
        combos(&root, &mut rows);
        assert_eq!(rows.len(), 4);
        rows[0].set_selected(ids().position(|v| v == CUSTOM).unwrap() as u32);
        rows[1].set_selected(3);
        rows[2].set_selected(2);
        wait();
        assert!(root.height() > compact);
        root.last_child()
            .and_downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        wait();
        assert_eq!(
            current.get(),
            (
                CUSTOM,
                DisplayOptions {
                    scaling: Scaling::Auto,
                    scale: 150,
                    mode: STRETCH,
                    custom: Some((1920, 1080))
                }
            )
        );
        window.close();
    }
}
