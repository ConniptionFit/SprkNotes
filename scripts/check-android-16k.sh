#!/usr/bin/env bash
# Checks that every native library in an Android APK (or in a folder of .so files) is built for 16 KB
# memory pages, which current Pixel phones and Android 15+ can use. A library whose LOAD segments are
# aligned to less than 16 KB (0x4000) fails to load on such a phone, so this stops a release.
#   scripts/check-android-16k.sh app-release.apk
#   scripts/check-android-16k.sh path/to/jniLibs/arm64-v8a
set -euo pipefail
src="${1:?usage: check-android-16k.sh <apk | folder of .so files>}"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
if [ -d "$src" ]; then dir="$src"; else unzip -q -o "$src" 'lib/arm64-v8a/*.so' -d "$tmp"; dir="$tmp/lib/arm64-v8a"; fi
bad=0; n=0
for so in "$dir"/*.so; do
  [ -e "$so" ] || { echo "check-android-16k: no .so files in $src" >&2; exit 1; }
  n=$((n + 1))
  # Smallest alignment among the LOAD segments, as a number.
  align=""
  while read -r a; do a=$((a)); { [ -z "$align" ] || [ "$a" -lt "$align" ]; } && align=$a; done < <(readelf -lW "$so" | awk '$1=="LOAD"{print $NF}')
  if [ "${align:-0}" -ge 16384 ]; then echo "ok    $(basename "$so") align=$align"
  else echo "FAIL  $(basename "$so") align=${align:-none} (needs 16384 or more)"; bad=1; fi
done
[ "$bad" = 0 ] && echo "check-android-16k: $n libraries, all 16 KB aligned" || { echo "check-android-16k: some libraries are not 16 KB aligned" >&2; exit 1; }
