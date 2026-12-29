# E9: Release quality

## E9-01 Install signed apps
**As a** user **I want** ready-to-install apps **so that** I never need to compile anything.

M4 · Size M · Depends on: E4-03 · Spec: [distribution](../licensing-and-release.md#distribution-for-v01)

- Given the TestFlight link, then the iPhone app installs and works with a release relay.
- Given the Mac download, then it's signed and notarized and opens without a security override.
- Given a tampered Mac download, then macOS refuses to open it.

## E9-02 Verify the relay image
**As an** operator **I want** a signed image **so that** I know what I'm running.

M4 · Size S · Depends on: E7-01 · Spec: [distribution](../licensing-and-release.md#distribution-for-v01)

- Given a release, then the documented command verifies its signature and links it to the source tag.
- Given a modified image, then verification fails.

## E9-03 Use Bound with assistive technology
**As a** person using assistive technology **I want** every flow accessible **so that** I can use Bound independently.

M4 · Size M · Depends on: E1-06, E2-05, E5-02 · Spec: [accessibility](../ux.md#accessibility)

- Given VoiceOver, then setup, sending, receiving, removal and recovery can all be completed.
- Given the largest text size, then no text or control is cut off.
- Given a state shown by colour, then it also has text.

## E9-04 Share protocol test vectors
**As a** developer **I want** fixed test cases **so that** every implementation agrees.

M1 · Size M · Depends on: none · Spec: [compatibility](../protocol.md#compatibility)

- Given the vectors, then the core, the Swift code and the relay all pass in CI.
- Given invalid signatures, truncated files, reordered chunks or unknown versions, then every implementation rejects them.

## E9-05 Prove the relay can't read files
**As a** user **I want** the privacy claim tested **so that** I needn't take it on trust.

M4 · Size M · Depends on: E4-06, E7-04 · Spec: [threat model](../threat-model.md)

- Given files with known marker names and contents have been sent, then a scan of the relay's volume, database and logs finds none of them.
- Given a marker is planted deliberately, then the scan finds it, which proves that the test works.
- Given the full relay volume, then no key that opens a transfer is present.

## E9-06 Complete a security review
**As a** user **I want** independent review **so that** mistakes are found before release.

M4 · Size L · Depends on: E1-06, E3-05, E4-06, E8-03, E9-05 · Spec: [before a public release](../threat-model.md#before-a-public-release)

- Given the review, then every critical and high finding is fixed and checked again before public release.
- Given an accepted lower finding, then it's listed in the known limits.
- Given no reviewer outside the project has looked at it, then the release is labelled experimental.

## E9-07 Keep the core free of I/O and storage replaceable
**As a** developer **I want** the build to enforce the architecture **so that** rules stay testable and storage can be replaced.

M1 · Size M · Depends on: none · Spec: [allowed dependencies](../architecture.md#allowed-dependencies), [storage](../architecture.md#storage)

- Given a change that breaks the dependency table, then CI fails and names the crate.
- Given file, socket or clock access added to the domain, wire or application crates, then CI fails.
- Given the in-memory and SQLite versions of a port, then both pass its contract tests.
- Given a deliberately faulty adapter that saves state without its effects, then the contract tests fail.

## E9-08 Share a debug log with a bug report
**As a** user with a problem **I want** to record a debug log and attach it to a GitHub issue **so that** someone can find the cause.

M4 · Size M · Depends on: E3-02, E4-03 · Spec: [settings](../ux.md#main-screens-iphone), [relay logging rules](../relay.md#logging)

- Given Settings, then "Debug logging" is off by default, and turning it on records more detail until I turn it off or 24 hours pass.
- Given a recorded log, when I choose **Share log**, then I see its full text before anything leaves the device, and Bound never sends it by itself.
- Given GitHub issues are public, then the log never contains filenames, file contents, device or person names, keys, secrets, codes, recovery words, relay addresses or network addresses. Devices and transfers appear as short labels that are different in each log.
- Given a test with marked names, addresses, codes and secrets, then none of them appear in a debug log.
- Given a log, then it includes the app and system versions, is limited to 5 MB, and is deleted 7 days after recording ends.
