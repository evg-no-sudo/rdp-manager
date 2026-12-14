use super::*;
use crate::update_install::{self, Phase, Progress, Target};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

pub struct Panel {
    pub root: gtk::Box,
    action: gtk::Button,
    tag: RefCell<Option<String>>,
    installed: Cell<bool>,
    job: RefCell<Option<Arc<Progress>>>,
    menu: gtk::MenuButton,
    compact: gtk::Label,
    line: gtk::ProgressBar,
    title: gtk::Label,
    bar: gtk::ProgressBar,
    details: gtk::Label,
    cancel: gtk::Button,
}

fn statistics(bytes: u64, total: Option<u64>, elapsed: Duration) -> (String, String) {
    let mib = 1048576.;
    let done = bytes as f64 / mib;
    let size = if let Some(total) = total {
        let size = total as f64 / mib;
        tr_format!("{done:.1} из {size:.1} МиБ", "{done:.1} of {size:.1} MiB")
    } else {
        tr_format!("{done:.1} МиБ", "{done:.1} MiB")
    };
    let mut details = size;
    if bytes > 0 && elapsed >= Duration::from_millis(500) {
        let speed = bytes as f64 / elapsed.as_secs_f64();
        let rate = speed / mib;
        details.push_str(&tr_format!("\n{rate:.2} МиБ/с", "\n{rate:.2} MiB/s"));
        if let Some(total) = total {
            let seconds = (total.saturating_sub(bytes) as f64 / speed).ceil() as u64;
            details.push_str(&tr_format!(
                " · осталось ≈ {seconds} с",
                " · ≈ {seconds} s left"
            ));
        }
    }
    let short = match total {
        Some(total) => format!("↓ {}%", bytes * 100 / total.max(1)),
        None => tr_format!("↓ {done:.1} МиБ", "↓ {done:.1} MiB"),
    };
    (short, details)
}

