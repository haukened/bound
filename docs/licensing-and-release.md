# Licensing and release

Status: the license and CLA are in effect; the release details are a draft

## License

Bound is AGPL-3.0 ([LICENSE](../LICENSE)), with no additional permissions.

## App Store

Section 10 of the AGPL forbids "further restrictions" on recipients. [Apple's minimum terms](https://www.apple.com/legal/internet-services/itunes/dev/minterms/) require a non-transferable license limited to the user's own Apple devices. The Free Software Foundation has argued that [these conflict](https://lwn.net/Articles/396535/). We know of no court ruling.

The AGPL doesn't bind copyright owners distributing their own work. The project owner can therefore publish Bound in the App Store, using their own code and code licensed to them through the CLA.

Anyone can still use, change, share, self-host and build Bound, including for their own iPhone. Publishing it in the App Store needs the owner's permission.

**Decision (2026-12-28):** don't grant a general app store permission. One can be added later, but can't be withdrawn from versions people already have. If the owner stops maintaining Bound, they can transfer the role or add the permission.

## Versions

Bound uses [semantic versioning](https://semver.org). The relay and the Apple apps have separate versions and tags, such as `relay-v0.1.0` and `apple-v0.1.0`. Before 1.0, a new minor version may break compatibility, and its release notes say so.

The protocol has its own whole-number version. Each release states which protocol versions it supports, and that decides whether an app and a relay work together.

## Contributions

Contributors accept a [contributor license agreement](../CLA.md) (CLA) on their first pull request. [CONTRIBUTING.md](../CONTRIBUTING.md) explains it.

The text is adapted from the [Apache Individual CLA](https://www.apache.org/licenses/contributor-agreements.html), with two deliberate changes:

- **Only the project owner receives the broad copyright license.** Apache's version also grants it to everyone who receives the software, which would let people use contributed code outside the AGPL.
- **The project owner commits to keeping accepted contributions open source.**

The CLA is essential: without it, one outside contribution could prevent App Store releases. The Developer Certificate of Origin wouldn't grant the rights needed.

The CLA is in effect from version 1.0. No contribution is merged until its author has accepted the current version, through the bot or by the comment described in CONTRIBUTING.md.

**CLA Assistant setup:**

1. Publish the exact text of [CLA.md](../CLA.md) for the bot.
2. Install the app for this repository only, and test it with a second account.
3. Require its check on `main`.

Until then, the maintainer checks for the acceptance comment before merging. A legal review of the CLA and the App Store approach is still recommended.

Changing the CLA later means asking contributors to accept the new version.

## Dependencies

- Licenses must be compatible with AGPL-3.0. Anything included in the iPhone or Mac apps must also be allowed in the App Store, so GPL and AGPL libraries owned by others are ruled out there.
- Lock files are committed. CI checks licenses and known vulnerabilities.
- Cryptography comes from CryptoKit and established Rust libraries. No custom primitives.

## Distribution for v0.1

| Component | Channel |
|---|---|
| iOS app | TestFlight, then App Store |
| macOS app | Signed and notarized download; App Store undecided |
| Relay | Signed container image with a software bill of materials |

Apple distribution requires a paid developer account, app privacy details, and answers about encryption export rules. Signing keys are never stored in the repository.

Every release has a changelog, checksums and the matching source tag. The protocol version is stated, and the relay supports the current and previous versions once version 2 exists.

## Name

The brief notes other products using "Bound", with no trademark clearance. Check before public TestFlight, because changing the bundle ID later means a new app. The protocol label `bound/v1` would stay even if the product name changed.
