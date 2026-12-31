# 0012: A folder travels as one file, in a ZIP with one form

Date: 2026-12-31 · Status: accepted

## Context

Owners want to send folders between their own devices, with links and programs intact. Everything in Bound handles one file: encrypting, resuming, progress, the relay, receipts and the screens. Unpacking somebody's archive is also where many programs have let files escape their folder.

## Decision

- **A folder is packed into one uncompressed ZIP** while it's encrypted, and sent like any file. The media type says that it's a folder, and only counts between own devices.
- **The ZIP has exactly one form** ([protocol](../protocol.md#folders)). Bound's own code writes it. The reader works out what Bound would have written, and refuses anything else.
- **Names, links and which files are programs are kept as they are.** If a device can't hold them, it keeps the ZIP and says so.
- **Bound doesn't judge what's in a folder.** On a Mac, everything in it gets the quarantine mark.
- **Folders from people aren't unpacked.** A ZIP from a person stays a ZIP.

## Consequences

- The relay and the transfer format don't change, and v0.2 and v0.3 save a ZIP that Finder opens.
- Without compression, a folder can't unpack to more than it is. On arrival it needs twice its size for a moment.
- ZIP says some things twice, and programs differ in which one they believe. With one form there's nothing to disagree about.
- It's more code of our own that reads untrusted input. It's in Rust without `unsafe`, writes nothing before everything is checked, and is part of the outside review.
- A misleading name in a folder is possible. It can only come from an own device, and can't lead out of the folder.

## Alternatives

- **A transfer with many files in it.** Then sending, resuming, progress, the relay and receipts all change, and every screen has to deal with half a folder.
- **A ZIP library that reads any ZIP.** It accepts far more than Bound ever writes, and each of those forms would have to be safe.
- **Cleaning names, as for single files.** Links would lead nowhere, programs wouldn't find their parts, and an app's signature would no longer be right.
