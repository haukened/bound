# Bound for iPhone and Mac

SwiftUI apps for iOS 26 and macOS 26, on top of the shared Rust core.

```sh
./build-core.sh        # builds the core and its Swift bindings into Generated/
open Bound.xcodeproj   # schemes: Bound (iPhone) and BoundMac
```

Run `build-core.sh` again whenever something in `crates/` changes. Use `build-core.sh release` before archiving by hand.

| Folder | Contents |
|---|---|
| `Shared/Core` | Keys, keychain, storage and app state |
| `Network` | Finding other devices, talking to the relay, and carrying bytes. Also used by the tests |
| `Shared/Views` | Bound's look, and the screens both apps use |
| `iPhone`, `Mac` | What differs |
| `Sending` | Choosing files, for the iPhone app and its share sheet |
| `Share` | The iPhone's share sheet. It never receives: its inbox says so |
| `Notice` | Asks the relay what a push is about, before iOS shows it. It has little memory, so it gets only a few files from `Shared` and `iPhone`, which the project lists one by one. It never saves files or destroys keys |
| `ShareMac` | Bound in the Mac's Share menu. It has no keys, and only passes files to the app |
| `UITests` | Tests that drive the iPhone app in the simulator. The test itself is the second device, on the real network |
| `MacTests` | Tests that run inside the Mac app, and send and receive files without a network |
| `Testing` | The second device that both kinds of tests use |

- Debug builds read `BOUND_PROFILE`. Each value has its own data and keychain items, so tests and several copies on one computer stay apart.
- The Mac app's debug build has its own bundle ID. macOS decides about local network access by bundle ID, for apps in the simulator too. With a shared ID, the iPhone app in the simulator finds nothing while macOS waits for an answer about the Mac app.
- Some tests need relays on this computer. `./with-relay.sh xcodebuild … test` builds one, runs it twice during the tests, for the owner and for another person, and tells them where. Without it, those tests are skipped. Debug builds read the addresses from `BOUND_TEST_RELAY` and `BOUND_TEST_THEIR_RELAY`.
- `./test-apps.sh` runs every test of both apps at the same time, the iPhone's on four simulators, as CI does. To check one change, name what it affects instead: `./with-relay.sh xcodebuild … -only-testing:BoundMacTests/PeopleTests test`.
- In a simulator, devices that are being added only find each other in the same simulator. Codes to type have two public digits, so several tests at once would otherwise meet each other's devices.
- With `BOUND_PROFILE`, the iPhone app has no animations, because tests would wait for each to end.
- `BOUND_TEST_SCAN` is the text of a code that the camera pretends to see once, in debug builds only. The simulator has no camera.
- Three more settings are for tests of receiving, in debug builds only: `BOUND_TEST_CELLULAR` pretends that there's only a cellular network, `BOUND_TEST_FREE` says how many bytes are free, and `BOUND_TEST_STOP` stops Bound right after it saved a file, before it can write that down.
- The simulator can't enforce Face ID or the passcode on Secure Enclave keys, so only the app asks there. The same goes for debug builds with a `BOUND_PROFILE`, because nobody is there while tests run.
- The iPhone app, its share sheet and its notifications share data through an app group and a keychain group. Both names are in `Config/iPhone.entitlements` and `Config/iPhone-Extension.entitlements`. Only the app has push.
- Debug builds give relays no push token. With `BOUND_TEST_PUSH`, they give its text instead, to see how a relay answers. For a push in the simulator, `with-relay.sh` passes on what a test leaves in the folder `PUSHES`. By hand: `xcrun simctl push <simulator> us.hauken.bound file.apns`, with the content that [the protocol](../../docs/protocol.md#push) describes.
- A simulator shows a push as it comes and never starts the `Notice` extension. So with `BOUND_TEST_NOTICE`, a debug build of the app does the extension's work for a push with the transfer ID in it and words of its own that mustn't show, and shows the result as a notification of its own a few seconds later. Release builds of the app leave that code out.
- iOS gives extensions no environment, and none to the app when it starts that itself. So debug builds note their settings in the app group, and use that note for 10 minutes.
- With `BOUND_PROFILE`, the Mac saves files in its own temporary folder instead of Downloads.
- An unsigned Mac debug build uses the login keychain, because the device-only one needs a signing team. Release builds have the entitlement for it in `Config/Mac-Release.entitlements`. Otherwise that file is the same as `Config/Mac.entitlements`, so change both.
- `Config/Mac-Info.plist` is `Config/Info.plist` plus what only the Mac app has, such as the settings for updates and the files that the Dock icon takes. Change both.
- Only the Mac app contains [Sparkle](https://sparkle-project.org), which Xcode downloads at the version in `Package.resolved`. `Mac/UpdateRules.swift` decides when an update may be installed. Debug builds never look for updates.
- Each `PrivacyInfo.xcprivacy` tells Apple which [sensitive system functions](https://developer.apple.com/documentation/bundleresources/describing-use-of-required-reason-api) the code uses, and why. Update it when that changes.

## Release

[Set up Apple's side](../../docs/licensing-and-release.md#before-the-first-app-release) and [the key for updates](../../docs/licensing-and-release.md#the-key-for-updates) first. Then change `MARKETING_VERSION` in the project (it's there twice) and run these on that commit in `main`:

```sh
./release.sh                                 # explains the settings it needs
./release.sh build-iphone
export BOUND_TAG=apple-v0.3.0                # or apple-v0.3.0-beta.1 for a test version
./release.sh build-mac
git tag $BOUND_TAG
./release.sh upload-iphone                   # to TestFlight
./release.sh notarize-mac                    # makes Release/mac/Bound-0.3.0-mac.zip
./release.sh list-mac                        # signs it, and adds it to the list of versions
git push origin $BOUND_TAG
BOUND_NOTES=notes.md ./release.sh publish-mac
```

The build commands upload no app. **`publish-mac` can't be taken back:** Macs with Bound install that version by themselves within a day. If it's broken, publish a higher one. It needs `gh` with write access to this repository. If it stops halfway, run it again.

The build number is the number of commits, so it goes up by itself. Apple refuses one it already has, and so does `list-mac`. A public version therefore needs at least one commit more than its last test version. The very first version needs `BOUND_NEW_LIST=yes` for `list-mac`, because there's no list yet.

A test version is built as one, so `build-mac` has to know the tag. Building again is the only way to turn a test version into a public one.
