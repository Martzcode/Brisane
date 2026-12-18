#!/usr/bin/env bash
# Usage: set-version.sh <version>
# Writes the version into Cargo.toml (package) and Cargo.lock (brisane entry).
# Idempotent; portable (no sed -i) so it runs on Linux, macOS and Windows runners.
set -euo pipefail
version="$1"
[[ "$version" =~ ^[0-9]{4}\.[0-9]{1,2}\.[0-9]+$ ]] || { echo "bad version: $version" >&2; exit 1; }

awk -v v="$version" '!done && /^version = "/ { print "version = \"" v "\""; done=1; next } { print }' \
  Cargo.toml > Cargo.toml.tmp && mv Cargo.toml.tmp Cargo.toml

awk -v v="$version" '
  /^name = "brisane"$/ { hit=1 }
  hit && /^version = "/ { print "version = \"" v "\""; hit=0; next }
  { print }' Cargo.lock > Cargo.lock.tmp && mv Cargo.lock.tmp Cargo.lock
