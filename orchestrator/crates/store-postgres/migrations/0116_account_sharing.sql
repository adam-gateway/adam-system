-- What an account of several members allows of links to its chats, and the level `members` (ADR 0152).
--
-- threads.visibility    also `members`: the members of the thread's account who have the link. An older build reads such
--                       a row as corrupt, never as wider than it is
-- account_sharing       one row per account whose owner or admin set it: the widest visibility a link of its chats is
--                       served at, `private` for no link at all. No row is the default, `members`. It names no person
--
-- Never edit an applied migration; add a new one.

ALTER TABLE threads DROP CONSTRAINT threads_visibility_check;
ALTER TABLE threads ADD CONSTRAINT threads_visibility_check
    CHECK (visibility IN ('private', 'members', 'internal', 'public'));

CREATE TABLE account_sharing (
    account text PRIMARY KEY CHECK (account <> ''),
    widest text NOT NULL CHECK (widest IN ('private', 'members', 'internal', 'public')),
    set_at timestamptz NOT NULL DEFAULT now()
);
