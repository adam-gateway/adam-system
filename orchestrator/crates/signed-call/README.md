# orch-signed-call

Checks a call that starts a task ([`tasks-v1`](../../../docs/api/tasks-v1.md), ADR 0151).

- `read_public_key` reads the public key a person uploads: PEM, Ed25519 or P-256. It refuses a private key.
- `verify` checks one request signed as [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421) says. The signature must cover the method, the path and `content-digest`, and be at most five minutes old. When the content type is `application/vnd.another.cose+cbor-seq; v=1`, it checks our signed compact stream instead.

`verify` answers the body and an id of the call. The caller keeps the id to refuse the same call twice.

**Pure**: no I/O and no clock. Depends on `orch-core` (`CallKey`), `adam-cose-stream`, `aws-lc-rs`, `sha2` and `base64`.
