#!/usr/bin/env bash
# This lane needs only Ubuntu archive packages. An unrelated runner feed's
# outage must not prevent the job from building or executing its actual tests.
set -euo pipefail

sources=/etc/apt/sources.list.d/ubuntu.sources
if [[ ! -s "$sources" ]]; then
  printf 'Missing Ubuntu runner archive sources: %s\n' "$sources" >&2
  exit 1
fi

# Reuse the image's signed archive mirror, releases and keyring. Apply the
# same view during install and preserve unrelated package lists on update.
archive=(-o "Dir::Etc::sourcelist=$sources" -o "Dir::Etc::sourceparts=-")
sudo apt-get "${archive[@]}" -o APT::Get::List-Cleanup=false --error-on=any update
sudo apt-get "${archive[@]}" install -y "$@"
