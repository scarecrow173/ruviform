# Shared --test-tmp parsing for mise test/bench lanes.
# shellcheck shell=bash

# Print an absolute, lexical normalization of $1. mise tasks run from the
# repository root, so relative task arguments are repository-root relative.
ruviform_test_tmp_normalize() {
  local input="$1"
  local drive_abs_re='^[A-Za-z]:[/\\]'
  if [[ ! $input =~ $drive_abs_re && ${input:0:1} != "/" && ${input:0:1} != $'\\' ]]; then
    input="$PWD/$input"
  fi

  local normalized=""
  if command -v cygpath >/dev/null 2>&1; then
    case "$input" in
      /*)
        input=$(ruviform_test_tmp_normalize_posix "$input")
        ;;
    esac
    if normalized=$(cygpath -w -- "$input" 2>/dev/null); then
      input="$normalized"
    fi
  else
    input=$(ruviform_test_tmp_normalize_posix "$input")
  fi
  printf '%s\n' "$input"
}

# Portable lexical normalization for absolute POSIX paths. This intentionally
# does not resolve symlinks and does not depend on GNU realpath.
ruviform_test_tmp_normalize_posix() {
  local input="$1"
  local prefix="/"
  local rest="${input#/}"
  if [[ $input == //* && $input != ///* ]]; then
    prefix="//"
    rest="${input#//}"
  fi
  local part=""
  local output="$prefix"
  local -a parts=()
  local count=0
  local index=0

  while [ -n "$rest" ]; do
    case "$rest" in
      */*)
        part="${rest%%/*}"
        rest="${rest#*/}"
        ;;
      *)
        part="$rest"
        rest=""
        ;;
    esac
    case "$part" in
      ""|.)
        ;;
      ..)
        if [ "$count" -gt 0 ]; then
          count=$((count - 1))
        fi
        ;;
      *)
        parts[$count]="$part"
        count=$((count + 1))
        ;;
    esac
  done

  while [ "$index" -lt "$count" ]; do
    if [ "$index" -eq 0 ]; then
      output="$prefix${parts[$index]}"
    else
      output="$output/${parts[$index]}"
    fi
    index=$((index + 1))
  done
  printf '%s\n' "$output"
}

# Parse --test-tmp <dir> and --test-tmp=<dir> out of "$@".
# Remaining arguments are left in the TEST_TMP_ARGS array. Values after --
# belong to the wrapped test/bench command and are never consumed here.
ruviform_test_tmp_parse() {
  TEST_TMP_ARGS=()
  TEST_TMP_ARG_COUNT=0
  TEST_TMP_VALUE=""
  TEST_TMP_VALUE_SET=0
  local after_double_dash=0

  while [ "$#" -gt 0 ]; do
    if [ "$after_double_dash" -eq 1 ]; then
      TEST_TMP_ARGS+=("$1")
      TEST_TMP_ARG_COUNT=$((TEST_TMP_ARG_COUNT + 1))
      shift
      continue
    fi
    case "$1" in
      --)
        after_double_dash=1
        TEST_TMP_ARGS+=("$1")
        TEST_TMP_ARG_COUNT=$((TEST_TMP_ARG_COUNT + 1))
        ;;
      --test-tmp)
        shift
        if [ "$#" -eq 0 ]; then
          echo "missing value for --test-tmp" >&2
          exit 2
        fi
        TEST_TMP_VALUE="$1"
        TEST_TMP_VALUE_SET=1
        ;;
      --test-tmp=*)
        TEST_TMP_VALUE="${1:11}"
        TEST_TMP_VALUE_SET=1
        ;;
      *)
        TEST_TMP_ARGS+=("$1")
        TEST_TMP_ARG_COUNT=$((TEST_TMP_ARG_COUNT + 1))
        ;;
    esac
    shift
  done

  if [ "$TEST_TMP_VALUE_SET" -eq 1 ]; then
    if [ -z "$TEST_TMP_VALUE" ]; then
      echo "empty value for --test-tmp" >&2
      exit 2
    fi
    RUVIFORM_TEST_TMP=$(ruviform_test_tmp_normalize "$TEST_TMP_VALUE")
    export RUVIFORM_TEST_TMP
  elif [ -n "${RUVIFORM_TEST_TMP:-}" ]; then
    RUVIFORM_TEST_TMP=$(ruviform_test_tmp_normalize "$RUVIFORM_TEST_TMP")
    export RUVIFORM_TEST_TMP
  fi
}


# Print the remaining argument count. The count is maintained while parsing
# because empty-array length expansion is unsafe on stock macOS Bash 3.2
# under `set -u`.
ruviform_test_tmp_arg_count() {
  printf '%s\n' "$TEST_TMP_ARG_COUNT"
}

# Parse a fixed lane that accepts no arguments other than --test-tmp.
ruviform_test_tmp_parse_fixed() {
  ruviform_test_tmp_parse ${1+"$@"}
  if [ "$TEST_TMP_ARG_COUNT" -ne 0 ]; then
    printf 'unexpected lane argument: %s\n' "${TEST_TMP_ARGS[0]}" >&2
    exit 2
  fi
}
