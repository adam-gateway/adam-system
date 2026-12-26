# API keys for chats

[Index](../reference.md).

What a person signs so that a key of the edge may write to their chats. Off unless the deployment sets `keyPledges`; see [what a key may do](../config/people/key-pledges.md).

| Procedure | Kind | What it does | Arguments | Result |
|---|---|---|---|---|
| `listKeyPledges` | query | Lists what the person signed for their keys, without the statements. | none | `KeyPledgeLine[]` |
| `putKeyPledge` | mutation | Keeps what the person's device signed for one key: the most it may use in a month, and until when. | `keyId`: `String`, `body`: `PutKeyPledgeRequest` | `KeyPledgeLine` |
