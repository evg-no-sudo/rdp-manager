#!/bin/bash
# Run as an unprivileged user in an up-to-date Arch environment.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -m) == x86_64 && $EUID != 0 ]]
prefix="$PWD/.deps/freerdp-h264"
# Arch and CachyOS transitioned to OpenSSL 4 at different times.
# Both provide the OpenSSL 3 ABI. Never install a second system OpenSSL.
opts=(-DWITH_SNDIO=OFF)
if [[ ! -e /usr/lib/libssl.so.3 ]]; then
    echo "Install the OpenSSL 3 development files (openssl-3 on Arch with OpenSSL 4)." >&2
    exit 1
fi
if [[ -f /usr/include/openssl-3/openssl/ssl.h ]]; then
    export OPENSSL_INCLUDE_DIR=/usr/include/openssl-3 OPENSSL_LIB_DIR=/usr/lib/openssl-3
    export PKG_CONFIG_PATH="$OPENSSL_LIB_DIR/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
    opts+=("-DOPENSSL_INCLUDE_DIR=$OPENSSL_INCLUDE_DIR"
        "-DOPENSSL_SSL_LIBRARY=$OPENSSL_LIB_DIR/libssl.so"
        "-DOPENSSL_CRYPTO_LIBRARY=$OPENSSL_LIB_DIR/libcrypto.so")
fi
bash scripts/build-h264.sh "${opts[@]}"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/arch}"
cargo build --locked --release
version=$(awk -F '"' '/^version = /{print $2;exit}' Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(rc|beta)\.[0-9]+)?$ ]]
mkdir -p target/dist
work=$(mktemp -d "$PWD/target/archpkg.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export PKGDEST=$PWD/target/dist
export RDPM_ROOT=$PWD
sed "s/^pkgver=.*/pkgver=${version/-/}/" scripts/arch/PKGBUILD > "$work/PKGBUILD"
cd "$work"
PKGEXT=.pkg.tar.zst makepkg --force --clean --noconfirm
