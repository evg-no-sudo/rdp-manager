# Roadmap

[Русский](ROADMAP.md) · [Project overview](README.en.md) · [Download RC15](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.15)

**1.0.0-rc.15** is available on **Beta**. We’ll release **1.0.0 Stable** once we’ve completed the remaining checks and resolved any blocking issues.

## Before 1.0.0

- [ ] Review [GitHub issues](https://github.com/evg-no-sudo/rdp-manager/issues) and comments since RC15. Retest any reported regressions.
- [ ] Update DEB, AppImage and pacman installations from RC14 to RC15 through Beta. Check profiles, history and saved passwords after updating all package formats.
- [ ] Check Num Lock on Windows after signing in, reconnecting and switching tabs.
- [ ] Check Windows UI scaling, text clarity and pointer alignment at 4K. Move the window between physical monitors with different scale factors on X11 and Wayland.
- [ ] Repeat keyboard capture, file transfers between tabs and reconnection through RD Gateway on Cinnamon, GNOME and KDE Plasma.
- [ ] Build all four DEBs, the pacman package and the AppImage for 1.0.0, sign the checksum list and verify the packages.

After publication, we’ll check that both update channels offer 1.0.0 to RC15 users.

## What changed in RC15

- The main window reopens maximized if you closed it that way. On X11 it also remembers its position and ignores coordinates on disconnected displays. On Wayland the compositor handles placement.

## What changed in RC14

- Added client-side scaling for servers that ignore the requested scale. Tested window resizing and fullscreen at 150% on KDE Plasma under Wayland with two Linux RDP servers.
- The app waits for RDP sessions to disconnect on exit.
- Verified the signed checksums for all six downloads and tested an AppImage upgrade from RC13 to RC14. Beta offers RC14 and Stable skips it.

## What changed in RC13

- Released a pacman package for Arch Linux and CachyOS. We tested GitHub updates for both the pacman package and the AppImage on CachyOS with KDE Plasma on Wayland.
- Updated the icons and start screen logo. The AppImage now offers to add a shortcut to the applications menu.
- Fixed overlapping fullscreen menu items ([#8](https://github.com/evg-no-sudo/rdp-manager/issues/8)). We checked the first and subsequent openings on two monitors under X11 and Wayland.
- Moved the H.264 hardware decoder check into a separate process for Auto and AVC444. If the check times out after three seconds, the client uses the CPU.

## What we tested in RC12

On X11 and Wayland, we moved a fullscreen session between two virtual monitors using the menu and by dragging the top bar, both pinned and unpinned. The connection stayed active. We also checked that disconnecting can close the tab, signing out of the last session returns to the main window and a failed connection leaves the tab open.

## What we tested in RC11

- On X11 and Wayland, we switched focus between two GTK views and checked that a late clipboard read did not send text to the previous view. We tested the 1 MiB limit separately.
- We checked that rolling back a profile deletion also cancels password cleanup. We tested RDP and gateway passwords in an isolated keyring.
- We copied a 10 GiB file through the local RDP test server and verified its SHA-256. We also tested progress reporting while the counters were locked.

## What we tested in RC10

| Test | Result |
| --- | --- |
| Large selections | Verified every file in 100 folders with 100 files each. The client accepted 16,384 items and rejected an oversized selection in full. |
| Large files | Copied a 10 GiB file from Linux Mint 27 to a Linux VM and back using Nemo and the RDP clipboard. The original and both copies had identical SHA-256 hashes. |
| Transfers between sessions | Copied a 2 MiB file from Debian 12 with xrdp to Windows 11 via the client and verified its SHA-256 hash. |
| Interrupted transfers | Tested cancellation, clipboard replacement, connection loss and session shutdown. After an abrupt client exit, the temporary FUSE mount was gone. |
| Responsiveness | The GTK event loop kept running while preparing 10,000 entries under Xvfb and Weston. A separate load test completed 20 rounds of 15 simultaneous sessions. |

## What we tested in RC9

| Test | Result |
| --- | --- |
| Sync | On Nextcloud and WsgiDAV we interrupted an upload and dropped replies at three stages of a write. In all eight cases, both clients agreed after retrying, with no duplicates. We also tested SFTP sync. |
| Shared folders | Files copied both ways on Debian 12 and 13 with xrdp 0.9 and 0.10, including after signing in again. On Ubuntu 26.04 the server detected the drive but lacked FUSE support to mount it. |
| Display | Windows 11 and xrdp delivered 3840 × 2160 frames. With two virtual monitors, Sway 1.7 and 1.11 produced matching desktop sizes at 125%, 150%, 175% and 200%. |
| Num Lock | We tested sign-in and focus changes on X11 with two xrdp versions. All ten consecutive toggles worked on Wayland. |
| Upgrading from RC8 | All four DEB builds retained profiles, history, the Beta channel and access to a test password after an APT upgrade. We tested the AppImage update locally and restarted it with and without FUSE. |
| Load | We ran 20 rounds of 15 simultaneous sessions. Windows ended the first long session after 74 minutes. With mouse activity, Windows and Debian ran for 2 h 33 min until we stopped the test. All 31 files returned with matching checksums. |

## Earlier tests

| Test | Result |
| --- | --- |
| Sync | On a test WebDAV server, we checked recovery after file loss, cancellation and unlinking a computer. When another client recreated the file first, the server rejected the second write. |
| Reconnection | We tested network loss on Windows 11 and reboots on Windows 11 and Debian 12 with xrdp. RD Gateway tests on Windows Server 2019 covered shared and separate credentials, policy denials, interrupted connections and certificate changes on both the gateway and the target server. |
| AppImage file transfers | Files copied both ways between CachyOS and Debian 12 with xrdp under X11 and Wayland using nested Weston. Checksums matched. [Test details](https://github.com/evg-no-sudo/rdp-manager/blob/v1.0.0-rc.9/docs/APPIMAGE.md) (Russian) |

## After 1.0.0

- **File transfer speed.** In one local VM test, sending 10 GiB averaged 208 MiB/s and receiving it averaged 89 MiB/s. Investigate the difference, compare Windows RDS and xrdp in both directions and measure frame rates during copying. Test whether a limited number of parallel reads helps with small files on high-latency links.
- **Clipboard compatibility.** Repeat the 10 GiB test with Windows and KRdp and over a WAN. Check reconnection and cleanup across FUSE versions.
- **Graphics.** Compare input latency and H.264 hardware decoding on Intel, AMD and NVIDIA. [Performance tests](docs/PERFORMANCE.md)
- **Devices and sign-in.** Test reinserting physical PC/SC tokens, printing through CUPS and microphone input on Windows RDS. Explore direct USB redirection and ticket-based Kerberos sign-in without joining the computer to a domain.
- **Sync.** Local folders already support encrypted bundles. We’d like to add the same two-way sync available over WebDAV and SFTP, then assess SMB.
- **Packages.** Continue testing AppImage on clean systems with Windows RDS, Secret Service and a physical token. For Flatpak, first check access to files, passwords and devices. Check whether the Arch Linux and CachyOS package needs rebuilding when FFmpeg or ICU changes. An RPM for RHEL is still under discussion.

## Longer term

**SSH and VNC** are planned as separate session types. Today the app uses SSH for SFTP storage. For VNC, we’ll start with display, input and clipboard text. File transfers and other features depend on the VNC server. We don’t have a release date yet.

**Android** will wait until the stable Linux release. We’ll start with an ARM64 prototype to test connections to Windows and xrdp, certificates, touch controls, Russian keyboard input and clipboard text. We plan to reuse the Rust code for profiles, encryption and sync. Later work includes RD Gateway, audio, files and returning to a session after switching apps.
