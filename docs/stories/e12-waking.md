# E12: Waking the iPhone

## E12-01 Hear about a file at once
**As a** recipient **I want** my iPhone to tell me about a file **so that** I don't have to open Bound to find out.

M8 · Size L · Depends on: E11-01, E12-02 · Spec: [notifications from the relay](../ux.md#receiving-iphone), [push](../protocol.md#push)

- Given a relay with push and a file that it has completely, when Bound is closed, then I get a notification with the sender and the file, and with **Save** and **Decline**.
- Given previews are hidden, then neither the sender nor the filename shows.
- Given "Save automatically" is on, then the download starts by itself.
- Given the phone can't ask the relay in time, then the notification says "A file is waiting", and opening it shows the file.
- Given the file ended before I choose **Save**, then I'm told that it's no longer available.
- Given the phone is locked, then **Save** and **Decline** need it unlocked.

## E12-02 Send pushes from the relay
**As an** operator with a push key **I want** my relay to tell Apple about waiting files **so that** iPhones are woken without another service.

M8 · Size L · Depends on: E7-02, E7-04 · Spec: [push](../relay.md#push), [decision 0005](../decisions/0005-push-in-the-relay.md)

- Given all four push settings, then a completely stored file causes one push to the device it's for.
- Given a file that's incomplete, or a device that may not receive it, then there's no push.
- Given the device has already read about the file, then there's no push.
- Given another device, a removed device or another owner, then it can't save or delete a device's token.
- Given Apple can't be reached, then uploads work as usual and the push is tried again until the file ends.
- Given Apple says that a token isn't valid any more, then the relay deletes it.
- Given any of this, then the logs and metrics hold no token, key or file ID.

## E12-03 Run a relay without push
**As an** operator without a push key **I want** everything else to work **so that** I can still host my own relay.

M8 · Size S · Depends on: E12-02 · Spec: [push](../relay.md#push)

- Given no push settings, then the relay makes no outgoing connections.
- Given only some of them, or a key that can't be used, then it doesn't start and says why.
- Given such a relay, then the app's relay screen says "Can't notify this iPhone", and files arrive when Bound is opened.
