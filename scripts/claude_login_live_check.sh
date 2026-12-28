#!/usr/bin/env bash
# Opt-in T3 live verification for `yi login claude` and token refresh against the real
# platform.claude.com endpoints. Never part of `just check`: it needs a built yi, a real Claude
# subscription, and a person to complete the browser authorize page and paste `code#state`.
#
# Side-by-side dogfooding against Claude Code 2.1.336 on the same machine and account:
#   1. In Claude Code 2.1.336 (`claude`), run `/login` and complete the browser authorize page.
#      Capture the authorize URL (query order and optional parameters) and the code shape shown.
#   2. Run this script; complete yi's printed authorize URL in the browser and paste the
#      `code#state` it shows. The script verifies the stored anthropic credential, forces
#      expiry_ms into the past, and exercises the real refresh endpoint with `--refresh 1`.
#   3. Compare both runs: any field the live servers accept from Claude Code and reject from yi
#      is a parity bug. Record the command log and outcome; `--record` appends the ledger row.
#
# Tokens never reach stdout or the summary: login and refresh output stay in files under a
# throwaway HOME, which also leaves your own ~/.yi credentials untouched.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
  cat <<'EOF'
usage: scripts/claude_login_live_check.sh [--yi <path>] [--no-browser] [--record]

Opt-in T3 live check for `yi login claude` and refresh (never run in `just check`).
Requires a built yi binary, a real Claude subscription, and an interactive terminal.

Steps:
  1. Runs `yi login claude` in an isolated temporary HOME; open its authorize URL and paste
     the real `code#state` from the browser page.
  2. Verifies $HOME/.yi/providers/tokens/anthropic.json was written (no token is printed).
  3. Forces expires_ms into the past, then runs `yi login claude --refresh 1` against the
     real token endpoint and verifies the stored expiry advanced and refresh stayed present.
  4. Prints the config fingerprint and PASS/FAIL outcome.

Options:
  --yi <path>     yi binary to test (default: target/debug/yi in this repository)
  --no-browser    pass --no-browser to `yi login claude`, printing the authorize URL instead
  --record        append a row to docs/eval-ledger.md (date, suite claude-login-live, outcome)
  -h, --help      show this help

Side-by-side Claude Code 2.1.336 dogfooding (same machine and account):
  1. `claude` -> `/login`, complete the browser page, note the authorize URL query order and
     optional parameters, and the code shape the page shows.
  2. Run this script, complete yi's authorize page, paste its code#state, and let refresh run.
  3. Compare the two runs: any field the servers accept from Claude Code and reject from yi
     is a parity bug. Keep the command log; `--record` records the outcome row.
EOF
}

yi="$repo/target/debug/yi"
record=0
no_browser=0
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --record) record=1; shift ;;
    --no-browser) no_browser=1; shift ;;
    --yi) yi="${2:?--yi needs a path}"; shift 2 ;;
    --yi=*) yi="${1#--yi=}"; shift ;;
    *) echo "error: unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [ ! -x "$yi" ]; then
  echo "error: no executable yi binary at $yi (build it with: cargo build -p yi-cli)" >&2
  exit 2
fi
if [ ! -t 0 ]; then
  echo "error: this live check is interactive; run it in a terminal to paste code#state" >&2
  exit 2
fi
command -v python3 >/dev/null || { echo "error: python3 is required" >&2; exit 2; }

work="$(mktemp -d "${TMPDIR:-/tmp}/yi-claude-live.XXXXXX")"
live_home="$work/home"
mkdir -p "$live_home"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT

echo "T3 live check: real Claude subscription login and refresh (opt-in, not in just check)."
echo "isolated HOME: $live_home (your ~/.yi is untouched)"
start=$SECONDS
outcome="FAIL"
detail=""
login_meta=""
refresh_meta=""

login_args=(login claude)
if [ "$no_browser" -eq 1 ]; then
  login_args+=(--no-browser)
fi
if ! HOME="$live_home" "$yi" "${login_args[@]}"; then
  detail="yi login claude exited non-zero"
fi
credential="$live_home/.yi/providers/tokens/anthropic.json"

if [ -z "$detail" ]; then
  if login_meta="$(credential="$credential" python3 - <<'PY'
import json, os, sys
path = os.environ["credential"]
if not os.path.exists(path):
    print("missing credential file: " + path, file=sys.stderr)
    sys.exit(1)
try:
    data = json.load(open(path))
except Exception as error:
    print(f"credential file is not valid JSON: {error}", file=sys.stderr)
    sys.exit(1)
if data.get("kind") != "oauth" or not data.get("access") or not data.get("refresh"):
    print("credential file lacks kind=oauth, access or refresh", file=sys.stderr)
    sys.exit(1)
if not isinstance(data.get("expires_ms"), int) or data["expires_ms"] <= 0:
    print("credential file lacks a positive expires_ms", file=sys.stderr)
    sys.exit(1)
