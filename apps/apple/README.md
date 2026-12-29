# Bound for iPhone and Mac

SwiftUI apps for iOS 26 and macOS 26, on top of the shared Rust core.

```sh
./build-core.sh        # builds the core and its Swift bindings into Generated/
open Bound.xcodeproj   # schemes: Bound (iPhone) and BoundMac
```

Run `build-core.sh` again whenever something in `crates/` changes. Use `build-core.sh release` before archiving.

| Folder | Contents |
|---|---|
| `Shared/Core` | Keys, keychain, storage and app state |
| `Network` | Finding other devices, talking to the relay, and carrying bytes. Also used by the tests |
| `Shared/Views` | Bound's look, and the screens both apps use |
| `iPhone`, `Mac` | What differs |
| `Sending` | Choosing and sending files, for the iPhone app and its share sheet |
| `Share` | The share sheet |
| `UITests` | Tests that drive the iPhone app in the simulator. The test itself is the second device, on the real network |
| `MacTests` | Tests that run inside the Mac app and receive files, without a network |
| `Testing` | The second device that both kinds of tests use |

- Debug builds read `BOUND_PROFILE`. Each value has its own data and keychain items, so tests and several copies on one computer stay apart.
- The Mac app's debug build has its own bundle ID. macOS decides about local network access by bundle ID, for apps in the simulator too. With a shared ID, the iPhone app in the simulator finds nothing while macOS waits for an answer about the Mac app.
- The relay test needs a relay on this computer. `./with-relay.sh xcodebuild … test` builds one, runs it during the tests and tells them where it is. Without it, that test is skipped. Debug builds read its address from `BOUND_TEST_RELAY`.
- The simulator can't enforce Face ID or the passcode on Secure Enclave keys, so only the app asks there. The same goes for debug builds with a `BOUND_PROFILE`, because nobody is there while tests run.
- The iPhone app and its share sheet share data through an app group and a keychain group. Both names are in `Config/iPhone.entitlements`.
- With `BOUND_PROFILE`, the Mac saves files in its own temporary folder instead of Downloads.
- An unsigned Mac debug build uses the login keychain, because the device-only one needs a signing team.
