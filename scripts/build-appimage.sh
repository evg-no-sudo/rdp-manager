#!/bin/sh
set -eu

if [ "$#" -ne 3 ]; then
    printf '%s\n' 'Usage: build-appimage.sh DEBIAN12_DEB APPIMAGETOOL TYPE2_RUNTIME' >&2
    exit 2
fi

. /etc/os-release
if [ "$ID" != debian ] || [ "$VERSION_ID" != 12 ] || [ "$(uname -m)" != x86_64 ]; then
    printf '%s\n' 'Build this AppImage in the Debian 12 amd64 build environment.' >&2
    exit 1
fi

deb=$(realpath "$1")
tool=$(realpath "$2")
runtime=$(realpath "$3")
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=$(dpkg-deb -f "$deb" Version | tr "~" "-")
[ "$(dpkg-deb -f "$deb" Package)" = rdp-manager ]
[ "$(dpkg-deb -f "$deb" Architecture)" = amd64 ]
out="$root/target/dist"
mkdir -p "$out"
work=$(mktemp -d "$out/appimage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
appdir="$work/RdpManager.AppDir"
dpkg-deb -x "$deb" "$appdir"
app="$appdir/usr/lib/rdp-manager"
test -f "$app/runtime/lib/libgtk-4.so.1"

# Include Debian 12 libraries with versioned SONAMEs that differ across distros.
# Use the host's glibc, display stack, GPU drivers and desktop services.
system_lib=/usr/lib/x86_64-linux-gnu
# The host may have no GdkPixbuf SVG loader, or one for a different ABI.
modules="$system_lib/gdk-pixbuf-2.0/2.10.0"
install -m 644 "$modules/loaders/libpixbufloader-svg.so" "$app/lib/"
sed -n '/libpixbufloader-svg.so"/,/^$/p' "$modules/loaders.cache" | tail -n +2 > "$app/lib/svg.cache"
test -s "$app/lib/svg.cache"
for soname in \
    libappstream.so.4 libavcodec.so.59 libavutil.so.57 libswscale.so.6 \
    libicuuc.so.72 libicudata.so.72 libjpeg.so.62 libswresample.so.4 \
    libSvtAv1Enc.so.1 libcodec2.so.1.0 libdav1d.so.6 libhwy.so.1 \
    libjxl.so.0.7 libjxl_threads.so.0.7 libmfx.so.1 librav1e.so.0 \
    libvpx.so.7 libx264.so.164 libx265.so.199 libldap-2.5.so.0 \
    liblber-2.5.so.0 libunistring.so.2 libcurl-gnutls.so.4 libstemmer.so.0d libsecret-1.so.0 \
    libfuse3.so.3 libtheoraenc.so.1 libtheoradec.so.1 libxml2.so.2 libyaml-0.so.2 \
    libOpenCL.so.1 libaom.so.3 libcairo-gobject.so.2 libgcrypt.so.20 \
    liblcms2.so.2 libnettle.so.8 libnuma.so.1 libopenjp2.so.7 libpsl.so.5 \
    librsvg-2.so.2 librtmp.so.1 libsasl2.so.2 libshine.so.3 libsnappy.so.1 \
    libsoxr.so.0 libspeex.so.1 libssh2.so.1 libtiff.so.6 libtwolame.so.0 \
    libwebp.so.7 libwebpmux.so.3 libxvidcore.so.4 libzvbi.so.0 \
    libLerc.so.4 libdeflate.so.0 libgpg-error.so.0 libhogweed.so.6 libjbig.so.0
do
    install -m 644 "$system_lib/$soname" "$app/lib/$soname"
    package=$(dpkg-query -S "*/$soname" | cut -d: -f1)
    install -Dm644 "/usr/share/doc/$package/copyright" "$appdir/usr/share/doc/$package/copyright"
done

# Keep the host GnuTLS and its Nettle dependencies together on newer hosts.
install -d "$app/fallback"
mv -- "$app/lib/libnettle.so.8" "$app/lib/libhogweed.so.6" "$app/fallback/"

# Older hosts use a private loader and the Debian 12 dependency closure.
# Do not export this library path to programs started by the app.
compat="$app/compat"
install -d "$compat"
LD_LIBRARY_PATH="$app/lib:$app/runtime/lib:$app/fallback" \
    ldd "$app/rdp-manager" "$app/runtime/libexec/gio-launch-desktop" > "$work/links"
if grep 'not found' "$work/links"; then
    exit 1
fi
awk '$2 == "=>" && $3 ~ /^\// { print $1, $3 }' "$work/links" |
    sort -u > "$work/libraries"
while read -r soname source; do
    case "$source" in "$app/"*) continue ;; esac
    install -m 644 "$source" "$compat/$soname"
    package=$(dpkg-query -S "*/$soname" | cut -d: -f1 | head -1)
    if [ -z "$package" ]; then
        printf 'Cannot find package owning %s\n' "$soname" >&2
        exit 1
    fi
    install -Dm644 "/usr/share/doc/$package/copyright" "$appdir/usr/share/doc/$package/copyright"
