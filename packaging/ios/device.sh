#!/bin/zsh
# Build PawMD.md for an iPhone or iPad connected to this Mac, sign it for
# development, install it and launch it (docs/design/mobile.md). Not a
# release path: no Xcode project, release unless PROFILE=debug.
#
#   [PAWMD_CLOUD_API=https://staging.api.pawmd.md] packaging/ios/device.sh [device]   # default: api.pawmd.md
#
# The device is a UDID (default: the one paired device that is not a
# simulator). It needs Developer Mode on, and a team provisioning profile
# that lists it: Xcode makes one when signed in to the team's account and
# asked to build for the device once (Xcode › Settings › Accounts, then any
# app run on the device with automatic signing). Console output goes to $LOG
# (default: target/ios-device/console.log).
set -e
cd "$(git rev-parse --show-toplevel)"
bundle_id=com.pawmd.app
dev=${1:-$(xcrun devicectl list devices 2>/dev/null | grep -v simulated | grep -iE 'paired|connected' | grep -oE '[0-9A-F]{8}-[0-9A-F]{16}' | head -1)}
[[ -n $dev ]] || { echo "no paired device: connect it, trust this Mac and turn Developer Mode on" >&2; exit 1 }
profile=${PROFILE:-release}
flag=(); [[ $profile == release ]] && flag=(--release)
out=target/ios-device/$profile
mkdir -p $out

# The newest development profile that lists the device and covers the app.
prov=""
for f in ~/Library/Developer/Xcode/UserData/Provisioning\ Profiles/*.mobileprovision(Nom) ~/Library/MobileDevice/Provisioning\ Profiles/*.mobileprovision(Nom); do
  security cms -D -i "$f" > $out/profile.plist 2>/dev/null || continue
  grep -q "$dev" $out/profile.plist || continue
  app_id=$(/usr/libexec/PlistBuddy -c "Print :Entitlements:application-identifier" $out/profile.plist 2>/dev/null)
  [[ $app_id == *.$bundle_id || $app_id == *.\* ]] && { prov=$f; break }
done
[[ -n $prov ]] || { echo "no provisioning profile lists $dev: build any app for it once from Xcode with the team's account" >&2; exit 1 }
team=$(/usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.developer.team-identifier" $out/profile.plist)
# The team's development identity (its certificate's OU is the team).
ident=""
for h in ${(f)"$(security find-identity -v -p codesigning | grep 'Apple Development' | awk '{print $2}')"}; do
  security find-certificate -a -Z -p -c "Apple Development" | awk -v h=$h '/SHA-1 hash:/ {keep = ($3 == h)} keep' | sed -n '/BEGIN/,/END/p' | openssl x509 -noout -subject 2>/dev/null | grep -q "OU *= *$team" && { ident=$h; break }
done
[[ -n $ident ]] || { echo "no Apple Development identity for team $team in the keychain" >&2; exit 1 }

# A development build on api.pawmd.md, like the App Store's (hand testing runs on production);
# PAWMD_CLOUD_API=https://staging.api.pawmd.md for the service's own smoke tests. Google sign-in uses the iOS client when Config/Base.xcconfig names
# one; until then (development builds only) the desktop client's secret is built in from
# PAWMD_GOOGLE_DESKTOP_SECRET, else the maintainer's keychain.
export PAWMD_CLOUD_API=${PAWMD_CLOUD_API:-https://api.pawmd.md}
xc() { sed -n "s/^$1 *= *//p" packaging/ios/Config/Base.xcconfig | head -1 }
gid=$(xc GOOGLE_IOS_CLIENT_ID)
if [[ -z $gid && -z $PAWMD_GOOGLE_DESKTOP_SECRET ]]; then
  PAWMD_GOOGLE_DESKTOP_SECRET=$(security find-generic-password -s quiet-google-desktop-secret -w 2>/dev/null || true)
  [[ -n $PAWMD_GOOGLE_DESKTOP_SECRET ]] && export PAWMD_GOOGLE_DESKTOP_SECRET
fi
[[ -n $gid ]] && unset PAWMD_GOOGLE_DESKTOP_SECRET
# Only the app: the workspace's quiet CLI embeds QuickJS, which has no iOS bindings.
IPHONEOS_DEPLOYMENT_TARGET=17.0 nice -n 10 cargo build -p pawmd --target aarch64-apple-ios $flag
app=$out/PawMD.md.app
rm -rf $app && mkdir -p $app
cp target/aarch64-apple-ios/$profile/pawmd $app/pawmd
sed -e "s/\$(MARKETING_VERSION)/$(xc MARKETING_VERSION)/" -e "s/\$(CURRENT_PROJECT_VERSION)/${BUILD:-1}/" -e "s/\$(GOOGLE_IOS_CLIENT_ID)/$gid/" packaging/ios/Info.plist > $app/Info.plist
cp packaging/ios/PrivacyInfo.xcprivacy $app/
packaging/ios/icons.sh $app
# The launch screen's colour (Assets.car; the icons stay icons.sh's PNGs here).
xcrun actool packaging/ios/Assets.xcassets --compile $app --platform iphoneos --minimum-deployment-target 17.0 --target-device iphone --target-device ipad --output-partial-info-plist $out/assets.plist >/dev/null
cp "$prov" $app/embedded.mobileprovision
cat > $out/entitlements.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>application-identifier</key><string>$team.$bundle_id</string>
  <key>com.apple.developer.team-identifier</key><string>$team</string>
  <key>get-task-allow</key><true/>
  <key>keychain-access-groups</key><array><string>$team.$bundle_id</string></array>
</dict></plist>
EOF
codesign --force --sign $ident --entitlements $out/entitlements.plist $app
xcrun devicectl device install app --device $dev $app
log=${LOG:-target/ios-device/console.log}
xcrun devicectl device process launch --device $dev --terminate-existing --console $bundle_id > $log 2>&1 &
echo "launched on $dev; console in $log"
