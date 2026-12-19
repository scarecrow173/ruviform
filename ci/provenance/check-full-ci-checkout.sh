#!/usr/bin/env bash
# Local reference for regression/parity checks. CI uses the pinned shared verify-checkout action.
set -euo pipefail
head_sha=$(git rev-parse --verify HEAD)
[[ ${CI_EVENT_SHA:-} =~ ^[0-9a-f]{40}$ && $head_sha == "$CI_EVENT_SHA" ]] || {
  printf 'Actual checkout %s does not match event SHA %s\n' "$head_sha" "${CI_EVENT_SHA:-<missing>}" >&2
  exit 1
}
[[ -z ${CI_EXPECTED_SHA:-} || $head_sha == "$CI_EXPECTED_SHA" ]] || {
  printf 'Actual checkout %s does not match expected SHA %s\n' "$head_sha" "$CI_EXPECTED_SHA" >&2
  exit 1
}
printf 'Actual checkout verified: %s\n' "$head_sha"
