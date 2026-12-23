use adw::prelude::*;
use gtk::gdk;
use std::{cell::RefCell, rc::Rc};

fn monitors(window: &gtk::Window) -> Vec<gdk::Monitor> {
    WidgetExt::display(window)
        .monitors()
        .iter::<gdk::Monitor>()
        .flatten()
        .filter(|m| m.is_valid())
        .collect()
}

fn current(window: &gtk::Window) -> Option<gdk::Monitor> {
    let surface = window.surface()?;
    surface.display().monitor_at_surface(&surface)
}

fn move_to(window: &gtk::Window, target: &gdk::Monitor) {
    if target.is_valid() && window.is_fullscreen() && current(window).as_ref() != Some(target) {
        // Some compositors ignore changing the output of an already fullscreen
        // surface. Wait for the windowed configure before requesting the new one.
        let target = target.clone();
        let start = std::time::Instant::now();
        window.unfullscreen();
        window.add_tick_callback(move |window, _| {
            if start.elapsed().as_secs() >= 2 {
                return gtk::glib::ControlFlow::Break;
            }
            if window.is_fullscreen() {
                return gtk::glib::ControlFlow::Continue;
            }
            if target.is_valid() {
                window.fullscreen_on_monitor(&target);
            } else {
                window.fullscreen();
            }
            gtk::glib::ControlFlow::Break
        });
    }
}

pub fn add_picker(container: &gtk::Box, trigger: &gtk::MenuButton) {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    container.append(&list);
    // Populate before GTK measures the popup. Changing its size in "show"
    // leaves the first Wayland popup with the previous allocation.
    trigger.set_create_popup_func(move |trigger| {
        let Some(menu) = trigger.popover() else {
            return;
        };

        while let Some(row) = list.first_child() {
            list.remove(&row);
        }
        list.set_visible(false);
        let Some(window) = menu
            .root()
            .and_downcast::<gtk::Window>()
            .filter(|w| w.is_fullscreen())
        else {
            return;
        };
        let displays = monitors(&window);
        if displays.len() < 2 {
            return;
        }
        list.append(&gtk::Label::new(Some(tr!(
            "Перенести на монитор",
            "Move to monitor"
        ))));
        let active = current(&window);
        for (index, monitor) in displays.into_iter().enumerate() {
            let name = monitor
                .connector()
                .or_else(|| monitor.model())
                .unwrap_or_default();
            let rect = monitor.geometry();
            let button = gtk::Button::with_label(&format!(
                "{}. {}  {} × {}",
                index + 1,
                name,
                rect.width(),
                rect.height()
            ));
            button.set_sensitive(active.as_ref() != Some(&monitor));
            let popup = menu.downgrade();
            let win = window.downgrade();
            button.connect_clicked(move |_| {
                if let Some(menu) = popup.upgrade() {
                    menu.popdown();
                }
                if let Some(window) = win.upgrade() {
                    move_to(&window, &monitor);
                }
            });
            list.append(&button);
        }
        list.set_visible(true);
    });
}

pub fn empty_space(bar: &adw::TabBar, x: f64, y: f64) -> bool {
    if x < 0. || y < 0. || x >= bar.width() as f64 || y >= bar.height() as f64 {
        return false;
    }
    let mut hit = bar.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(widget) = hit {
        if widget == *bar {
            return true;
        }
        if widget.is::<gtk::Button>()
            || widget.is::<gtk::MenuButton>()
            || widget.css_name() == "tab"
        {
            return false;
        }
        hit = widget.parent();
    }
    false
}

fn contains(rect: gdk::Rectangle, x: f64, y: f64) -> bool {
    let x = x - f64::from(rect.x());
    let y = y - f64::from(rect.y());
    x >= 0. && x < f64::from(rect.width()) && y >= 0. && y < f64::from(rect.height())
}

