#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
target=$1
mode=$2
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
rust_version=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
name=labwc-panel-gtk4
output="$PWD/dist/$target"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

if [[ $target == manjaro-stable ]]; then
    pacman-mirrors --get-branch | grep -qx stable
fi

if [[ $mode == verify ]]; then
    case "$target" in
        arch|manjaro-stable)
            pacman -Syu --noconfirm
            pacman -U --noconfirm "$output"/*.pkg.tar.zst
            ;;
        debian-13)
            apt-get update
            apt-get install -y --no-install-recommends "$output"/*.deb
            ;;
        fedora-44)
            dnf -y --setopt=install_weak_deps=False install "$output"/*.rpm
            ;;
        *) exit 2 ;;
    esac

    installed_version=$(labwc-panel-gtk4 --version)
    printf 'Installed version: %s\n' "$installed_version"
    if [[ $installed_version != "$name $version" ]]; then
        printf 'Expected %s %s\n' "$name" "$version" >&2
        exit 1
    fi
    exit
fi

[[ $mode == build ]]
if [[ -n ${GITHUB_REF_NAME:-} && ${GITHUB_REF_TYPE:-} == tag ]]; then
    [[ $GITHUB_REF_NAME == "v$version" ]]
fi

case "$target" in
    arch|manjaro-stable)
        pacman -Syu --noconfirm --needed base-devel ca-certificates curl glib2-devel gtk4 gtk4-layer-shell libpulse libxkbcommon wayland
        ;;
    debian-13)
        apt-get update
        apt-get install -y --no-install-recommends \
            build-essential ca-certificates curl dpkg-dev pkgconf \
            libgtk-4-dev libgtk4-layer-shell-dev libpulse-dev libwayland-dev libxkbcommon-dev
        ;;
    fedora-44)
        dnf -y install \
            ca-certificates curl gcc gcc-c++ make pkgconf-pkg-config rpm-build \
            gtk4-devel gtk4-layer-shell-devel libxkbcommon-devel pulseaudio-libs-devel wayland-devel
        ;;
    *) exit 2 ;;
esac

curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 https://sh.rustup.rs -o "$work/rustup-init.sh"
sh "$work/rustup-init.sh" -y --profile minimal --default-toolchain "$rust_version" --no-modify-path
"$HOME/.cargo/bin/cargo" build --release --locked
mkdir -p -- "$output"

payload="$work/payload"
install -Dm755 target/release/"$name" "$payload/usr/bin/$name"
install -Dm644 panel.ini "$payload/usr/share/doc/$name/panel.ini"

case "$target" in
    arch|manjaro-stable)
        install -Dm644 LICENSE "$payload/usr/share/licenses/$name/LICENSE"
        sed "s/^pkgver=.*/pkgver=$version/" packaging/PKGBUILD > "$work/PKGBUILD"
        chown -R nobody -- "$work"
        (cd "$work" && runuser -u nobody -- makepkg --noconfirm)
        cp -- "$work"/*.pkg.tar.zst "$output/$name-$version-1-$target-x86_64.pkg.tar.zst"
        ;;
    debian-13)
        install -Dm644 LICENSE "$payload/usr/share/doc/$name/copyright"
        install -d -- "$work/debian" "$payload/DEBIAN"
        cat > "$work/debian/control" <<'EOF'
Source: labwc-panel-gtk4
Section: x11
Priority: optional
Maintainer: labwc Panel maintainers <wintergreen-dream@users.noreply.github.com>

Package: labwc-panel-gtk4
Architecture: any
Description: A Wayland desktop panel for labwc
EOF
        depends=$(cd "$work" && dpkg-shlibdeps -O -e "payload/usr/bin/$name")
        cat > "$payload/DEBIAN/control" <<EOF
Package: $name
Version: $version-1
Architecture: amd64
Section: x11
Priority: optional
Maintainer: labwc Panel maintainers <wintergreen-dream@users.noreply.github.com>
Depends: ${depends#shlibs:Depends=}
Homepage: https://github.com/wintergreen-dream/labwc-panel-gtk4
Description: A Wayland desktop panel for labwc
 Written in Rust and GTK 4.
EOF
        dpkg-deb --root-owner-group --build "$payload" "$output/${name}_${version}-1_debian13_amd64.deb"
        ;;
    fedora-44)
        install -Dm644 LICENSE "$payload/usr/share/licenses/$name/LICENSE"
        mkdir -p -- "$work/rpm/SOURCES"
        tar -C "$payload" -cf "$work/rpm/SOURCES/payload.tar" usr
        rpmbuild -bb --define "_topdir $work/rpm" --define "panel_version $version" packaging/"$name.spec"
        cp -- "$work/rpm/RPMS/x86_64/"*.rpm "$output/"
        ;;
esac
