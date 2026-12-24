#!/bin/sh
# Makes a file to hand to others: the finished program, the installer, a guide.
set -eu
cd "$(dirname "$0")/.."
# No paths of this computer in the program.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
cargo build --release --bin teleshelf
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="teleshelf-$v-linux-$(uname -m)"
out="target/$name"
rm -rf "$out" && mkdir -p "$out/assets"
cp "${CARGO_TARGET_DIR:-target}/release/teleshelf" install.sh README.md "$out/"
cp -r packaging "$out/" && rm "$out/packaging/release.sh" "$out/packaging/publish.sh"
cp assets/teleshelf-256.png assets/teleshelf.svg assets/OpenSans-OFL.txt "$out/assets/"
tar -C target -czf "target/$name.tar.gz" "$name"
echo "target/$name.tar.gz"
