# Every key: compressed chat lists

| Key | Type, default | Meaning |
|---|---|---|
| `server.compressChatLists` | boolean, `false` | Gzips the answers of `listThreads`, `listThreadChanges`, `listProjectThreads` and `searchThreads` for a client whose `Accept-Encoding` names `gzip` |

A list says the same agents, states and dates in every row. A made-up list of 40 chats is 15,961 bytes of CBOR and 2,424 gzipped (`orch-rpc`, `tests/forward.rs`). Forty chats read in compact keys through a gateway that signs took 2,537 bytes instead of 17,400 (2026-12-27).

- An answer under 512 bytes, or over 512 KiB, is sent as it is.
- No other answer is compressed, and no stream ever is.
- An answer that is compressed says `Content-Encoding: gzip`. A list always says `Vary: accept-encoding`.

In the chart: `server.compressChatLists`.
