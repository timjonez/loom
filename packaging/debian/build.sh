#!/usr/bin/env bash
set -euo pipefail

# Build Debian packages (loom and loom-desktop) from the repository root.
# Usage:
#   packaging/debian/build.sh [version] [out_dir]

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

cargo_ver="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)"
pkgver="${1:-$cargo_ver}"
out_dir="${2:-$repo_root/dist/debian}"
deb_arch="$(dpkg --print-architecture)"
maintainer="Tim Jones <57257388+timjonez@users.noreply.github.com>"
homepage="https://github.com/timjonez/loom"

if [[ -z "$pkgver" ]]; then
  echo "error: could not determine package version" >&2
  exit 1
fi

mkdir -p "$out_dir"
work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo_root/target}"

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$repo_root=/usr/src/loom"
  cargo build --locked --release -p loom-cli -p loom-server -p loom-ui
fi

if [[ "${SKIP_TESTS:-0}" != "1" ]]; then
  cargo test --locked --workspace
fi

loom_bin="$work_dir/loom.bin"
loomd_bin="$work_dir/loomd.bin"
desktop_bin="$work_dir/loom-desktop.bin"
cp "$CARGO_TARGET_DIR/release/loom" "$loom_bin"
cp "$CARGO_TARGET_DIR/release/loomd" "$loomd_bin"
cp "$CARGO_TARGET_DIR/release/loom-ui" "$desktop_bin"
strip --strip-unneeded "$loom_bin" "$loomd_bin" "$desktop_bin"

# Compute exact shared library dependencies using dpkg-shlibdeps.
mkdir -p "$work_dir/shlibs/debian"
cat > "$work_dir/shlibs/debian/control" <<EOF
Source: loom
Maintainer: ${maintainer}

Package: loom
Architecture: ${deb_arch}

Package: loom-desktop
Architecture: ${deb_arch}
EOF

resolve_shlibs() {
  (
    cd "$work_dir/shlibs"
    dpkg-shlibdeps -O "$@" | sed -n 's/^shlibs:Depends=//p'
  )
}

loom_shlibs="$(resolve_shlibs "$loom_bin" "$loomd_bin")"
desktop_shlibs="$(resolve_shlibs "$desktop_bin")"

append_dep() {
  local base="$1"
  local extra="$2"
  if [[ -n "$base" ]]; then
    printf '%s, %s' "$base" "$extra"
  else
    printf '%s' "$extra"
  fi
}

loom_depends="${loom_shlibs}"
desktop_depends="$(append_dep "$desktop_shlibs" "hicolor-icon-theme, libgl1 | libegl1, libxkbcommon0")"

write_changelog() {
  local pkg_name="$1"
  local doc_dir="$2"
  local rfc_date
  rfc_date="$(date -R)"
  mkdir -p "$doc_dir"
  cat <<EOF | gzip -n -9 > "$doc_dir/changelog.gz"
${pkg_name} (${pkgver}) unstable; urgency=medium

  * Release ${pkgver}.

 -- ${maintainer}  ${rfc_date}
EOF
}

build_deb() {
  local pkg_name="$1"
  local pkg_root="$work_dir/pkg-${pkg_name}"
  local deb_file="$out_dir/${pkg_name}_${pkgver}_${deb_arch}.deb"

  (
    cd "$pkg_root"
    find . -type f ! -path './DEBIAN/*' -exec md5sum {} + \
      | sed 's| \./| |' \
      | LC_ALL=C sort -k2 > DEBIAN/md5sums
  )

  chmod 0755 "$pkg_root/DEBIAN"
  chmod 0644 "$pkg_root/DEBIAN/control" "$pkg_root/DEBIAN/md5sums"
  dpkg-deb --root-owner-group --build "$pkg_root" "$deb_file"
}

# --- Package 1: loom (CLI + headless loomd server) ---
loom_root="$work_dir/pkg-loom"
install -Dm755 "$loom_bin" "$loom_root/usr/bin/loom"
install -Dm755 "$loomd_bin" "$loom_root/usr/bin/loomd"
install -Dm644 packaging/systemd/loomd.service "$loom_root/usr/lib/systemd/user/loomd.service"
install -Dm644 packaging/debian/copyright "$loom_root/usr/share/doc/loom/copyright"
write_changelog loom "$loom_root/usr/share/doc/loom"

loom_size="$(du -sk "$loom_root" | awk '{print $1}')"
mkdir -p "$loom_root/DEBIAN"
cat > "$loom_root/DEBIAN/control" <<EOF
Package: loom
Version: ${pkgver}
Section: devel
Priority: optional
Architecture: ${deb_arch}
Installed-Size: ${loom_size}
Maintainer: ${maintainer}
Homepage: ${homepage}
Depends: ${loom_depends}
Recommends: git
Suggests: loom-desktop, libnotify-bin
Description: Headless Loom server daemon (loomd) and CLI (loom)
 Headless server daemon (\`loomd\`, with systemd user service) and command-line
 interface (\`loom\`) for managing Loom workstreams, agent sessions, trackers,
 and Remote Control over Unix socket and TLS WebSockets.
EOF

build_deb loom

# --- Package 2: loom-desktop (GUI) ---
desktop_root="$work_dir/pkg-loom-desktop"
install -Dm755 "$desktop_bin" "$desktop_root/usr/bin/loom-desktop"
install -Dm644 packaging/loom-desktop.desktop "$desktop_root/usr/share/applications/loom-desktop.desktop"
install -Dm644 assets/logo/loom-icon.svg "$desktop_root/usr/share/icons/hicolor/scalable/apps/loom-desktop.svg"
install -Dm644 assets/logo/loom-icon-256.png "$desktop_root/usr/share/icons/hicolor/256x256/apps/loom-desktop.png"
install -Dm644 assets/logo/loom-icon.png "$desktop_root/usr/share/icons/hicolor/512x512/apps/loom-desktop.png"
install -Dm644 packaging/debian/copyright "$desktop_root/usr/share/doc/loom-desktop/copyright"
write_changelog loom-desktop "$desktop_root/usr/share/doc/loom-desktop"

desktop_size="$(du -sk "$desktop_root" | awk '{print $1}')"
mkdir -p "$desktop_root/DEBIAN"
cat > "$desktop_root/DEBIAN/control" <<EOF
Package: loom-desktop
Version: ${pkgver}
Section: devel
Priority: optional
Architecture: ${deb_arch}
Installed-Size: ${desktop_size}
Maintainer: ${maintainer}
Homepage: ${homepage}
Depends: ${desktop_depends}
Recommends: loom
Suggests: libnotify-bin, wl-clipboard, xclip
Description: Native Linux GUI client for Loom
 Connect to local and remote \`loomd\` servers to organize Claude Code, OpenCode,
 and Antigravity (agy) agent sessions around Linear and self-hosted Huly tickets.
EOF

build_deb loom-desktop

echo "=== Built Debian packages ==="
ls -lh "$out_dir"/*.deb

if command -v lintian >/dev/null 2>&1; then
  echo "=== lintian ==="
  for deb in "$out_dir"/*.deb; do
    echo "--- $deb ---"
    lintian "$deb" || true
  done
fi
