# Roadmap

[Русский](ROADMAP.md) · [Project overview](README.en.md) · [Download RC9](https://github.com/evg-no-sudo/rdp-manager/releases/tag/v1.0.0-rc.9)

RC9 is available on **Beta**. We’re collecting feedback and fixing critical issues until December 24, 2026. We’ll then decide whether 1.0.0 is ready for Stable. There’s no release date yet.

## RC10 in testing

We built a [test version with the updated file clipboard](docs/CLIPBOARD.en.md). We copied 10 GiB in both directions with LuRDP 137 and Nemo and verified all three SHA-256 hashes. Next we will test KRdp and reconnections across FUSE versions.

## Before 1.0.0

- [ ] Review new GitHub reports and retest issues we can reproduce on RC9.
- [ ] Check Num Lock on Windows after signing in, reconnecting and switching tabs.
- [ ] Check actual Windows UI scaling, text clarity and pointer alignment at 4K. Move the window between physical monitors with different scale factors on X11 and Wayland.
- [ ] Test the in-app update from RC8 to the published RC9 and confirm that Stable skips it.
- [ ] Repeat everyday tasks on Cinnamon, GNOME and KDE Plasma, including keyboard capture, file transfers between tabs and reconnecting through RD Gateway.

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

- **File transfers.** Measure latency between Windows RDS and xrdp in both directions. Test bounded parallel requests for small files and measure frame rates during a transfer.
- **Graphics.** Compare input latency and H.264 hardware decoding on Intel, AMD and NVIDIA. [Performance tests](docs/PERFORMANCE.md)
- **Devices and sign-in.** Test reinserting physical PC/SC tokens, printing through CUPS and microphone input on Windows RDS. Explore direct USB redirection and ticket-based Kerberos sign-in without joining the computer to a domain.
- **Sync.** Local folders already support encrypted bundles. We’d like to add the same two-way sync available over WebDAV and SFTP, then assess SMB.
- **Packages.** Continue testing AppImage on clean systems with Windows RDS, Secret Service and a physical token. For Flatpak, first check access to files, passwords and devices. Separate packages for Arch and RHEL are still under discussion.

## Longer term

**SSH and VNC** are planned as separate session types. Today the app uses SSH for SFTP storage. For VNC, we’ll start with display, input and clipboard text. File transfers and other features depend on the VNC server. We don’t have a release date yet.

**Android** will wait until the stable Linux release. We’ll start with an ARM64 prototype to test connections to Windows and xrdp, certificates, touch controls, Russian keyboard input and clipboard text. We plan to reuse the Rust code for profiles, encryption and sync. Later work includes RD Gateway, audio, files and returning to a session after switching apps.
