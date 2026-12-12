#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n1)
arch=$(dpkg --print-architecture)
cargo build --release --locked
mkdir -p dist
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -Dm755 target/release/gitgrove "$root/usr/bin/gitgrove"
install -Dm644 README.md "$root/usr/share/doc/gitgrove/README.md"
install -Dm644 LICENSE "$root/usr/share/doc/gitgrove/copyright"
mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: gitgrove
Version: $version
Section: vcs
Priority: optional
Architecture: $arch
Maintainer: GitGrove maintainers <maintainers@example.invalid>
Depends: git (>= 2.23), coreutils, libc6
Description: Terminal Git history and diff explorer
 Navigate coloured commit graphs, compare commits, inspect file changes,
 and switch branches with automatic stashing from a keyboard-first TUI.
CONTROL
# Resolve the ELF dependencies using Debian package metadata. On stripped-down
# containers with no shlibs metadata, fall back to inspecting the ELF itself.
deps=""
if command -v dpkg-shlibdeps >/dev/null; then
  mkdir -p "$root/debian"
  printf 'Source: gitgrove\nSection: vcs\nPriority: optional\nMaintainer: GitGrove maintainers <maintainers@example.invalid>\n\nPackage: gitgrove\nArchitecture: any\nDescription: Terminal Git explorer\n' > "$root/debian/control"
  if resolved=$(cd "$root" && dpkg-shlibdeps -O usr/bin/gitgrove 2>/dev/null); then
    deps=$(printf '%s\n' "$resolved" | sed -n 's/^shlibs:Depends=//p')
  fi
  rm -rf "$root/debian"
fi
if [[ -z "$deps" ]]; then
  command -v readelf >/dev/null || { echo 'Need dpkg-shlibdeps or readelf (binutils)' >&2; exit 1; }
  elf="$root/usr/bin/gitgrove"
  version_info=$(readelf --version-info "$elf")
  glibc=$(printf '%s\n' "$version_info" | { grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' || true; } | sed 's/GLIBC_//' | sort -V | tail -n1)
  deps="libc6${glibc:+ (>= $glibc)}"
  needed=$(readelf -d "$elf" | sed -n 's/.*Shared library: \[\([^]]*\)\].*/\1/p')
  while IFS= read -r lib; do
    case "$lib" in
      '') ;;
      libc.so.6|libm.so.6|libpthread.so.0|libdl.so.2|librt.so.1|ld-linux*) ;;
      libgcc_s.so.1) deps="$deps, libgcc-s1" ;;
      *) echo "Unrecognised library dependency: $lib; install dpkg-dev on a normal Debian/Ubuntu builder" >&2; exit 1 ;;
    esac
  done <<< "$needed"
fi
sed -i "s/^Depends:.*/Depends: git (>= 2.23), coreutils, $deps/" "$root/DEBIAN/control"
pkg="dist/gitgrove_${version}_${arch}.deb"
dpkg-deb --root-owner-group --build "$root" "$pkg"
printf 'Package: %s\n' "$pkg"
