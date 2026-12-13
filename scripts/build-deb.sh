#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
prefix="$root/.deps/freerdp-h264"
cd "$root"
[ "$(dpkg --print-architecture)" = amd64 ] && [ "$(uname -m)" = x86_64 ]
test -f "$prefix/lib/pkgconfig/freerdp-client3.pc"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export CARGO_TARGET_DIR="$root/target/h264"
runtime=/usr/lib/rdp-manager/runtime
private_gtk=${RDP_MANAGER_PRIVATE_GTK:-0}
gtk_dependencies=', libgtk-4-1 (>= 4.14), libadwaita-1-0 (>= 1.5)'
if [ "$private_gtk" = 1 ]; then
    . /etc/os-release
    [ "$ID" = debian ] && [ "$VERSION_ID" = 12 ]
    test -f "$runtime/lib/pkgconfig/gtk4.pc"
    export PKG_CONFIG_PATH="$runtime/lib/pkgconfig:$PKG_CONFIG_PATH"
    gtk_dependencies=''
fi
cargo build --release --locked
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
test -n "$version"
revision=$(cat data/deb-revision)
version="$version${revision:+-$revision}"
deb_version=$(printf '%s' "$version" | sed 's/-rc[.]/~rc./;s/-beta[.]/~beta./')
out="$root/target/dist"
mkdir -p "$out"
work=$(mktemp -d "$out/deb.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
stage="$work/rdp-manager"
app="$stage/usr/lib/rdp-manager"
id=io.github.rdpmanager.RdpManager
install -d "$stage/DEBIAN" "$stage/usr/bin" "$app/lib" "$work/debian"
install -m 755 "$CARGO_TARGET_DIR/release/rdp-manager" "$app/rdp-manager"
install -m 644 scripts/launch-h264.sh scripts/h264-backend.sh "$app/"
for lib in libfreerdp-client3 libfreerdp3 libwinpr3; do
    install -m 644 "$prefix/lib/$lib.so.3" "$app/lib/$lib.so.3"
    printf '%s 3 rdp-manager\n' "$lib" >>"$work/debian/shlibs.local"
done
set -- "$app/rdp-manager" "$app/lib/"*.so.3
if [ "$private_gtk" = 1 ]; then
    patchelf --set-rpath '$ORIGIN/runtime/lib' "$app/rdp-manager"
    for library in libglib-2.0.so.0 libgobject-2.0.so.0 libgio-2.0.so.0 \
        libgmodule-2.0.so.0 libgtk-4.so.1 libadwaita-1.so.0; do
        install -Dm644 "$runtime/lib/$library" "$app/runtime/lib/$library"
        patchelf --set-rpath '$ORIGIN' "$app/runtime/lib/$library"
        printf '%s %s rdp-manager\n' "${library%.so.*}" "${library##*.so.}" >>"$work/debian/shlibs.local"
        set -- "$@" "$app/runtime/lib/$library"
    done
    install -Dm755 "$runtime/libexec/gio-launch-desktop" "$app/runtime/libexec/gio-launch-desktop"
    schemas="$app/runtime/share/glib-2.0/schemas"
    install -d "$schemas"
    install -m 644 "$runtime/share/glib-2.0/schemas/"*.xml "$schemas/"
    LD_LIBRARY_PATH="$runtime/lib" "$runtime/bin/glib-compile-schemas" --strict "$schemas"
    for library in glib-2.80.5 gtk-4.14.5 libadwaita-1.5.0; do
        install -Dm644 "$root/.deps/debian12-runtime/$library/COPYING" \
            "$stage/usr/share/doc/rdp-manager/copyright.$library"
    done
fi
install -Dm644 "data/$id.desktop" "$stage/usr/share/applications/$id.desktop"
install -Dm644 "data/$id.metainfo.xml" "$stage/usr/share/metainfo/$id.metainfo.xml"
install -Dm644 LICENSE "$stage/usr/share/doc/rdp-manager/copyright"
cp -R data/icons "$stage/usr/share/"
install -Dm644 "$root/.deps/src/FreeRDP-3.32.2/LICENSE" "$stage/usr/share/doc/rdp-manager/copyright.FreeRDP"
cat >"$stage/usr/bin/rdp-manager" <<'LAUNCHER'
#!/bin/sh
app=/usr/lib/rdp-manager
export LD_LIBRARY_PATH="$app/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
if [ -d "$app/runtime/share/glib-2.0/schemas" ]; then
    export GSETTINGS_SCHEMA_DIR="$app/runtime/share/glib-2.0/schemas"
fi
exec sh "$app/launch-h264.sh" "$app/rdp-manager" "$@"
LAUNCHER
chmod 755 "$stage/usr/bin/rdp-manager"
cat >"$work/debian/control" <<'CONTROL'
Source: rdp-manager
Section: net
Priority: optional
Maintainer: Evgeny Anishchenkov <hitttmannn@users.noreply.github.com>

Package: rdp-manager
Architecture: amd64
Description: Remote Desktop client for Linux
CONTROL
if [ "$private_gtk" = 1 ]; then
    set -- -l"$app/runtime/lib" "$@"
fi
depends=$(cd "$work" && dpkg-shlibdeps -O -xrdp-manager -l"$app/lib" "$@")
depends=${depends#shlibs:Depends=}
test -n "$depends"
cat >"$stage/DEBIAN/control" <<CONTROL
Package: rdp-manager
Version: $deb_version
Architecture: amd64
Section: net
Priority: optional
Maintainer: Evgeny Anishchenkov <hitttmannn@users.noreply.github.com>
Depends: $depends$gtk_dependencies, fuse3, hicolor-icon-theme
Recommends: gnome-keyring, openssl, pkexec, pcscd, libpcsclite1, cups-client
Installed-Size: $(du -sk "$stage/usr" | cut -f1)
Homepage: https://github.com/evg-no-sudo/rdp-manager
Description: Remote Desktop client for Linux
 Linux RDP Manager provides RDP tabs, saved connection profiles,
 clipboard and drive redirection, and audio playback.
CONTROL
if [ "$private_gtk" = 1 ]; then
    artifact="rdp-manager_${version}_debian12_amd64.deb"
else
    artifact="rdp-manager_${version}_amd64.deb"
fi
dpkg-deb --root-owner-group --build "$stage" "$out/$artifact"
(cd "$out" && sha256sum "$artifact" >"$artifact.sha256")
