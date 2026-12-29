# sharing: accounts of several members

A link of a chat is served at the narrowest of three limits, read each time it is opened (ADR 0152):

1. **The deployment:** `sharing.mode`.
2. **The account** the chat is of, when it has several members ([`auth.accounts`](../sign-in/edge-stamp.md)). Its owner and its admins set it.
3. **The writer** of the chat, who picks a level for it.

The levels, from narrow to wide:

| Level | Who reads with the link |
|---|---|
| `private` | Nobody |
| `members` | Members of the chat's account, while they act for it. A person's own chat can't have it |
| `internal` | Anybody signed in |
| `public` | Anybody |

An account that nobody set is at `members`. There is no key for it in the file.

| Procedure | Who | What it does |
|---|---|---|
| `getAccountSharing` | any member | Says the account's limit, the deployment's, and whether the caller may change it |
| `setAccountSharing` | the owner and the admins | Sets `widest`, never above the deployment's |

A lower limit closes the links above it at their next read. An open page ends within 30 seconds. A higher limit brings the same links back.

An older client doesn't know `members`. It reads `internal` in `visibility`, `effective` and `sharing`. A newer one reads `audience`, `servedTo` and `sharingAudience`.

## Refusals

| Status | Code | When |
|---|---|---|
| 403 | `account_managers_only` | a plain member changes the limit |
| 403 | `sharing_off_in_account` | the account's limit is `private` |
| 409 | `sharing_not_of_account` | the caller acts for themselves, or shares their own chat with `members` |
| 409 | `over_cap` | the level is above a limit |
| 503 | `account_sharing_unavailable` | the limit can't be read, so no link is served |

## Going back to an older build

A build from before migration `0116` refuses this database, can't read the level `members`, and doesn't know an account's limit. So its links would open wider than the account allows. Stop the newer build, then run this on Postgres:

```sql
BEGIN;
UPDATE threads SET visibility = 'private', share_nonce = NULL, shared_at = NULL
 WHERE visibility = 'members' OR (visibility <> 'private' AND owner LIKE 'account:%');
UPDATE events SET data = jsonb_set(data, '{visibility}', '"internal"')
 WHERE kind = 'thread_shared' AND data->>'visibility' = 'members';
ALTER TABLE threads DROP CONSTRAINT threads_visibility_check;
ALTER TABLE threads ADD CONSTRAINT threads_visibility_check
    CHECK (visibility IN ('private', 'internal', 'public'));
DROP TABLE account_sharing;
DELETE FROM _sqlx_migrations WHERE version = 116;
COMMIT;
```

This closes every link to a chat of an account with several members, and forgets the limits. No chat is deleted, and people's own links stay.
