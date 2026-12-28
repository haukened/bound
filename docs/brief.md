# Bound

**Securely bound. Destination bound.**

Product concept · December 28, 2026 · Working name

Bound is an open-source file delivery app for people and small businesses. Choose a trusted device or verified contact from the system share menu. Bound sends the file directly when it can. If the destination is asleep or unreachable, an optional self-hosted relay holds an encrypted copy until delivery or expiry. The sender can disconnect once the relay confirms storage.

## The experience that defines Bound

You're out walking. You take a picture, tap Share → Bound → My Mac, and put your phone away. Your Mac is asleep at home. The phone finishes uploading over cellular and powers off. Later, the Mac wakes, retrieves the photo, verifies it, and saves the original in your chosen folder. By the time you get home, it's there.

No public link, shared cloud folder, or second device waiting for a code. You chose the destination once. Bound handled when and how the file got there.

## Why build it

Bound shares the motivation behind [gone](https://github.com/haukened/gone), a separate project for expiring secret sharing. Carry forward the emphasis on confidentiality, short retention, approachable design, branding, and self-hosting. Add persistent identities, trusted relationships, and mobility. Keep the products independent.

Security should be free. A person running Bound at home and a small business deploying it for staff should get the same security features. Publish ready-to-install clients so using open source never requires compiling a project. Make setup, updates, recovery, and removal part of the product experience.

## People and workflows

| Who | What they need | Proposed behavior |
|---|---|---|
| Individual | Move an original photo, video, or document between personal devices | Pick a named device. Allow automatic saving on explicitly trusted devices. |
| Friends and family | Share media between iPhone and Android without advertising to strangers | Verify each other once. Accept incoming transfers from known contacts with a preview of sender, type, and size. |
| Small business | Receive field photos on an office workstation | Run a branded relay, enroll approved devices, and define allowed delivery directions. |
| Administrator | Remove a lost device without rebuilding every relationship | Revoke its enrollment and block future deliveries. Show outstanding transfers and their status. |

A managed Mac receiving photos from a personal phone is an **administrator-approved** use case. A policy may allow incoming photos and prohibit outgoing files. All transports must honor that policy. If local delivery is prohibited, switching to a relay must never bypass the restriction.

## Product architecture

### Identity and trust

- Give each user a durable identity. Give every device its own key pair and revocable enrollment under that identity. Prefer hardware-backed key protection where supported, including Secure Enclave, Android Keystore, and TPM-backed storage.
- Start with QR pairing between devices in the owner's possession. Show both names and require confirmation. Design recovery and replacement separately from ordinary enrollment.
- Keep trust in a person distinct from permission to deliver to a particular device. Adding a device to a contact's account should never silently broaden access to sensitive transfers.
- Default to known peers. Avoid broadcasting stable personal identifiers or accepting unsolicited transfer prompts. Make discovery temporary during pairing.
- Let recipients choose whether to accept manually or save automatically. Never automatically open or execute received content.

### Delivery paths

| Path | When to use it | What happens |
|---|---|---|
| Direct | A trusted destination is reachable over an allowed local connection | Authenticate both endpoints and transfer directly. Local transfers should work without contacting a hosted service. |
| Store and forward | The destination is unreachable and relay use is authorized | Encrypt for the destination before upload. Store ciphertext temporarily. The recipient retrieves it later, verifies it, saves it, and acknowledges receipt. |
| Local queue | Neither path is available or relay use is disabled | Keep the job on the sender, show the reason, and offer retry or cancellation. The sender must reconnect to finish. |

Start with ordinary local networking. Evaluate Bluetooth Low Energy for nearby discovery and peer-to-peer Wi-Fi for bulk transfers where platforms permit. Treat cross-platform radio interoperability and background execution as prototype questions. Avoid making the product depend on access to Apple's private AirDrop implementation.

### Transfer lifecycle

1. Select the recipient and show the exact destination, file size, and expiry.
2. Check device trust, transfer policy, and available routes.
3. Protect the content and sensitive metadata for the intended destination using reviewed protocols and libraries.
4. Show **Queued locally**, **Sending**, or **Stored on relay**. Only the last of these means the sender can go offline before the recipient connects.
5. The recipient verifies the sender and content, writes the file safely, and acknowledges a successful save. Mark **Delivered** only after that acknowledgment.
6. Delete the relay copy after acknowledged delivery or expiry. Make retries safe so a lost acknowledgment cannot create duplicate files. Surface failures and expired transfers explicitly.

### Trust boundaries

The relay must be able to deliver files without possessing the keys to read them. Minimize retained metadata and document what an operator can still observe, including timing, sizes, and network addresses. Keep filenames and previews out of relay logs. Set storage quotas and enforce expiry even when the recipient never connects.

Expiry limits retention on the service. It cannot erase a downloaded file. Revocation can block future sends, but previously issued ciphertext and keys may still be usable. Specify what cancellation can guarantee before offering it. Treat relay compromise, malicious senders, lost devices, and account recovery as separate security review cases.

## Distribution and sustainability

- **Clients** — Native experiences on iOS, macOS, Android, and Windows. Offer signed releases through appropriate platform channels, native share actions, desktop context menus, and configurable inboxes.
- **Self-hosting** — Publish the relay source, a deployable container, minimal configuration, and instructions for TLS, upgrades, backups, retention, and branding. A local-only installation should need no vendor account.
- **Optional hosting** — Explore a managed relay around $0.99 per month for people who prefer convenience. This is a pricing hypothesis. Model bandwidth, retention, abuse, support, and store fees before committing. Keep security and self-hosted functionality available without a subscription.
- **Implementation proposal** — Start with Swift on Apple platforms. Evaluate Rust for the relay and shared transfer logic. Keep platform key storage and UI native. Document the wire protocol and publish interoperability tests before adding more clients. Language and license choices remain open.

## Competitive landscape

Preliminary findings from the December 2026 discussion. These are points of overlap, not proof of market demand or uniqueness.

| Product | Existing overlap | Implication for Bound |
|---|---|---|
| [Blip](https://blip.net/security) | Direct encrypted transfers with live relay fallback | Demonstrate delivery when the endpoints are never online together. |
| [Send Anywhere](https://support.send-anywhere.com/hc/en-us/articles/360005222894-How-long-the-transferred-files-are-kept-on-the-server) | Device-targeted delivery with up to 48 hours of storage | Asynchronous delivery already exists. Differentiate through self-hosting, verified recipients, automatic receipt, and a documented relay trust model. |
| [Taildrop](https://tailscale.com/docs/features/taildrop) | Encrypted transfers between personal devices | Extend the experience to verified contacts without requiring a shared private network. |
| [LocalSend](https://localsend.org/) and [PairDrop](https://github.com/schlagmichdoch/PairDrop) | Open-source nearby sharing and browser-based peer transfers | Match the ease of local transfer and add durable offline delivery. |
| [Syncthing](https://docs.syncthing.net/users/untrusted.html) | Encrypted storage on untrusted peers | Make a single delivery possible without maintaining a synchronized folder. |
| [Signal](https://support.signal.org/hc/en-us/articles/360043272451-Note-to-Self) | Encrypted file sharing with linked devices | Let the sender target one device and have the file arrive in its filesystem. |
| [AirDrop and Quick Share](https://support.google.com/android/answer/9286773?hl=en) | Native interoperability on supported Android devices | Cross-platform sharing alone is insufficient differentiation. |

## Proposed first release

Build the walk-home scenario first. Use an iPhone share extension, a macOS receiving app, and a small self-hostable relay. Pair by QR, send an original photo directly on the LAN, then repeat with the Mac asleep. Include expiry, delivery receipts, and device removal. Defer contact groups, clipboard sync, managed hosting, and broad enterprise administration.

### Acceptance tests

- [ ] Transfer locally with internet access disabled and no relay running.
- [ ] Put the Mac to sleep, upload from cellular, confirm relay storage, and power off the phone. Wake the Mac and verify the saved file matches the original byte for byte.
- [ ] Interrupt an upload and lose a delivery acknowledgment. Retry without duplicating the destination file.
- [ ] Leave the Mac offline past expiry. Confirm the relay removes the payload and the sender sees an expired transfer.
- [ ] Confirm unknown peers cannot prompt the recipient and revoked devices cannot receive new sends.
- [ ] Inspect relay storage and logs for plaintext files, filenames, previews, or decryption keys.
- [ ] Verify that a blocked transfer stays blocked across every delivery path.

Next, add Android for cross-platform contact sharing and Windows for desktop reach. Test with a household and a small business. Measure time to first successful transfer, failed deliveries, setup friction, and whether users understand when they can turn off the sender.

## Decisions before implementation

1. How does an owner recover after losing every trusted device? What authority can enroll a replacement?
2. When sending to a person, who selects the destination device? How are newly enrolled devices verified?
3. Can two people using different self-hosted relays exchange files without a central directory?
4. What are the default expiry, upload limits, and cellular data rules? What happens when a relay fills up?
5. Which transfers can finish reliably after the iOS share sheet closes or the phone locks?
6. Which open-source license best supports redistribution, branding, and independent hosting?

## Naming note

**Bound** is the chosen working name. It evokes both a trusted relationship and a destination. The proposed tagline is optional.

The existing [anonatul/BOUND](https://github.com/anonatul/BOUND) prototype focuses on forensic document attribution through recipient-specific watermarking. It overlaps in encrypted distribution but has a different purpose. Other apps and U.S. registrations also use Bound. The preliminary search did not establish trademark clearance. Revisit the name before investing in a public launch.
