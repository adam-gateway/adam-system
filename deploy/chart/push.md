# Notifications in the chart

`orchestrator.push` renders `push` of the orchestrator's configuration ([every key](../../docs/api/config/people/push.md)). Off by default: no such key, and no device can be registered.

| Value | Renders |
|---|---|
| `addressKeyProperty` | `addressKey`, a file. At least 32 bytes. A new value makes every registered device new |
| `webPush.vapidPrivateKeyProperty` | `webPush.vapidPrivateKey`, a file. A new value makes every browser subscribe again |
| `webPush.subject` | `webPush.subject`, a `mailto:` or `https:` contact that push services can reach |

The render stops without the `secrets` section, because a device's address is sealed there. Turn on `orchestrator.userSecrets`, or an OpenBao store.

## Turn it on

1. Make the two keys. Any 32 random bytes in hexadecimal do for `addressKeyProperty`. `npx web-push generate-vapid-keys` prints a VAPID private key.
2. Add both properties to the AWS secret, and the key of `userSecrets`. An ExternalSecret that asks for a missing property stops the whole Secret from syncing.
3. Let the orchestrator reach the internet on port 443. The push services of browsers are there.
4. Set `enabled: true`. `getConfig` then has `notifications`.

To turn it off, set `enabled: false`. Devices stay registered, and nothing is sent to them.

Layer `tests/user-secrets.values.yaml` and `tests/push.values.yaml` to try it.
