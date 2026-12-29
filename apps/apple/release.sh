#!/bin/bash
# Builds, checks and sends out the apps. Run it without arguments for how.
# docs/licensing-and-release.md lists what must exist at Apple first.
set -euo pipefail
cd "$(dirname "$0")"
root=$(cd ../.. && pwd -P)
out=$PWD/Release
bundle=us.hauken.bound
# The Developer ID profile for the Mac app. The owner makes it once, under this name.
mac_profile="Bound Mac"
profiles="$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"

usage() {
  cat <<'END'
Usage: ./release.sh <command>

  build-iphone    Archives and signs the iPhone app for App Store Connect
  build-mac       Archives and signs the Mac app with Developer ID
  upload-iphone   Uploads what build-iphone made to TestFlight
  notarize-mac    Uploads what build-mac made to Apple's notary service, and makes the download

The build commands upload no app. They do let Xcode create certificates, App IDs and profiles in
your developer account. The other two need a tag such as apple-v0.1.0 on the commit that was built.

Set these first:
  BOUND_TEAM_ID       The developer team
  BOUND_API_KEY       Path to the App Store Connect key, AuthKey_<ID>.p8, outside this repository
  BOUND_API_ISSUER    The key's issuer ID
  BOUND_APP_ID        The app's Apple ID, a number. Only for upload-iphone
  BOUND_BUILD         The build number, if the number of commits doesn't suit
END
}
fail() { echo "$1" >&2; exit 1; }
needs() { local name; for name in "$@"; do [ -n "${!name:-}" ] || fail "Set $name"; done; }

