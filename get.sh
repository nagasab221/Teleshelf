#!/bin/sh
# Gets the newest finished Teleshelf and installs it for this user. No root.
#   curl -fsSL https://raw.githubusercontent.com/nagasab221/Teleshelf/main/get.sh | sh
# Take it off again:
#   curl -fsSL https://raw.githubusercontent.com/nagasab221/Teleshelf/main/get.sh | sh -s -- --remove
set -eu

fail() {
    echo "$1" >&2
    exit 1
}

# All in one piece, so that nothing runs if only half of this arrives.
main() {
    from="https://github.com/nagasab221/Teleshelf/releases"
    [ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] || fail "There's only a finished Teleshelf for 64-bit Linux (x86_64)."
    for c in curl tar gzip; do
        command -v "$c" >/dev/null || fail "Please install '$c' first."
    done
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    trap 'exit 1' INT TERM
    if [ "${1:-}" = "--remove" ]; then
        curl -fsSL -o "$dir/install.sh" https://raw.githubusercontent.com/nagasab221/Teleshelf/main/install.sh || fail "GitHub can't be reached."
        sh "$dir/install.sh" --remove
        return
    fi
    # The newest one's address ends with its version.
    v=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$from/latest") || fail "GitHub can't be reached."
    v=${v##*/v}
    case "$v" in [0-9]*.[0-9]*) ;; *) fail "The newest version wasn't found. See $from" ;; esac
    name="teleshelf-$v-linux-x86_64"
    echo "Downloading Teleshelf $v…"
    curl -fL --progress-bar -o "$dir/t.tar.gz" "$from/download/v$v/$name.tar.gz" || fail "The download didn't work. Try again."
    tar -xzf "$dir/t.tar.gz" -C "$dir" || fail "The download is damaged. Try again."
    "$dir/$name/teleshelf" --version >/dev/null 2>&1 || fail "Teleshelf doesn't start on this system. It needs glibc 2.30 or newer."
    sh "$dir/$name/install.sh" "$@"
}

main "$@"
