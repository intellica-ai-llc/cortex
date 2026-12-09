#!/usr/bin/env bash
# Checkpoint 1 cleanup. Run from the repo root on a new branch. Safe to re-run.
set -euo pipefail
[ -f Cargo.toml ] && [ -d crates/cortex-cli ] || { echo "Run from the cortex repo root"; exit 1; }
mkdir -p experimental/crates experimental/scaffold docs/archive
move() { if [ -e "$1" ]; then git mv "$1" "$2"; fi; }
for d in crates/*/; do
  n=$(basename "$d")
  case "$n" in
    cortex-core|cortex-gateway|cortex-provenance|cortex-security|cortex-integration|cortex-cli) ;;
    *) move "crates/$n" "experimental/crates/$n" ;;
  esac
done
for f in lfab-core lfab-sleep; do move "$f" "experimental/$f"; done
for f in batch_*.sh phase_*.sh; do move "$f" "experimental/scaffold/$f"; done
for f in CORTEX_ARC42.md CORTEX_ARCHITECTURE.md CORTEX_PROJECT_PLAN.md SCAFFOLD_PLAN.md; do move "$f" "docs/archive/$f"; done
git rm -r -q --cached --ignore-unmatch target check.log
echo "Done. Next: cargo build && git add -A && git status"
