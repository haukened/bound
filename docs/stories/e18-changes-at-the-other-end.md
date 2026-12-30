# E18: Changes at the other end

For v0.3. [Where it stands](README.md#where-v03-stands)

## E18-01 Follow somebody's devices
**As an** owner **I want** to know when a person's devices change **so that** I notice if something is wrong.

M12 · Size M · Depends on: E16-02, E15-03 · Spec: [people](../identity.md#people-in-v03)

- Given a person adds a device, then I'm told once, their screen has the date, and the next file can be accepted on it.
- Given it was added with the recovery key, then that's what it says.
- Given they remove a device, when my app hears of it, then nothing is encrypted for it, its files are refused, and it can no longer recognize me after my devices have their new keys.
- Given I remove one of my own devices, then every person gets new keys from me, also if an own device with v0.2 did the removing.
- Given two people without a relay who both changed keys while apart, then they still find each other within 90 days.
- Given a relay holds back a removal, then a direct connection with any other device of that person brings it.

## E18-02 Follow somebody's name
**As an** owner **I want** to decide about new names **so that** nobody can pose as somebody else.

M12 · Size S · Depends on: E14-04 · Spec: [people](../identity.md#people-in-v03)

- Given a person changes their name, then I still see the old one, and can take the new one with a tap.
- Given I had given them a name myself, then that stays.
- Given a name with control characters or invisible ones, then it's refused as it is for devices.

## E18-03 Follow somebody's relay
**As a** sender **I want** their new relay to be used **so that** I needn't do anything.

M12 · Size S · Depends on: E16-02 · Spec: [people](../identity.md#people-in-v03)

- Given a person changes relays, when my app hears of it, then new files go to the new one.
- Given their old relay still runs, then my app reads the new address there, also if I have no relay and we don't meet.
- Given their old relay is gone and I have a relay, then their app leaves the new address at mine.
- Given a person stops using a relay, then I see "Only nearby", and my files go when we're near each other.
- Given a file is still at the old one, then it stays there until it expires or goes directly, and I see its true state.
- Given it hears nothing, then I see "Not sent, no longer available" or that their relay is offline, and no file is lost here before it expires.

## E18-04 Stop when somebody's device list has two histories
**As an** owner **I want** sending to pause **so that** a thief doesn't get my files.

M12 · Size M · Depends on: E18-01, E1-07 · Spec: [conflicts](../identity.md#conflicts-and-stolen-devices)

- Given two histories of a person's log, then nothing new is sent to or accepted from them, and I'm told what they have to do.
- Given they settle it with their recovery key, when my app hears of it, then sending goes on by itself.
- Given both histories have an entry by their recovery key, then I'm told to remove and add them again.
- Given this happens to one person, then sending to everyone else goes on.

## E18-05 Add somebody who started over
**As an** owner **I want** to replace an old entry **so that** I don't send to somebody's lost devices.

M12 · Size S · Depends on: E14-07 · Spec: [adding](../ux.md#adding)

- Given a person with a new identity and the same name as before, when I add them, then I'm asked whether they replaced the old entry and can remove it.
- Given I keep both, then I can tell them apart by the date they were added.
