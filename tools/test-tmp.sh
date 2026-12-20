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
    if normalized=$(cygpath -w -- "$input" 2>/dev/null); then
      input="$normalized"
    fi
  elif normalized=$(realpath -m -- "$input" 2>/dev/null); then
    input="$normalized"
  fi
  printf '%s\n' "$input"
}

# Parse --test-tmp <dir> and --test-tmp=<dir> out of "$@".
# Remaining arguments are left in the TEST_TMP_ARGS array. Values after --
# belong to the wrapped test/bench command and are never consumed here.
ruviform_test_tmp_parse() {
  TEST_TMP_ARGS=()
  TEST_TMP_VALUE=""
  TEST_TMP_VALUE_SET=0
  local after_double_dash=0

  while [ "$#" -gt 0 ]; do
    if [ "$after_double_dash" -eq 1 ]; then
      TEST_TMP_ARGS+=("$1")
      shift
      continue
    fi
    case "$1" in
      --)
        after_double_dash=1
        TEST_TMP_ARGS+=("$1")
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


# Print the remaining argument count. mise renders task scripts as Tera, so
# task bodies cannot contain Bash's `${#array[@]}` spelling directly.
ruviform_test_tmp_arg_count() {
  printf '%s\n' "${#TEST_TMP_ARGS[@]}"
}

# Parse a fixed lane that accepts no arguments other than --test-tmp.
ruviform_test_tmp_parse_fixed() {
  ruviform_test_tmp_parse "$@"
  if [ "${#TEST_TMP_ARGS[@]}" -ne 0 ]; then
    printf 'unexpected lane argument: %s\n' "${TEST_TMP_ARGS[0]}" >&2
    exit 2
  fi
}
