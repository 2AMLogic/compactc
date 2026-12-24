#!/usr/bin/env bash
set -euo pipefail

PROG=licence-gate

EXCLUDED=(
  ':(exclude).loom'
  ':(exclude).claude'
  ':(exclude).codex'
  ':(exclude).agents'
  ':(exclude)deny.toml'
  ':(exclude)scripts/licence-gate.sh'
  ':(exclude)scripts/licence-gate-selftest.sh'
)

usage() {
  cat <<EOF
usage: scripts/licence-gate.sh <command>

  notice                 Copyleft-notice scan. Fails when a tracked file outside
                         the vendored toolkit trees (.loom, .claude, .codex,
                         .agents), deny.toml and this gate's own scripts
                         carries GPL, AGPL or LGPL licence text, or names one
                         of those licences anywhere outside README.md,
                         CONTRIBUTING.md and CLAUDE.md. The exemption reasons:
                         README.md, CONTRIBUTING.md and CLAUDE.md state the
                         licence policy, and each may name a copyleft licence
                         only while it carries no declaration phrase anywhere,
                         so a notice split over any number of lines is not a
                         mention; deny.toml is the licence allow list and may
                         name the licences it rejects; this gate's scripts
                         name them to find them; the toolkit trees are
                         installed and resynced by Loom, not authored here.
                         A docs/specs/*.md file or
                         docs/sources.md may carry a single 'Licence: <id>'
                         field in its leading header block (before the first
                         blank line, ten lines at most).
  spec-route [--base R]  Spec-route PR isolation. Fails when the diff against R
                         touches docs/specs/ and any path other than docs/specs/
                         and docs/sources.md. Without --base, R is
                         origin/\$GITHUB_BASE_REF; on any event other than
                         pull_request the check is a no-op. A base that cannot
                         be diffed, say one with an unrelated history, is a
                         usage error.

Exit status: 0 clean, 1 findings, 2 usage error.
Self-test: scripts/licence-gate-selftest.sh
EOF
}

note() { printf '%s: %s\n' "$PROG" "$*"; }
err() { printf '%s: %s\n' "$PROG" "$*" >&2; }
die() {
  local rc=$1
  shift
  err "$*"
  if [[ $rc -eq 2 ]]; then usage >&2; fi
  exit "$rc"
}

cmd_notice() {
  # Scan the whole decoded file, preserving original line numbers for findings.
  # A checked subprocess and explicit file reads make an incomplete scan fatal.
  python3 - "${EXCLUDED[@]}" <<'PYTHON'
import codecs
from pathlib import Path
import re
import subprocess
import sys

# A licence name can wrap onto the next line, including in a source comment.
space = r"(?:[^\S\n]|\n(?:[ \t]*(?://+|\*|#|--|;))?)+"
copyleft = re.compile(
    r"(?<!\w)(?:A?GPL|LGPL)|GNU" + space
    + r"(?:(?:Affero|Lesser|Library)" + space + r")?General"
    + space + "Public" + space + "Licen[cs]e", re.IGNORECASE
)
declaration = re.compile(
    r"SPDX[-_ ]?Licen[cs]e|Licen[cs]ed" + space + r"(?:under|as)"
    + r"|Licen[cs]e[\"']?\s*[:=]|is" + space + "free" + space + "software"
    + r"|redistribut|Free" + space + "Software" + space + "Foundation",
    re.IGNORECASE
)
source_licence = re.compile(r"Licen[cs]e:[ \t]+[A-Za-z0-9][A-Za-z0-9.+-]{0,59}\s*")
licence_key = re.compile(r"^Licen[cs]e\s*:", re.IGNORECASE)


def decode(data):
    for bom, encoding in (
        (codecs.BOM_UTF32_LE, "utf-32"), (codecs.BOM_UTF32_BE, "utf-32"),
        (codecs.BOM_UTF16_LE, "utf-16"), (codecs.BOM_UTF16_BE, "utf-16"),
        (codecs.BOM_UTF8, "utf-8-sig"),
    ):
        if data.startswith(bom):
            return data.decode(encoding)
    if b"\0" not in data:
        return data.decode("utf-8", errors="surrogateescape")
    # A BOM-less UTF-16 or UTF-32 file may contain non-ASCII text around
    # the licence. Try both byte orders and require a decoded licence name.
    # Binary blobs containing ordinary ASCII tokens remain exempt.
    for encoding, width in (
        ("utf-32-le", 4), ("utf-32-be", 4),
        ("utf-16-le", 2), ("utf-16-be", 2),
    ):
        if len(data) % width:
            continue
        try:
            text = data.decode(encoding)
        except UnicodeError:
            continue
        if "\0" not in text and copyleft.search(text):
            return text
    return None


def scan(path):
    text = decode(Path(path).read_bytes())
    if text is None:
        return 0
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    lines = text.split("\n")
    if path in ("CONTRIBUTING.md", "CLAUDE.md", "README.md") and not declaration.search(text):
        return 0

    allowed_line = None
    if path == "docs/sources.md" or (path.startswith("docs/specs/") and path.endswith(".md")):
        header = []
        for line in lines[:10]:
            if not line.strip():
                break
            header.append(line)
        fields = [index for index, line in enumerate(header) if licence_key.match(line)]
        if len(fields) == 1 and source_licence.fullmatch(header[fields[0]]):
            allowed_line = fields[0]

    findings = set()
    for match in copyleft.finditer(text):
        start = text.count("\n", 0, match.start())
        end = text.count("\n", 0, match.end())
        if start == end == allowed_line:
            continue
        findings.add(start)
    for index in sorted(findings):
        print(f"{path}:{index + 1}:{lines[index]}")
    return len(findings)


try:
    listed = subprocess.check_output(["git", "ls-files", "-z", "--", ".", *sys.argv[1:]])
except (OSError, subprocess.CalledProcessError) as err:
    print(f"licence-gate: notice: cannot list tracked files: {err}", file=sys.stderr)
    sys.exit(2)

findings = 0
for filename in listed.split(b"\0"):
    if not filename:
        continue
    path = filename.decode(sys.getfilesystemencoding(), errors="surrogateescape")
    try:
        findings += scan(path)
    except (OSError, UnicodeError) as err:
        print(f"licence-gate: notice: cannot scan {path}: {err}", file=sys.stderr)
        sys.exit(2)
if findings:
    print(f"licence-gate: {findings} copyleft-notice finding(s): every tracked file must be MIT-clean", file=sys.stderr)
    print("licence-gate: copyleft licences may be named only in README.md, CONTRIBUTING.md and CLAUDE.md, never declared, or recorded as the single 'Licence:' header field of a docs/specs/*.md file or docs/sources.md", file=sys.stderr)
    sys.exit(1)
print("licence-gate: notice: no copyleft licence text in tracked files")
PYTHON
}

cmd_spec_route() {
  local base=$OPT_BASE
  if [[ -z $base ]]; then
    case "${GITHUB_EVENT_NAME:-}" in
      '' | pull_request) ;;
      *) note "spec-route: nothing to check on a $GITHUB_EVENT_NAME event"; return 0 ;;
    esac
    [[ -n "${GITHUB_BASE_REF:-}" ]] || die 2 "spec-route: --base REF is required outside a pull_request"
    base="origin/$GITHUB_BASE_REF"
  fi
  git rev-parse --verify --quiet "$base^{commit}" >/dev/null || die 2 "spec-route: cannot resolve base '$base'"
  local -a outside spec
  local path list rc=0 count=0
  outside=()
  spec=()
  list=$(mktemp) || die 2 "spec-route: cannot create a temporary file"
  git diff --name-only -z --no-renames "$base...HEAD" >"$list" || rc=$?
  if ((rc)); then
    rm -f -- "$list"
    die 2 "spec-route: git diff against '$base' failed (exit $rc)"
  fi
  while IFS= read -r -d '' path; do
    count=$((count + 1))
    case "$path" in
      docs/specs/*) spec+=("$path") ;;
      docs/sources.md) ;;
      *) outside+=("$path") ;;
    esac
  done <"$list"
  rm -f -- "$list"
  if ((${#spec[@]})) && ((${#outside[@]})); then
    err "spec-route: this pull request touches docs/specs/ and ${#outside[@]} path(s) outside docs/specs/ and docs/sources.md"
    err "spec-route: a spec-route PR writes only the spec, zero code, tests or fixtures (CONTRIBUTING.md, \"The spec route for copyleft sources\")"
    printf 'spec-route:   in docs/specs: %s\n' "${spec[@]}" >&2
    printf 'spec-route:   outside:       %s\n' "${outside[@]}" >&2
    exit 1
  fi
  note "spec-route: ok ($count changed path(s) against $base)"
}

main() {
  local cmd OPT_BASE=''
  [[ $# -ge 1 ]] || die 2 "missing command"
  cmd=$1
  shift
  case "$cmd" in
    -h | --help | help) usage; return 0 ;;
  esac
  git rev-parse --show-toplevel >/dev/null 2>&1 || die 2 "not inside a git repository"
  cd "$(git rev-parse --show-toplevel)"
  case "$cmd" in
    notice) [[ $# -eq 0 ]] || die 2 "notice: unknown argument '$1'"; cmd_notice ;;
    spec-route)
      while [[ $# -gt 0 ]]; do
        case "$1" in
          --base) [[ $# -ge 2 ]] || die 2 "--base needs a ref"; OPT_BASE=$2; shift 2 ;;
          --base=*) OPT_BASE=${1#--base=}; shift ;;
          -h | --help) usage; return 0 ;;
          *) die 2 "spec-route: unknown argument '$1'" ;;
        esac
      done
      cmd_spec_route
      ;;
    *) die 2 "unknown command '$cmd'" ;;
  esac
}

main "$@"