// Some compositors clamp the final pointer position to the edge of the
// fullscreen surface. Look one logical pixel across that edge on release.
fn drop_point(rect: gdk::Rectangle, x: f64, y: f64, dx: f64, dy: f64) -> (f64, f64) {
    let edge = |value: f64, delta: f64, start: i32, size: i32| {
        let start = f64::from(start);
        let end = start + f64::from(size);
        if delta < -8. && value >= start && value < start + 1. {
            start - 1.
        } else if delta > 8. && value >= end - 1. && value < end {
            end
        } else {
            value
        }
    };
    (
        edge(x + dx, dx, rect.x(), rect.width()),
        edge(y + dy, dy, rect.y(), rect.height()),
    )
}

pub fn install_drag(bar: &adw::TabBar, window: &adw::ApplicationWindow) {
    // Keep the grab on the window even if the unpinned panel slides away.
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let anchor = Rc::new(RefCell::new(None));
    let start = anchor.clone();
    let weak_bar = bar.downgrade();
    drag.connect_drag_begin(move |gesture, x, y| {
        let find = || {
            let win = gesture.widget().and_downcast::<gtk::Window>()?;
            let bar = weak_bar.upgrade()?;
            if !win.is_fullscreen() || !bar.is_mapped() {
                return None;
            }
            let picked = win.pick(x, y, gtk::PickFlags::DEFAULT)?;
            if picked != bar && !picked.is_ancestor(&bar) {
                return None;
            }
            let point = win.compute_point(&bar, &gtk::graphene::Point::new(x as f32, y as f32))?;
            if !empty_space(&bar, point.x().into(), point.y().into()) || monitors(&win).len() < 2 {
                return None;
            }
            let origin = current(&win)?;
            let rect = origin.geometry();
            Some((origin, x + f64::from(rect.x()), y + f64::from(rect.y())))
        };
        let point = find();
        gesture.set_state(if point.is_some() {
            gtk::EventSequenceState::Claimed
        } else {
            gtk::EventSequenceState::Denied
        });
        start.replace(point);
    });
    let cancel = anchor.clone();
    drag.connect_cancel(move |_, _| {
        cancel.take();
    });
    drag.connect_drag_end(move |gesture, dx, dy| {
        let Some((origin, x, y)) = anchor.take() else {
            return;
        };
        let Some(win) = gesture.widget().and_downcast::<gtk::Window>() else {
            return;
        };
        if dx.hypot(dy) < 8. || !origin.is_valid() || current(&win).as_ref() != Some(&origin) {
            return;
        }
        // GDK reports both geometry and drag offsets in logical coordinates.
        let (x, y) = drop_point(origin.geometry(), x, y, dx, dy);
        if let Some(target) = monitors(&win)
            .into_iter()
            .find(|m| contains(m.geometry(), x, y))
        {
            move_to(&win, &target);
        }
    });
    window.add_controller(drag);
}

#[test]
fn logical_monitor_edges() {
    let left = gdk::Rectangle::new(-1920, 0, 1920, 1080);
    let above = gdk::Rectangle::new(0, -1440, 2560, 1440);
    let center = gdk::Rectangle::new(0, 0, 1920, 1080);
    assert_eq!(drop_point(center, 900., 20., -900., 40.), (-1., 60.));
    assert_eq!(drop_point(center, 900., 20., 1019., 30.), (1920., 50.));
    assert_eq!(drop_point(center, 900., 20., 20., -20.), (920., -1.));
    assert_eq!(drop_point(center, 900., 20., 0., 1059.), (900., 1080.));
    assert!(contains(left, -0.5, 50.));
    assert!(!contains(left, 0., 50.));
    assert!(!contains(left, -1., 1080.));
    assert!(contains(above, 0., -1440.));
    assert!(!contains(above, 2560., -1.));
}