impl Panel {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.set_visible(false);
        let action = gtk::Button::with_label(tr!("↑ Обновление", "↑ Update"));
        root.append(&action);
        let menu = gtk::MenuButton::builder()
            .visible(false)
            .always_show_arrow(false)
            .build();
        let compact = gtk::Label::builder().width_chars(8).build();
        let line = gtk::ProgressBar::builder()
            .css_classes(["update-line"])
            .valign(gtk::Align::End)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&compact));
        overlay.add_overlay(&line);
        menu.set_child(Some(&overlay));
        root.append(&menu);
        let popover = gtk::Popover::new();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
        body.set_width_request(235);
        body.set_margin_top(6);
        body.set_margin_bottom(6);
        body.set_margin_start(6);
        body.set_margin_end(6);
        let title = gtk::Label::builder()
            .xalign(0.)
            .css_classes(["heading"])
            .build();
        let bar = gtk::ProgressBar::builder()
            .css_classes(["update-bar"])
            .build();
        let details = gtk::Label::builder().xalign(0.).wrap(true).build();
        let cancel = gtk::Button::with_label(tr!("Отменить загрузку", "Cancel download"));
        body.append(&title);
        body.append(&bar);
        body.append(&details);
        body.append(&cancel);
        popover.set_child(Some(&body));
        menu.set_popover(Some(&popover));
        let panel = Rc::new(Self {
            root,
            action,
            menu,
            compact,
            line,
            title,
            bar,
            details,
            cancel,
            tag: Default::default(),
            installed: Cell::new(false),
            job: Default::default(),
        });
        let weak = Rc::downgrade(&panel);
        panel.cancel.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                if let Some(job) = p.job.borrow().as_ref() {
                    job.cancel();
                    p.render(job.phase(), Duration::ZERO);
                }
            }
        });
        let weak = Rc::downgrade(&panel);
        panel.action.connect_clicked(move |button| {
            let Some(p) = weak.upgrade() else { return };
            if p.installed.get() {
                let dialog = adw::AlertDialog::builder()
                    .heading(tr!("Перезапустить приложение?", "Restart the app?"))
                    .body(tr!(
                        "Открытые RDP-подключения закроются.",
                        "Open RDP connections will close."
                    ))
                    .build();
                dialog.add_responses(&[
                    ("close", tr!("Позже", "Later")),
                    ("restart", tr!("Перезапустить", "Restart")),
                ]);
                dialog.set_close_response("close");
                dialog.connect_response(Some("restart"), |_, _| {
                    if let Some(app) = gio::Application::default() {
                        app.activate_action("restart-after-update", None);
                    }
                });
                dialog.present(Some(button));
            } else if let Some(tag) = p.tag.borrow().clone() {
                offer_update(button, &tag, &p);
            };
        });
        panel
    }

    pub(super) fn busy(&self) -> bool {
        self.job.borrow().is_some() || self.installed.get()
    }

    pub(super) fn available(&self, tag: Option<String>) {
        if self.busy() {
            return;
        }
        self.root.set_visible(tag.is_some());
        self.tag.replace(tag);
    }

    fn render(&self, phase: Phase, elapsed: Duration) {
        let (short, text) = match phase {
            Phase::Preparing => (
                tr!("Подготовка…", "Preparing…").into(),
                tr!("Получение контрольных сумм…", "Fetching checksums…").into(),
            ),
            Phase::Signature => (
                tr!("Проверка…", "Verifying…").into(),
                tr!("Проверка подписи…", "Verifying signature…").into(),
            ),
            Phase::Checksum => (
                tr!("Проверка…", "Verifying…").into(),
                tr!("Проверка SHA-256…", "Verifying SHA-256…").into(),
            ),
            Phase::Installing => (
                tr!("Установка…", "Installing…").into(),
                tr!("Установка обновления…", "Installing update…").into(),
            ),
            Phase::Cancelled => (
                tr!("Отмена…", "Cancelling…").into(),
                tr!("Отменяем загрузку…", "Cancelling download…").into(),
            ),
            Phase::Download { bytes, total } => statistics(bytes, total, elapsed),
        };
        for bar in [&self.line, &self.bar] {
            if let Phase::Download {
                bytes,
                total: Some(total),
            } = phase
            {
                bar.set_fraction(bytes as f64 / total.max(1) as f64);
            } else {
                bar.pulse();
            }
        }
        self.compact.set_text(&short);
        self.details.set_text(&text);
        self.menu.set_tooltip_text(Some(&text));
        self.cancel.set_visible(matches!(
            phase,
            Phase::Preparing | Phase::Signature | Phase::Download { .. }
        ));
    }

    pub(super) fn start(self: &Rc<Self>, tag: String, target: Target) {
        if self.busy() {
            return;
        }
        self.available(Some(tag.clone()));
        let channel = Channel::current();
        let version = tag.trim_start_matches('v');
        self.title
            .set_text(&tr_format!("Обновление {version}", "Update {version}"));
        let job = Arc::new(Progress::default());
        self.job.replace(Some(job.clone()));
        self.action.set_visible(false);
        self.menu.set_visible(true);
        self.render(Phase::Preparing, Duration::ZERO);
        let view = self.clone();
        let progress = job.clone();
        let mut started = None;
        let timer = glib::timeout_add_local(Duration::from_millis(150), move || {
            let phase = progress.phase();
            if matches!(phase,Phase::Download{bytes,..} if bytes>0) {
                started.get_or_insert_with(Instant::now);
            }
            view.render(phase, started.map(|t| t.elapsed()).unwrap_or_default());
            glib::ControlFlow::Continue
        });
        let view = self.clone();
        let task = async move {
            let worker = job.clone();
            let version = tag.clone();
            let result = gio::spawn_blocking(move || {
                update_install::install(&version, target, &worker).map_err(|e| e.to_string())
            })
            .await;
            timer.remove();
            view.menu.popdown();
            view.menu.set_visible(false);
            view.job.take();
            view.action.set_visible(true);
            if job.phase() == Phase::Cancelled {
                if Channel::current() != channel {
                    view.available(None);
                }
                return;
            }
            match result {
                Ok(Ok(true)) => {
                    view.installed.set(true);
                    view.action.set_label(tr!("Перезапустить", "Restart"));
                    view.action
                        .set_tooltip_text(Some(tr!("Обновление установлено", "Update installed")));
                    return;
                }
                Ok(Ok(false)) => return,
                Ok(Err(e)) => eprintln!("[rdp-update] {e}"),
                Err(_) => eprintln!("[rdp-update] worker interrupted"),
            }
            if view.root.root().is_none() {
                return;
            }
            let text = tr!(
                "Не удалось скачать, проверить или установить пакет. Его можно скачать со страницы релиза.",
                "Could not download, verify or install the package. You can download it from the release page."
            );
            let dialog = adw::AlertDialog::builder()
                .heading(tr!("Обновление", "Update"))
                .body(text)
                .build();
            dialog.add_responses(&[
                ("close", tr!("Закрыть", "Close")),
                ("release", tr!("Открыть релиз", "Open Release")),
            ]);
            dialog.set_close_response("close");
            dialog.connect_response(Some("release"), move |_, _| open_release(&tag));
            dialog.present(Some(&view.root));
        };
        glib::MainContext::default().spawn_local(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estimated_time_needs_a_size_and_a_rate() {
        let (button, details) = statistics(1048576, Some(4194304), Duration::from_secs(2));
        assert_eq!(button, "↓ 25%");
        assert!(details.contains("0.50") && details.contains("≈ 6"));
        let (button, details) = statistics(1048576, None, Duration::from_secs(2));
        assert!(!button.contains('%') && !details.contains('≈'));
        assert!(!statistics(0, Some(100), Duration::ZERO).1.contains('≈'));
    }
}
