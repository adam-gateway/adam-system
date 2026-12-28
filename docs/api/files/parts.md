# Person files: upload in parts

Part of [Person files (v1)](../files.md). For a client whose network breaks off a long upload: a cut then costs one part, not the file.

```
POST /rpc/procedure.uploadFile     { threadId, data: <one part>, filename: "upload.part" }     once for each part
POST /rpc/procedure.joinFile       { threadId, body: { parts, sha256, mediaType?, filename? } }
```

| Member of `body` | Rule |
|---|---|
| `parts` | The `sha256` of each part, in order. 2 to 64 parts, else `400`. |
| `sha256` | The hash of the whole file. Parts that do not make it are `400`, and nothing is kept. |
| `mediaType`, `filename` | Hints, as in an [upload](upload.md). |

The answer holds `file`, the same object an upload answers, or `missing`, the hashes of the parts that are not there.

```json
{"file": null, "missing": ["9c56…64 hex…"]}
```

```mermaid
sequenceDiagram
    accTitle: A cut upload goes on with the missing part
    participant C as Client
    participant O as Orchestrator (App::join_person_file)
    C->>O: uploadFile, part 1
    O-->>C: its sha256
    C-xO: uploadFile, part 2: the network goes
    Note over C: the network is back, or the client started again
    C->>O: joinFile
    O-->>C: missing: part 2
    C->>O: uploadFile, part 2
    C->>O: joinFile
    O-->>C: file
```

```mermaid
stateDiagram-v2
    accTitle: From parts to one file
    [*] --> Parts: uploadFile, once or more
    Parts --> Parts: joinFile names what is missing
    Parts --> Refused: over the ceiling, or not the file with this hash
    Refused --> Parts
    Parts --> File: joinFile, the parts are removed
    File --> File: joinFile again, the same answer
    File --> [*]
```

## Rules

- A part is a file of the caller's like any other. It counts for the storage limit, and it stays until its thread is deleted if nobody joins it.
- The whole file has the ceiling of one upload, 10 MiB or the deployment's lower cap. Parts do not raise it.
- Only parts named `upload.part` are removed. A file the person attached under its own name stays, even when its bytes are also a part.
- The parts must be in the same thread and belong to the caller. Another person's part is `missing`, as one that never was.
- An API key cannot join: the scope `chats:write` names `uploadFile` only.
- An orchestrator older than this procedure answers that it does not know it. The client then sends the file whole.
