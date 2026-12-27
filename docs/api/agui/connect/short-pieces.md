# Short live pieces

While an agent writes, `runAgent` and `connectThread` send the reply in small pieces, up to ten a second. Each repeats the message id, the run and the live marker around a few letters. A client that calls with the query `?short-pieces=true` gets the words alone (ADR 0118, amendment of 2026-12-27).

| Event | `event` of the frame |
|---|---|
| The first [live piece](../words/live-text.md) of a message or of its reasoning | the whole event. The reader keeps it as the base |
| A piece equal to the base but for its `delta`, whose `offset` is where the last piece ended | a string: the `delta` |
| Any other event, and every resume point | the whole event. The base stays |

The reader rebuilds the event from the base, with the `offset` moved by the UTF-16 length of the piece before. The base belongs to one connection. A reopened stream starts with none. Every event goes through the reader in order, resume points too. No server sends words with no base before them. A reader that gets some opens the stream again.

`orch_agui_proto::short` holds both halves: `Shortener` and `Expander`. In its test, 125 pieces of 16 letters take 19,232 bytes whole and 2,632 short.

Without the query nothing changes, so an older app reads what it always read. The query is no argument of the procedures, because a new argument changes [the contract](../../../../orchestrator/crates/rpc/docs/contract-lock.md). So a server from before it ignores the query and sends whole events, which `Expander` passes on. A new app and an older server work together.
