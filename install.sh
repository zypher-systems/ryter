#!/bin/sh
# Install Ryter from its releases on codevault.
#
#   curl -fsSL https://codevault.sh/zypher-systems/Ryter/raw/main/install.sh | sh
#
# Environment:
#   RYTER_VERSION      a release tag like v0.22.0 (default: the latest release)
#   RYTER_INSTALL_DIR  where the binary goes (default: ~/.local/bin)
#   RYTER_DOWNLOAD_URL where release files are (default: codevault; for mirrors)
#   RYTER_GUI          the window (ryter-gui) too: auto (the default: where the
#                      release has it, on Linux x86_64 with a desktop session,
#                      or to update one already installed), 1 (must), 0 (TUI only)
#                      0 and 1 are remembered for Ryter's own updates, in
#                      $RYTER_HOME/settings.toml (update_window = never / auto)
#   RYTER_HOME         Ryter's settings folder (default: ~/.ryter)
#
# The window goes beside ryter, with its entry in your applications menu
# (under ~/.local/share). It needs WebKitGTK 4.1, which most desktops have;
# the script says which package brings it when it is missing.
#
# Linux on x86_64 (static, any distro). Releases up to 0.44.3 also have
# arm64 Linux and macOS builds; anything newer builds from source there.
# Every download is checked against signed SHA256SUMS using the pinned release key.
# Requires OpenSSL 3+ with Ed25519 support (RYTER_INSTALL_OPENSSL may name it).

set -eu

REPO="zypher-systems/Ryter"
HOST="https://codevault.sh"
DIR="${RYTER_INSTALL_DIR:-$HOME/.local/bin}"
GUI="${RYTER_GUI:-auto}"
SHARE="${XDG_DATA_HOME:-$HOME/.local/share}"
SETTINGS="${RYTER_HOME:-$HOME/.ryter}/settings.toml"
APP_ID="systems.zypher.ryter"

say() { printf '%s\n' "$*"; }
warn() { printf 'ryter install: %s\n' "$*" >&2; }
die() { printf 'ryter install: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }

need uname
need tar
need mkdir
openssl_bin="${RYTER_INSTALL_OPENSSL:-openssl}"
need "$openssl_bin"
if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL "$1" -o "$2"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q "$1" -O "$2"; }
else
    die "needs curl or wget"
fi

os=$(uname -s)
arch=$(uname -m)
case "$os" in
    Linux) sys="unknown-linux-musl" ;;
    Darwin) sys="apple-darwin" ;;
    *) die "no prebuilt binary for $os yet; build from source: cargo install --git $HOST/$REPO ryter-cli" ;;
esac
case "$arch" in
    x86_64 | amd64) cpu="x86_64" ;;
    arm64 | aarch64) cpu="aarch64" ;;
    *) die "no prebuilt binary for $arch yet; build from source: cargo install --git $HOST/$REPO ryter-cli" ;;
esac
target="$cpu-$sys"
asset="ryter-$target.tar.gz"
case "$GUI" in
    0 | 1 | auto) ;;
    *) die "RYTER_GUI is auto, 1 or 0, not $GUI" ;;
esac
# The window is a glibc build (it links WebKitGTK): Linux on x86_64 only.
gui_target="x86_64-unknown-linux-gnu"
gui_asset="ryter-gui-$gui_target.tar.gz"
if [ "$target" != "x86_64-unknown-linux-musl" ]; then
    [ "$GUI" != 1 ] || die "the window is built for Linux on x86_64 only"
    GUI=0
fi
# auto: no desktop here (a server, a container, ssh) and no window to update
# means the TUI alone; RYTER_GUI=1 adds the window anyway.
if [ "$GUI" = auto ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ] \
    && [ -z "${XDG_CURRENT_DESKTOP:-}" ] && [ ! -e "$DIR/ryter-gui" ]; then
    say "no desktop session here: installing the TUI alone (RYTER_GUI=1 adds the window)"
    GUI=0
fi
# auto: a window turned down before (RYTER_GUI=0, or "never" in the
# settings) isn't added now either; one already installed is updated.
if [ "$GUI" = auto ] && [ ! -e "$DIR/ryter-gui" ] && [ -f "$SETTINGS" ] \
    && sed -n '/^[[:space:]]*\[/q;p' "$SETTINGS" | grep -Eq '^[[:space:]]*update_window[[:space:]]*=[[:space:]]*"never"'; then
    say "the window is turned down in $SETTINGS: installing the TUI alone (RYTER_GUI=1 adds it)"
    GUI=0
fi
if [ "$target" != "x86_64-unknown-linux-musl" ] && [ -z "${RYTER_DOWNLOAD_URL:-}" ] && [ -z "${RYTER_VERSION:-}" ]; then
    die "releases are built for Linux on x86_64 only; build from source: cargo install --git $HOST/$REPO ryter-cli (or RYTER_VERSION=v0.44.3, the last release with $target)"
fi

if [ -n "${RYTER_DOWNLOAD_URL:-}" ]; then
    base="$RYTER_DOWNLOAD_URL"
