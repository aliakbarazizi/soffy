#!/bin/sh
# Installs the latest Soffy release on macOS or Linux:
#
#   curl -fsSL https://raw.githubusercontent.com/aliakbarazizi/soffy/main/install.sh | sh
#
# macOS  puts Soffy.app in /Applications, or in ~/Applications when that
#        folder cannot be written to.
# Linux  puts the AppImage in ~/.local/bin/soffy and adds Soffy to the
#        applications menu.
#
# Settings, as environment variables:
#   SOFFY_INSTALL_DIR    the folder to install into instead
#   SOFFY_DOWNLOAD_BASE  where to download from instead of the latest release
set -eu

BASE="${SOFFY_DOWNLOAD_BASE:-https://github.com/aliakbarazizi/soffy/releases/latest/download}"
SOURCE="https://github.com/aliakbarazizi/soffy#build-from-source"
work=""
mount=""

say() { printf '%s\n' "$*"; }
fail() {
  printf 'Soffy was not installed: %s\n' "$*" >&2
  exit 1
}
cleanup() {
  if [ -n "$mount" ] && [ -d "$mount" ]; then hdiutil detach "$mount" -quiet 2>/dev/null || true; fi
  if [ -n "$work" ]; then rm -rf "$work"; fi
}

download() {
  say "Downloading $1 ..."
  if [ -t 2 ]; then progress=--progress-bar; else progress=-sS; fi
  curl -fL "$progress" -o "$work/$1" "$BASE/$1" || fail "could not download $BASE/$1"
}

install_mac() {
  case "$(uname -m)" in
    arm64) arch=arm64 ;;
    x86_64)
      # A terminal running under Rosetta reports an Intel Mac.
      if [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then arch=arm64; else arch=x64; fi
      ;;
    *) fail "there is no build for $(uname -m). Build it from source: $SOURCE" ;;
  esac

  dir="${SOFFY_INSTALL_DIR:-/Applications}"
  if [ -z "${SOFFY_INSTALL_DIR:-}" ] && [ ! -w "$dir" ]; then dir="$HOME/Applications"; fi
  if pgrep -xiq soffy; then fail "Soffy is running. Quit it and run this again."; fi

  file="Soffy-mac-$arch.dmg"
  download "$file"
  mount="$work/mount"
  hdiutil attach "$work/$file" -nobrowse -readonly -mountpoint "$mount" >/dev/null ||
    fail "could not open $file"
  [ -d "$mount/Soffy.app" ] || fail "$file does not hold Soffy.app"

  mkdir -p "$dir"
  rm -rf "$dir/Soffy.app"
  ditto "$mount/Soffy.app" "$dir/Soffy.app"
  # Nothing downloaded by curl is marked as "from the internet", so macOS
  # opens the app without its warning. This covers a copy that was.
  xattr -dr com.apple.quarantine "$dir/Soffy.app" 2>/dev/null || true

  say "Soffy is installed in $dir."
  say "Open it from there, or run: open \"$dir/Soffy.app\""
}

install_linux() {
  [ "$(uname -m)" = x86_64 ] ||
    fail "there is no build for $(uname -m). Build it from source: $SOURCE"

  dir="${SOFFY_INSTALL_DIR:-$HOME/.local/bin}"
  data="${XDG_DATA_HOME:-$HOME/.local/share}"
  file="Soffy-linux-x86_64.AppImage"
  download "$file"
  mkdir -p "$dir" "$data/applications" "$data/icons"
  chmod +x "$work/$file"
  mv -f "$work/$file" "$dir/soffy"

  # The icon comes out of the AppImage itself, which can unpack one of its
  # files without starting the app. Soffy is installed either way.
  icon="$data/icons/soffy.png"
  (cd "$work" && "$dir/soffy" --appimage-extract Soffy.png >/dev/null 2>&1) &&
    cp "$work/squashfs-root/Soffy.png" "$icon" 2>/dev/null ||
    icon=""
  {
    say "[Desktop Entry]"
    say "Type=Application"
    say "Name=Soffy"
    say "Comment=SSH client with a synced, encrypted vault"
    say "Exec=\"$dir/soffy\" %U"
    if [ -n "$icon" ]; then say "Icon=$icon"; fi
    say "Terminal=false"
    say "Categories=Development;Network;"
    say "StartupWMClass=soffy"
  } >"$data/applications/soffy.desktop"

  say "Soffy is installed: $dir/soffy"
  say "Start it from the applications menu, or run: $dir/soffy"
  say "If it does not start, see https://github.com/aliakbarazizi/soffy#linux"
}

main() {
  command -v curl >/dev/null 2>&1 || fail "curl is needed."
  work=$(mktemp -d)
  trap cleanup EXIT
  trap 'exit 1' INT TERM
  case "$(uname -s)" in
    Darwin) install_mac ;;
    Linux) install_linux ;;
    *) fail "this script is for macOS and Linux. On Windows use install.ps1." ;;
  esac
}

# Everything runs from here, so a download that stopped halfway runs nothing.
main
