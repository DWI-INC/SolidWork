#!/usr/bin/env bash
# Runs one part of the test suite, so several CI machines can share it.
#   scripts/ci-tests.sh <part> <parts> [cargo options]    e.g. scripts/ci-tests.sh 1 3 --locked
#   LIST=1 scripts/ci-tests.sh <part> <parts>             only print the test programs of the part
# Every file in tests/ belongs to exactly one part; part 1 also runs the unit tests of the library
# and the programs, builds the examples and runs the doc tests. All parts together are `cargo test`.
#
# Link-time optimisation is off here: it does not change what is tested, but each of the more than
# 100 test programs would take minutes to link. The released programs are still built with it.
set -euo pipefail
cd "$(dirname "$0")/.."
part=$1; parts=$2; shift 2
if [ "$part" -lt 1 ] || [ "$part" -gt "$parts" ]; then echo "part $part of $parts does not exist" >&2; exit 2; fi

# the slowest programs first, so they end up in different parts
slow="stresstest cam simulation library_app slicer_advanced volume_helix"
names=""
for n in $slow; do [ -f "tests/$n.rs" ] && names="$names $n"; done
for f in tests/*.rs; do
  n=$(basename "$f" .rs)
  case " $slow " in *" $n "*) ;; *) names="$names $n";; esac
done

i=0; args=()
[ "$part" = 1 ] && args=(--lib --bins --examples)
for n in $names; do
  if [ $((i % parts + 1)) = "$part" ]; then args+=(--test "$n"); [ -n "${LIST:-}" ] && echo "$n"; fi
  i=$((i + 1))
done
[ -n "${LIST:-}" ] && exit 0

export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
status=0
cargo test --release --no-fail-fast "$@" "${args[@]}" || status=$?
if [ "$part" = 1 ]; then cargo test --release "$@" --doc || status=$?; fi
exit $status
