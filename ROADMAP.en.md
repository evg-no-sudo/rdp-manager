# Roadmap

[Русский](ROADMAP.md) · [Project overview](README.en.md)

## Linux priorities

1. **Stable release.** Direct sessions recovered after a Windows 11 network interruption and after Windows 11 and Debian 12/xrdp reboots. Cancellation was tested on a local fixture. Windows Server 2019 RD Gateway tests covered shared and separate credentials and rejecting and accepting a replacement gateway certificate. Verified transport recovery, cancellation and target certificate rotation behind the gateway. A graceful gateway service stop ended the test session with a user-logoff code. Tested CAP and RAP denials, invalid gateway credentials and a successful connection from the AppImage GUI. Verified session startup without the default PulseAudio socket. Verified the GitHub update from 62 to 63 and AppImage restart with and without FUSE in a local 1.0.0-rc.1 build. After publishing the RC, verify that Beta offers it and Stable does not.
2. **Profile sync.** Start with Nextcloud/WebDAV. Add on-demand two-way sync, followed by optional startup and background sync. Sync groups and connection settings, including RD Gateway and audio, with explicit conflict resolution and deletion propagation. Keep manual exchange backward compatible. Extend the same mechanism to folders and SFTP, then assess SMB. Passwords and keys stay on each device. [Sync requirements](docs/SYNC.md)
3. **File transfers and performance.** Show progress, speed, result and cancellation per transfer. Benchmark Windows RDS and xrdp transfers in both directions. Verify hardware decoding on Intel, AMD and NVIDIA, input latency, and multi-monitor fullscreen. [Performance plan](docs/PERFORMANCE.md)
4. **Devices and sign-in.** Expand coverage of existing PC/SC and CUPS redirection on Windows RDS and xrdp. Test token reinsertion and print a test page. Track direct USB redirection and optional ticket-based Kerberos SSO without joining the computer to the domain as separate tasks.

## Packaging and validation

- **DEB.** Keep separate amd64 builds for Ubuntu 24.04 / Mint 22.3, Ubuntu 26.04, Debian 12 and Debian 13. Automate builds, signing, and upgrade checks from the preceding version. The Debian 12 package bundles compatible graphical libraries.
- **Desktop environments.** Test Cinnamon, GNOME and KDE Plasma on X11 and Wayland where available. Cover HiDPI, keyboard capture, Secret Service, files and audio. Test microphones with servers that allow audio recording redirection.
- **AppImage.** Builds are available for x86-64. Bidirectional RDP file clipboard transfers were verified with Debian 12/xrdp, including from CachyOS under X11 and Wayland (nested Weston). Wayland checks on Debian 10/11, Arch and Red Hat UBI covered opening the application window. [Validation results](docs/APPIMAGE.md) (Russian)
- **Next AppImage checks.** On clean systems, test the file clipboard with Windows RDS, Secret Service, audio and a physical PC/SC token. Verified an extract-and-run update on Wayland and a FUSE update with saved profiles on Debian 12/X11. Repeat after publishing the first build with in-app installation.
- **Flatpak and native packages.** For Flatpak, validate clipboard files, password storage and smart-card access. Decide whether to ship native Arch and RHEL packages after testing the portable formats.

## Android

1. **Test APK for arm64-v8a.** Use FreeRDP's Android build and a separate Kotlin UI. Test one session against Windows and xrdp, certificate handling, touch input, the on-screen keyboard, Russian input and text clipboard.
2. **Shared profiles.** Reuse the Rust data format, encryption and sync logic. Add Nextcloud profile import, RD Gateway and audio. Store passwords locally using Android facilities.
3. **Phone testing.** Verify Bluetooth keyboard input and resuming a session after switching apps. Start file transfers with explicit selection and saving through the system picker, then evaluate clipboard files and background sync.
