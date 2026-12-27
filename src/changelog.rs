use crate::ui::State;
use adw::prelude::*;
use std::rc::Rc;

pub fn show(parent: &adw::ApplicationWindow, _: Rc<State>) {
    let dialog = adw::Dialog::builder()
        .title(tr!("Что нового", "What's New"))
        .content_width(580)
        .content_height(500)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(20);
    content.set_margin_end(20);

    let version = crate::build_version();
    content.append(
        &gtk::Label::builder()
            .label(tr_format!(
                "Текущая сборка: {version}",
                "Current build: {version}"
            ))
            .xalign(0.0)
            .build(),
    );
    for (number, changes) in [
        ("1.0.0-rc.16",tr!("При смене сервера, учётной записи или шлюза нужно заново указать пароли и разрешить доступ к устройствам и общей папке.\n\nПосле закрытия вкладок освобождаются ресурсы интерфейса и файлового буфера. При переподключении сохраняется выбор захвата клавиатуры. Исправлены обрыв сеанса при длинном вводе через IME и запуск после прерванного обновления старой базы.", "Changing the server, account or gateway requires fresh credentials and permission to use devices and shared folders.\n\nClosing tabs releases UI and file clipboard resources. Reconnecting keeps your keyboard capture preference. Fixed disconnects on long IME input and startup after an interrupted upgrade of an older database.")),
        ("1.0.0-rc.15",tr!("Если закрыть главное окно развёрнутым, при следующем запуске оно снова развернётся. На X11 клиент также запоминает положение обычного окна. Если монитор отключён, окно откроется на доступном экране. На Wayland положение выбирает оконный менеджер.", "If you close the main window while maximized, it opens maximized next time. On X11, the app also remembers the position of the unmaximized window. If that monitor is disconnected, the window opens on an available display. On Wayland, the compositor chooses the position.")),
        ("1.0.0-rc.14",tr!("Если на удалённом Linux всё слишком мелкое, выберите «По размеру окна» и «Масштабирование → На клиенте». В профиле и в меню «Экран сеанса» можно выбрать масштаб монитора или задать процент вручную.\n\nПри выходе клиент дожидается отключения всех сеансов RDP.", "If controls look too small on a Linux desktop, choose Fit window and set Scaling to Client. Use the monitor scale or choose a percentage in the profile or Session display menu.\n\nThe app now waits for all RDP sessions to disconnect before exiting.")),
        ("1.0.0-rc.13",tr!("Клиент проверяет аппаратное декодирование H.264 в фоне. Пока проверка идёт или если она не удалась, новые сеансы используют процессор. Настройки подключений сохраняются.\n\nИсправлено наложение пунктов при первом открытии полноэкранного меню. В AppImage можно добавить ярлык в меню приложений. Обновлены значки для экранов с высоким разрешением. Для Arch Linux и CachyOS появился пакет pacman с обновлениями через GitHub.", "The client checks H.264 hardware decoding in the background. New sessions use the CPU while the check is running or if it fails. Your profile settings stay unchanged.\n\nFixed overlapping items when first opening the fullscreen menu. AppImage can now add a desktop menu entry. Icons stay sharp on high-resolution screens. Arch Linux and CachyOS now have a pacman package with updates from GitHub.")),
        ("1.0.0-rc.12",tr!("В полноэкранном режиме перетащите окно за свободное место верхней панели на другой монитор или выберите монитор в меню сеанса. В настройках можно включить закрытие вкладки при отключении. При ошибке или переподключении вкладка останется открытой.", "In fullscreen, drag an empty part of the top bar to another monitor or choose a monitor from the session menu. You can now turn on automatic tab closing on disconnect in Settings. Tabs stay open on errors and during reconnection.")),
        ("1.0.0-rc.11",tr!("Текст из буфера обмена получает только активный сеанс. Если текст больше 1 МиБ, клиент предупредит об этом и уберёт предыдущий текст из очереди. Исправлено мерцание прогресса передачи файлов. При удалении профиля через синхронизацию удаляются и его локальные пароли RDP и RD Gateway.", "Only the focused session receives clipboard text. If text exceeds 1 MiB, the client warns you and clears the previous queued text. File transfer progress no longer flickers when busy. Deleting a profile through sync also removes its local RDP and RD Gateway passwords.")),
        ("1.0.0-rc.10",tr!("Через буфер обмена можно передать до 16 384 файлов и папок за раз. Файлы от 2 ГиБ доступны, если сервер поддерживает их передачу. На вкладке видны количество объектов, объём, скорость и процент передачи. Отправку можно отменить.", "Copy up to 16,384 files and folders at once. Files of 2 GiB and larger require server support. Hover over the tab for item count, bytes, speed and percentage. You can cancel an outgoing transfer.")),
        ("1.0.0-rc.9",tr!("Num Lock синхронизируется при подключении и возврате в сеанс. При обрыве загрузки на WebDAV сохраняется предыдущая версия подключений. Исправили перенаправление папок на старых серверах xrdp и расчёт дробного масштаба на Wayland. Если сервер пропустил изменение разрешения, клиент повторит запрос один раз.", "Num Lock follows the local keyboard when connecting or returning to a session. WebDAV keeps the previous connection list if an upload is interrupted. Fixed folder redirection on older xrdp servers and fractional scaling on Wayland. The client retries once if the server misses a resolution change.")),
        ("1.0.0-rc.8",tr!("В профиле доступны 11 разрешений до 4K, размер монитора, ручной ввод и масштаб ОС от 100 до 200%. По умолчанию размер и масштаб выбираются автоматически. В меню «Экран сеанса» можно временно изменить их, вписать изображение, показать его 1:1 или растянуть. Полные названия параметров видны при наведении.", "Choose from 11 resolutions up to 4K, match the monitor, enter a custom size or set remote scaling from 100% to 200%. Resolution and scale default to automatic. Use Session display for temporary changes and fit, actual size or stretch modes. Hover over settings for full descriptions.")),
        ("1.0.0-rc.7",tr!("Если файл синхронизации исчез, его можно создать заново из локальных подключений после резервного копирования или выбрать другую папку. Добавлен сброс синхронизации на этом ПК.", "If the sync file is missing, recreate it from local profiles after a backup or choose another folder. You can now reset sync on this computer.")),
        ("1.0.0-rc.6",tr!("Синхронизация WebDAV и SFTP связывает точные совпадения с разными UUID и пропускает лишние облачные копии. Уже существующие локальные дубли не удаляются.", "WebDAV and SFTP sync links exact matches with different IDs and skips redundant cloud copies. Existing local duplicates are preserved.")),
        ("1.0.0-rc.5",tr!("Тестовый выпуск для проверки обновления с RC4. Новых функций нет.", "Test release for verifying updates from RC4. No new features.")),
        ("1.0.0-rc.4",tr!("Удалить подключение теперь можно через меню ⋮ рядом с его названием. Перед удалением клиент покажет имя и адрес сервера.\n\nКнопка обновления показывает ход загрузки DEB и AppImage. Нажмите её, чтобы увидеть объём, скорость и оставшееся время или отменить загрузку. После установки можно перезапустить клиент.", "Delete a connection from its ⋮ menu in the sidebar. The confirmation shows the profile name and server address.\n\nThe update button shows DEB and AppImage download progress. Click it to see the size, speed and time remaining or cancel the download. Restart the client when installation finishes.")),
        ("1.0.0-rc.3",tr!("В настройках синхронизации Nextcloud и WebDAV можно выбрать папку на сервере или создать новую.", "Browse or create a server folder in Nextcloud and WebDAV sync settings.")),
        (
            "1.0.0-rc.2",
            tr!(
                "Тема, язык, обновления, захват клавиатуры и автопереподключение собраны в разделе «Настройки». В профиле параметры сгруппированы по разделам. Состояние сохранённого пароля видно сразу.\n\nДвусторонняя синхронизация подключений и групп через Nextcloud / WebDAV или SFTP / SSH работает при запуске и по кнопке. При конфликте можно сравнить версии и выбрать нужную. Пароли подключений остаются на устройстве.",
                "Settings now groups appearance, language, updates, keyboard capture and automatic reconnection. Connection profiles have collapsible sections and show whether a password is saved.\n\nSync connections and groups both ways via Nextcloud / WebDAV or SFTP / SSH at startup or on demand. Compare conflicting versions and choose which to keep. Connection passwords stay on your device."
            ),
        ),
        (
            "1.0.0-rc.1",
            tr!(
                "После обновления AppImage сохраняет способ запуска. Если вы запустили клиент без FUSE с параметром --appimage-extract-and-run, при перезапуске он снова распакует образ.",
                "AppImage now keeps its launch mode after updates. If you start without FUSE using --appimage-extract-and-run, the client extracts the image again on restart."
            ),
        ),
        (
            "0.1.0-63",
            tr!(
                "В меню подключений появился выбор канала обновлений. Stable предлагает только стабильные версии. Beta также включает бета-версии и кандидаты в релиз. Смена канала не понижает установленную версию.\n\nПри отказе RD Gateway клиент подсказывает, что проверить — разрешение на вход через шлюз или доступ к конкретному серверу. Если стандартный аудиосервер недоступен, сеанс можно открыть без звука.",
                "Choose an update channel in the Connections menu. Stable offers stable releases only. Beta also includes betas and release candidates. Changing channels never downgrades the installed version.\n\nRD Gateway errors now distinguish gateway sign-in policies from server access policies. Sessions can start without playback when the default audio service is missing."
            ),
        ),
        (
            "0.1.0-62",
            tr!(
                "AppImage теперь может установить обновление после проверки подписи и предложить перезапуск. Имя файла и профили сохраняются.\n\nИсправили вход через RD Gateway с учётными данными рабочего стола. В предупреждении о сертификате видно, какой узел требует подтверждения — шлюз или удалённый компьютер.\n\nУлучшили восстановление связи после перезагрузки сервера и обрыва соединения со шлюзом. Ограничили число повторных попыток и уточнили сообщения об ошибках. Исправили сбой при одновременном входе в несколько сеансов.",
                "AppImage can now verify and install updates and offer a restart. Your filename and profiles are preserved.\n\nFixed RD Gateway sign-in with shared desktop credentials. Certificate prompts now identify the gateway or remote desktop.\n\nImproved recovery after server reboots and interrupted gateway connections. Limited repeated retries, clarified connection errors and fixed a crash during simultaneous sign-ins."
            ),
        ),
        (
            "0.1.0-61",
            tr!("В дополнительных настройках профиля появился режим совместимости с Windows Server 2003 без TLS и NLA. По умолчанию он выключен.\n\nКлиент передаёт серверу масштаб экрана при подключении. В режиме автоматического разрешения размер и масштаб обновляются при переносе окна между мониторами.", "Advanced profile settings now include an opt-in Windows Server 2003 compatibility mode without TLS or NLA.\n\nThe client sends the display scale when connecting. In automatic resolution mode, the size and scale update when moving the window between monitors."),
        ),
        (
            "0.1.0-60",
            tr!(
                "Убрали дублирующую надпись об ошибке из верхней панели. Наведите курсор на вкладку с красным индикатором, чтобы увидеть причину и код ошибки.",
                "Removed the duplicate error text from the toolbar. Hover over the tab with the red indicator to see the reason and error code."
            ),
        ),
        (
            "0.1.0-59",
            tr!(
                "Вкладки и управление сеансом теперь в одной строке. Полноэкранную панель можно открепить и вызвать курсором у верхнего края по центру. Вкладки показывают состояние подключения и ход отправки файлов.",
                "Tabs and session controls now share one row. Unpin the fullscreen toolbar and move the pointer to the top center to reveal it. Tabs show connection status and outgoing file progress."
            ),
        ),
        ("0.1.0-58", tr!("В профиль добавлены переключатели звука и микрофона. Звук включён по умолчанию, микрофон выключен.", "Profiles now have audio playback and microphone switches. Playback defaults to on and microphone defaults to off.")),
        ("0.1.0-57", tr!("Для RD Gateway можно использовать данные рабочего стола или отдельный логин и пароль.", "RD Gateway supports desktop credentials or a separate username and password.")),
        ("0.1.0-56", tr!("В профиль добавлены адрес и порт RD Gateway.", "Connection profiles can now specify an RD Gateway address and port.")),
        ("0.1.0-55", tr!("Обновлена настройка проброса микрофона и добавлена диагностика канала записи.", "Updated microphone redirection setup and added recording channel diagnostics.")),
        ("0.1.0-54", tr!("Исправлено подключение с включённым пробросом принтеров.", "Fixed connections with printer redirection enabled.")),
        ("0.1.0-53", tr!("Переключатель «Принтеры» переносит доступные принтеры CUPS без ввода имени очереди.", "The Printers switch redirects available CUPS printers without a queue name.")),
        ("0.1.0-52", tr!("В профиль добавлен проброс смарт-карт PC/SC и выбранной очереди CUPS.", "Profiles can redirect PC/SC smart cards and a selected CUPS queue.")),
        ("0.1.0-51", tr!("Добавлен пакет для Debian 12 со встроенными графическими библиотеками.", "Added a Debian 12 package with bundled graphical libraries.")),
        ("0.1.0-50", tr!("Тестовый выпуск для проверки перезапуска после обновления.", "Test release for restarting after an update.")),
        ("0.1.0-49", tr!("После успешной установки обновления клиент предлагает перезапуск.", "After a successful update, the app offers to restart.")),
        ("0.1.0-48", tr!("Тестовый выпуск для проверки установки подписанного обновления из приложения.", "Test release for signed in-app updates.")),
        ("0.1.0-47", tr!("Клиент может проверить подпись DEB и установить обновление через системный запрос прав.", "The app can verify and install a DEB update with system authorization.")),
        ("0.1.0-46", tr!("При запуске клиент проверяет обновления. Если есть новая версия, кнопка «↑ Обновление» открывает её страницу на GitHub.", "The app checks for updates at launch. When a new build is available, the ↑ Update button opens its GitHub release page.")),
        ("0.1.0-45", tr!("Убрана дублирующая ссылка на сайт в разделе «О программе».", "Removed the duplicate website link from the About dialog.")),
        ("0.1.0-44", tr!("В разделе «О программе» появилась ручная проверка обновлений.", "Added a manual update check to the About dialog.")),
        ("0.1.0-43", tr!("Добавлен раздел «О программе» с версией, лицензией и ссылками проекта.", "Added an About dialog with the version, license and project links.")),
        ("0.1.0-42", tr!("При смене сертификата сравните отпечатки и подтвердите замену сохранённого доверия.", "When the server certificate changes, compare fingerprints and confirm whether to replace saved trust.")),
        ("0.1.0-41", tr!("Повторное подключение к профилю закрывает предыдущую вкладку. После обрыва связи клиент пытается восстановить сеанс в той же вкладке.", "Opening a profile again closes its previous tab. After a network interruption, the client tries to restore the session in the same tab.")),
        ("0.1.0-40", tr!("Enter подтверждает пароль, а подключение запускается без ожидания системного хранилища.", "Enter submits the password, and connections start without waiting for the system keyring.")),
        ("0.1.0-39", tr!("Меню подключений привязано к нижнему краю полноэкранной панели.", "The connection menu is anchored to the bottom edge of the fullscreen bar.")),
        ("0.1.0-38", tr!("Полноэкранное меню обрабатывает ПКМ напрямую и поддерживает диагностику RDP_MANAGER_TRACE_MENU.", "The fullscreen menu handles right-button events directly and supports RDP_MANAGER_TRACE_MENU diagnostics.")),
        ("0.1.0-37", tr!("ПКМ по полноэкранной панели обрабатывается на уровне окна. Высота списка подстраивается под раскрытые группы.", "Fullscreen right-clicks are handled at window level. The connection list sizes to expanded groups.")),
        ("0.1.0-36", tr!("Полноэкранный список подключений получил ограниченную по размеру окна высоту и видимую полосу прокрутки.", "The fullscreen connection list has a window-aware height and a visible scrollbar when needed.")),
        ("0.1.0-35", tr!("ПКМ по свободному месту полноэкранной панели обрабатывается по всей её высоте.", "Right-clicking empty space on the fullscreen bar is handled across its full height.")),
        ("0.1.0-34", tr!("Зашифрованный обмен переносит папки подключений и восстанавливает их у ранее импортированных профилей.", "Encrypted profile exchange includes folders and restores them on previously imported profiles.")),
        ("0.1.0-33", tr!("В DEB добавлены метаданные AppStream, лицензия Apache-2.0 и имя разработчика.", "The DEB now includes AppStream metadata, the Apache-2.0 license, and the developer name.")),
        ("0.1.0-32", tr!("Ширина полноэкранного списка подстраивается под самое длинное имя подключения.", "The fullscreen connection list sizes to the longest connection name.")),
        ("0.1.0-31", tr!("Увеличена минимальная ширина полноэкранного списка подключений.", "Increased the minimum width of the fullscreen connection list.")),
        ("0.1.0-30", tr!("Полноэкранное меню показывает полные имена подключений при наведении. Одновременно раскрывается одна папка.", "Hover over a connection in the fullscreen menu to see its full name. Only one folder is expanded at a time.")),
        ("0.1.0-29", tr!("Ускорено сворачивание и раскрытие папок подключений в боковой панели.", "Made expanding and collapsing connection folders in the sidebar faster.")),
        ("0.1.0-28", tr!("Уплотнён список серверов. Клик за пределами меню закрывает его и продолжает выбранное действие.", "Made the server list more compact. Clicking outside dismisses it and allows the clicked control to work.")),
        ("0.1.0-27", tr!("Пункт «Что нового…» перенесён в конец меню.", "Moved What's New to the bottom of the menu.")),
        ("0.1.0-26", tr!("Сохраняются размер главного окна и раскрытые папки. Полноэкранное меню закрывается по клику снаружи.", "The main window size and expanded folders are remembered. Click outside the fullscreen menu to dismiss it.")),
        ("0.1.0-25", tr!("Добавлена история изменений в меню приложения.", "Added release notes to the application menu.")),
        ("0.1.0-22 — 0.1.0-24", tr!("Правый клик по полноэкранной панели открывает список подключений. Порядок совпадает с боковой панелью. Группы свёрнуты по умолчанию.", "Right-click the fullscreen toolbar to open saved connections. The order matches the sidebar. Groups start collapsed.")),
        ("0.1.0-20 — 0.1.0-21", tr!("Захват клавиш восстанавливается при возврате в сеанс. Добавлены коды цифрового блока и синхронизация Num Lock.", "Keyboard capture is restored when returning to a session. Added numeric keypad support and Num Lock synchronization.")),
        ("0.1.0-18 — 0.1.0-19", tr!("Убрана пустая вкладка «Новая сессия». Добавлены английский интерфейс, выбор языка и двуязычная документация.", "Removed the placeholder session tab. Added an English interface, a language selector and bilingual documentation.")),
        ("0.1.0-15 — 0.1.0-17", tr!("Папки подключений, импорт групп Remmina и сортировка. Закрытие вкладки в полном экране переключает на соседнюю. Включено опережающее чтение файлов из буфера.", "Added profile folders, Remmina group import and sorting. Closing a fullscreen tab selects its neighbor. Enabled read-ahead for clipboard files.")),
        ("0.1.0-8 — 0.1.0-14", tr!("Передача файлов и папок между сеансами через буфер обмена, потоковая отправка и счётчик переданных данных. Вкладки и кнопки размещены в одной строке полноэкранного режима.", "Added streamed clipboard transfers of files and folders between sessions, with a byte counter. Fullscreen tabs and controls share one row.")),
        ("0.1.0 — 0.1.0-7", tr!("Первый пакет DEB для Mint 22.3, значок приложения, меню обмена профилями, возврат вкладки из отдельного окна и выбор темы.", "First DEB for Mint 22.3, desktop icon, profile exchange menu, tab return from separate windows, and theme selection.")),
    ] {
        let release = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let heading = gtk::Label::builder().label(number).xalign(0.0).build();
        heading.add_css_class("heading");
        release.append(&heading);
        release.append(&gtk::Label::builder().label(changes).xalign(0.0).wrap(true).selectable(true).build());
        content.append(&release);
    }

    root.append(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&content)
            .build(),
    );
    dialog.set_child(Some(&root));
    dialog.present(Some(parent));
}
