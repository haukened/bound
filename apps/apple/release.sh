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
repository=haukened/bound
# Where Xcode puts Sparkle and its tools. The lock file pins both.
packages=$out/packages
sparkle=$packages/artifacts/sparkle/Sparkle/bin

usage() {
  cat <<'END'
Usage: ./release.sh <command>

  build-iphone    Archives and signs the iPhone app for App Store Connect
  build-mac       Archives and signs the Mac app with Developer ID
  upload-iphone   Uploads what build-iphone made to TestFlight
  notarize-mac    Uploads what build-mac made to Apple's notary service, and makes the download
  list-mac        Signs the download and adds it to the list of versions, and checks both. Uploads nothing
  publish-mac     Puts the download and the list on GitHub. From then on, Macs install it

The build commands upload no app. They do let Xcode create certificates, App IDs and profiles in
your developer account. The others need a tag such as apple-v0.2.0 on the commit that was built.

Set these first:
  BOUND_TEAM_ID       The developer team
  BOUND_API_KEY       Path to the App Store Connect key, AuthKey_<ID>.p8, outside this repository
  BOUND_API_ISSUER    The key's issuer ID
  BOUND_APP_ID        The app's Apple ID, a number. Only for upload-iphone
  BOUND_BUILD         The build number, if the number of commits doesn't suit
  BOUND_TAG           The tag that the Mac app is built for, such as apple-v0.2.0, or apple-v0.2.0-beta.1
                      for a test version. Only for build-mac
  BOUND_NOTES         A file that says what changed. Only for publish-mac
  BOUND_NEW_LIST      Set it to yes for the very first version, when GitHub has no list yet. Only for list-mac
  BOUND_UPDATES_KEY   A file with the key that signs updates, if it isn't in the keychain. Only for list-mac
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

# archive_and_export <iphone|mac> <scheme> <platform> <method> [build settings]
archive_and_export() {
  local place=$out/$1 options
  rm -rf "$place"
  mkdir -p "$place"
  ./build-core.sh release
  local access=(-allowProvisioningUpdates -authenticationKeyPath "$key" -authenticationKeyID "$key_id" -authenticationKeyIssuerID "$BOUND_API_ISSUER")
  xcodebuild -quiet -project Bound.xcodeproj -scheme "$2" -configuration Release -destination "generic/platform=$3" \
    -archivePath "$place/Bound.xcarchive" "${access[@]}" \
    -clonedSourcePackagesDirPath "$packages" -onlyUsePackageVersionsFromResolvedFile \
    DEVELOPMENT_TEAM="$BOUND_TEAM_ID" CURRENT_PROJECT_VERSION="$BOUND_BUILD" "${@:5}" archive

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

# has_mac_profile <name>: whether Xcode has that profile, and it hasn't expired.
has_mac_profile() {
  local file
  for file in "$profiles"/*.provisionprofile; do
    [ -f "$file" ] && security cms -D -i "$file" > "$work/profile.plist" 2>/dev/null || continue
    [ "$(plist "$work/profile.plist" Name)" = "$1" ] || continue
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
  # Given a file name, codesign would add to the file, and this would read the previous app's rights.
  codesign --display --entitlements - --xml "$1" > "$entitlements" 2>/dev/null
  # Without this group the app can't save its keys. A profile must allow it.
  [ "$(plist "$entitlements" keychain-access-groups.0)" = "$BOUND_TEAM_ID.$bundle" ] || fail "$1 lacks its keychain group"
  # Only builds for testing on a developer's device let a debugger in.
  if grep -q 'get-task-allow' "$entitlements"; then
    [ "$(plist "$entitlements" 'get-task-allow' 2>/dev/null || plist "$entitlements" 'com\.apple\.security\.get-task-allow')" = false ] || fail "$1 allows debugging"
  fi
}

# A test version's tag ends in -beta.1 and so on. Only test versions are offered others.
read_tag() {
  case "$1" in
    "apple-v$version") is_test=NO ;;
    "apple-v$version-beta."[1-9]*) is_test=YES ;;
    *) fail "The tag should be apple-v$version, or apple-v$version-beta.1 for a test version" ;;
  esac
}

updates_key() {
  [[ $1 =~ ^[A-Za-z0-9+/]{43}=$ ]] || fail "The app has no public key for updates yet. docs/licensing-and-release.md says how to make it"
}

# check_updates <app>: whether it can update itself, and Xcode signed all of Sparkle for it.
check_updates() {
  local info=$1/Contents/Info.plist framework=$1/Contents/Frameworks/Sparkle.framework/Versions/B part
  updates_key "$(plist "$info" SUPublicEDKey)"
  [ "$(plist "$info" SUFeedURL)" = "https://github.com/$repository/releases/download/mac-updates/appcast.xml" ] || fail "The app looks for updates in the wrong place"
  [ "$(plist "$info" SURequireSignedFeed)" = true ] && [ "$(plist "$info" SUVerifyUpdateBeforeExtraction)" = true ] || fail "The app doesn't check signatures"
  [ "$(plist "$info" BoundIsTestVersion)" = "$is_test" ] || fail "The app doesn't know whether it's a test version"
  # Still there from check_bundle.
  grep -q "$bundle-spks" "$work/entitlements.plist" && grep -q "$bundle-spki" "$work/entitlements.plist" || fail "The app can't talk to Sparkle's installer"
  for part in XPCServices/Installer.xpc XPCServices/Downloader.xpc Autoupdate Updater.app .; do
    codesign --verify --strict "$framework/$part"
    codesign --display --verbose=2 "$framework/$part" 2> "$work/signature"
    grep -q '^Authority=Developer ID Application: ' "$work/signature" && grep -q "^TeamIdentifier=$BOUND_TEAM_ID$" "$work/signature" \
      || fail "Sparkle's $part isn't signed with your Developer ID"
    [ "$part" = . ] || grep -q 'flags=.*runtime' "$work/signature" || fail "Sparkle's $part lacks the hardened runtime"
    # With the app's own entitlements, as --deep would give them, the installer would be stuck in a sandbox.
    codesign --display --entitlements - --xml "$framework/$part" > "$work/inner.plist" 2>/dev/null
    ! grep -qE 'app-sandbox|get-task-allow' "$work/inner.plist" || fail "Sparkle's $part has the wrong entitlements"
  done
}

# get_list <address> <file>: downloads the list of versions that Macs see now. Returns 1 if there's none.
get_list() {
  local status
  status=$(curl --silent --show-error --location --max-time 60 --output "$2" --write-out '%{http_code}' "$1") || fail "Can't download the list of versions"
  case "$status" in 200) ;; 404) return 1 ;; *) fail "Can't download the list of versions: $status" ;; esac
}

# Reads what notarize-mac made: the app, its key and the addresses that it uses.
notarized() {
  recall mac to-notarize.zip
  download=Bound-$version-mac.zip
  [ -f "$out/mac/notarized" ] && [ "$(shasum -a 256 "$out/mac/$download" | cut -d' ' -f1)" = "$(cat "$out/mac/notarized")" ] || fail "Run notarize-mac first"
  ditto -x -k "$out/mac/$download" "$work/app"
  info=$work/app/Bound.app/Contents/Info.plist
  public=$(plist "$info" SUPublicEDKey)
  updates_key "$public"
  list=$(plist "$info" SUFeedURL)
  # Next to the list, in the release for this tag.
  address=${list%/mac-updates/appcast.xml}/$tag/$download
  channel=; [ "$is_test" = NO ] || channel=beta
}
check_list() { xcrun swift check-update.swift "$public" "$@"; }

# The Mac app's share extension passes files on to the app, so it has no keys and needs no profile.
check_mac_share() {
  local share=$1/Contents/PlugIns/BoundShareMac.appex entitlements=$work/share.plist
  codesign --verify --strict "$share"
  [ "$(plist "$share/Contents/Info.plist" CFBundleIdentifier)" = "$bundle.share-mac" ] || fail "$share has the wrong bundle ID"
  [ "$(plist "$share/Contents/Info.plist" CFBundleVersion)" = "$BOUND_BUILD" ] || fail "$share has the wrong build number"
  [ -f "$share/Contents/Resources/PrivacyInfo.xcprivacy" ] || fail "$share has no privacy manifest"
  codesign --display --verbose=2 "$share" 2> "$work/signature"
  grep -q '^Authority=Developer ID Application: ' "$work/signature" && grep -q "^TeamIdentifier=$BOUND_TEAM_ID$" "$work/signature" \
    || fail "$share isn't signed with your Developer ID"
  grep -q 'flags=.*runtime' "$work/signature" || fail "$share lacks the hardened runtime"
  codesign --display --entitlements "$entitlements" --xml "$share" 2>/dev/null
  [ "$(plist "$entitlements" 'com\.apple\.security\.app-sandbox')" = true ] || fail "$share isn't in a sandbox, so macOS wouldn't run it"
  ! grep -q -e keychain-access-groups -e get-task-allow "$entitlements" || fail "$share may do more than it should"
}

# Remembers what was built, for the commands that send it out.
remember() {
  printf 'commit=%s\nversion=%s\nbuild=%s\nsum=%s\ntag=%s\n' "$(git -C "$root" rev-parse HEAD)" "$version" "$BOUND_BUILD" "$(shasum -a 256 "$out/$1/$2" | cut -d' ' -f1)" "${BOUND_TAG:-}" > "$out/$1/built"
  echo "Built $version ($BOUND_BUILD): $out/$1/$2"
}

# recall <iphone|mac> <file>: stops unless the file is what was built, from a tagged commit.
recall() {
  local built=$out/$1/built sum wanted
  [ -f "$built" ] || fail "Run build-$1 first"
  commit=$(sed -n 's/^commit=//p' "$built")
  version=$(sed -n 's/^version=//p' "$built")
  BOUND_BUILD=$(sed -n 's/^build=//p' "$built")
  sum=$(sed -n 's/^sum=//p' "$built")
  wanted=$(sed -n 's/^tag=//p' "$built")
  [ "$(shasum -a 256 "$out/$1/$2" | cut -d' ' -f1)" = "$sum" ] || fail "$2 changed since it was built"
  if [ "$1" = mac ]; then
    # The app itself knows which kind it is, so another tag won't do.
    tag=$wanted
    read_tag "$tag"
    [ "$(git -C "$root" rev-parse --quiet --verify "refs/tags/$tag^{commit}")" = "$commit" ] || fail "Tag the commit that was built first: git tag $tag $commit"
    return
  fi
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
    # Relays send pushes for apps from TestFlight and the App Store, never for development builds.
    [ "$(plist "$work/entitlements.plist" aps-environment 2>/dev/null)" = production ] || fail "$app can't get notifications from a relay. Turn on Push Notifications for $bundle, see docs/licensing-and-release.md"
    for extension in share notice; do
      case $extension in share) place=$app/PlugIns/BoundShare.appex ;; notice) place=$app/PlugIns/BoundNotice.appex ;; esac
      check_bundle "$place" "$place/Info.plist" "$place" "$bundle.$extension"
      # Without the group it can't reach the app's data.
      [ "$(plist "$work/entitlements.plist" 'com\.apple\.security\.application-groups.0' 2>/dev/null)" = "group.$bundle" ] || fail "$place lacks the app group"
      ! grep -q aps-environment "$work/entitlements.plist" || fail "$place may do more than it should"
    done
    # The app and its extensions share the core, so nothing starts without it.
    codesign --verify --strict "$app/Frameworks/BoundCore.framework"
    for program in "$app/Bound" "$app/PlugIns/BoundShare.appex/BoundShare" "$app/PlugIns/BoundNotice.appex/BoundNotice"; do
      otool -L "$program" | grep -q '@rpath/BoundCore.framework/BoundCore' || fail "$program doesn't use the shared core"
    done
    ! plist "$app/Info.plist" SUFeedURL >/dev/null 2>&1 && [ ! -e "$app/Frameworks/Sparkle.framework" ] || fail "The iPhone app must not update itself"
    remember iphone export/Bound.ipa
    ;;

  build-mac)
    credentials
    build_settings
    needs BOUND_TAG
    read_tag "$BOUND_TAG"
    # Before the long build.
    while read -r public; do updates_key "$public"; done < <(sed -n 's/.*BOUND_UPDATE_KEY = "\(.*\)";/\1/p' Bound.xcodeproj/project.pbxproj)
    security find-identity -v -p codesigning | grep -q "Developer ID Application: .*($BOUND_TEAM_ID)" \
      || fail "This Mac's keychain has no Developer ID Application certificate for your team"
    has_mac_profile "$mac_profile" || fail "Xcode has no valid profile named $mac_profile for your team. docs/licensing-and-release.md says how to make it"
    archive_and_export mac BoundMac macOS developer-id BOUND_TEST_VERSION="$is_test"
    app=$out/mac/export/Bound.app
    check_bundle "$app" "$app/Contents/Info.plist" "$app/Contents/Resources" "$bundle"
    check_updates "$app"
    [ -f "$app/Contents/embedded.provisionprofile" ] || fail "The app has no profile, so it couldn't save its keys"
    codesign --display --verbose=2 "$app" 2> "$work/signature"
    grep -q '^Authority=Developer ID Application: ' "$work/signature" || fail "The app isn't signed with Developer ID"
    check_mac_share "$app"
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
    cut -d' ' -f1 "$out/mac/$download.sha256" > "$out/mac/notarized"
    echo "Ready for list-mac: $out/mac/$download"
    ;;

  list-mac)
    notarized
    [ -x "$sparkle/generate_appcast" ] || fail "Sparkle's tools are missing. Run build-mac first"
    signer=(--account bound)
    if [ -n "${BOUND_UPDATES_KEY:-}" ]; then signer=(--ed-key-file "$BOUND_UPDATES_KEY"); fi
    mkdir "$work/list"
    before=0
    rm -f "$out/mac/appcast.xml" "$out/mac/appcast-before.xml"
    if get_list "$list" "$work/list/appcast.xml"; then
      # Otherwise a list that someone changed on GitHub would get a signature here.
      check_list "$work/list/appcast.xml"
      cp "$work/list/appcast.xml" "$work/before.xml"
      before=$(grep -c '<sparkle:version>' "$work/before.xml" || true)
      while read -r build; do
        [ "$BOUND_BUILD" -gt "$build" ] || fail "The list already has build $build, so Macs with it wouldn't install $BOUND_BUILD"
      done < <(sed -n 's/.*<sparkle:version>\(.*\)<\/sparkle:version>.*/\1/p' "$work/before.xml")
    else
      rm -f "$work/list/appcast.xml"
      [ "${BOUND_NEW_LIST:-}" = yes ] || fail "GitHub has no list of versions. If this is the first version, set BOUND_NEW_LIST=yes"
    fi
    cp "$out/mac/$download" "$work/list/"
    "$sparkle/generate_appcast" "${signer[@]}" ${channel:+--channel "$channel"} --download-url-prefix "${address%"$download"}" \
      --maximum-versions 0 --maximum-deltas 0 "$work/list"
    check_list "$work/list/appcast.xml" "$BOUND_BUILD" "$out/mac/$download" "$address" "$channel"
    [ "$(grep -c '<sparkle:version>' "$work/list/appcast.xml")" = $((before + 1)) ] || fail "The new list lacks older versions"
    [ ! -f "$work/before.xml" ] || cp "$work/before.xml" "$out/mac/appcast-before.xml"
    cp "$work/list/appcast.xml" "$out/mac/appcast.xml"
    echo "Ready for publish-mac: $version ($BOUND_BUILD), ${channel:-public}"
    ;;

  publish-mac)
    needs BOUND_NOTES
    [ -s "$BOUND_NOTES" ] || fail "BOUND_NOTES should be a file that says what changed"
    notarized
    [ -f "$out/mac/appcast.xml" ] || fail "Run list-mac first"
    check_list "$out/mac/appcast.xml" "$BOUND_BUILD" "$out/mac/$download" "$address" "$channel"
    # If there's none, publishing may have stopped halfway, and the new list has all of the old one.
    if get_list "$list" "$work/now.xml"; then
      ! cmp -s "$work/now.xml" "$out/mac/appcast.xml" || { echo "Already published"; exit; }
      cmp -s "$work/now.xml" "$out/mac/appcast-before.xml" || fail "The list on GitHub changed meanwhile. Run list-mac again"
    fi
    api=repos/$repository
    uploads=https://uploads.github.com/$api/releases
    [ "$(gh api "$api/commits/$tag" --jq .sha)" = "$commit" ] || fail "Push the tag $tag first"

    # Hidden until it's complete. If the list failed last time, the version is already there.
    if ! gh api "$api/releases/tags/$tag" --silent 2>/dev/null; then
      prerelease=false; [ -z "$channel" ] || prerelease=true
      release=$(gh api "$api/releases" -f tag_name="$tag" -f name="Bound ${tag#apple-v} for Mac" -F body="@$BOUND_NOTES" \
        -F draft=true -F prerelease=$prerelease --jq .id)
      if ! gh api "$uploads/$release/assets?name=$download" -H 'Content-Type: application/zip' --input "$out/mac/$download" --silent \
        || ! gh api "$uploads/$release/assets?name=$download.sha256" -H 'Content-Type: text/plain' --input "$out/mac/$download.sha256" --silent; then
        gh api -X DELETE "$api/releases/$release" --silent || true
        fail "The download wasn't uploaded. Nothing is public"
      fi
      gh api -X PATCH "$api/releases/$release" -F draft=false --silent
    fi
    # Macs must find the download before the list names it.
    curl --silent --show-error --fail --location --retry 5 --retry-all-errors --output "$work/$download" "$address"
    cmp "$work/$download" "$out/mac/$download" || fail "GitHub has another $download for $tag"

    # A release of its own that never moves. It isn't one that people should see as the latest.
    lists=$(gh api "$api/releases/tags/mac-updates" --jq .id 2>/dev/null) || lists=$(gh api "$api/releases" -f tag_name=mac-updates \
      -f name="List of Mac versions" -f body="Bound for Mac reads this list to update itself." -F prerelease=true -f make_latest=false --jq .id)
    assets=$(gh api "$api/releases/$lists/assets" --jq '.[] | "\(.id) \(.name)"')
    # Uploaded under another name first, so that the list is only missing for a moment.
    while read -r id name; do [ "$name" != appcast-new.xml ] || gh api -X DELETE "$api/releases/assets/$id" --silent; done <<< "$assets"
    new=$(gh api "$uploads/$lists/assets?name=appcast-new.xml" -H 'Content-Type: application/xml' --input "$out/mac/appcast.xml" --jq .id)
    while read -r id name; do [ "$name" != appcast.xml ] || gh api -X DELETE "$api/releases/assets/$id" --silent; done <<< "$assets"
    gh api -X PATCH "$api/releases/assets/$new" -f name=appcast.xml --silent
    # GitHub can go on showing the old one for some minutes.
    for wait in 0 5 15 30 60 120 120; do
      sleep $wait
      if get_list "$list" "$work/now.xml" && cmp -s "$work/now.xml" "$out/mac/appcast.xml"; then
        echo "Published $version ($BOUND_BUILD). Macs find it within a day"
        exit
      fi
    done
    fail "GitHub doesn't show the new list yet. Compare $list with $out/mac/appcast.xml"
    ;;

  *) usage >&2; exit 2 ;;
esac
