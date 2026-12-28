# E4: Relay delivery

E4-04 (accept on only one of several devices) moved to the next release, because v0.1 always targets one named device.

## E4-01 Upload in the background
**As a** sender **I want** the upload to continue after I close the share sheet **so that** I can put my phone away.

M3 · Size L · Depends on: E2-04, E7-02 · Spec: [iOS behaviour](../architecture.md#ios-behaviour), [relay API](../protocol.md#relay-api)

- Given the Mac isn't on the LAN, when I tap Send and lock the phone, then the upload finishes without opening Bound.
- Given the network drops, then finished parts are kept and at most one part per connection is sent again.
- Given a proxy that rejects requests over 100 MB, then a 5 GB file still uploads.
- Given parts arrive out of order or twice, then the stored file is still correct.
- Given the relay is unreachable, then the system keeps trying until expiry.
- Given the file is on the relay, then no filename, type, preview or content is readable there.

## E4-02 Know when it's safe to go offline
**As a** sender **I want** a clear "Stored" signal **so that** I know I can turn my phone off.

M3 · Size M · Depends on: E4-01, E6-01 · Spec: [states](../delivery.md#sender-visible-states)

- Given the relay has saved the complete file to disk, then I see "Safe to turn off your phone".
- Given the relay restarts right after confirming, then the file is still there.
- Given any part is missing, then "Stored" is never shown.

## E4-03 Retrieve when the Mac wakes
**As a** recipient **I want** my Mac to fetch waiting files on wake **so that** they're there when I get home.

M3 · Size M · Depends on: E4-02, E5-01, E5-06 · Spec: [macOS behaviour](../architecture.md#macos-behaviour)

- Given a file is stored and the Mac wakes with network, then it checks the relay within 30 seconds.
- Given the phone is off, then retrieval still works.
- Given the Mac has restarted and hasn't been unlocked, then it retrieves after the first unlock.
- Given the download is interrupted, then it resumes.

## E4-05 Expire undelivered files
**As an** owner **I want** undelivered files deleted on time **so that** nothing lingers.

M3 · Size M · Depends on: E4-02 · Spec: [lifetime](../delivery.md#lifetime)

- Given the Mac stays offline past expiry, then the relay deletes the file and wrapped keys.
- Given cleanup hasn't run yet, then an expired file still can't be downloaded.
- Given I open Bound after expiry, then I see that the file wasn't delivered.
- Given expiry passes during an active download, then the download may finish only within the current lease, and a valid receipt still shows "Delivered".
- Given a file waited in the outbox first, then that time counts towards expiry.

## E4-06 Never save duplicates
**As a** recipient **I want** retries to be harmless **so that** I get exactly one file.

M3 · Size M · Depends on: E4-03, E6-02 · Spec: [receipts](../protocol.md#receipts)

- Given the receipt is lost after saving, then the Mac sends it again without saving another copy.
- Given the same upload is sent twice, then the relay stores one copy.
- Given the Mac crashes between saving and recording, then on restart it finds the saved file and doesn't create a second.
- Given an existing transfer ID with different content, then it's rejected.