old_expiry = data["expires_ms"]
data["expires_ms"] = 1000
with open(path, "w") as handle:
    json.dump(data, handle, separators=(",", ":"))
print(f"credential written (kind=oauth, access=present, refresh=present, expires_ms={old_expiry}); forced expires_ms=1000")
PY
  )"; then
    :
  else
    detail="anthropic credential check or expiry forcing failed"
  fi
fi

if [ -z "$detail" ]; then
  refresh_out="$work/refresh.out"
  refresh_err="$work/refresh.err"
  if HOME="$live_home" "$yi" login claude --refresh 1 > "$refresh_out" 2> "$refresh_err"; then
    if refresh_meta="$(refresh_out="$refresh_out" credential="$credential" python3 - <<'PY'
import json, os, sys, time
try:
    fresh = json.load(open(os.environ["refresh_out"]))
except Exception as error:
    print(f"refresh output is not valid JSON: {error}", file=sys.stderr)
    sys.exit(1)
if not isinstance(fresh, dict) or not fresh.get("access"):
    print("refresh output lacks an access token", file=sys.stderr)
    sys.exit(1)
stored = json.load(open(os.environ["credential"]))
now_ms = int(time.time() * 1000)
if not isinstance(stored.get("expires_ms"), int) or stored["expires_ms"] <= now_ms:
    print("stored expiry did not advance after refresh", file=sys.stderr)
    sys.exit(1)
if not stored.get("refresh"):
    print("stored refresh token disappeared after refresh", file=sys.stderr)
    sys.exit(1)
print(f"refresh ok (stored expires_ms={stored['expires_ms']}, refresh=present, output kind={fresh.get('kind')})")
PY
    )"; then
      outcome="PASS"
    else
      detail="refresh output or stored credential verification failed"
    fi
  else
    detail="yi login claude --refresh 1 exited non-zero: $(head -c 300 "$refresh_err" | tr '\n' ' ')"
  fi
fi

version="$("$yi" --version 2>/dev/null | head -n 1 | tr -d '\r')"
rev="$(git -C "$repo" rev-parse --short HEAD 2>/dev/null || echo unknown)"
suite="claude-login-live@$rev"
model="none (live Claude subscription OAuth)"
mode="t3-live"
fingerprint="$(PYTHONPATH="$repo/evals/adapters" python3 - "$version" "$model" "$mode" "$suite" <<'PY'
import sys
import yi_usage
print(yi_usage.config_fingerprint(*sys.argv[1:5]))
PY
)" || fingerprint="unknown"
wall=$((SECONDS - start))

echo "config fingerprint: $fingerprint"
echo "  yi: $version @ $rev"
echo "  suite: $suite"
echo "  model: $model"
echo "  mode: $mode"
[ -n "$login_meta" ] && echo "  login: $login_meta"
[ -n "$refresh_meta" ] && echo "  refresh: $refresh_meta"
echo "  wall: ${wall}s"
echo "  tokens printed: none"
echo "outcome: $outcome"
if [ -n "$detail" ]; then
  echo "problem: $detail" >&2
fi

if [ "$record" -eq 1 ]; then
  ledger="$repo/docs/eval-ledger.md"
  if [ ! -f "$ledger" ]; then
    echo "error: ledger not found at $ledger" >&2
    exit 1
  fi
  passed_cell="0/1"
  [ "$outcome" = "PASS" ] && passed_cell="1/1"
  note="**T3 live check (\`scripts/claude_login_live_check.sh\`, opt-in, not in \`just check\`).** outcome: $outcome; login credential written, expiry forced past, refresh exercised against platform.claude.com, tokens withheld. Side-by-side Claude Code 2.1.336 dogfooding follows the script usage: compare authorize URL query order and code shape; any field the live servers accept from Claude Code and reject from yi is a parity bug."
  if [ -n "$detail" ]; then
    note="$note Failure: $detail."
  fi
  python3 - "$ledger" "$(date -u +%F)" "$suite" "$model" "$fingerprint" "$passed_cell" "$wall" "$note" <<'PY'
import re, sys
path, date, suite, model, fp, passed, wall, note = sys.argv[1:9]
text = open(path).read()
ids = [int(match.group(1)) for match in re.finditer(r"^\| (\d{4}) \|", text, re.M)]
run_id = f"{max(ids, default=0) + 1:04d}"
note = " ".join(note.replace("|", "/").split())
cells = [run_id, date, suite, model, fp, passed, "k=1", "-", "0.0000", f"{wall}s",
         "-", "-", "-", note] + ["-"] * 9
if len(cells) != 23:
    raise SystemExit(f"ledger row has {len(cells)} cells, expected 23")
row = "| " + " | ".join(cells) + " |"
with open(path, "a") as handle:
    if text and not text.endswith("\n"):
        handle.write("\n")
    handle.write(row + "\n")
print(f"recorded run {run_id} in docs/eval-ledger.md")
PY
fi

if [ "$outcome" = "PASS" ]; then
  exit 0
fi
exit 1