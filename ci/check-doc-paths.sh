#!/usr/bin/env bash
# Read the whole index, including committed files on a shallow checkout.
set -euo pipefail
export LC_ALL=C
shopt -s nocasematch

git ls-files --cached --full-name -z | (
  failed=0
  while IFS= read -r -d '' path; do
    [[ $path =~ (^|/)[.]?((implementation|project|work|agent|docs?)[_-])?(plans?|planning|archives?|archived)([-_][0-9]{4})?/ ]] || continue
    # Do not reserve genuine module names such as io/src/archive/.
    if [[ $path =~ ^(crates|ui|drivers)/[^/]+/(src|tests?)/.*[.](rs|[cm]?[jt]sx?|c|h|cpp|hpp)$ ]]; then
      continue
    fi
    printf 'Keep plans and archives out of Git: %q\n' "$path" >&2
    failed=1
  done
  exit "$failed"
)
