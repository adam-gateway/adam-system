# What the stamp gives

- `EdgeAuth::new()` reads `Credentials::edge`: `x-edge-verified`, `x-edge-sub`, `x-account-id`, `x-edge-device`, `x-edge-kind`, `x-edge-roles`. It never reads the bearer token or e-mail header.
- **A stamp is a header, so the network decides who may send one.** The authenticator cannot tell the edge from another caller. The network policy lets only the edge's pods reach the API listener; agents call their own listener (`server.agentListener`), which never reads a stamp. No stamp is `AuthError::Invalid`.
- The stamp must be whole: `x-edge-verified` is `1`; `x-edge-sub` is non-blank text, no control character, at most 255 bytes; `x-account-id`, when sent, is the same.
- **An account of several members** ([`auth.accounts`](../../../../docs/api/config/sign-in/edge-stamp.md), `EdgeAuth::with_accounts`): `x-account-id` may be another id, of 1 to 64 `a-z 0-9 _ -`. `user` is then `account:<account>:<person>`, `subject` stays the person's, and the `Principal` expires after 60 seconds. An API key never acts for one. `x-edge-account-role` of `owner` or `admin` sets `manages_account`; any other value, or none, does not.
- The `Principal` is the person. `user` is the subject as `UserId::new` reads it (the owner key `auth.jwt.userClaim: sub` gives). `subject` is as sent, and `client_id` is `x-edge-kind`. `roles` are those of `x-edge-roles` when stamped (not yet), else empty, so `auth.defaultRole` applies. A missing kind, or one not of letters, digits, `.`, `_`, `-`, is `Some("")`, the fail-closed sentinel of a token with no client (ADR 0087). No e-mail, name or expiry. A stream's lifetime bounds it.
- **An API key** (`x-edge-kind: key`, `x-api-key-id`, `x-edge-scope`) is refused unless the deployment sets [`keyPledges`](../../../../docs/api/config/people/key-pledges.md). Then the `Principal` is still the person, with `edge_key` naming the key and its scopes. A key with no id or no scope it knows is refused.

Next: [The edge client](edge-client.md).
