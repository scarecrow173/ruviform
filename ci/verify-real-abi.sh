#!/usr/bin/env bash
# Run only the qualified L1 groups with the matching fixture/runner pairs.
set -euo pipefail

run_cases() {
  local pkg="$1" target="$2" selector="$3" expected="$4" match="$5" listed output status=0
  local args=(--locked -p "$pkg")
  if [[ "$target" == --lib ]]; then
    args+=(--lib)
  else
    args+=(--test "$target")
  fi
  args+=("$selector")
  local opts=(--ignored)
  [[ "$match" != exact ]] || opts+=(--exact)
  listed="$(cargo test "${args[@]}" -- "${opts[@]}" --list)"
  printf '%s\n' "$listed"
  local selected
  selected="$(grep -c ': test$' <<< "$listed" || true)"
  if [[ "$selected" != "$expected" ]]; then
    printf 'Expected %s cases for %s, got %s\n' "$expected" "$selector" "$selected" >&2
    return 1
  fi
  output="$(timeout 120s cargo test "${args[@]}" -- "${opts[@]}" --nocapture --test-threads=1 2>&1)" || status=$?
  printf '%s\n' "$output"
  [[ $status -eq 0 ]] || return "$status"
  if grep -Fiq 'env-blocked' <<< "$output"; then
    printf 'Hosted environment did not exercise %s\n' "$selector" >&2
    return 1
  fi
}

set_pair() {
  local format="$1" target="$2" dir exe='' prefix='lib' ext='so'
  if [[ "$RUNNER_OS" == Windows ]]; then
    dir="$(cd -- "$target/debug" && pwd -W)"
    exe='.exe'; prefix=''; ext='dll'
  else
    dir="$(cd -- "$target/debug" && pwd -P)"
  fi
  local runner="$dir/ruviform-plugin-test-$format-l1-runner$exe"
  local fixture="$dir/${prefix}ruviform_plugin_test_$format.$ext"
  test -f "$runner"
  test -f "$fixture"
  export "RUVIFORM_RF1730_${format^^}_L1_RUNNER=$runner"
}

host=ruviform-plugin-host
supervisor=l1_supervisor_real_abi_e2e
exporter=ruviform-plugin-export
runner_test=l1_runner_e2e
unset RVF_TEST_EDITOR_HANG_ON_KEYDOWN
case "${RUNNER_OS:-}" in
  Linux|Windows) ;;
  *) printf 'Hosted ABI fixture qualification requires Linux or Windows\n' >&2; exit 2 ;;
esac

case "${1:-}" in
  standard)
    set_pair vst3 "${CARGO_TARGET_DIR:-target}"
    set_pair clap "${CARGO_TARGET_DIR:-target}"
    run_cases "$host" "$supervisor" real_abi_gui_less_ 2 prefix
    run_cases "$host" --lib composite::dedicated_candidate_tests::dedicated_candidate_real_ 2 prefix
    run_cases "$host" "$supervisor" quiesced_capture::real_abi_quiesced_capture_vst3 1 exact
    run_cases "$host" "$supervisor" quiesced_capture::real_abi_quiesced_capture_clap 1 exact
    run_cases "$exporter" "$runner_test" e2e_vst3_state_exchange_excludes_own_audio_real_abi 1 exact
    run_cases "$exporter" "$runner_test" e2e_clap_state_exchange_excludes_own_audio_real_abi 1 exact
    if [[ "$RUNNER_OS" == Windows ]]; then
      run_cases "$host" "$supervisor" real_abi_floating_close_recreate_keeps_channels_healthy_vst3_and_clap 1 exact
      for case in \
        e2e_owner_affinity_vst3_editor_real_abi \
        e2e_owner_affinity_clap_editor_real_abi \
        e2e_owner_affinity_clap_stateful_callback_real_abi; do
        run_cases "$exporter" "$runner_test" "$case" 1 exact
      done
    fi
    ;;
  stateful)
    test "$RUNNER_OS" = Windows
    # Same-name C3 and C5 outputs are kept in separate directories.
    set_pair vst3 target/l1-c3-fixture
    set_pair clap target/l1-c5-fixture
    RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58 run_cases "$host" "$supervisor" real_abi_floating_ui_hang_recovers_with_confirmed_forced_kill_vst3_and_clap 1 exact
    CARGO_TARGET_DIR=target/l1-c3-fixture run_cases "$exporter" "$runner_test" rf1727_owner_probe::e2e_vst3_popup_owner_topology_rf1727 1 exact
    CARGO_TARGET_DIR=target/l1-c5-fixture run_cases "$exporter" "$runner_test" rf1727_owner_probe::e2e_clap_popup_owner_topology_rf1727 1 exact
    ;;
  *) printf 'Expected standard or stateful fixture lane\n' >&2; exit 2 ;;
esac