# Reads the settings. The key itself is only ever read by Apple's tools.
credentials() {
  needs BOUND_TEAM_ID BOUND_API_KEY BOUND_API_ISSUER
  [[ $BOUND_TEAM_ID =~ ^[A-Z0-9]{10}$ ]] || fail "BOUND_TEAM_ID should be 10 letters and digits"
  [ -f "$BOUND_API_KEY" ] || fail "BOUND_API_KEY should be the path of a file"
  key_folder=$(cd "$(dirname "$BOUND_API_KEY")" && pwd -P)
  local file
  file=$(basename "$BOUND_API_KEY")
  [[ $file =~ ^AuthKey_([A-Za-z0-9]+)\.p8$ ]] || fail "The key's file should have the name Apple gave it, AuthKey_<ID>.p8"
  key_id=${BASH_REMATCH[1]}
  key=$key_folder/$file
  [ ! -L "$key" ] || fail "BOUND_API_KEY should be the file itself, not a link"
  case "$key_folder/" in "$root"/*) fail "Keep the key outside the repository" ;; esac
}

build_settings() {
  [ -z "$(git -C "$root" status --porcelain)" ] || fail "Commit or remove your changes first, so that the build matches its source"
  version=$(sed -n 's/.*MARKETING_VERSION = \(.*\);/\1/p' Bound.xcodeproj/project.pbxproj | sort -u)
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "The project should have one MARKETING_VERSION, such as 0.1.0"
  if [ -z "${BOUND_BUILD:-}" ]; then
    [ "$(git -C "$root" rev-parse --is-shallow-repository)" = false ] || fail "This clone lacks the history that build numbers come from. Set BOUND_BUILD"
    BOUND_BUILD=$(git -C "$root" rev-list --count HEAD)
  fi
  [[ $BOUND_BUILD =~ ^[1-9][0-9]*$ ]] || fail "BOUND_BUILD should be a whole number"
}

plist() { plutil -extract "$2" raw -o - "$1"; }

# archive_and_export <iphone|mac> <scheme> <platform> <method>
archive_and_export() {
  local place=$out/$1 options
  rm -rf "$place"
  mkdir -p "$place"
  ./build-core.sh release
  local access=(-allowProvisioningUpdates -authenticationKeyPath "$key" -authenticationKeyID "$key_id" -authenticationKeyIssuerID "$BOUND_API_ISSUER")
  xcodebuild -quiet -project Bound.xcodeproj -scheme "$2" -configuration Release -destination "generic/platform=$3" \
    -archivePath "$place/Bound.xcarchive" "${access[@]}" \
    DEVELOPMENT_TEAM="$BOUND_TEAM_ID" CURRENT_PROJECT_VERSION="$BOUND_BUILD" archive

  options=$place/export-options.plist
  plutil -create xml1 "$options"
  plutil -insert method -string "$4" "$options"
  plutil -insert destination -string export "$options"
  if [ "$1" = mac ]; then
    # With an API key, automatic signing asks Apple to sign with Developer ID, which it refuses.
    plutil -insert signingStyle -string manual "$options"
    plutil -insert signingCertificate -string "Developer ID Application" "$options"
    plutil -insert provisioningProfiles -json "{\"$bundle\": \"$mac_profile\"}" "$options"
  else
    plutil -insert signingStyle -string automatic "$options"
  fi
  plutil -insert teamID -string "$BOUND_TEAM_ID" "$options"
  if [ "$1" = iphone ]; then plutil -insert manageAppVersionAndBuildNumber -bool NO "$options"; fi
  xcodebuild -quiet -exportArchive -archivePath "$place/Bound.xcarchive" -exportPath "$place/export" \
    -exportOptionsPlist "$options" "${access[@]}"
}

# Whether Xcode has the Mac app's profile, and it hasn't expired.
has_mac_profile() {
  local file
  for file in "$profiles"/*.provisionprofile; do
    [ -f "$file" ] && security cms -D -i "$file" > "$work/profile.plist" 2>/dev/null || continue
    [ "$(plist "$work/profile.plist" Name)" = "$mac_profile" ] || continue
    [ "$(plist "$work/profile.plist" TeamIdentifier.0)" = "$BOUND_TEAM_ID" ] || continue
    [[ $(plist "$work/profile.plist" ExpirationDate) > $(date -u +%Y-%m-%dT%H:%M:%SZ) ]] && return
  done
  return 1
}

# check_bundle <app or extension> <Info.plist> <folder with resources> <bundle ID>
check_bundle() {
  codesign --verify --strict "$1"
  [ "$(plist "$2" CFBundleIdentifier)" = "$4" ] || fail "$1 has the wrong bundle ID"
  [ "$(plist "$2" CFBundleShortVersionString)" = "$version" ] || fail "$1 has the wrong version"
  [ "$(plist "$2" CFBundleVersion)" = "$BOUND_BUILD" ] || fail "$1 has the wrong build number"
  [ -f "$3/PrivacyInfo.xcprivacy" ] || fail "$1 has no privacy manifest"
  local entitlements=$work/entitlements.plist
  codesign --display --entitlements "$entitlements" --xml "$1" 2>/dev/null
  # Without this group the app can't save its keys. A profile must allow it.
  [ "$(plist "$entitlements" keychain-access-groups.0)" = "$BOUND_TEAM_ID.$bundle" ] || fail "$1 lacks its keychain group"
  # Only builds for testing on a developer's device let a debugger in.
  if grep -q 'get-task-allow' "$entitlements"; then
    [ "$(plist "$entitlements" 'get-task-allow' 2>/dev/null || plist "$entitlements" 'com\.apple\.security\.get-task-allow')" = false ] || fail "$1 allows debugging"
  fi
}

# Remembers what was built, for the commands that send it out.
remember() {
  printf 'commit=%s\nversion=%s\nbuild=%s\nsum=%s\n' "$(git -C "$root" rev-parse HEAD)" "$version" "$BOUND_BUILD" "$(shasum -a 256 "$out/$1/$2" | cut -d' ' -f1)" > "$out/$1/built"
  echo "Built $version ($BOUND_BUILD): $out/$1/$2"
}

# recall <iphone|mac> <file>: stops unless the file is what was built, from a tagged commit.
recall() {
  local built=$out/$1/built commit sum tag
  [ -f "$built" ] || fail "Run build-$1 first"
  commit=$(sed -n 's/^commit=//p' "$built")
  version=$(sed -n 's/^version=//p' "$built")
  BOUND_BUILD=$(sed -n 's/^build=//p' "$built")
  sum=$(sed -n 's/^sum=//p' "$built")
  [ "$(shasum -a 256 "$out/$1/$2" | cut -d' ' -f1)" = "$sum" ] || fail "$2 changed since it was built"
  for tag in $(git -C "$root" tag --points-at "$commit"); do
    case "$tag" in "apple-v$version" | "apple-v$version-"*) return ;; esac
  done
  fail "Tag the commit that was built first, for example: git tag apple-v$version $commit"
}

[ $# = 1 ] || { usage >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

case "$1" in
  build-iphone)
    credentials
    build_settings
    archive_and_export iphone Bound iOS app-store-connect
    ditto -x -k "$out/iphone/export/Bound.ipa" "$work/ipa"
    app=$work/ipa/Payload/Bound.app
    check_bundle "$app" "$app/Info.plist" "$app" "$bundle"
    share=$app/PlugIns/BoundShare.appex
    check_bundle "$share" "$share/Info.plist" "$share" "$bundle.share"
    remember iphone export/Bound.ipa
    ;;

  build-mac)
    credentials
    build_settings
    # Before the long build.
    security find-identity -v -p codesigning | grep -q "Developer ID Application: .*($BOUND_TEAM_ID)" \
      || fail "This Mac's keychain has no Developer ID Application certificate for your team"
    has_mac_profile || fail "Xcode has no valid profile named $mac_profile for your team. docs/licensing-and-release.md says how to make it"
    archive_and_export mac BoundMac macOS developer-id
    app=$out/mac/export/Bound.app
    check_bundle "$app" "$app/Contents/Info.plist" "$app/Contents/Resources" "$bundle"
    [ -f "$app/Contents/embedded.provisionprofile" ] || fail "The app has no profile, so it couldn't save its keys"
    codesign --display --verbose=2 "$app" 2> "$work/signature"
    grep -q '^Authority=Developer ID Application: ' "$work/signature" || fail "The app isn't signed with Developer ID"
    ditto -c -k --keepParent "$app" "$out/mac/to-notarize.zip"
    remember mac to-notarize.zip
    ;;

  upload-iphone)
    credentials
    needs BOUND_APP_ID
    recall iphone export/Bound.ipa
    # altool finds the key by its ID in this folder.
    API_PRIVATE_KEYS_DIR=$key_folder xcrun altool --upload-package "$out/iphone/export/Bound.ipa" --platform ios \
      --apple-id "$BOUND_APP_ID" --bundle-id "$bundle" --bundle-version "$BOUND_BUILD" --bundle-short-version-string "$version" \
      --api-key "$key_id" --api-issuer "$BOUND_API_ISSUER"
    ;;

  notarize-mac)
    credentials
    recall mac to-notarize.zip
    access=(--key "$key" --key-id "$key_id" --issuer "$BOUND_API_ISSUER")
    status=0
    xcrun notarytool submit "$out/mac/to-notarize.zip" "${access[@]}" --wait --output-format json > "$work/answer.json" || status=$?
    if [ $status != 0 ] || [ "$(plist "$work/answer.json" status)" != Accepted ]; then
      cat "$work/answer.json" >&2
      if id=$(plist "$work/answer.json" id 2>/dev/null); then xcrun notarytool log "$id" "${access[@]}" >&2 || true; fi
      fail "Apple didn't notarize the app"
    fi
    # The app from the archive that was sent, so that nothing else can slip in.
    ditto -x -k "$out/mac/to-notarize.zip" "$work/app"
    app=$work/app/Bound.app
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    codesign --verify --deep --strict "$app"
    spctl --assess --type execute --verbose=2 "$app"
    download=Bound-$version-mac.zip
    ditto -c -k --keepParent "$app" "$out/mac/$download"
    (cd "$out/mac" && shasum -a 256 "$download" | tee "$download.sha256")
    echo "Ready to publish: $out/mac/$download"
    ;;

  *) usage >&2; exit 2 ;;
esac
