#!/usr/bin/env bash
# Prints the Android versionCode for a SprkNotes version, for example:
#   0.2.0-alpha.17 -> 200017     0.2.0-beta.2 -> 200202     0.2.0 -> 200900     1.4.12 -> 10412900
# Android installs an APK over an older one only when its versionCode is higher, and Tauri would
# otherwise ignore the "-alpha.N" part, so every alpha would look identical. The code is
# major*10,000,000 + minor*100,000 + patch*1,000 + stage, where stage is the alpha number (1-99),
# 200 plus the beta number, or 900 for the stable release. Stays below Android's 2,100,000,000 limit
# up to major 209.
set -euo pipefail
v="${1:?usage: android-version-code.sh <version, no leading v>}"
v="${v#v}"
if [[ ! "$v" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)(-(alpha|beta)\.([0-9]+))?$ ]]; then
  echo "android-version-code: '$v' is not X.Y.Z or X.Y.Z-alpha.N / -beta.N" >&2; exit 2
fi
maj=${BASH_REMATCH[1]}; min=${BASH_REMATCH[2]}; pat=${BASH_REMATCH[3]}; chan=${BASH_REMATCH[5]:-}; n=${BASH_REMATCH[6]:-0}
case "$chan" in
  alpha) stage=$n ;;
  beta)  stage=$((200 + n)) ;;
  *)     stage=900 ;;
esac
if [ "$min" -gt 99 ] || [ "$pat" -gt 99 ] || { [ "$chan" = alpha ] && { [ "$n" -lt 1 ] || [ "$n" -gt 99 ]; }; } || { [ "$chan" = beta ] && [ "$n" -gt 99 ]; }; then
  echo "android-version-code: '$v' is outside the supported range (minor and patch up to 99, pre-release numbers up to 99)" >&2; exit 2
fi
echo $((maj * 10000000 + min * 100000 + pat * 1000 + stage))
