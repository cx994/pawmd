#!/bin/zsh
# An App Store build of PawMD for iOS (docs/mobile/USER-CHECKLIST.md): makes the Xcode project
# from project.yml, archives the Release configuration (the service at api.pawmd.md, no desktop
# secret built in) and, with EXPORT=1, exports the .ipa for App Store Connect.
#
#   packaging/ios/archive.sh                 # signed archive: Xcode signed in to the team's account
#   SIGN=0 packaging/ios/archive.sh          # unsigned archive, to check the build alone
#   EXPORT=1 packaging/ios/archive.sh        # then the .ipa in dist/ios-<version>/
#   UPLOAD=1 EXPORT=1 packaging/ios/archive.sh   # and straight to App Store Connect
#
# The build number is the commit count of HEAD (always grows on one branch); BUILD=<n> overrides.
set -e
here=${0:a:h}
cd $here/../..
command -v xcodegen >/dev/null || { echo "xcodegen is missing: brew install xcodegen" >&2; exit 1 }
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
build=${BUILD:-$(git rev-list --count HEAD)}
out=dist/ios-$version
mkdir -p $out
(cd $here && xcodegen generate --quiet)
archive=$out/PawMD-$version-$build.xcarchive
rm -rf $archive
sign=(); [[ ${SIGN:-1} == 0 ]] && sign=(CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY=)
prov=(); [[ ${SIGN:-1} != 0 ]] && prov=(-allowProvisioningUpdates)
xcodebuild archive -project $here/PawMD.xcodeproj -scheme PawMD -configuration Release \
  -destination 'generic/platform=iOS' -archivePath $archive $prov \
  CURRENT_PROJECT_VERSION=$build MARKETING_VERSION=$version $sign | tee $out/archive.log | grep -E '^\*\*|error:|warning: .*(Info|entitle|sign)' || true
[[ -d $archive/Products/Applications/PawMD.app ]] || { echo "archive failed: see $out/archive.log" >&2; exit 1 }
app=$archive/Products/Applications/PawMD.app
echo "archived $archive ($(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' $app/Info.plist) ($(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' $app/Info.plist)))"
if [[ ${EXPORT:-0} == 1 ]]; then
  opts=$out/ExportOptions.plist
  cp $here/ExportOptions.plist $opts
  [[ ${UPLOAD:-0} == 1 ]] && /usr/libexec/PlistBuddy -c "Add :destination string upload" $opts
  xcodebuild -exportArchive -archivePath $archive -exportOptionsPlist $opts -exportPath $out -allowProvisioningUpdates
  echo "exported to $out"
fi
