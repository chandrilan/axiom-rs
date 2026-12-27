#!/usr/bin/env bash
# Whether a release or a night needs the scenarios with real programs again (V-373).
# Prints again=false if they passed for a commit whose program is the same,
# apart from the cockpit, the unit tests and the version number.
set -euo pipefail
repo=${GITHUB_REPOSITORY:?}
same() {
  git cat-file -e "$1^{commit}" 2>/dev/null || return 1
  # The version stands alone on its line; another crate also changes its checksum.
  [ -z "$(git diff -I '^version = "' "$1" HEAD -- src Cargo.toml Cargo.lock rust-toolchain.toml \
    scripts/real-tests.sh scripts/upgrade-test.sh scripts/pi-tests.sh scripts/test-lib.sh \
    .github/workflows/real-tests.yml \
    ':!src/web' ':!src/web.rs' ':!src/**/tests.rs')" ]
}
runs=$(gh api "repos/$repo/actions/workflows/real-tests.yml/runs?status=success&branch=main&per_page=20" --jq '.workflow_runs[].head_sha')
for sha in $runs; do
  if same "$sha"; then
    echo "The scenarios passed for $sha, the program is the same." >&2
    echo "again=false"
    exit 0
  fi
done
echo "again=true"
