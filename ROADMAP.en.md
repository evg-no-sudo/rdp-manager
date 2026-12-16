# Roadmap

[Русский](ROADMAP.md) · [Project overview](README.en.md) · [Download RC8](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.8)

We’re preparing Linux RDP Manager 1.0.0. With RC8, we’re focusing on how remote desktops look across different displays and what happens to saved profiles during upgrades and sync.

## Before 1.0.0

- [ ] **4K on Windows and xrdp.** Our test server received a 3840 × 2160 request at 200% scaling, but it draws a 640 × 480 frame. We still need to check text clarity, pointer accuracy and scrolling at actual size on a full 4K desktop.
- [ ] **Two monitors with different scale factors.** Move a window between displays, enter fullscreen and switch back. Check 125%, 150%, 175% and 200% under X11 and Wayland. A manual scale should stay put. Automatic scaling should follow the monitor.
- [ ] **Sync across two computers.** Test simultaneous edits, deletions and reconnecting after file recovery on Nextcloud, another WebDAV server and SFTP. Check that sync doesn’t duplicate profiles or silently bring back deleted connections.
- [ ] **Upgrading from the previous release.** Repeat in-app updates for all four DEB builds and for AppImage with and without FUSE. Check profiles, folders, history and access to saved passwords after restart.
- [ ] **Everyday use.** Test Cinnamon, GNOME and KDE Plasma. Switch tabs with keyboard capture on, copy files between sessions and reconnect both directly and through RD Gateway.

## What we’ve verified

| Test | Result |
| --- | --- |
| RC7 to RC8 | AppImage upgraded the test database. Automatic resolution and all three existing presets were preserved. |
| Update channels | RC7 offers RC8 on Beta and skips it on Stable. |
| Session display | We tested GTK controls and scrolling under X11 and Wayland. The test server received new dimensions and scale from the active tab without a reconnect. |
| Sync | On a test WebDAV server, we checked recovery after file loss, cancellation and unlinking a computer. When another client recreated the file first, the server rejected the second write. |
| Reconnection | We tested network loss on Windows 11 and reboots on Windows 11 and Debian 12 with xrdp. RD Gateway tests on Windows Server 2019 covered shared and separate credentials, policy denials, interrupted connections and certificate changes on both the gateway and the target server. |
| AppImage file transfers | Files copied both ways between CachyOS and Debian 12 with xrdp under X11 and Wayland using nested Weston. Checksums matched. [Test details](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.8/docs/APPIMAGE.md) (Russian) |

## After 1.0.0

- **File transfers.** Tabs already show progress. We’d like to add speed, completion status and cancellation for each transfer. We’ll also investigate why transfers between Windows RDS and xrdp are noticeably slower in one direction.
- **Graphics.** Compare input latency and H.264 hardware decoding on Intel, AMD and NVIDIA. [Performance tests](docs/PERFORMANCE.md)
- **Devices and sign-in.** Test reinserting physical PC/SC tokens, printing through CUPS and microphone input on Windows RDS. Explore direct USB redirection and ticket-based Kerberos sign-in without joining the computer to a domain.
- **Sync.** Local folders already support encrypted bundles. We’d like to add the same two-way sync available over WebDAV and SFTP, then assess SMB.
- **Packages.** Continue testing AppImage on clean systems with Windows RDS, Secret Service and a physical token. For Flatpak, first check access to files, passwords and devices. Separate packages for Arch and RHEL are still under discussion.

## Longer term

**SSH and VNC** are planned as separate session types. Today the app uses SSH for SFTP storage. For VNC, we’ll start with display, input and clipboard text. File transfers and other features depend on the VNC server. We don’t have a release date yet.

**Android** will wait until the stable Linux release. We’ll start with an ARM64 prototype to test connections to Windows and xrdp, certificates, touch controls, Russian keyboard input and clipboard text. We plan to reuse the Rust code for profiles, encryption and sync. Later work includes RD Gateway, audio, files and returning to a session after switching apps.
