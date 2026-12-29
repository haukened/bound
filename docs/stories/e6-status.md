# E6: Status and notifications

## E6-01 Understand transfer states
**As a** sender **I want** exact statuses **so that** I always know whether I can put my phone away.

M2 · Size M · Depends on: E2-01 · Spec: [states](../delivery.md#sender-visible-states), [messages](../ux.md#sending-share-sheet)

- Given any state, then its text matches the [table](../ux.md#sending-share-sheet), and "Sent" never appears before the relay has the whole file.
- Given the app restarts, then every transfer shows its correct state.
- Given an unknown error, then it's shown as failed, never as sent.

## E6-02 Get a trustworthy delivery receipt
**As a** sender **I want** proof the file was saved **so that** "Delivered" means delivered.

M2 · Size M · Depends on: E3-02, E5-04 · Spec: [receipts](../protocol.md#receipts)

- Given the receiver saved and verified the file, then I see "Delivered" once my app has the receipt.
- Given a receipt with an invalid signature or from an inactive device, then it's ignored and recorded as an error.
- Given the receiver can't open a file, then I see "Not delivered" with the reason and can send it again.
- Given the relay claims delivery without a valid receipt, then "Delivered" isn't shown.

## E6-03 Be notified
**As a** user **I want** useful notifications **so that** I don't need to keep checking.

M3 · Size S · Depends on: E4-02, E5-02, E6-01 · Spec: [sending](../ux.md#sending-share-sheet)

- Given an upload finishes in the background, then I get a "Sent" notification.
- Given default settings, then lock-screen notifications don't show filenames.
- Given notifications are denied, then the same information is in the app.

## E6-04 Understand undelivered files
**As a** sender **I want** to know why a file didn't arrive **so that** I can fix it.

M3 · Size S · Depends on: E2-05, E4-05 · Spec: [errors](../ux.md#errors)

- Given an expired, declined or failed transfer, then I see the reason and a next step.
- Given I choose "Send again" and the original is still available, then a new transfer starts with a new ID.
- Given the original is gone, then I'm asked to share it again.
