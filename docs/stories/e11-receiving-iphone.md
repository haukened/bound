# E11: Receiving on iPhone

## E11-01 Accept or decline on iPhone
**As a** recipient **I want** to approve files on my iPhone **so that** nothing is saved without my consent.

M7 · Size M · Depends on: E5-02 · Spec: [receiving](../ux.md#receiving-iphone)

- Given Bound is open and a file waits, then Home shows the sender, name, type and size, with **Save** and **Decline**.
- Given I decline, then the sender sees "Not delivered, declined" and any relay copy is deleted.
- Given I turn on "Save automatically", which starts off, then files from my own devices are saved without asking.
- Given the sending device was removed, then its files aren't saved.

## E11-02 Find received files
**As a** recipient **I want** photos in Photos and other files in Files **so that** they're where I look for them.

M7 · Size M · Depends on: E11-01, E5-04, E5-05 · Spec: [receiving](../ux.md#receiving-iphone)

- Given a photo or video, when it's saved, then Photos has the original, byte for byte.
- Given any other file, then it's in the Bound folder in Files, and an existing file is never overwritten.
- Given I refused access to Photos, or Photos doesn't take the file, then it goes to the Bound folder and its screen says so.
- Given saving fails, then the sender isn't told "Delivered".

## E11-03 Receive over cellular with care
**As a** recipient **I want** large downloads to wait for Wi-Fi **so that** they don't use up my data.

M7 · Size S · Depends on: E11-01, E2-07 · Spec: [limits](../delivery.md#limits)

- Given a file over the cellular limit and no Wi-Fi, then it shows "Waiting for Wi-Fi" with **Receive now**.
- Given cellular use is off, then there's no **Receive now**.

## E11-04 Download with Bound closed
**As a** recipient **I want** downloads to finish by themselves **so that** I can put my phone away.

M8 · Size L · Depends on: E11-02, E4-06 · Spec: [downloading in parts](../protocol.md#downloading-in-parts)

- Given I accepted a file, when I lock the phone or leave Bound, then the download finishes, the file is checked and saved, and the sender gets a receipt.
- Given the network drops, then at most one part is fetched again.
- Given a part was changed or the file fails its check, then nothing is saved and the sender isn't told "Delivered".
- Given there's too little space, then I'm told how much is needed and nothing is left behind.
- Given the phone is locked and Photos can't be used, then the checked file is kept, and saved the next time that Bound runs while the phone is unlocked.
