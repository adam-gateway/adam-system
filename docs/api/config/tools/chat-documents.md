# chatDocuments: the files of a chat, read with tools

Off by default ([ADR 0142](../../../architecture/09-architecture-decisions.md), accepted). When on, the agents of every chat read the documents people send there with tools, a page at a time. A document's text is then not in the message.

```yaml
toolServers:
  - { id: documents, name: Documents, url: http://documents.internal:8310/mcp, protocol: "2026-07-28", personStamp: true }
chatDocuments:
  server: documents
  url: http://documents.internal:8310/threads
```

| Key | Type, default |
|---|---|
| `chatDocuments.server` | string, **required**. A server of `toolServers` with [`personStamp`](tool-servers-person-stamp.md) |
| `chatDocuments.url` | `http` or `https` URL, **required**. Where that server takes a file and erases a chat |
| `chatDocuments.pictures` | boolean, `false`. [Pictures go there too](chat-documents-pictures.md), and the sender pays for reading them |

In the Helm chart: `orchestrator.chatDocuments.url` and `.pictures`, with `orchestrator.toolServers.documents`.

**Refused** at start: a server that is not there or takes no stamp, and a `url` with a user name or password. So is a tool server with the id `chat-documents`.

## What the agent gets

- **A line in place of the file**, for a PDF, Word, PowerPoint or text file. It names the file and its pages, says how many have no text, and says to use the tools. Pictures and sound go to the agent as before.
- **More types of file.** The types a client may offer ([`inputModes`](../../message-parts-v1/setting-and-agents.md)) gain Word and PowerPoint, which no agent takes itself.
- **The tools of the server** `chat-documents`, once the chat has such a file. There is nothing to switch on.
- **The files of this chat only.** An agent that works for another one does not read them.

An agent whose card does not list [thread tools](../../thread-tools-v1.md) gets the file itself, as without this section.

```mermaid
sequenceDiagram
  accTitle: How a file of a chat reaches the document server and the agent
  participant P as Person
  participant O as Orchestrator
  participant D as Document server
  participant A as Agent
  P->>O: a message with a file
  O->>D: GET url/{chat}/files/{sha256}
  alt it is not there
    O->>D: PUT the bytes, as svc:orchestrator
  end
  alt read
    D-->>O: its pages
    O->>A: the words, and a line that names the file
  else no answer
    O->>A: the file itself, or a line that says to try again
  end
  A->>O: tools/call chat-documents
  O->>D: server url/threads/{chat}, with the stamp and x-edge-thread
  D-->>A: an outline, or a page
```

```mermaid
stateDiagram-v2
  accTitle: The life of a chat's file at the document server
  [*] --> kept: sent with a message
  [*] --> missing: the server did not answer
  missing --> kept: the agent asks for the overview
  kept --> [*]: the file, the chat or the account is deleted
  kept --> refused: the chat is deleted
  refused --> refused: a late file, answered with 410
```

## What the server must do

1. **Compare `x-edge-thread` with the chat in the address.** The orchestrator sends it in that chat only. Without the check, a person could write the address into an agent of their own.
2. **Take and erase files for `svc:orchestrator` only** (`x-edge-kind: svc`).
3. **Answer an erase with 204** when nothing is left, also for a chat it never had, and refuse a file that arrives after.

| The orchestrator asks | Answers |
|---|---|
| `GET url/{chat}/files/{sha256}?name=` | 200 `{pages, chars, needsOcr}`; 404 when it is not there |
| `PUT` the same | 200; 422 for a file it cannot read; 409 when the chat has too many; 410 after the erase; 503 to try later |
| `DELETE url/{chat}` | 204 |

A chat goes only after its files are erased: with another answer the delete is a 503, and is tried again.

## Before you turn it on

1. **Update every replica first.**
2. **Old chats need nothing.** Their files are sent to the server when an agent first asks for the overview.
3. **Before you take it away, delete nothing.** Without the section the orchestrator no longer erases what the server still has.
