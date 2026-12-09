#!/usr/bin/env bash
set -euo pipefail

# Bundles a self-contained `kuku-mux` terminal session server inside a macOS `.app` bundle
# following strict Apple CFBundle layout rules (`codesign --verify --deep --strict`):
#   - Executable : Contents/MacOS/kuku-mux
#   - Dylibs     : Contents/Frameworks/<lib>.dylib (rewritten to @executable_path/../Frameworks/<lib>.dylib)
#   - Terminfo   : Contents/Resources/kuku-mux/terminfo/{74,t}/tmux-256color & {78,x}/xterm-256color

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_PATH="${1:-$REPO_ROOT/target/release/bundle/macos/KuKu Remote.app}"
if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  SIGN_IDENTITY="$APPLE_SIGNING_IDENTITY"
elif [[ -f "$REPO_ROOT/scripts/ensure-macos-codesign-cert.sh" ]]; then
  SIGN_IDENTITY="$(bash "$REPO_ROOT/scripts/ensure-macos-codesign-cert.sh")"
else
  SIGN_IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null | awk '/"/{print $2; exit}')"
  if [[ -z "$SIGN_IDENTITY" || "$SIGN_IDENTITY" == "-" ]]; then
    echo "ERROR: APPLE_SIGNING_IDENTITY is required (ad-hoc '-' signing is forbidden because it breaks macOS TCC permissions)." >&2
    echo "       Export APPLE_SIGNING_IDENTITY='<Your Code Signing Identity SHA-1 or Common Name>' and retry." >&2
    exit 1
  fi
fi

if [[ ! -d "$APP_PATH/Contents/MacOS" ]]; then
  echo "ERROR: Invalid macOS .app bundle at $APP_PATH" >&2
  exit 1
fi

SRC_MUX=""
for cand in "${KUKU_MUX_SOURCE_BIN:-}" "/opt/homebrew/bin/tmux" "/usr/local/bin/tmux"; do
  if [[ -n "$cand" && -x "$cand" ]]; then
    SRC_MUX="$cand"
    break
  fi
done

if [[ -z "$SRC_MUX" ]]; then
  echo "WARN: No local tmux binary found to bundle as kuku-mux; skipping bundle step." >&2
  exit 0
fi

MACOS_DIR="$APP_PATH/Contents/MacOS"
FW_DIR="$APP_PATH/Contents/Frameworks"
TI_DIR="$APP_PATH/Contents/Resources/kuku-mux/terminfo"
DEST_MUX="$MACOS_DIR/kuku-mux"

mkdir -p "$MACOS_DIR" "$FW_DIR" "$TI_DIR/74" "$TI_DIR/t" "$TI_DIR/78" "$TI_DIR/x"
cp -f "$SRC_MUX" "$DEST_MUX"
chmod 755 "$DEST_MUX"

copy_and_rewrite_deps() {
  local target_bin="$1"
  local dep
  while IFS= read -r dep; do
    [[ -z "$dep" ]] && continue
    case "$dep" in
      /System/*|/usr/lib/*|@*) continue ;;
    esac
    if [[ -f "$dep" ]]; then
      local base
      base="$(basename "$dep")"
      if [[ ! -f "$FW_DIR/$base" ]]; then
        cp -fL "$dep" "$FW_DIR/$base"
        chmod 755 "$FW_DIR/$base"
        install_name_tool -id "@executable_path/../Frameworks/$base" "$FW_DIR/$base"
        copy_and_rewrite_deps "$FW_DIR/$base"
      fi
      install_name_tool -change "$dep" "@executable_path/../Frameworks/$base" "$target_bin"
    fi
  done < <(otool -L "$target_bin" | tail -n +2 | awk '{print $1}')
}

copy_and_rewrite_deps "$DEST_MUX"

# Verify zero external Homebrew / /usr/local dynamic library references remain
for bin_check in "$DEST_MUX" "$FW_DIR"/*.dylib; do
  [[ -f "$bin_check" ]] || continue
  if otool -L "$bin_check" | tail -n +2 | awk '{print $1}' | grep -E '^/(opt/homebrew|usr/local)/'; then
    echo "ERROR: Unrewritten external dylib path in $bin_check" >&2
    exit 1
  fi
done

# Bundle tmux-256color & xterm-256color terminfo entries (both Darwin hex & GNU char subdirs)
for src_ti in "/opt/homebrew/opt/ncurses/share/terminfo/74/tmux-256color" "/usr/share/terminfo/74/tmux-256color"; do
  if [[ -f "$src_ti" ]]; then
    cp -f "$src_ti" "$TI_DIR/74/tmux-256color"
    cp -f "$src_ti" "$TI_DIR/t/tmux-256color"
    break
  fi
done
for src_xt in "/opt/homebrew/opt/ncurses/share/terminfo/78/xterm-256color" "/usr/share/terminfo/78/xterm-256color"; do
  if [[ -f "$src_xt" ]]; then
    cp -f "$src_xt" "$TI_DIR/78/xterm-256color"
    cp -f "$src_xt" "$TI_DIR/x/xterm-256color"
    break
  fi
done

# Sign bundled dylibs and kuku-mux binary with persistent release signing identity
for dylib in "$FW_DIR"/*.dylib; do
  [[ -f "$dylib" ]] || continue
  codesign --force --sign "$SIGN_IDENTITY" "$dylib"
done
codesign --force --sign "$SIGN_IDENTITY" "$DEST_MUX"

VER_OUT="$("$DEST_MUX" -V)"
echo "==> Bundled self-contained kuku-mux ($VER_OUT) into $APP_PATH"
