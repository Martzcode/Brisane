#!/usr/bin/env bash
# Prints the next version, YYYY.MM.N (UTC date). N restarts at 1 each month.
# Numbers are not zero-padded because Cargo requires valid SemVer (no leading zeros).
set -euo pipefail
current=$(grep -m1 '^version = ' Cargo.toml | cut -d'"' -f2)
prefix="$(date -u +%Y).$(date -u +%-m)"
if [[ "$current" =~ ^${prefix//./\\.}\.([0-9]+)$ ]]; then
  echo "$prefix.$(( BASH_REMATCH[1] + 1 ))"
else
  echo "$prefix.1"
fi
