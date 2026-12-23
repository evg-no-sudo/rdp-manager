# Arch Linux / CachyOS · x86_64

## Сборка

Собирайте в актуальном Arch Linux под обычным пользователем. На системе с OpenSSL 4 установите также пакет `openssl-3`. Вариант с OpenSSL 3 подходит и для CachyOS, где ещё нет OpenSSL 4. Для сборки AppImage в Debian 12 отдельно требуется `librsvg2-common`.

## Build

Run the build as a regular user on an up-to-date Arch Linux system. Install `openssl-3` alongside OpenSSL 4 where applicable. The OpenSSL 3 ABI is shared by older CachyOS installations and current Arch. The Debian 12 AppImage builder separately requires `librsvg2-common`.

```bash
sudo pacman -S --needed base-devel git cmake rust gtk4 libadwaita glib2 librsvg gdk-pixbuf2 libsecret sqlite libssh2 openssl jansson icu krb5 libusb opus ffmpeg fuse3 libpulse pcsclite libcups wayland polkit ca-certificates libarchive json-c
bash scripts/build-arch.sh
```

Скрипт собирает FreeRDP с патчами проекта, затем клиент и пакет в `target/dist/`. PKGBUILD используется только для локальной упаковки. В GitHub Releases публикуется файл с исходным именем pacman. Пример для RC13 — `rdp-manager-1.0.0rc.13-1-x86_64.pkg.tar.zst`. Версия 1.0.0 выше 1.0.0rc.13 по правилам pacman.

The script builds the patched FreeRDP libraries and the client, then runs makepkg to create the package in `target/dist/`. The PKGBUILD is a local packaging stage. Keep the pacman filename when attaching the package to GitHub Releases. The stable version 1.0.0 sorts after 1.0.0rc.13.

An installed build uses the same Stable/Beta channel selection and signed release manifest as the DEB build. It checks package identity, version and architecture before requesting authorization for pacman. The AppImage continues to update itself separately. Rebuild the Arch package when runtime library ABIs change.
