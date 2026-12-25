#!/usr/bin/env bash
# Installs the system packages needed to build Brisane on Debian and Ubuntu.
set -euo pipefail

sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  build-essential cmake clang pkg-config python3 \
  libssl-dev libfontconfig1-dev libfreetype-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libgl1-mesa-dev libegl1-mesa-dev libgles2-mesa-dev libgbm-dev \
  libdbus-1-dev libudev-dev libharfbuzz-dev
