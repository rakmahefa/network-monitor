#!/bin/bash
# Construit le paquet nightly depuis l'arbre de travail, à l'intérieur d'un
# Arch Linux (conteneur archlinux en x86_64, image Arch Linux ARM en aarch64).
#
# Le binaire est compilé ici et non sur Ubuntu : les sonames d'Arch
# (libxdo.so.4, libssl.so.4) ne sont plus ceux d'Ubuntu 24.04 (libxdo.so.3,
# libssl.so.3), et un binaire lié sur Ubuntu ne démarre pas sur Arch.
set -euo pipefail

cd "$(dirname "$0")/../.."
arch=$(uname -m)
work=/tmp/nightly

# Le rootfs Arch Linux ARM arrive sans trousseau de clés initialisé (l'image
# archlinux x86_64, elle, l'a déjà).
if ! ls /etc/pacman.d/gnupg/pubring.* >/dev/null 2>&1; then
    pacman-key --init
    pacman-key --populate archlinux archlinuxarm
fi

# Le sandbox Landlock de pacman ne s'applique pas dans un conteneur Docker :
# on le désactive comme le fait l'image archlinux officielle.
if grep -q '^#\?DisableSandboxFilesystem' /etc/pacman.conf; then
    sed -i 's/^#\?DisableSandboxFilesystem.*/DisableSandboxFilesystem/' /etc/pacman.conf
else
    sed -i '/^\[options\]/a DisableSandboxFilesystem' /etc/pacman.conf
fi

pacman -Syu --noconfirm --needed \
    base-devel git pkg-config rust \
    webkit2gtk-4.1 gtk3 libsoup3 xdotool vnstat iproute2 python

cargo build --release --locked --manifest-path network-monitor-ui/Cargo.toml

ver="$(grep -m1 '^version' network-monitor-ui/Cargo.toml | cut -d'"' -f2).nightly.$(date -u +%Y%m%d)"
stage="network-monitor-nightly-$ver"
tarball="$stage-$arch.tar.gz"

rm -rf "$work"
mkdir -p "$work/$stage"
strip -s network-monitor-ui/target/release/network-monitor -o "$work/$stage/network-monitor"
cp -r network-monitor-companion packaging LICENSE README.md "$work/$stage/"
find "$work/$stage" -name '__pycache__' -type d -prune -exec rm -rf {} +
tar -C "$work" -czf "$work/$tarball" "$stage"

mkdir -p "$work/pkg"
cp packaging/arch/PKGBUILD-nightly "$work/pkg/PKGBUILD"
cp packaging/arch/network-monitor.install "$work/pkg/"
sed -i "s/^pkgver=.*/pkgver=$ver/" "$work/pkg/PKGBUILD"
sum=$(sha256sum "$work/$tarball" | cut -d' ' -f1)
sed -i "s/^sha256sums=.*/sha256sums=('$sum')/" "$work/pkg/PKGBUILD"
cp "$work/$tarball" "$work/pkg/"

useradd -m builder 2>/dev/null || true
chown -R builder:builder "$work/pkg"
su builder -c "cd '$work/pkg' && makepkg -f --noconfirm"

# Arch Linux ARM empaquette encore en .xz : on ne fige pas l'extension.
pkg=$(ls "$work/pkg"/network-monitor-nightly-*.pkg.tar.* | grep -v -- '-debug')
mkdir -p dist
cp "$pkg" dist/
echo "paquet : $(basename "$pkg")"
bsdtar -xOf "$pkg" .PKGINFO | grep -E '^(pkgname|pkgver|arch|depend|provides) '
