#!/bin/sh
# Copies the libraries the AppImage carries for systems that lack them
# (libxkbcommon-x11 and what it needs) into a folder. Runs in the same
# AlmaLinux 8 container as the build, so the copies need no newer glibc
# than the programs do. make-appimage.sh puts them in usr/lib.
# Usage: sh tools/appimage-libs.sh <out folder>
set -e
out=$1
[ -n "$out" ] || { echo "usage: $0 <out folder>" >&2; exit 2; }
dnf install -y -q libxkbcommon-x11
mkdir -p "$out"
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
  cp -L "/usr/lib64/$lib" "$out/"
done
ls -l "$out"
