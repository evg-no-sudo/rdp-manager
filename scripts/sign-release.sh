#!/bin/sh
set -eu

if [ "$#" -ne 2 ]; then
    printf '%s\n' 'Usage: sign-release.sh VERSION DIST_DIRECTORY' >&2
    exit 2
fi
: "${RDP_RELEASE_SIGNING_KEY:?Set the path to the release signing key}"
repository=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
key=$(realpath -- "$RDP_RELEASE_SIGNING_KEY")
version=$1
# Accept historical numbered packages, release candidates and stable versions.
case "$version" in
    *[!0-9a-z.-]*) exit 2 ;;
esac
if ! printf '%s\n' "$version" | LC_ALL=C grep -Eq '^[0-9]+[.][0-9]+[.][0-9]+(-((rc|beta)[.])?[0-9]+)?$'; then
    echo "Invalid release version" >&2
    exit 2
fi
cd -- "$2"
temp=$(mktemp -d .release-signing.XXXXXXXX)
trap 'rm -rf -- "$temp"' EXIT
sha256sum -- \
    "rdp-manager_${version}_ubuntu24.04_amd64.deb" \
    "rdp-manager_${version}_ubuntu26.04_amd64.deb" \
    "rdp-manager_${version}_debian13_amd64.deb" > "$temp/SHA256SUMS"
debian12="rdp-manager_${version}_debian12_amd64.deb"
if [ -f "$debian12" ]; then
    sha256sum -- "$debian12" >> "$temp/SHA256SUMS"
fi
arch="rdp-manager-$(printf '%s' "$version" | tr -d '-')-1-x86_64.pkg.tar.zst"
if [ -f "$arch" ]; then
    sha256sum -- "$arch" >> "$temp/SHA256SUMS"
fi
appimage="rdp-manager_${version}_x86_64.AppImage"
if [ -f "$appimage" ]; then
    sha256sum -- "$appimage" >> "$temp/SHA256SUMS"
fi
openssl pkeyutl -sign -rawin -inkey "$key" -in "$temp/SHA256SUMS" -out "$temp/SHA256SUMS.sig"
openssl pkeyutl -verify -pubin -rawin -inkey "$repository/data/release-signing-public.pem" \
    -in "$temp/SHA256SUMS" -sigfile "$temp/SHA256SUMS.sig"
mv -- "$temp/SHA256SUMS" "$temp/SHA256SUMS.sig" .
