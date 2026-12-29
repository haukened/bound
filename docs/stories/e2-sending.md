# E2: Sending from iPhone

## E2-01 Share to Bound
**As a** sender **I want** Bound in the share menu **so that** I can send without opening an app.

M2 · Size M · Depends on: E1-03 · Spec: [sending](../ux.md#sending-share-sheet)

- Given a photo, video or document, when I tap Share, then Bound is available.
- Given setup isn't finished, then the extension explains and offers to open the app.
- Given several items, then each becomes its own transfer with its own state.
- Given an item the host app can't provide as a file, then I'm told it can't be sent.

## E2-02 Choose a device
**As a** sender **I want** to pick a named device **so that** I know where the file is going.

M2 · Size S · Depends on: E2-01 · Spec: [delivery model](../delivery.md#model)

- Given I have one other device, then it's preselected, but I still tap Send.
- Given a device is on the LAN, then it shows "Nearby".
- Given a device has been removed, then it isn't offered.

## E2-03 See details before sending
**As a** sender **I want** to see size, route and expiry **so that** there are no surprises.

M2 · Size S · Depends on: E2-02 · Spec: [lifetime](../delivery.md#lifetime)

- Given a file, then I see its name, size, destination, route and expiry before Send.
- Given I set a different default expiry in settings, then new transfers use it.
- Given I change the expiry, then only 1 hour to 30 days (or the relay's lower maximum) is allowed.
- Given the file is over the relay's limit and the device isn't nearby, then Send is disabled with the reason.

## E2-04 Encrypt without altering the file
**As a** sender **I want** the exact original delivered and protected immediately **so that** I lose neither quality nor privacy.

M2 · Size L · Depends on: E1-01, E9-04 · Spec: [transfer file](../protocol.md#transfer-file)

- Given any file handed to Bound, then the saved copy has the same SHA-256.
- Given a photo, then it isn't recompressed and its metadata isn't removed by Bound.
- Given encryption finishes or fails, then any plaintext working copy is deleted.
- Given too little free space, then I'm told how much is needed and nothing is sent.
- Given a file too large for the extension, then I'm asked to continue in the app.

## E2-05 Manage the outbox
**As a** sender **I want** to see everything I've sent **so that** I can act on problems.

M2 · Size M · Depends on: E2-04, E6-01 · Spec: [states](../delivery.md#sender-visible-states)

- Given transfers in any state, then the outbox lists each with its state and reason.
- Given a failed transfer, when I retry, then the same encrypted file is sent with the same transfer ID.
- Given a failed transfer, then its encrypted file is kept until it expires or I dismiss it.
- Given I force-quit during an upload, when I reopen Bound, then it's shown as stopped and can resume.
- Given a transfer is delivered, declined, expired or cancelled, then its encrypted file is deleted from the phone.

## E2-06 Cancel a transfer
**As a** sender **I want** to cancel **so that** I can fix a mistake.

M3 · Size M · Depends on: E2-05, E4-02 · Spec: [cancelling](../delivery.md#cancelling)

- Given a queued or sending transfer, when I cancel, then it stops and partial data is deleted on both ends.
- Given a stored transfer nobody has claimed, when I cancel, then the relay deletes it.
- Given a claimed or delivered transfer, then I'm told it's too late.
- Given the relay can't be reached, then I see "Cancelling" until it confirms.

## E2-07 Control cellular use
**As a** sender **I want** large files to wait for Wi-Fi **so that** I don't use up my data.

M3 · Size S · Depends on: E4-01 · Spec: [limits](../delivery.md#limits)

- Given a file up to 200 MB, then it uploads on cellular without asking.
- Given a larger file, then it waits for Wi-Fi and offers **Send now**.
- Given I change the 200 MB threshold in settings, then the new value applies to later transfers.
- Given I turn cellular uploads off, then nothing uploads on cellular.

## E2-08 Send from the app
**As a** sender **I want** to pick a file inside Bound **so that** I don't have to find it in another app first.

M2 · Size M · Depends on: E2-01, E2-02 · Spec: [main screens](../ux.md#main-screens-iphone)

- Given Home, when I tap Send and pick a photo or file, then "Send to" opens with it.
- Given I tap a nearby device first, then it's already selected.
- Given a photo, then the original is sent, as from the share sheet.
- Given I pick something that can't be read, then I'm told and nothing is sent.
- Given I send from the app, then the transfer behaves exactly like one from the share sheet.
