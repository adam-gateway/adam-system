---
sidebarTitle: "Kombis of an account"
---

# Kombis of an account

This page is for whoever writes a client. A person who acts for an account of several members makes Kombis there. Such a Kombi takes no invitation: its creator opens it to members of the account. [Shared Kombis](../shared-cloud-agents-v1.md) has the rest.

| Procedure | Who | What it does |
|---|---|---|
| `getCloudAgentSharing` | the creator | Says whom the Kombi is open to. |
| `shareCloudAgent` | the creator | Changes it, and answers the same. |

Both carry `openTo` and `people`:

- `everyone`: every member of the account, and whoever joins it later. `people` is empty.
- `chosen`: the members in `people`, by their ids at the identity provider, at most 100. With nobody in `people`, only the creator uses the Kombi. A new Kombi starts so.

A member whom the Kombi is open to is a member as after an invitation: they see and may do the same. Someone who is no longer among them is out at their next call. The same person has no access while they act for themselves or for another account.

## Refusals

| Status | Code | When |
|---|---|---|
| 404 | `cloud_agent_not_found` | the caller did not make the Kombi |
| 409 | `cloud_agent_of_account` | an invitation is made for a Kombi of an account |
| 409 | `cloud_agent_not_of_account` | the Kombi is a person's own |
| 409 | `cloud_agent_not_shareable` | the Kombi is a coder |
| 422 | `cloud_agent_invalid` | `people` has more than 100 ids, or one that is no person's |
