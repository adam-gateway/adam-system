# orch-signed-call

Checks a call that starts a task ([`tasks-v1`](../../../docs/api/tasks-v1.md), ADR 0151).

- `read_public_key` reads the public key a person uploads: PEM, Ed25519 or P-256. It refuses a private key.
- `verify` checks one request signed as [RFC 9421](https://www.rfc-editor.org/rfc/rfc9421) says. The signature must cover the method, the path and `content-digest`, and be at most five minutes old.

`verify` answers the SHA-256 of what was signed. The caller keeps it to refuse the same call twice.

**Pure**: no I/O and no clock. Depends on `orch-core` (`CallKey`), `aws-lc-rs`, `sha2` and `base64`.
