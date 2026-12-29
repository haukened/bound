# E3: LAN delivery

## E3-01 Find my devices privately
**As an** owner **I want** my devices to find each other without revealing me **so that** strangers on the network learn little.

M1 · Size M · Depends on: E1-03 · Spec: [LAN](../protocol.md#lan)

- Given two of my devices on one network, then they find each other within 2 seconds in 19 of 20 attempts.
- Given someone inspects the network, then they see no name, hostname, identity ID or tag that stays the same across periods.
- Given a stranger connects to a device, then the connection closes before any certificate or key is revealed.
- Given an unknown Bound device, then neither side shows a prompt.
- Given Local Network access is denied, then I'm told how to allow it.

## E3-02 Transfer directly
**As a** sender **I want** files to go straight to a nearby device **so that** transfers are fast and private.

M2 · Size L · Depends on: E1-03, E2-04, E3-01 · Spec: [LAN](../protocol.md#lan)

- Given both devices are awake on the LAN, then the file transfers with no relay contact.
- Given a device whose key isn't active in my log, then the connection is refused before any file details are sent.
- Given an altered or truncated stream, then the file isn't saved and the transfer isn't marked delivered.

## E3-03 Work with no internet and no relay
**As an** owner **I want** Bound to work entirely locally **so that** I don't need any service.

M2 · Size S · Depends on: E3-02 · Spec: [routes](../transports.md#choosing-a-route)

- Given internet is off and no relay was ever set up, then setup, adding a device and sending all work.
- Given normal LAN use, then a network capture shows no connections outside the LAN made by Bound.
- Given the other device isn't there, then the transfer waits in the outbox and I'm told to open Bound near it.

## E3-04 Resume an interrupted transfer
**As a** sender **I want** transfers to continue where they stopped **so that** a Wi-Fi drop costs little.

M2 · Size M · Depends on: E3-02 · Spec: [LAN](../protocol.md#lan)

- Given the connection drops at 60%, when it returns, then sending resumes at the first chunk the receiver hasn't verified.
- Given the partial file on the receiver is damaged, then sending resumes at the first damaged chunk.
- Given the transfer expired meanwhile, then the receiver refuses to resume and deletes the partial file.

## E3-05 Fall back to the relay
**As a** sender **I want** the relay used if the direct transfer stops **so that** the file still arrives.

M3 · Size M · Depends on: E3-04, E4-01, E8-03 · Spec: [routes](../transports.md#choosing-a-route)

- Given a broken LAN transfer and an allowed relay, then the relay upload starts without me doing anything, using the same transfer ID.
- Given I close the share sheet during a LAN transfer, then the file still arrives through the relay.
- Given both routes complete, then only one file is saved.
- Given the LAN transfer completes first, then the scheduled upload is cancelled.
- Given relay use is blocked, then no upload is scheduled.
