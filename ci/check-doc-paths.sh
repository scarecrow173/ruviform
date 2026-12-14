#!/usr/bin/env bash
# Read the whole index, including committed files on a shallow checkout.
set -euo pipefail
export LC_ALL=C
shopt -s nocasematch

# Year, year-month or date suffixes, with optional separators.
date_suffix='([-_][0-9]{4}([-_]?[0-9]{2}){0,2})?'
plan_dir='[.]?((implementation|project|work|agent|docs?)[_-])?(plans?|planning|archives?|archived|計画|実装計画|アーカイブ)'
# "tasks" is a valid source module: reserve it only in documentation roots.
doc_dir='(^|/)(docs?|[.](agents|cursor|claude))/(tasks?|roadmaps?)'

git ls-files --cached --full-name -z | (
  failed=0
  while IFS= read -r -d '' path; do
    if [[ $path == evidence/* ]]; then
      printf 'Keep generated evidence out of Git: %q\n' "$path" >&2
      failed=1
      continue
    fi
    [[ $path =~ (^|/)${plan_dir}${date_suffix}/ || $path =~ ${doc_dir}${date_suffix}/ ]] || continue
    # Do not reserve genuine module names such as io/src/archive/.
    if [[ $path =~ ^(crates|ui|drivers)/[^/]+/(src|tests?)/.*[.](rs|[cm]?[jt]sx?|c|h|cpp|hpp)$ ]]; then
      continue
    fi
    printf 'Keep plans and archives out of Git: %q\n' "$path" >&2
    failed=1
  done
  exit "$failed"
)
