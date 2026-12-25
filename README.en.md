# Linux RDP Manager

[Русский](README.md) · [Download RC15](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.15) · [All releases](https://github.com/evg-no-sudo/rdp-manager/releases) · [Roadmap](ROADMAP.en.md)

Manage multiple remote desktops on Linux. Connect to Windows over RDP or to Linux servers running xrdp. Keep sessions in tabs or move them between windows without reconnecting.

![Debian XFCE desktop with the connections sidebar](docs/screenshots/rdp-session.png)

## Installation

**1.0.0-rc.15 is available on the Beta channel.** Close the main window while maximized and it will open maximized next time. On X11, the app also remembers where you left the window. On Wayland, the compositor controls placement.

In Auto and AVC444 modes, the client [checks H.264 hardware decoding](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/H264.md) in a separate process. You can connect right away. If the check is still running or fails, that session uses the CPU until you disconnect.

> **Upgrading from RC7 or earlier?** Close the app and back up `~/.local/share/rdp-manager/` first. If you set `XDG_DATA_HOME`, use `$XDG_DATA_HOME/rdp-manager/` instead. The profile database format changed in RC8. You’ll need the backup to go back to RC7. Update all your computers before syncing the new display settings.

Choose the build for your computer. All downloads are for x86-64.

| System | Download |
| --- | --- |
| Ubuntu 24.04, Linux Mint 22.x | [DEB for Ubuntu 24.04](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_ubuntu24.04_amd64.deb) |
| Ubuntu 26.04, Linux Mint 27 | [DEB for Ubuntu 26.04](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_ubuntu26.04_amd64.deb) |
| Debian 12 | [DEB for Debian 12](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_debian12_amd64.deb) |
| Debian 13 | [DEB for Debian 13](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_debian13_amd64.deb) |
| Arch Linux, CachyOS | [pacman (.pkg.tar.zst)](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager-1.0.0rc.15-1-x86_64.pkg.tar.zst) |
| Other distributions | [AppImage](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_x86_64.AppImage) · [SHA-256](https://github.com/evg-no-sudo/rdp-manager/releases/download/v1.0.0-rc.15/rdp-manager_1.0.0-rc.15_x86_64.AppImage.sha256) |

**DEB.** Open a terminal in your download directory. This example uses Mint 22.x or Ubuntu 24.04. For other systems, substitute the name of the package you downloaded.

```sh
sudo apt install ./rdp-manager_1.0.0-rc.15_ubuntu24.04_amd64.deb
rdp-manager
```

**Arch Linux and CachyOS.** Open a terminal in the directory where you saved the package.

```bash
sudo pacman -U ./rdp-manager-1.0.0rc.15-1-x86_64.pkg.tar.zst
rdp-manager
```

The client downloads updates from GitHub Releases on your selected channel, **Stable** or **Beta**. Confirm the pacman installation in the system prompt. [Build the package from source](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/ARCH.md)

**AppImage.** Save the image and its SHA-256 file in the directory where you plan to keep the application. Run these commands there.

```sh
sha256sum -c rdp-manager_1.0.0-rc.15_x86_64.AppImage.sha256 &&
chmod +x rdp-manager_1.0.0-rc.15_x86_64.AppImage &&
./rdp-manager_1.0.0-rc.15_x86_64.AppImage
```

On first launch, you can add a shortcut to the applications menu without administrator privileges. If you move the file, launch it again and confirm the shortcut update.

If FUSE is unavailable, add `--appimage-extract-and-run` to the launch command. Receiving files through the RDP clipboard still requires FUSE. [AppImage compatibility tests](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/APPIMAGE.md) (Russian)

## Your first connection

1. Select **New Connection**, enter the server address and username, and save the profile.
2. Click **▶** next to the server name to connect. Click the name itself to edit the profile.
3. Already using Remmina? Open **⋮ → Import and export → Import from Remmina** to bring over selected profiles and their groups.

Search the sidebar, organize profiles in folders or sort them by name or frequency of use. Open **⋮** next to a profile to clone or delete it.

![Connection profile and server groups](docs/screenshots/connection-profile.png)

## Working with sessions

| Action | How |
| --- | --- |
| Enter or leave fullscreen | Press **Ctrl+Shift+F11** |
| Return keyboard control to your computer | Press **Right Ctrl** or turn off keyboard capture in the toolbar |
| Connect to another server in fullscreen | Right-click an empty area of the top bar |
| Move a fullscreen window to another monitor | Drag an empty part of the top bar to that monitor, or select it under **☰ → Move to monitor**. If the bar is hidden, move the pointer to the top centre of the screen. |
| Change resolution or scaling for this tab | Open **☰ → Session display** |
| Save display settings for future connections | Open **Display and graphics** in the profile |

By default, the remote resolution follows the window size and the remote interface follows your monitor’s scale. For a fixed desktop, choose one of 11 presets up to 4K, match the current monitor or enter custom dimensions. Fit the desktop to the window, scroll at actual size (1:1) or stretch it to fill the window.

You can set remote interface scaling separately from 100% to 200%. Changing resolution or scaling without reconnecting requires server support. If the server misses a resize request, the client retries once.

**For xrdp**, try **Scaling → Client** if the server ignores the scale setting. Leave **Scale → Auto** to follow your monitor or choose a percentage. The client requests fewer pixels and enlarges the image, so text may look slightly softer. Live resizing requires server support.

With **Scaling → Auto**, the client scales locally when the server reports Unix. Some Linux servers report Windows or omit the OS type. Select **Client** manually in those cases. For Windows, you can leave **Auto** selected.

When you connect or return to a tab, the remote session picks up the Num Lock state of your local keyboard. If you toggle Num Lock in another app, the change takes effect when you return.

![Windows 11 in fullscreen](docs/screenshots/windows-session.png)

If the network drops, the client tries to reconnect in the same tab. Opening the same profile again replaces its previous tab.

Open **⋮ → Settings → New sessions** and enable **Close tab on disconnect** to close the tab when you disconnect or sign out on the server. This is off by default. Errors and reconnection attempts keep the tab open.

![Right-click connection menu in fullscreen](docs/screenshots/fullscreen-menu.png)

## Syncing and sharing profiles

**To keep several computers in sync**, open **⋮ → Sync**. Choose Nextcloud / WebDAV or SFTP / SSH. Use the same folder and master password on each computer. For Nextcloud, enter your server address and connect to browse or create a folder. SFTP supports passwords and SSH keys.

Run sync manually or enable it once at startup. If you edit a profile on two computers, you can choose which version to keep. If the server file goes missing, run sync manually on the computer with the most up-to-date profiles. The client backs up the database before recreating the file. [Setup and recovery](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/SYNC.md) (Russian)

When sync deletes a profile on this computer, the client also removes its RDP and RD Gateway passwords. If the keyring is unavailable, the client retries on the next sync.

**For WebDAV**, update every computer that writes to the shared folder. The client uploads changes to a temporary file and verifies its contents before replacing the original. The server must allow `MOVE` and `DELETE`. If the file is already damaged, restore it from version history or a backup.

**To share a few profiles once**, open **⋮ → Import and export** and create an encrypted bundle. Save it to a [folder](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/TRANSFER.md), [WebDAV](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/WEBDAV.md) or [SFTP](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/SFTP.md).

Saved RDP and gateway passwords stay in your computer’s Secret Service. Sync files and exported bundles exclude them.

## Copying files and folders

Use **Ctrl+C** and **Ctrl+V** to copy text, files and folders in either direction. To copy between remote desktops, copy in one tab, switch to the other and paste. Keep the source session open until the transfer finishes.

Click inside the destination desktop before pasting. Only the focused session receives text. For text over 1 MiB, copy smaller sections or transfer a text file.

- Each file and folder counts toward the 16,384-item limit, including subfolders. If the selection exceeds the limit, split it into smaller batches. The client rejects the entire selection to avoid skipping files.
- If the server cannot transfer files of 2 GiB or more through the clipboard, set up a shared folder in the connection profile. This also helps when xrdp rejects nested folders.
- Files are read on demand. Hover over the sending tab to see item count, bytes, speed and percentage. You can cancel sending from the session toolbar. When receiving files, follow progress in your file manager.
- After reconnecting, copy the files again with **Ctrl+C**.

## Shared folders, audio and devices

- Shared folders on Linux require an xrdp server built with FUSE support. If the server logs the drive but the folder never appears, check the build options with `xrdp --version`. The Ubuntu 26.04 package we tested was built with `--disable-fuse`.
- Audio playback is on by default. Microphone forwarding is off and requires the server to allow recording over RDP.
- Open **Audio and devices** to forward PC/SC smart cards and tokens or local CUPS printers.

## Gateways and older servers

Set the RD Gateway address and HTTPS port in the profile. You can use the desktop credentials or a separate gateway login and password. If a certificate changes, the client shows both fingerprints. Verify the new fingerprint with your administrator before accepting it.

For Windows Server 2003, enable **Compatibility → Legacy RDP compatibility** in the profile. This disables TLS and NLA. Use it only for the affected profile on a trusted network.

## Settings and updates

The app follows the system language and theme. Open **⋮ → Settings** to choose English or Russian and a light or dark theme.

Open **⋮ → Settings → Update channel**. **Stable** is the default. Choose **Beta** to receive test builds and release candidates as well. Changing channels does not downgrade your installed version. In 0.1.0-63 and RC1, the channel selector is directly in the **⋮** menu.

The client checks at startup or when you select **Check for Updates** in **About**. Before installing, it verifies the signature on the checksum list and checks the downloaded file. DEB and Arch package updates request authorization through Polkit. Replace AppImage versions 0.1.0-61 and earlier manually.

## Building from source

We develop and publish beta builds from [`develop`](https://github.com/evg-no-sudo/rdp-manager/tree/develop). For a new feature, branch from `develop` into `feature/*` and open a pull request against `develop`. We reserve `main` for stable releases. The first stable release is still in preparation.

The client is written in Rust. It uses GTK4 and libadwaita for the interface and FreeRDP for connections.

To build RC15, [use the v1.0.0-rc.15 tag](https://github.com/evg-no-sudo/rdp-manager/tree/v1.0.0-rc.15). You’ll need Rust and Cargo, pkg-config, and development packages for GTK4 ≥ 4.14, libadwaita ≥ 1.5, FreeRDP ≥ 3.25, SQLite, libsecret, OpenSSL and zlib.

You’ll also need Wayland Client ≥ 1.20 (`libwayland-dev`).

```sh
cargo build --locked
cargo test --locked
```

To build FreeRDP with H.264, FUSE and PulseAudio, run the app and create a DEB, use the commands below. Packaging requires `dpkg-dev`. The package appears in `target/dist/`. The `build-h264.sh` script builds FreeRDP 3.32.2 with patches for the file clipboard and shared folders on xrdp 0.9.

```sh
sh scripts/build-h264.sh
sh scripts/run-h264.sh
sh scripts/build-deb.sh
```

<details>
<summary>Building the Debian 12 package</summary>

In a Debian 12 container, also install Meson ≥ 1.2, the Python `packaging` module, Ninja, gettext, `libdrm-dev` and `patchelf`. The package bundles its own versions of GLib, GTK and libadwaita.

```sh
sh scripts/build-debian12-runtime.sh
sh scripts/build-h264.sh
RDP_MANAGER_PRIVATE_GTK=1 sh scripts/build-deb.sh
```

</details>

[Testing](docs/TESTING.md) · [H.264 diagnostics](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/H264.md) · [Signing and publishing](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.15/docs/RELEASE.md) · [Apache 2.0 license](LICENSE)
