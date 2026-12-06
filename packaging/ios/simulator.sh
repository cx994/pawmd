#!/bin/zsh
# Build PawMD for the iOS simulator, install it on a booted simulator and
# launch it (docs/design/mobile.md). Not a release path: no Xcode project,
# ad-hoc signed, debug unless PROFILE=release.
#
#   [PAWMD_CLOUD_API=https://staging.api.pawmd.md] packaging/ios/simulator.sh [device]   # default: api.pawmd.md
#
# The device is a simulator name or UDID (default: the booted one). Console
# output goes to $LOG (default: target/ios/console.log).
#
# Cloud sync (docs/design/cloud-sync.md): PAWMD_CLOUD_API at build time is the
# service the app talks to (a phone app can't be given it at launch). The
# Google desktop client's secret is built in from PAWMD_GOOGLE_DESKTOP_SECRET,
# else read from the maintainer's keychain (`quiet-google-desktop-secret`).
# PAWMD_CLOUD_TEST_SECRET / PAWMD_CLOUD_TEST_EMAIL go to the app at launch for
# the service's test sign-in (staging only); PAWMD_HOME likewise.
set -e
cd "$(git rev-parse --show-toplevel)"
dev=${1:-booted}
profile=${PROFILE:-debug}
flag=(); [[ $profile == release ]] && flag=(--release)
# The iOS client (Config/Base.xcconfig) needs no secret: the desktop one is built in only while it is empty.
if [[ -n $(sed -n "s/^GOOGLE_IOS_CLIENT_ID *= *//p" packaging/ios/Config/Base.xcconfig) ]]; then
  unset PAWMD_GOOGLE_DESKTOP_SECRET
elif [[ -z $PAWMD_GOOGLE_DESKTOP_SECRET ]]; then
  PAWMD_GOOGLE_DESKTOP_SECRET=$(security find-generic-password -s quiet-google-desktop-secret -w 2>/dev/null || true)
  [[ -n $PAWMD_GOOGLE_DESKTOP_SECRET ]] && export PAWMD_GOOGLE_DESKTOP_SECRET
fi
# Only the app: the workspace's quiet CLI embeds QuickJS, which has no iOS bindings.
IPHONEOS_DEPLOYMENT_TARGET=17.0 nice -n 10 cargo build -p pawmd --target aarch64-apple-ios-sim $flag
app=target/ios/$profile/PawMD.app
rm -rf target/ios/$profile/PawMD.md.app
mkdir -p $app
cp target/aarch64-apple-ios-sim/$profile/pawmd $app/pawmd
# Info.plist's build variables, as device.sh fills them (an unfilled $(GOOGLE_IOS_CLIENT_ID) read as a client id).
xc() { sed -n "s/^$1 *= *//p" packaging/ios/Config/Base.xcconfig | head -1 }
sed -e "s/\$(MARKETING_VERSION)/$(xc MARKETING_VERSION)/" -e "s/\$(CURRENT_PROJECT_VERSION)/${BUILD:-1}/" -e "s/\$(GOOGLE_IOS_CLIENT_ID)/$(xc GOOGLE_IOS_CLIENT_ID)/" packaging/ios/Info.plist > $app/Info.plist
cp packaging/ios/PrivacyInfo.xcprivacy $app/
packaging/ios/icons.sh $app
codesign --force --sign - $app
xcrun simctl install $dev $app
log=${LOG:-target/ios/console.log}
mkdir -p ${log:h}
# simctl passes SIMCTL_CHILD_* to the app; an empty variable would name nothing.
for v in PAWMD_HOME PAWMD_CLOUD_TEST_SECRET PAWMD_CLOUD_TEST_EMAIL PAWMD_CLOUD_FAKE PAWMD_CLOUD_TRACE PAWMD_LANG; do
  [[ -n ${(P)v} ]] && export SIMCTL_CHILD_$v=${(P)v}
done
SIMCTL_CHILD_RUST_BACKTRACE=1 xcrun simctl launch --console-pty --terminate-running-process $dev com.pawmd.app > $log 2>&1 &
echo "launched; console in $log"
