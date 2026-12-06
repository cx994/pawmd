#!/bin/zsh
# A test copy of a Quiet bundle that the perf harness can inject qperf.dylib into:
#   mkbundle.sh <skeleton.app> <out.app> <tag> [binary]
# <skeleton.app> is a shipped bundle (Info.plist, icon, CLI); [binary] replaces its quiet_md
# (a dist build of another tag). The copy gets its own bundle id (com.s1dashu.quietmd.perf-<tag>,
# so it shares no defaults or Launch Services entry with an installed Quiet) and an ad-hoc
# signature without the hardened runtime (which would refuse DYLD_INSERT_LIBRARIES).
# The code itself is unchanged; the binary's sha256 is printed for the record.
set -euo pipefail
skel=$1 out=$2 tag=$3 bin=${4:-}
rm -rf "$out"
ditto "$skel" "$out"
[[ -n $bin ]] && cp "$bin" "$out/Contents/MacOS/quiet_md"
plist="$out/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set CFBundleIdentifier com.s1dashu.quietmd.perf-$tag" -c "Set CFBundleName Quiet perf $tag" "$plist"
/usr/libexec/PlistBuddy -c "Set CFBundleDisplayName Quiet perf $tag" "$plist" 2>/dev/null || true
codesign --force --deep --sign - "$out" 2>/dev/null
xattr -cr "$out"
shasum -a 256 "$out/Contents/MacOS/quiet_md"
