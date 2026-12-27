#!/bin/sh
# Makes a file to hand to others: the finished program, the installer, a guide.
set -eu
cd "$(dirname "$0")/.."
# No paths of this computer in the program.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
# Built for older systems too: one built the usual way only starts where the C
# library is as new as here. Needs: pip install ziglang cargo-zigbuild
command -v cargo-zigbuild >/dev/null || { echo "cargo-zigbuild is missing (pip install ziglang cargo-zigbuild)."; exit 1; }
kind="$(uname -m)-unknown-linux-gnu"
cargo zigbuild --release --bin teleshelf --target "$kind.2.31"
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="teleshelf-$v-linux-$(uname -m)"
out="target/$name"
rm -rf "$out" && mkdir -p "$out/assets"
cp "${CARGO_TARGET_DIR:-target}/$kind/release/teleshelf" install.sh README.md LICENSE "$out/"
cp -r packaging "$out/" && rm "$out/packaging/release.sh" "$out/packaging/publish.sh" "$out/packaging/windows.ps1" "$out/packaging/windows.sh" "$out/packaging/teleshelf.manifest"
cp assets/teleshelf-256.png assets/teleshelf.svg assets/OpenSans-OFL.txt "$out/assets/"
tar -C target -czf "target/$name.tar.gz" "$name"
echo "target/$name.tar.gz"