elif [ -n "${RYTER_VERSION:-}" ]; then
    base="$HOST/$REPO/releases/download/$RYTER_VERSION"
else
    base="$HOST/$REPO/releases/latest/download"
fi

tmp=$(mktemp -d)
stage=""
cleanup() {
    [ -z "$stage" ] || rm -f "$stage"
    rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# Same trust anchor as the built-in updater. Mirrors cannot replace it.
cat > "$tmp/release-key.pem" <<'RYTER_RELEASE_KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAHEf0ueXkc4v4QwCDBRhHnvJ6OouJ354zn/nBj4xOt/k=
-----END PUBLIC KEY-----
RYTER_RELEASE_KEY

say "downloading $asset ${RYTER_VERSION:-(latest)}"
fetch "$base/$asset" "$tmp/$asset" || die "download failed: $base/$asset"
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "download failed: $base/SHA256SUMS"
fetch "$base/SHA256SUMS.sig" "$tmp/SHA256SUMS.sig" || die "release has no signature: refusing to install"
tr -d '\r\n' < "$tmp/SHA256SUMS.sig" > "$tmp/signature.b64"
"$openssl_bin" base64 -d -A -in "$tmp/signature.b64" -out "$tmp/signature.bin" || die "invalid release signature"
"$openssl_bin" pkeyutl -verify -pubin -inkey "$tmp/release-key.pem" -rawin \
    -in "$tmp/SHA256SUMS" -sigfile "$tmp/signature.bin" >/dev/null 2>&1 || \
    die "signature verification failed: refusing to install (OpenSSL 3+ with Ed25519 is required)"

# check_sum FILE: FILE (downloaded to $tmp) is what the signed SHA256SUMS says.
check_sum() {
    want=$(grep " $1\$" "$tmp/SHA256SUMS" | cut -d ' ' -f 1)
    [ -n "$want" ] || die "$1 is not listed in SHA256SUMS"
    if command -v sha256sum >/dev/null 2>&1; then
        got=$(sha256sum "$tmp/$1" | cut -d ' ' -f 1)
    elif command -v shasum >/dev/null 2>&1; then
        got=$(shasum -a 256 "$tmp/$1" | cut -d ' ' -f 1)
    else
        die "needs sha256sum or shasum to verify the download"
    fi
    [ "$want" = "$got" ] || die "checksum mismatch for $1: refusing to install"
}
check_sum "$asset"

# The window, where the release has it (from 0.61.0). Checked before
# anything is installed, so a bad archive leaves both programs as they were.
if [ "$GUI" != 0 ]; then
    if grep -q " $gui_asset\$" "$tmp/SHA256SUMS"; then
        say "downloading $gui_asset"
        fetch "$base/$gui_asset" "$tmp/$gui_asset" || die "download failed: $base/$gui_asset"
        check_sum "$gui_asset"
        GUI=1
    elif [ "$GUI" = 1 ]; then
        die "this release has no window ($gui_asset): it came in 0.61.0"
    else
        say "this release has no window (it came in 0.61.0): installing the TUI alone"
    fi
fi

# Extract only the expected executable after authenticating the archive.
tar -xzf "$tmp/$asset" -C "$tmp" "ryter-$target/ryter"
binary="$tmp/ryter-$target/ryter"
[ -f "$binary" ] && [ ! -L "$binary" ] || die "release executable is missing or linked"
g="ryter-gui-$gui_target"
if [ "$GUI" = 1 ]; then
    tar -xzf "$tmp/$gui_asset" -C "$tmp" "$g/ryter-gui" "$g/$APP_ID.desktop" "$g/$APP_ID.png"
    for f in ryter-gui "$APP_ID.desktop" "$APP_ID.png"; do
        [ -f "$tmp/$g/$f" ] && [ ! -L "$tmp/$g/$f" ] || die "the window's $f is missing or linked"
    done
fi
mkdir -p "$DIR"
# A unique staging file cannot collide with another installer or follow a
# pre-existing .ryter.new link. Rename keeps a running Ryter working.
stage=$(mktemp "$DIR/.ryter.XXXXXX")
cp "$binary" "$stage"
chmod 755 "$stage"
mv -f "$stage" "$DIR/ryter"
stage=""

# install_file SRC DEST MODE: through a unique staging file and a rename,
# as the binary is, so a running copy keeps working and no link is followed.
install_file() {
    stage=$(mktemp "$(dirname "$2")/.ryter.XXXXXX")
    cp "$1" "$stage"
    chmod "$3" "$stage"
    mv -f "$stage" "$2"
    stage=""
}

gui_installed=0
menu=""
if [ "$GUI" = 1 ]; then
    install_file "$tmp/$g/ryter-gui" "$DIR/ryter-gui" 755
    # The menu entry runs this copy, by its full path.
    # A path the desktop entry's quoting (or this sed) can't carry plainly
    # gets no menu entry; the window still runs from the folder.
    case "$DIR" in
        *[\"\`\$\\\|\&%]* | *"
"*)
            warn "no menu entry: the install folder's name has a character a menu entry can't hold ($DIR); run $DIR/ryter-gui"
            ;;
        *)
            mkdir -p "$SHARE/applications" "$SHARE/icons/hicolor/256x256/apps"
            sed "s|^Exec=ryter-gui|Exec=\"$DIR/ryter-gui\"|" "$tmp/$g/$APP_ID.desktop" > "$tmp/entry.desktop"
            install_file "$tmp/entry.desktop" "$SHARE/applications/$APP_ID.desktop" 644
            install_file "$tmp/$g/$APP_ID.png" "$SHARE/icons/hicolor/256x256/apps/$APP_ID.png" 644
            command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$SHARE/applications" 2>/dev/null || true
            command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$SHARE/icons/hicolor" 2>/dev/null || true
            menu=", with Ryter in your applications menu"
            ;;
    esac
    gui_installed=1
fi

# remember_window WORD: Ryter's own updates add the window by
# `update_window` in settings.toml (auto or never), so RYTER_GUI=0 or 1 is
# kept there. A top-level key goes before the file's first table.
remember_window() {
    line="update_window = \"$1\""
    mkdir -p "$(dirname "$SETTINGS")" || return 1
    if [ ! -f "$SETTINGS" ]; then
        printf '%s\n' "$line" > "$SETTINGS"
        return
    fi
    # Called where `set -e` doesn't hold: each step checks its own.
    stage=$(mktemp "$(dirname "$SETTINGS")/.settings.XXXXXX") || return 1
    awk -v line="$line" '
        !table && /^[[:space:]]*\[/ { if (!done) print line; done = 1; table = 1 }
        !table && /^[[:space:]]*update_window[[:space:]]*=/ { if (!done) print line; done = 1; next }
        { print }
        END { if (!done) print line }
    ' "$SETTINGS" > "$stage" || return 1
    if [ -L "$SETTINGS" ]; then
        # A link (into a dotfiles folder, say) stays a link: write through it.
        cat "$stage" > "$SETTINGS" || return 1
        rm -f "$stage"
    else
        mv -f "$stage" "$SETTINGS" || return 1
    fi
    stage=""
}
case "${RYTER_GUI:-}" in
    0) remember_window never || warn "couldn't record RYTER_GUI=0 in $SETTINGS" ;;
    1) remember_window auto || warn "couldn't record RYTER_GUI=1 in $SETTINGS" ;;
