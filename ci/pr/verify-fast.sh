#!/usr/bin/env bash
# Product verification for the shared first-stage PR precheck. No eval,
# checkout, credentials, installation, or cache writes happen here.
set -euo pipefail

verify_mode=${VERIFY_MODE:-full}
scope=()
adaptive_features=()
product_features=ruviform/plugin-clap,ruviform/plugin-vst3,ruviform/codec-aac,ruviform/codec-rf64-read,ruviform-ui-gpui/gpui,ruviform-observability/logging
case $verify_mode in
  adaptive)
    read -r -a scope <<< "${PACKAGE_ARGS:-}"
    if (( ${#scope[@]} < 2 || ${#scope[@]} > 400 || ${#scope[@]} % 2 != 0 )); then
      printf '%s\n' 'Expected an explicit nonempty package scope for adaptive verification.' >&2
      exit 2
    fi
    for ((i=0; i<${#scope[@]}; i+=2)); do
      pkg=${scope[i+1]}
      if [[ ${scope[i]} != -p || ! $pkg =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$ ]]; then
        printf '%s\n' 'Invalid adaptive package scope.' >&2
        exit 2
      fi
      case $pkg in
        ruviform) adaptive_features+=(ruviform/plugin-clap ruviform/plugin-vst3 ruviform/codec-aac ruviform/codec-rf64-read) ;;
        ruviform-ui-gpui) adaptive_features+=(ruviform-ui-gpui/gpui) ;;
        ruviform-observability) adaptive_features+=(ruviform-observability/logging) ;;
        ruviform-plugin-clap|ruviform-plugin-vst3) adaptive_features+=("$pkg/host") ;;
        ruviform-io-symphonia) adaptive_features+=(ruviform-io-symphonia/mp4 ruviform-io-symphonia/aac) ;;
      esac
    done
    if [[ ${NEED_PLUGIN_ABI:-} != true && ${NEED_PLUGIN_ABI:-} != false ]]; then
      printf '%s\n' 'Adaptive verification must supply its plugin ABI scope.' >&2
      exit 2
    fi
    ;;
  full|mq-full)
    scope=(--workspace)
    ;;
  *)
    printf '%s\n' 'Unknown verification mode.' >&2
    exit 2
    ;;
esac

cargo fmt --all -- --check

features=()
if [[ $verify_mode != adaptive ]]; then
  features=(--features "$product_features")
elif (( ${#adaptive_features[@]} )); then
  features=(--features "$(IFS=,; printf '%s' "${adaptive_features[*]}")")
fi
cargo clippy --locked "${scope[@]}" --all-targets --profile ci "${features[@]}" -- -D warnings

if [[ $verify_mode != adaptive || $NEED_PLUGIN_ABI == true ]]; then
  # Host unit tests resolve the standard adapter binaries and test fixture
  # binaries from the same target profile as their own executable.
  cargo build --locked --profile ci --lib -p ruviform-plugin-clap -p ruviform-plugin-vst3 --features host
  cargo build --locked --profile ci --lib -p ruviform-plugin-test-clap -p ruviform-plugin-test-vst3
  for suffix in "" "test_"; do
    nm -D --defined-only "${CARGO_TARGET_DIR:-target}/ci/libruviform_plugin_${suffix}clap.so" | awk '$NF == "clap_entry" { seen=1 } END { exit !seen }'
    nm -D --defined-only "${CARGO_TARGET_DIR:-target}/ci/libruviform_plugin_${suffix}vst3.so" | awk '$NF == "GetPluginFactory" { seen=1 } END { exit !seen }'
  done
fi

if [[ $verify_mode == adaptive ]]; then
  cargo nextest run --locked "${scope[@]}" --cargo-profile ci --no-tests=fail "${features[@]}"
else
  cargo nextest run --locked --workspace --lib --cargo-profile ci --no-tests=fail
  cargo test --locked --workspace --doc --profile ci
fi
