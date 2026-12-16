# Linux RDP Manager

[Русский](README.md) · [Roadmap](ROADMAP.en.md) · [Releases](https://github.com/evg-no-sudo/rdp-manager/releases)

RDP client for Linux built with Rust, GTK4, libadwaita and FreeRDP. Connects to Windows RDP and Linux/xrdp. The project targets Cinnamon, GNOME and KDE Plasma on X11 and Wayland.

![Debian XFCE in Linux RDP Manager with the connections sidebar](docs/screenshots/rdp-session.png)

## Features

- **Connection profiles.** SQLite storage, history, search, collapsible folders and sorting by usage or name. Clone profiles or selectively import RDP profiles and groups from Remmina.
- **Sessions.** Tabs and separate windows, moving tabs back without reconnecting, and a compact fullscreen bar with tabs and a right-click connection list. Reopening a profile replaces its previous tab. The client attempts to reconnect in the same tab after a network interruption.
- **Display and input.** Resolution follows the window and remote scaling follows the local display by default. Display and graphics offers the monitor size, 11 presets up to 4K, custom dimensions and 100–200% scaling. Fit, scroll at actual size, or stretch a fixed desktop. **☰ → Session display** changes only the current tab. Live resolution and scale changes require server support. H.264 hardware decoding requires a compatible GPU and driver. Keyboard capture can be toggled with the mouse. Right **Ctrl** releases capture and **Ctrl+Shift+F11** toggles fullscreen. [H.264 diagnostics](docs/H264.md)
- **Gateway and security.** RD Gateway host and HTTPS port per profile. Use the desktop credentials or a separate gateway login and password. Passwords are stored in the local Secret Service. If a certificate changes, the client displays both fingerprints and lets you explicitly accept and remember the replacement.
- **Legacy servers.** For Windows Server 2003, enable **Compatibility → Legacy RDP compatibility** in the connection profile. This disables TLS and NLA for that connection. Use only on trusted networks.
- **Clipboard and files.** Bidirectional text, files and folders, streaming transfers between RDP sessions, a transfer counter and optional shared-folder redirection. Receiving clipboard files on Linux requires FUSE.
- **Audio and devices.** Independent playback and microphone switches per profile. Playback defaults to on and microphone forwarding to off. The server must allow audio recording redirection. Optional PC/SC smart card and token forwarding and local CUPS printer redirection.
- **Nextcloud / WebDAV and SFTP / SSH sync.** Sync connections and groups both ways at startup or on demand. Open **Connections → ⋮ → Sync**, select a backend and enter an existing folder, login details and a separate master password. Choose Sync now to review changes. Resolve conflicts before applying.
- **Profile exchange.** Manual encrypted transfer of selected profiles and groups through a folder, WebDAV/Nextcloud or SFTP. SFTP supports SSH keys and passwords. Passwords remain local. [Profile exchange](docs/TRANSFER.md) · [WebDAV](docs/WEBDAV.md) · [SFTP](docs/SFTP.md)
- **Interface and updates.** System, light and dark themes, Russian and English UI with system detection and manual selection. Includes What's New and About, automatic and manual update checks, and installation of verified DEB updates with system authorization and an option to restart.

## Screenshots

**Windows 11 in fullscreen mode**

![Windows 11 in fullscreen mode](docs/screenshots/windows-session.png)

**Connection profile settings and profile groups**

![Connection profile settings and profile groups](docs/screenshots/connection-profile.png)

**Fullscreen session with the right-click connection menu**

![Fullscreen session with the right-click connection menu](docs/screenshots/fullscreen-menu.png)

## Installation

**1.0.0-rc.8 is a release candidate.** To update from 0.1.0-63, select **Connections → ⋮ → Update channel → Beta**.

Download the DEB for your system from [1.0.0-rc.8](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.8). All packages are amd64. Debian 12 bundles compatible GLib, GTK and libadwaita. The release includes signed checksums.

| System | Package |
| --- | --- |
| Ubuntu 24.04 / Linux Mint 22.3 | `rdp-manager_1.0.0-rc.8_ubuntu24.04_amd64.deb` |
| Ubuntu 26.04 / Linux Mint 27 | `rdp-manager_1.0.0-rc.8_ubuntu26.04_amd64.deb` |
| Debian 12 | `rdp-manager_1.0.0-rc.8_debian12_amd64.deb` |
| Debian 13 | `rdp-manager_1.0.0-rc.8_debian13_amd64.deb` |

For Mint 22.3 or Ubuntu 24.04, run from the download directory

```sh
sudo apt install ./rdp-manager_1.0.0-rc.8_ubuntu24.04_amd64.deb
rdp-manager
```

### AppImage (x86-64)

If you use AppImage 0.1.0-61 or earlier, replace the file manually. Starting with 0.1.0-62, you can install future updates from the app.

In RC2, open **Connections → ⋮ → Settings → Update channel**. In 1.0.0-rc.1 the channel is available directly in the ⋮ menu. **Stable** (default) offers stable releases only. **Beta** also includes betas and release candidates. Both automatic and manual checks use this setting. Switching channels does not downgrade the installed version.

Download the AppImage and its SHA-256 file from the [release page](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.8). Run from the download directory:

```sh
sha256sum -c rdp-manager_1.0.0-rc.8_x86_64.AppImage.sha256
chmod +x rdp-manager_1.0.0-rc.8_x86_64.AppImage
./rdp-manager_1.0.0-rc.8_x86_64.AppImage
```

Bidirectional RDP file clipboard transfers were verified with Debian 12 xrdp and the AppImage running on CachyOS under X11 and Wayland. If FUSE mounting is unavailable, use `--appimage-extract-and-run` to start the application. Incoming RDP file clipboard transfers still require FUSE. See the [compatibility and build guide](docs/APPIMAGE.md) (Russian).

## Build

Development requires Rust/Cargo, pkg-config and development packages for GTK4 ≥ 4.14, libadwaita ≥ 1.5, FreeRDP ≥ 3.25, SQLite, libsecret, OpenSSL and zlib. Password storage requires a Secret Service provider in the user's session.

```sh
cargo build --locked
cargo test --locked
```

Build the engine with H.264, FUSE and PulseAudio, run the app and build the DEB (requires `dpkg-dev`):

```sh
sh scripts/build-h264.sh
sh scripts/run-h264.sh
sh scripts/build-deb.sh
```

In-app installation requires the release assets `SHA256SUMS` and `SHA256SUMS.sig`. Generate them with `RDP_RELEASE_SIGNING_KEY=/path/to/key sh scripts/sign-release.sh VERSION target/dist`. Keep the private key outside the repository. The app verifies the signature with its embedded public key and hands the verified DEB to APT through Polkit.

The package and SHA-256 file appear in `target/dist/`. The default profile database is `${XDG_DATA_HOME:-$HOME/.local/share}/rdp-manager/profiles.sqlite3`. See [testing](docs/TESTING.md) and the [roadmap](ROADMAP.en.md).

### Debian 12 build

In a Debian 12 build container, install the FreeRDP and application build dependencies, Meson ≥ 1.2, Python's `packaging` module, Ninja, gettext, `libdrm-dev`, and `patchelf`. The runtime script installs libraries into a private directory inside the container.

```sh
sh scripts/build-debian12-runtime.sh
sh scripts/build-h264.sh
RDP_MANAGER_PRIVATE_GTK=1 sh scripts/build-deb.sh
```

The `*_debian12_amd64.deb` package bundles GLib, GTK and libadwaita in the application's directory. Debian 12 supplies the remaining libraries.

## License

[Apache-2.0](LICENSE)
