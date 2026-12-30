# E19: A relay for people

For v0.3. E19-01 to E19-03 are built in the relay and in the core of the apps, but not in their screens yet.

## E19-01 Let my people upload
**As an** owner **I want** my relay to take files from people I've added **so that** they reach me when I'm away.

M11 · Size L · Depends on: E7-02, E14-01 · Spec: [API](../protocol.md#relay-api-for-people), [decision 0007](../decisions/0007-the-relay-knows-a-drop-not-a-sender.md)

- Given I add a person, then a drop for them exists at my relay, and nobody without its key can upload.
- Given the drop is deleted, then its files and notes are gone, and everything signed with its key is refused before the body is read.
- Given a request for another relay, an old one or a repeated one, then it's refused.
- Given a drop's key, then it can't read the inbox, the log, the list or another drop, and can't download a file.
- Given a removed person's app keeps asking, then the supplied CrowdSec scenario doesn't ban its address.
- Given an operator who sets `BOUND_PEOPLE` to `off`, then no drop can be made, and the app says so.

## E19-02 Limit what people can use
**As an** operator **I want** limits for people **so that** they can't fill my disk.

M11 · Size M · Depends on: E19-01, E7-03 · Spec: [settings](../relay.md#settings-for-people)

- Given one person's share or the share of all is used up, then their upload is refused at the start with `507`, and own devices can still upload.
- Given many uploads at once through several drops, then no limit is ever exceeded.
- Given changed settings and a restart, then the new limits apply.
- Given notes, then they count, and their number and size are limited.

## E19-03 Keep the list of people
**As an** owner **I want** my relay to have an encrypted copy **so that** my devices get it, and recovery works.

M11 · Size M · Depends on: E14-05, E7-05 · Spec: [API](../protocol.md#relay-api-for-people)

- Given two devices replace the list at once, then one is refused, merges, and nothing is lost.
- Given another identity, then it can't read or replace the list.
- Given a backup is restored, then the list and the drops are there, and notes come again by themselves.
- Given the operator removes an identity, then its list, drops and notes are gone.

## E19-04 Prove what the relay learns
**As a** user **I want** proof that the relay doesn't know my people **so that** I don't have to trust its operator.

M12 · Size M · Depends on: E16-03, E17-04, E9-05 · Spec: [what the relay learns](../relay.md#what-the-relay-learns-about-people)

- Given marked names, identity IDs and device IDs of two people, then a search of the recipient's relay finds none of the sender's in its database, files, logs, metrics and pushes.
- Given the sender's own relay, then nothing in it changes when a file is sent to a person elsewhere.
- Given two drops of the same sender at two relays, then nothing stored is the same.
- Given one relay for both people, then the documentation says what its operator can work out.
