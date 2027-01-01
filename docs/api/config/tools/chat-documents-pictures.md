# chatDocuments.pictures: pictures are read too

Off by default. Turn it on only for a [document server](chat-documents.md) that has a model to read pictures: **the person who sent a file pays for it**.

```yaml
chatDocuments:
  server: documents
  url: http://documents.internal:8310/threads
  pictures: true
```

- **Which files:** JPEG, PNG and WebP. The agent still gets the picture itself, as before.
- **The message never waits.** The picture goes to the server beside it. One that fails goes again when an agent asks for the overview.
- **Every `PUT` names who pays,** for a picture and for a PDF, whose scanned pages the server may have read:

| Header | Value |
|---|---|
| `x-for-person` | The sender, as the edge names them: the chat's owner, or in a project's chat the person who asked last |
| `x-for-account` | The account they act in, or their own id |

Without the switch, or for a person the edge does not name, neither is sent and the server must ask no model.

The server answers 422 for a picture it cannot read, and 503 for one to try again.

**Before you turn it on,** update every replica: an older one refuses the key and does not start.
