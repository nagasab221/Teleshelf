#!/bin/bash
# Makes the two files for Windows on Linux, the same as windows.ps1 does there.
#   packaging/windows.sh
# Needs:
#   rustup target add x86_64-pc-windows-gnullvm
#   MINGW       llvm-mingw, the one for ucrt: github.com/mstorsjo/llvm-mingw
#   WINFSP_LIB  winfsp-x64.lib, out of WinFsp's installer
set -euo pipefail
cd "$(dirname "$0")/.."
tools="$HOME/.cache/teleshelf-dev/winbuild"
export MINGW="${MINGW:-$tools/mingw}" WINFSP_LIB="${WINFSP_LIB:-$tools/lib/winfsp-x64.lib}"
[ -x "$MINGW/bin/x86_64-w64-mingw32-clang" ] || { echo "llvm-mingw isn't in $MINGW."; exit 1; }
[ -f "$WINFSP_LIB" ] || { echo "WinFsp's library isn't at $WINFSP_LIB."; exit 1; }
kind=x86_64-pc-windows-gnullvm
tool="$MINGW/bin/x86_64-w64-mingw32"
export CC_x86_64_pc_windows_gnullvm="$tool-clang" CXX_x86_64_pc_windows_gnullvm="$tool-clang++" AR_x86_64_pc_windows_gnullvm="$MINGW/bin/llvm-ar"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER="$tool-clang" WINDRES="$tool-windres"
# No paths of this computer in the program, and nothing it would need beside it.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build -C target-feature=+crt-static"
export CFLAGS_x86_64_pc_windows_gnullvm="-ffile-prefix-map=$HOME=/build" CXXFLAGS_x86_64_pc_windows_gnullvm="-ffile-prefix-map=$HOME=/build"
if [ $# -gt 0 ]; then
    # Something else with the same tools, such as: windows.sh cargo test --no-run
    exec "$@" --target "$kind"
fi
cargo build --release --bin teleshelf --target "$kind"
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
exe="${CARGO_TARGET_DIR:-target}/$kind/release/teleshelf.exe"
needs=$("$MINGW/bin/llvm-readobj" --coff-imports "$exe" | sed -n '/^Import {/,/^}/s/^  Name: //p')
if grep -iE '^(lib|winfsp|vcruntime|msvcp)' <<< "$needs"; then echo "It would need these beside it."; exit 1; fi
# Nothing about this computer or its owner goes along.
for w in "$HOME" "$(git config user.email || echo none@none)"; do
    if grep -aqF -e "$w" "$exe" || grep -aqP -e "$(sed 's/./&\\x00/g; s/\.\\x00/\\.\\x00/g' <<< "$w")" "$exe"; then echo "There's something personal in the program. It stays here."; exit 1; fi
done
name="teleshelf-$v-windows-x86_64"
# "setup" in its name makes it offer to install itself.
cp "$exe" "target/teleshelf-$v-setup-windows-x86_64.exe"
rm -rf "target/$name" && mkdir -p "target/$name"
cp "$exe" README.md LICENSE assets/OpenSans-OFL.txt "target/$name/"
tar -C target -czf "target/$name.tar.gz" "$name"
ls -l "target/teleshelf-$v-setup-windows-x86_64.exe" "target/$name.tar.gz"
