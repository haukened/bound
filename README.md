# Bound

Send files between your own devices, encrypted so that only those devices can open them.

Bound is an open-source alternative to AirDrop and Send Anywhere that you can host yourself. It sends directly when your devices are on the same network, and otherwise through a relay that stores the files but can't read them.

> **Status: experimental.** Bound is being tested, and no finished version is out yet. Nobody outside the project has reviewed its security, so don't rely on it for files that must stay secret.
>
> **Sending to other people, from v0.3, is experimental too.** Nobody outside the project has checked its cryptography, so a mistake in it could let others read your files or learn who you know. The project's own checks of [v0.3](docs/checks/v0.3-cryptography.md) and [v0.5](docs/checks/v0.5-cryptography.md) don't replace that.

## How it will work

- **Your devices are the accounts.** Each one holds its own keys, in secure hardware where available. You approve a device before it can send or receive, and can remove it later.
- **Send now, receive later.** With a relay, your Mac can be asleep when you send.
- **Files expire.** The relay deletes a file once it's delivered, or after 7 days by default.
- **No company in the middle.** You run the relay, and don't need one if your devices share a network.

## Roadmap

| Release | Includes |
|---|---|
| **v0.1** | iPhone share sheet, Mac receiver and relay, for one person's devices |
| **v0.2** | Sending from the Mac, receiving on the iPhone, and a Mac app that updates itself |
| **v0.3** | Other people |
| **v0.4** | Folders, and sending to any of your devices |
| **v0.5** | Keys that should withstand quantum computers |
| **Being tested** | Apps for Android and Windows |
| **Later** | Sending with no network at all |

## In this repository

| Folder | Contents |
|---|---|
| [`docs/`](docs/plan.md) | Plan, architecture, protocol, threat model and user stories |
| [`apps/apple/`](apps/apple) | The iPhone and Mac apps |
| [`apps/android/`](apps/android) | The Android app, for Android 12 and later |
| [`apps/windows/`](apps/windows) | The Windows app |
| [`crates/`](crates) | The Rust code that all apps share, and the relay |
| [`deploy/`](deploy) | A ready-made setup for [running a relay](docs/running-a-relay.md) |
| [`prototypes/`](prototypes) | Throwaway experiments. They don't encrypt files, so use test files only |

Good places to start: the [plan](docs/plan.md), the [architecture](docs/architecture.md) and the [threat model](docs/threat-model.md).

## Contributing and security

The [privacy policy](docs/privacy.md) says who learns what. See [CONTRIBUTING.md](CONTRIBUTING.md) to take part. Please [report vulnerabilities privately](https://github.com/haukened/bound/security/advisories/new).

Licensed under [AGPL-3.0](LICENSE).
