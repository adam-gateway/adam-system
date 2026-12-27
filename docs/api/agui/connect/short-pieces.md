# Short live pieces

While an agent writes, `runAgent` and `connectThread` send the reply in small pieces, up to ten a second. Each repeats the message id, the run and the live marker around a few letters. A client that calls with `shortPieces: true` gets the words alone (ADR 0118, amendment of 2026-12-27).

| Event | `event` of the frame |
|---|---|
| The first [live piece](../words/live-text.md) of a message or of its reasoning | the whole event. The reader keeps it as the base |
| A piece equal to the base but for its `delta`, whose `offset` is where the last piece ended | a string: the `delta` |
| Any other event, and every resume point | the whole event. The base stays |

The reader rebuilds the event from the base, with the `offset` moved by the UTF-16 length of the piece before. The base belongs to one connection. A reopened stream starts with none.

`orch_agui_proto::short` holds both halves: `Shortener` and `Expander`. In its test, 125 pieces of 16 letters take 19,232 bytes whole and 2,632 short.

Without `shortPieces` nothing changes, so an older app reads what it always read. A server from before this argument refuses a call of a newer client with `415` ([the contract lock](../../../../orchestrator/crates/rpc/docs/contract-lock.md)): update the server first.
