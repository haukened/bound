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

## Distribution

| Component | Channel |
|---|---|
| iOS app | TestFlight, then App Store |
| macOS app | Signed and notarized download, for Apple silicon; App Store undecided |
| Relay | Signed container image with a software bill of materials. [How to verify it](running-a-relay.md#use-a-released-image) |

Apple distribution requires a paid developer account, app privacy details, and answers about encryption export rules. Signing keys are never stored in the repository.

Every release has a changelog, checksums and the matching source tag. The protocol version is stated, and the relay supports the current and previous versions once version 2 exists.

### Releasing the relay

Set the version in `Cargo.toml`, merge it, and push a tag such as `relay-v0.1.0`. The [Relay release](../.github/workflows/relay-release.yml) workflow builds, checks, signs and publishes `ghcr.io/haukened/bound-relay`. If anything fails, that version doesn't appear. Tags ending in `-amd64`, `-arm64` or `-unsigned` are steps on the way, not releases.

On GitHub, once:

- [ ] Let only the owner create `relay-v*` and `apple-v*` tags, with a tag ruleset. Whoever can push such a tag can release.
- [ ] After the first release, check that the package `bound-relay` is public, because others can't pull it otherwise.

### Releasing the apps

[`apps/apple/release.sh`](../apps/apple/README.md#release) does it, on a Mac. Building and uploading are separate commands.

### Before the first app release

The owner does this once.

In [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources):

- [ ] App group `group.us.hauken.bound`
- [ ] App ID `us.hauken.bound`, for the iPhone and Mac apps, with App Groups set to that group
- [ ] App ID `us.hauken.bound.share`, for the share sheet, with the same App Groups setting
- [ ] A **Developer ID Application** certificate, in the keychain of the Mac that builds. Only the Account Holder can [create one](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)
- [ ] A **Developer ID** profile for `us.hauken.bound` with that certificate, named `Bound Mac`. Download it on the Mac that builds and put it in `~/Library/Developer/Xcode/UserData/Provisioning Profiles`
- [ ] The iPhone and the Mac under Devices. *Unconfirmed:* Xcode needs one of each to sign the archives

In [App Store Connect](https://appstoreconnect.apple.com):

- [ ] Any agreements that wait for acceptance
- [ ] A **team** API key with the **Admin** role, under Users and Access, Integrations. [Individual keys](https://developer.apple.com/documentation/appstoreconnectapi/creating-api-keys-for-app-store-connect-api) can't notarize or make profiles. *Unconfirmed:* developers [report](https://developer.apple.com/forums/thread/698117) that lesser roles can't sign for the App Store. The file downloads only once. Keep its name, and keep it outside the repository
- [ ] An app record for iOS with the bundle ID `us.hauken.bound`. Its Apple ID, a number under App Information, is `BOUND_APP_ID`
- [ ] The [encryption questions](#encryption-export-rules)
- [ ] App privacy: "Data Not Collected", and the address of a privacy policy
- [ ] In TestFlight, a group of testers. A public link needs Apple's beta review first

Tried with a real account on 2026-12-29: with an Admin key, Xcode makes the iPhone app's certificate and profiles by itself. For the Mac app, Apple refuses to sign in the cloud with an API key, so `release.sh` uses the certificate and the profile above.

### Mac updates

From v0.2, the Mac app updates itself with [Sparkle](https://sparkle-project.org/documentation/).

| Item | Place |
|---|---|
| The app, notarized | The GitHub release for its tag |
| The list of versions, `appcast.xml` | A GitHub release named `mac-updates`, which never moves. "Latest release" wouldn't do, because it skips pre-releases and the relay's releases are in the same repository |
| The key that signs both | The keychain of the Mac that releases, and a backup. Never GitHub |

- The app refuses an update or a list without a valid signature. Updates also have to be signed with the same Developer ID.
- Bound asks once a day, and sends nothing about the owner or the Mac. GitHub sees the IP address and the time. With "Update automatically" off, it asks only when told to.
- Test versions are marked `beta` in the list. Only Macs that already run a test version are offered them.
- **If the signing key is lost,** Sparkle accepts a new one only in an update that's still signed with the same Developer ID. *Unconfirmed* together with a signed list, so keep the backup.
- **If the place has to change,** one last version at the old place names the new one.

### App privacy

Apple [counts data as collected](https://developer.apple.com/app-store/app-privacy-details/) if the publisher or its partners can read it later. Bound sends nothing to its publisher. Files go to the owner's devices, or encrypted to a relay that the owner chose. The privacy manifests in the apps say the same. This has to be answered again before the publisher's relay is offered to others, and before push is released, because that relay then has push tokens.

### Encryption export rules

This is a draft, not legal advice. The owner answers Apple's questions and is responsible for them.

- `ITSAppUsesNonExemptEncryption` is **false** in the app. That doesn't mean it has no encryption, but that Apple [needs no documents](https://developer.apple.com/documentation/security/complying-with-encryption-export-regulations) for it. Bound has its own copies of AES-GCM, HPKE, P-256 and TLS 1.3, and CPace. On 2026-12-29 the owner declared standard algorithms besides Apple's, and no availability in France. App Store Connect then asked for no documents. **Answer the questions again before offering the app in France or changing its encryption.**
- For standard algorithms outside Apple's systems, Apple [asks for](https://developer.apple.com/help/app-store-connect/reference/app-information/export-compliance-documentation-for-encryption/) a French declaration, and only if the app is offered in France. Until there is one, France stays out of the app's availability.
- For proprietary algorithms that no standards body has accepted, Apple also asks for a US classification (CCATS). CPace is still [a draft](https://datatracker.ietf.org/doc/draft-irtf-cfrg-cpace/), but it's published and not proprietary. US rules call cryptography [non-standard](https://www.ecfr.gov/current/title-15/part-772/section-772.1) if it's "proprietary or unpublished", which includes protocols that no standards body has approved "and have not otherwise been published". By that reading CPace isn't. Apple's form says "proprietary or not accepted as standard", which can be read more strictly.
- US rules leave out published source code, but want an email first if it has "non-standard cryptography" ([15 CFR 742.15(b)](https://www.ecfr.gov/current/title-15/part-742/section-742.15)). The same reading applies to this repository.
- If documents are needed later, Apple gives a code once it approves them. Set the value above to true then, and add the code to `apps/apple/Config/Info.plist` as `ITSEncryptionExportComplianceCode`. Without it, Apple refuses the upload.
- *Unconfirmed:* whether the owner has to send the US government a yearly self-classification report. Apple mentions it for apps like this. The rules leave out published source code.

## Name

The brief notes other products using "Bound", with no trademark clearance. Check before public TestFlight, because changing the bundle ID later means a new app. The protocol label `bound/v1` would stay even if the product name changed.
