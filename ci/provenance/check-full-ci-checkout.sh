#!/usr/bin/env bash
# The Jobs API records whether this unconditional checkout step proved HEAD.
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
