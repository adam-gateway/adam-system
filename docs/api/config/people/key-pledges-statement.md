# keyPledges: what the person signs

Part of [keyPledges](key-pledges.md). A script has no device that signs its messages. So the person's device signs once for the key, and the statement goes with each message in place of a signature.

It is the envelope of a [signed prompt](../../agui/props/signature.md) with this payload, a CBOR array: `"key-pledge/v1"`, the key's id, the person's `sub`, the device's id, a revision, the end in seconds, the most a month in millionths, the currency.

```mermaid
sequenceDiagram
    accTitle: A limit is signed once and goes with each message
    participant A as The person's app
    participant S as A script with the key
    participant O as Orchestrator
    participant G as Model gateway
    A->>O: putKeyPledge {statement}
    O->>G: is it theirs, and newer?
    G-->>O: yes
    O-->>A: kept
    S->>O: runAgent
    O->>G: the agent's call, with the statement
    G-->>S: the answer, or 402 at the limit
```

```mermaid
stateDiagram-v2
    accTitle: A key's life in the chats
    [*] --> ReadsOnly
    ReadsOnly --> Writes: signed
    Writes --> Writes: signed again, higher revision
    Writes --> ReadsOnly: ended, or the device was removed
    Writes --> [*]: revoked
    ReadsOnly --> [*]: revoked
```

The gateway takes a statement within five minutes. After a new one, an answer that runs under the older one is refused at its next model call.
