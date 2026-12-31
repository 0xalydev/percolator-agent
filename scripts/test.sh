#!/usr/bin/env bash
# Run the desk against Percolator's compiled Core on LiteSVM.
# Needs a checkout of aeyakovenko/percolator-lean at the pinned commit with build/percolator.so in it:
# PERCOLATOR_LEAN=/path/to/percolator-lean bash scripts/test.sh
# Without PERCOLATOR_LEAN the checkout is made in ./percolator-lean and Core is built there (long).
set -euo pipefail
cd "$(dirname "$0")/.."
PIN=e0653a79
CORE_SHA=1c5840cd5428aad17eadea6dc330c897bf655125bdcfa628acbbe32855333eca

if [ -z "${PERCOLATOR_LEAN:-}" ]; then
  PERCOLATOR_LEAN="$PWD/percolator-lean"
  if [ ! -d "$PERCOLATOR_LEAN/.git" ]; then
    git clone https://github.com/aeyakovenko/percolator-lean "$PERCOLATOR_LEAN"
  fi
  git -C "$PERCOLATOR_LEAN" checkout -q "$PIN"
  if [ ! -f "$PERCOLATOR_LEAN/build/percolator.so" ]; then
    (cd "$PERCOLATOR_LEAN" && lake build Percolator.Core.Program && lake build lean-svm:lean-svm && mkdir -p build &&
      LEAN_PATH=".lake/packages/lean-svm/.lake/build/lib/lean:.lake/build/lib/lean" \
        .lake/packages/lean-svm/.lake/build/bin/lean-svm build Percolator.Core.Program Percolator.Core.program \
        -o build/percolator.so --certify)
  fi
fi
export PERCOLATOR_LEAN

echo "$CORE_SHA  $PERCOLATOR_LEAN/build/percolator.so" | sha256sum -c
(cd build && sha256sum -c SHA256SUMS)
(cd agent && cargo test)
(cd svm-tests && cargo test --release -- --nocapture)
