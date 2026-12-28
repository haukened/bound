# Contributing to Bound

Bound is in the planning stage. Feedback on the [plan](docs/plan.md) and specs is the most useful contribution right now.

## Before you start

- Open an issue before a large change, so we can agree on the approach.
- Changes to security, the protocol or file formats need a spec update in the same pull request.
- Don't write new cryptographic algorithms. Use the ones in [protocol.md](docs/protocol.md).

## Reporting a security problem

Don't open a public issue. Use **Report a vulnerability** on the repository's Security tab.

## Pull requests

- Keep each one to a single topic, and link its story or issue.
- Add tests, including at least one failure case.
- New dependencies need a reason and a license compatible with ours ([details](docs/licensing-and-release.md#dependencies)).

## Contributor license agreement

Before we can merge your first contribution, you need to accept the [Bound Individual Contributor License Agreement](CLA.md). You only do this once per version.

To accept, follow the CLA bot's prompt on your pull request. If there is no prompt, post this comment on it from your own GitHub account:

> I have read and accept the Bound Individual Contributor License Agreement, version 1.0.

In short:

- You keep your copyright.
- The project owner may use and license your contribution, including under other licenses. This includes publishing it in Apple's App Store, whose terms conflict with the AGPL.
- Accepted contributions always stay available under an open-source license.
- If your employer may own what you write, get its permission first.

Everyone else receives your work under the project's license, [AGPL-3.0](LICENSE). This means that the project owner has rights others don't: anyone can use, change and share Bound, but publishing it in Apple's App Store needs the owner's permission. [Why](docs/licensing-and-release.md#app-store).
