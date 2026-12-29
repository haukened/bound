# iPhone upload test

A throwaway app that answers three questions on a real iPhone. It isn't the Bound app: it doesn't encrypt files, so share only test files.

| | Question | Passes when |
|---|---|---|
| P1 | Does an upload started from the share sheet finish after the sheet closes and the phone locks? | 20 of 20 uploads of 100 MB finish. One scheduled 2 minutes ahead starts on time, and can be cancelled |
| P2 | Which part size and order works best? | There is a clear choice between 32 MiB parts, 64 MiB parts and one request, all at once or one after another |
| P3 | What happens if the phone is turned off or the app is closed in the App Switcher? | The app shows the true state and resumes without starting over |

## Set up

1. Run the server in `../upload-server` where the phone can reach it. For **One request**, set `BOUND_MAX_PART_SIZE` to at least the file size in bytes. Files are deleted after 24 hours, and the server holds 20 GiB by default.
2. Open `BoundUpload.xcodeproj`. For both **BoundUpload** and **BoundShare**, choose your team under **Signing & Capabilities**. If the identifiers are taken, change `us.hauken.boundproto` everywhere, including the app group.
3. Run it on the iPhone, enter the server address and token, tap **Save** and allow notifications.
4. Disconnect Xcode and open the app from the Home Screen. The debugger changes how iOS treats background work.

## Run

For each upload, make a test file, tap **Share**, choose **Bound Upload Test**, wait for "Uploading", then close the sheet.

- **P1:** lock the phone straight away and leave it for a few minutes. Do 20, some on Wi-Fi and some on cellular. Then set **Start** to **After 2 minutes** and do one that starts while locked and one that you delete before it starts.
- **P2:** send the 1,000 MB file with each part size and order, on the same network. Three of each is enough to see a pattern.
- **P3:** during a 1,000 MB upload, turn the phone off, turn it on, unlock it and wait. In another, close the app in the App Switcher. Each time, open the app, note what it says, tap **Ask server** to compare, then **Resume** if it stopped.

Tap **Delete** when a run is finished, so the server doesn't fill up. **Share the event log** exports the results. It holds times, sizes, networks and errors, but not the token or file names.

## Check without a phone

`./sim-check.sh <path to bound-upload-test>` tests the app in a simulator against a local server. A simulator can't answer P1 to P3, because it doesn't lock, lose power or limit background work as an iPhone does.