done < "$work/libraries"
install -m 755 /lib64/ld-linux-x86-64.so.2 "$compat/ld-linux-x86-64.so.2"

id=io.github.rdpmanager.RdpManager
desktop="$appdir/usr/share/applications/$id.desktop"
sed -i "s|^Icon=.*|Icon=$id|" "$desktop"
printf 'X-AppImage-Version=%s\n' "$version" >> "$desktop"
ln -s "usr/share/applications/$id.desktop" "$appdir/$id.desktop"
ln -s "usr/share/icons/hicolor/128x128/apps/$id.png" "$appdir/$id.png"
ln -s "$id.png" "$appdir/.DirIcon"

rm "$appdir/usr/bin/rdp-manager"
ln -s ../../AppRun "$appdir/usr/bin/rdp-manager"
cat > "$appdir/AppRun" <<'LAUNCHER'
#!/bin/sh
set -eu
appdir=${APPDIR:-$(CDPATH= cd -- "$(dirname -- "$(readlink -f -- "$0")")" && pwd)}
app="$appdir/usr/lib/rdp-manager"
export GSETTINGS_SCHEMA_DIR="$app/runtime/share/glib-2.0/schemas"
export RDP_MANAGER_ICON_PATH="$appdir/usr/share/icons"
libraries="$app/lib:$app/runtime/lib"
host_glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null || :)
case "$host_glibc" in
    "glibc "*) host_glibc=${host_glibc#glibc } ;;
    *) host_glibc=0.0 ;;
esac
major=${host_glibc%%.*}
minor=${host_glibc#*.}
cache=$(/sbin/ldconfig -p 2>/dev/null || :)
if ! printf '%s\n' "$cache" | grep -E 'libnettle\.so\.8 .*x86-64' >/dev/null ||
   ! printf '%s\n' "$cache" | grep -E 'libhogweed\.so\.6 .*x86-64' >/dev/null; then
    libraries="$libraries:$app/fallback"
fi
if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 35 ]; } ||
   ! /lib64/ld-linux-x86-64.so.2 --library-path "$libraries${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
       --list "$app/rdp-manager" >/dev/null 2>&1; then
    export GSK_RENDERER=cairo RDP_MANAGER_H264_DECODER=software
    export GDK_DEBUG="${GDK_DEBUG:+$GDK_DEBUG,}gl-disable"
    unset LD_LIBRARY_PATH
    exec "$app/compat/ld-linux-x86-64.so.2" --inhibit-cache \
        --library-path "$libraries:$app/fallback:$app/compat" "$app/rdp-manager" "$@"
fi
export LD_LIBRARY_PATH="$libraries${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec sh "$app/launch-h264.sh" "$app/rdp-manager" "$@"
LAUNCHER
chmod 755 "$appdir/AppRun"

name="rdp-manager_${version}_x86_64.AppImage"
ARCH=x86_64 "$tool" --appimage-extract-and-run --runtime-file "$runtime" \
    --mksquashfs-opt=-processors --mksquashfs-opt=4 "$appdir" "$work/$name"
mv -- "$work/$name" "$out/$name"
(cd "$out" && sha256sum -- "$name" > "$name.sha256")
printf '%s\n' "$out/$name"
