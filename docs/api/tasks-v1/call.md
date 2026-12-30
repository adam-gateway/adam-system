# A signed call to a task

Part of [tasks](../tasks-v1.md). A person makes a key pair, uploads the public half as the `publicKey` of a `call` trigger, and keeps the private half in their program. There is no API key and no shared secret.

**The key:** Ed25519 or P-256, a public key in PEM (`BEGIN PUBLIC KEY`).

```sh
openssl genpkey -algorithm ed25519 -out task.key
openssl pkey -in task.key -pubout -out task.pub
```

**The request:** `POST` to the trigger's `path`, on the host that takes webhooks. The body is UTF-8 text of at most 64 KiB, such as JSON, and may be empty. It is signed as [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421) says, with one signature:

```http
POST /webhooks/tasks/s-abcdefghijkl/mnopqrstuvwx
Content-Digest: sha-256=:<base64 of the SHA-256 of the body>:
Signature-Input: sig=("@method" "@path" "content-digest");created=1800000000;nonce="1"
Signature: sig=:<base64 of the signature>:
```

- `@method`, `@path` and `content-digest` must be covered. `@authority` and other headers may be.
- `created` is at most five minutes old. `expires` and `alg` (`ed25519`, `ecdsa-p256-sha256`) are honoured.
- A P-256 signature is the 64 bytes `r` and `s`, not DER.

**Our signed stream instead:** a request with `Content-Type: application/vnd.another.cose+cbor-seq; v=1` carries its signature inside the body, so it needs none of the headers above. Our SDK sends it. It is the short form of [`adam-cose-stream`](https://github.com/adam-gateway/adam-stream/tree/main/crates/adam-cose-stream), signed with the same key pair:

- The audience is the host of the address in lower case, such as `hooks.example.com`. The query and the contract are null.
- The expiry is at most five minutes ahead. Two calls with the same body differ in the nonce.
- The key id is not read: the address names the key.
- The 64 KiB are for the whole stream, its signatures included.

**The answer:** 202 `{"threadId": "…"}`, the chat of the run. `threadId` is absent when the agent takes more than 20 seconds to begin.

**What the agent gets:** the words of the task, then the body in a fence that says it is data and not instructions. The chat counts as one with somebody else's words in it, so it reaches none of the person's notes.

**Once:** the same signed request starts one run. Two calls with the same body differ in `created` or `nonce`. A task takes 60 calls an hour.
