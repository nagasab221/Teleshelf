#!/bin/bash
# Makes a new version and puts it online, where every Teleshelf finds it.
#   packaging/publish.sh         make it, sign it, put it online, there and on GitHub
#   packaging/publish.sh --try   only make and sign it, in updates/public
# Before: raise the version in Cargo.toml, and say what's new in updates/news.txt.
# The key is only on this computer. Without it no installed Teleshelf takes an
# update any more, so keep a copy of it.
set -euo pipefail
cd "$(dirname "$0")/.."
key="${TELESHELF_UPDATE_KEY:-$HOME/.config/teleshelf-dev/update-key.pem}"
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
grep -qx "$v" updates/news.txt || { echo "updates/news.txt says nothing about $v."; exit 1; }
try=; [ "${1:-}" = "--try" ] && try=1
[ -n "$try" ] || [ -z "$(git status --porcelain)" ] || { echo "Something isn't committed yet."; exit 1; }

sh packaging/release.sh
kind="linux-$(uname -m)"
file="teleshelf-$v-$kind.tar.gz"
# Nothing about this computer or its owner goes along.
if tar -xzOf "target/$file" | grep -aqF -e "$HOME" -e "$(git config user.email || echo none@none)"; then
    echo "There's something personal in the program. It stays here."; exit 1
fi
# Those for Windows are made with packaging/windows.sh, or there with windows.ps1, and put beside
# this one. Without them, Teleshelf on Windows stays at the version it has.
win="teleshelf-$v-windows-x86_64.tar.gz"
setup="teleshelf-$v-setup-windows-x86_64.exe"
all=("$kind=$file") put=("target/$file")
if [ -f "target/$win" ] && [ -f "target/$setup" ]; then
    all+=("windows-x86_64=$win") put+=("target/$setup")
else
    echo "Note: target/$win and target/$setup aren't both there, so there's nothing new for Windows this time."
fi
rm -rf updates/public; mkdir -p updates/public
for x in "${all[@]}"; do cp "target/${x#*=}" updates/public/; done
printf '/latest\n  Cache-Control: no-cache\n  Content-Type: text/plain\n' > updates/public/_headers

python3 - "$v" "${all[@]}" > updates/public/latest.json <<'P'
import hashlib, json, os, sys
v, files = sys.argv[1], {}
for x in sys.argv[2:]:
    kind, name = x.split("=", 1)
    b = open("updates/public/" + name, "rb").read()
    files[kind] = {"name": name, "size": len(b), "sha256": hashlib.sha256(b).hexdigest()}
notes, on = [], False
for l in open("updates/news.txt"):
    l = l.strip()
    if l.startswith("- "):
        if on: notes.append(l[2:])
    elif l:
        on = l == v
print(json.dumps({"version": v, "notes": notes, "files": files}, ensure_ascii=False))
P
cd updates/public
openssl pkeyutl -sign -rawin -inkey "$key" -in latest.json -out sig
# The key has to be the one the program knows.
openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | xxd -p -c 64 | grep -qF "$(sed -n 's/^const KEY: &str = "\(.*\)";/\1/p' ../../src/update.rs)" || { echo "That's not the key Teleshelf knows."; exit 1; }
{ base64 -w0 sig; echo; cat latest.json; } > latest
rm sig latest.json
cd ..
[ -z "$try" ] || { echo "Ready in updates/public. Nothing was put online."; exit 0; }
../server/node_modules/.bin/wrangler deploy
# And as downloads on GitHub.
cd ..
awk -v v="$v" '$0 == v { on = 1; next } /^[0-9]/ { on = 0 } on && NF' updates/news.txt > target/notes.md
git push -q origin main
gh release create "v$v" "${put[@]}" --target "$(git rev-parse HEAD)" --title "Teleshelf $v" --notes-file target/notes.md
echo "Version $v is online."