esac

say "installed $("$DIR/ryter" --version 2>/dev/null || echo ryter) to $DIR/ryter"
if [ "$gui_installed" = 1 ]; then
    say "installed $("$DIR/ryter-gui" --version 2>/dev/null || echo ryter-gui) to $DIR/ryter-gui$menu"
    # What the window needs that this system lacks: WebKitGTK 4.1, mostly.
    missing=""
    if command -v ldd >/dev/null 2>&1; then
        missing=$(ldd "$DIR/ryter-gui" 2>&1 | grep -E 'not found' | sed 's/^[[:space:]]*//' || true)
    fi
    if [ -n "$missing" ]; then
        id=""; like=""
        if [ -r /etc/os-release ]; then
            id=$(sed -n 's/^ID=//p' /etc/os-release | tr -d '"')
            like=$(sed -n 's/^ID_LIKE=//p' /etc/os-release | tr -d '"')
        fi
        case " $id $like " in
            *" fedora "* | *" rhel "*) pkg="sudo dnf install webkit2gtk4.1" ;;
            *" debian "* | *" ubuntu "*) pkg="sudo apt install libwebkit2gtk-4.1-0" ;;
            *" arch "*) pkg="sudo pacman -S webkit2gtk-4.1" ;;
            *" suse "* | *" opensuse "*) pkg="sudo zypper install libwebkit2gtk-4_1-0" ;;
            *) pkg="install WebKitGTK 4.1 (webkit2gtk 4.1) from your distribution" ;;
        esac
        n=$(printf '%s\n' "$missing" | wc -l | tr -d ' ')
        case "$missing" in
            *GLIBC*) warn "the window can't start here: it needs glibc 2.35 or newer (Debian 12, Ubuntu 22.04, or later). ryter in a terminal works anyway." ;;
            *) warn "the window can't start yet: it needs WebKitGTK 4.1 ($n libraries are missing). To add it: $pkg" ;;
        esac
    fi
fi
case ":$PATH:" in
    *":$DIR:"*) ;;
    *) say "note: $DIR is not on your PATH. Add it, e.g. to ~/.profile:"
       say "  export PATH=\"$DIR:\$PATH\"" ;;
esac
say "next: cd into a project and run: ryter"
if [ "$gui_installed" = 1 ]; then
    if [ -n "$menu" ]; then
        say "or open Ryter from your applications menu, or run: ryter-gui ~/code/your-project"
    else
        say "or run: ryter-gui ~/code/your-project"
    fi
fi
say "Ryter updates itself from now on (from 0.9.0): ryter update checks on demand"
