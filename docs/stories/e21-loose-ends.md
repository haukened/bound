# E21: Loose ends of v0.3

For v0.3.1. The first two are findings of the [check of v0.3's cryptography](../checks/v0.3-cryptography.md) that v0.3.0 left open. [Where it stands](README.md#where-v031-stands)

## E21-01 Reach somebody after a change of relay
**As an** owner **I want** people to follow my new relay whatever a clock says **so that** their files don't go to the old one.

M13 · Size S · Depends on: E18-03 · Spec: [notes](../protocol.md#people)

- Given one of my devices had a clock that was a year ahead when it last wrote to Sam, when I change my relay on another, then Sam's app uses the new address after reading one note.
- Given Sam's app has v0.3.0, then it works the same, because only the writing side changes.
- Given I change relays twice before Sam's app hears, then it uses the last one.
- Given two of my devices change it while apart, then after they and Sam's app have exchanged lists and notes, all agree on one address.
- Given Sam and I meet with no relay reachable before Sam has read the note, then we still find each other nearby.
- Given I remove my relay, then the same holds, and Sam sees "Only nearby".

## E21-02 Check my people after recovery
**As an** owner **I want** to see who's on the list after a recovery **so that** nobody I removed is back.

M13 · Size S · Depends on: E14-06, E14-07 · Spec: [people in v0.3](../identity.md#people-in-v03)

- Given I recover with a relay that has people, then after removing lost devices I see them all with the dates they were added, and can remove any of them.
- Given I choose **Keep all**, then recovery goes on, and I'm not asked again.
- Given I close Bound at that screen, then nothing is sent to anybody or saved from them until I've answered it, and it's there when I open Bound again.
- Given an old copy of the list, then somebody I had removed is on that screen, and removing them holds from then on.
- Given no people, or no relay, then the screen doesn't appear.
- Given another own device with a newer list connects later, then its removals count, as in v0.3.
- Given I delete my identity while the question is open, then the question goes with it.
- Given VoiceOver or the largest text size, then each row says the name, the date and **Remove**, and nothing is cut off.

## E21-03 Have up to 500 people
**As an** owner with many people **I want** to add more than 100 **so that** I don't have to choose.

M13 · Size M · Depends on: E15-01, E14-05 · Spec: [people](../protocol.md#people)

- Given up to 120 tags, then the advertisement is as in v0.3.0, so older versions still recognize it.
- Given more, then tags have 4 bytes, 240 at a time. If they don't fit, groups take turns every few seconds.
- Given one side has v0.3.0, then it's still found, because v0.3.1 recognizes its tags and one side is enough.
- Given a false match, then the proof fails, nothing is shown and it isn't tried again for that name.
- Given 500 people with several devices each, then the encrypted list stays within its limit and syncs without the app freezing.
- Given 0.3.0 on another own device, then it still reads the list.
