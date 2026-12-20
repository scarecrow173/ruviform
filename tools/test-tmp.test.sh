#!/usr/bin/env bash
# Regression coverage for Bash-3.2-compatible --test-tmp parsing.
set -euo pipefail

cd "$(dirname "$0")/.."
source tools/test-tmp.sh

fail() {
  echo "test-tmp regression: $1" >&2
  exit 1
}

entry_parse() {
  ruviform_test_tmp_parse ${1+"$@"}
}

entry_fixed() {
  ruviform_test_tmp_parse_fixed ${1+"$@"}
}

# Valid zero-argument entries must be safe under nounset, including on
# stock macOS Bash 3.2.
entry_parse
[ "$(ruviform_test_tmp_arg_count)" -eq 0 ] || fail "zero-arg dynamic parse count"
check_empty_array_expansion() {
  set -- ${TEST_TMP_ARGS[@]+"${TEST_TMP_ARGS[@]}"}
  [ "$#" -eq 0 ]
}
check_empty_array_expansion || fail "zero-arg safe array expansion produced arguments"
entry_fixed
[ "$(ruviform_test_tmp_arg_count)" -eq 0 ] || fail "zero-arg fixed parse count"

# A flag-only fixed lane is valid and leaves an empty remainder array.
entry_fixed --test-tmp target/test-tmp-regression
[ "$(ruviform_test_tmp_arg_count)" -eq 0 ] || fail "flag-only fixed parse count"
[ -n "${RUVIFORM_TEST_TMP:-}" ] || fail "flag-only fixed parse did not export RUVIFORM_TEST_TMP"

# Remaining arguments keep their ordering and whitespace.
entry_parse alpha "two words" --test-tmp=target/test-tmp-regression-equals
[ "$(ruviform_test_tmp_arg_count)" -eq 2 ] || fail "dynamic parse count"
[ "${TEST_TMP_ARGS[0]}" = alpha ] || fail "dynamic parse first arg"
[ "${TEST_TMP_ARGS[1]}" = "two words" ] || fail "dynamic parse whitespace arg"

# Once -- is seen by the helper, even --test-tmp belongs to the wrapped command.
entry_parse -- alpha --test-tmp downstream-value
[ "$(ruviform_test_tmp_arg_count)" -eq 4 ] || fail "double-dash parse count"
[ "${TEST_TMP_ARGS[0]}" = -- ] || fail "double-dash marker"
[ "${TEST_TMP_ARGS[2]}" = --test-tmp ] || fail "double-dash passthrough"
[ "${TEST_TMP_ARGS[3]}" = downstream-value ] || fail "double-dash passthrough value"

# Fixed lanes reject leftovers without expanding an empty array.
if (entry_fixed unexpected) >/dev/null 2>&1; then
  fail "fixed lane accepted an unexpected argument"
fi

# Portable POSIX normalization is lexical and handles dot segments without
# GNU realpath.
[ "$(ruviform_test_tmp_normalize_posix /a/./b/../c)" = /a/c ] || fail "posix dot-segment normalization"
[ "$(ruviform_test_tmp_normalize_posix '/a/x y//z/')" = '/a/x y/z' ] || fail "posix whitespace normalization"
[ "$(ruviform_test_tmp_normalize_posix //server/share/a/../b)" = //server/share/b ] || fail "posix double-slash normalization"
if command -v cygpath >/dev/null 2>&1; then
  expected=$(cygpath -w "$PWD/target/b")
  [ "$(ruviform_test_tmp_normalize target/a/../b)" = "$expected" ] || fail "cygpath dot-segment normalization"
fi

# Static guards for the exact Bash 3.2 hazards this regression covers.
if grep -nE 'ruviform_test_tmp_parse(_fixed)? "\$@"' mise.toml tools/test-tmp.sh >/dev/null; then
  fail 'plain "$@" parse entry remains'
fi
if grep -nF '${#TEST_TMP_ARGS[@]}' mise.toml tools/test-tmp.sh >/dev/null; then
  fail 'unsafe TEST_TMP_ARGS length expansion remains'
fi
unsafe_array_expansion=$(grep -nF '"${TEST_TMP_ARGS[@]}"' mise.toml tools/test-tmp.sh 2>/dev/null || true)
unsafe_array_expansion=$(printf '%s\n' "$unsafe_array_expansion" | grep -vF '${TEST_TMP_ARGS[@]+"${TEST_TMP_ARGS[@]}"}' 2>/dev/null || true)
if [ -n "$unsafe_array_expansion" ]; then
  printf '%s\n' "$unsafe_array_expansion" >&2
  fail 'unguarded TEST_TMP_ARGS word expansion remains'
fi
grep -qF '${1+"$@"}' mise.toml || fail 'safe parse entry idiom missing'
grep -qF '${TEST_TMP_ARGS[@]+"${TEST_TMP_ARGS[@]}"}' mise.toml || fail 'safe array expansion idiom missing'

echo 'test-tmp shell regressions pass'
