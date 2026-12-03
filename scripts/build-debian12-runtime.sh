#!/bin/sh
set -eu

. /etc/os-release
if [ "$ID" != debian ] || [ "$VERSION_ID" != 12 ]; then
    printf '%s\n' 'Build the private runtime inside Debian 12.' >&2
    exit 1
fi

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
prefix=/usr/lib/rdp-manager/runtime
cache="$root/.deps/debian12-runtime"
mkdir -p "$cache"
cd "$cache"
export PATH="$prefix/bin:$PATH"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LD_LIBRARY_PATH="$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

build_gnome() {
    name=$1
    series=$2
    version=$3
    checksum=$4
    shift 4
    archive="$name-$version.tar.xz"
    source="$name-$version"
    build="$source-build"

    if [ ! -f "$archive" ]; then
        curl --fail --silent --show-error --location \
            "https://download.gnome.org/sources/$name/$series/$archive" -o "$archive.part"
        mv "$archive.part" "$archive"
    fi
    printf '%s  %s\n' "$checksum" "$archive" | sha256sum --check
    if [ ! -d "$source" ]; then
        tar -xf "$archive"
    fi
    if [ -f "$build/meson-private/coredata.dat" ]; then
        meson setup --reconfigure "$build" "$source" "$@"
    else
        meson setup "$build" "$source" --prefix="$prefix" --libdir=lib --buildtype=release "$@"
    fi
    meson compile -C "$build" -j "${RDP_MANAGER_BUILD_JOBS:-4}"
    meson install -C "$build" --no-rebuild
}

build_gnome glib 2.80 2.80.5 9f23a9de803c695bbfde7e37d6626b18b9a83869689dd79019bf3ae66c3e6771 \
    -Dintrospection=disabled -Ddocumentation=false -Dtests=false
build_gnome gtk 4.14 4.14.5 5547f2b9f006b133993e070b87c17804e051efda3913feaca1108fa2be41e24d \
    -Dintrospection=disabled -Ddocumentation=false -Dbuild-demos=false \
    -Dbuild-tests=false -Dbuild-testsuite=false -Dbuild-examples=false \
    -Dmedia-gstreamer=disabled -Dprint-cups=disabled -Dvulkan=disabled
build_gnome libadwaita 1.5 1.5.0 fd92287df9bb95c963654fb6e70d3e082e2bcb37b147e0e3c905567167993783 \
    -Dintrospection=disabled -Dgtk_doc=false -Dtests=false -Dexamples=false
