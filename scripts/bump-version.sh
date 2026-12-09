#!/usr/bin/env bash
set -euo pipefail

# KuKu Remote Versioning Standard (X.Y.Z.BBBB):
#   - Default (`--build`): increments ONLY the 4th-segment build number `BBBB` (+1),
#     keeping `X.Y.Z` unchanged so workspace Cargo cache stays warm.
#   - `--patch` / `--minor` / `--major` / `--set X.Y.Z.BBBB`: updates base SemVer when explicitly requested.

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION_FILE="$REPO_ROOT/VERSION"
CUR_VER="$(tr -d '[:space:]' < "$VERSION_FILE")"

MODE="${1:---build}"
if [[ "$MODE" == "--set" ]]; then
  NEXT_VER="${2:?Usage: $0 [--build | --patch | --minor | --major | --set X.Y.Z.BBBB]}"
else
  if [[ ! "$CUR_VER" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)\.([0-9]{4})$ ]]; then
    echo "ERROR: Expected X.Y.Z.BBBB in VERSION, found '$CUR_VER'" >&2
    exit 1
  fi
  MAJ=$((10#${BASH_REMATCH[1]}))
  MIN=$((10#${BASH_REMATCH[2]}))
  PAT=$((10#${BASH_REMATCH[3]}))
  BLD=$((10#${BASH_REMATCH[4]} + 1))

  case "$MODE" in
    --build|"")
      if (( BLD > 9999 )); then
        PAT=$((PAT + 1))
        BLD=1
      fi
      ;;
    --patch) PAT=$((PAT + 1)) ;;
    --minor) MIN=$((MIN + 1)); PAT=0 ;;
    --major) MAJ=$((MAJ + 1)); MIN=0; PAT=0 ;;
    *)
      echo "ERROR: Unknown option '$MODE'. Usage: $0 [--build | --patch | --minor | --major | --set X.Y.Z.BBBB]" >&2
      exit 1
      ;;
  esac
  NEXT_VER="$(printf "%d.%d.%d.%04d" "$MAJ" "$MIN" "$PAT" "$BLD")"
fi

if [[ ! "$NEXT_VER" =~ ^([0-9]+\.[0-9]+\.[0-9]+)\.([0-9]{4})$ ]]; then
  echo "ERROR: Invalid target version '$NEXT_VER' (must match X.Y.Z.BBBB)" >&2
  exit 1
fi
NEXT_SEMVER="${BASH_REMATCH[1]}"
printf "%s\n" "$NEXT_VER" > "$VERSION_FILE"

python3 - "$REPO_ROOT" "$CUR_VER" "$NEXT_SEMVER" <<'PY'
import json, pathlib, re, sys

root = pathlib.Path(sys.argv[1])
old_semver = ".".join(sys.argv[2].split(".")[:3])
new_semver = sys.argv[3]

if new_semver != old_semver:
    for cf in [root / "Cargo.toml", *root.glob("*/Cargo.toml")]:
        if cf.is_file():
            s = cf.read_text(encoding="utf-8")
            s2 = re.sub(r'^(version\s*=\s*)"[0-9]+\.[0-9]+\.[0-9]+"', rf'\1"{new_semver}"', s, flags=re.M)
            if s2 != s:
                cf.write_text(s2, encoding="utf-8")

    for jf in [root / "package.json", root / "src-tauri" / "tauri.conf.json"]:
        if jf.is_file():
            data = json.loads(jf.read_text(encoding="utf-8"))
            if data.get("version") != new_semver:
                data["version"] = new_semver
                jf.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
PY

echo "Updated VERSION: $CUR_VER -> $NEXT_VER"