#[test]
#[ignore = "Requires a private GTK desktop with two monitors"]
fn gtk_fullscreen_monitors() {
    adw::init().unwrap();
    let wait = || {
        gtk::glib::MainContext::default().block_on(gtk::glib::timeout_future(
            std::time::Duration::from_millis(450),
        ))
    };
    let app = adw::Application::builder()
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gtk::gio::Cancellable>).unwrap();
    let window = adw::ApplicationWindow::new(&app);
    window.set_default_size(850, 600);
    let win = window.upcast_ref::<gtk::Window>();
    let monitors = monitors(win);
    eprintln!(
        "screens {:?}",
        monitors.iter().map(|m| m.geometry()).collect::<Vec<_>>()
    );
    assert_eq!(monitors.len(), 2);
    let tabs = adw::TabView::new();
    tabs.append(&gtk::Label::new(None)).set_title("test");
    let bar = adw::TabBar::builder()
        .view(&tabs)
        .autohide(false)
        .expand_tabs(false)
        .build();
    let menu = gtk::Popover::new();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // Match the session menu, which also has fixed actions before the picker.
    list.append(&gtk::Button::with_label("Move to New Window"));

    menu.set_child(Some(&list));
    let button = gtk::MenuButton::builder()
        .popover(&menu)
        .icon_name("rdpm-open-menu-symbolic")
        .build();
    add_picker(&list, &button);
    let footer = gtk::CheckButton::with_label("Text mode");
    list.append(&footer);
    bar.set_end_action_widget(Some(&button));
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&bar);
    root.append(&tabs);
    window.set_content(Some(&root));
    install_drag(&bar, &window);
    window.fullscreen_on_monitor(&monitors[0]);
    window.present();
    wait();
    assert!(window.is_fullscreen());
    let first = current(win).unwrap();
    let second = monitors.iter().find(|m| **m != first).unwrap();
    assert!(empty_space(&bar, bar.width() as f64 / 2., 20.));
    assert!(!empty_space(&bar, 60., 20.));
    assert!(!empty_space(&bar, bar.width() as f64 - 18., 20.));
    button.popup();
    wait();
    let rows = footer.prev_sibling().unwrap();
    let first_height = list.height();
    assert!(rows.height() > 0);
    let area = rows.compute_bounds(&list).unwrap();
    assert!(area.y() + area.height() <= footer.compute_bounds(&list).unwrap().y());
    button.popdown();
    wait();
    button.popup();
    wait();
    assert_eq!(list.height(), first_height);
    assert!(rows.is_visible());
    let target = rows.first_child().unwrap().next_sibling().unwrap();
    let target = if target.is_sensitive() {
        target
    } else {
        target.next_sibling().unwrap()
    };
    target.downcast::<gtk::Button>().unwrap().emit_clicked();
    wait();
    assert_eq!(current(win).as_ref(), Some(second));
    assert!(window.is_fullscreen());
    window.close();
}

#[cfg(test)]
pub(crate) fn test_drag(window: &gtk::Window) {
    let source = current(window).unwrap();
    let wait = || {
        gtk::glib::MainContext::default().block_on(gtk::glib::timeout_future(
            std::time::Duration::from_millis(100),
        ))
    };
    let width = source.geometry().width();
    let start = source.geometry().x() + width / 2;
    let end = 2 * width - start;
    let driver = std::process::Command::new("xdotool")
        .args(["mousemove", &start.to_string(), "2"])
        .status()
        .unwrap();
    assert!(driver.success());
    for _ in 0..4 {
        wait();
    }
    let mut mouse = std::process::Command::new("xdotool")
        .args([
            "mousemove",
            &start.to_string(),
            "20",
            "sleep",
            "0.1",
            "mousedown",
            "1",
            "sleep",
            "0.1",
            "mousemove",
            &(start + 50).to_string(),
            "20",
            "sleep",
            "0.1",
            "mousemove",
            &end.to_string(),
            "170",
            "sleep",
            "0.1",
            "mouseup",
            "1",
        ])
        .spawn()
        .unwrap();
    for _ in 0..12 {
        wait();
    }
    assert!(mouse.wait().unwrap().success());
    assert!(window.is_fullscreen());
    assert_ne!(current(window).unwrap(), source);
}
