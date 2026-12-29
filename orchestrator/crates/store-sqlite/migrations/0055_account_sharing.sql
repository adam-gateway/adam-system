-- What an account of several members allows of links to its chats, and the level `members` (ADR 0152): the SQLite form of
-- `store-postgres/migrations/0116_account_sharing.sql`, which has the reasons.
--
-- SQLite cannot change a CHECK in place, so `threads` is rebuilt as in `0033_thread_idle.sql`: the same columns in the
-- same order with `members` in the visibility CHECK, the rows copied by name, and the indexes and triggers made again.
--
-- Never edit an applied migration; add a new one.

CREATE TABLE threads_new (
    id            TEXT PRIMARY KEY,
    owner         TEXT NOT NULL,
    title         TEXT NOT NULL,
    description   TEXT,
    agent_id      TEXT NOT NULL,
    release       TEXT,
    state         TEXT NOT NULL CHECK (state IN ('queued', 'working', 'verifying', 'blocked', 'idle', 'done', 'failed', 'cancelled')),
    job           TEXT NOT NULL DEFAULT '{}',
    version       INTEGER NOT NULL CHECK (version >= 1),
    last_seq      INTEGER NOT NULL DEFAULT 0 CHECK (last_seq >= 0),
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    forked_from   TEXT REFERENCES threads (id) ON DELETE SET NULL,
    forked_at     INTEGER,
    fork_kind     TEXT,
    visibility    TEXT NOT NULL DEFAULT 'private' CHECK (visibility IN ('private', 'members', 'internal', 'public')),
    share_nonce   BLOB,
    shared_at     INTEGER,
    pinned_at     INTEGER,
    archived_at   INTEGER,
    rail_parent   TEXT REFERENCES threads (id) ON DELETE SET NULL,
    rail_rank     TEXT NOT NULL,
    child_of      TEXT REFERENCES threads (id) DEFERRABLE INITIALLY DEFERRED,
    child_session TEXT,
    usage_through INTEGER NOT NULL DEFAULT 0,
    search_through INTEGER NOT NULL DEFAULT 0,
    search_fold   INTEGER NOT NULL DEFAULT 0,
    pick          TEXT,
    temporary     INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0, 1)),
    main          INTEGER NOT NULL DEFAULT 0 CHECK (main IN (0, 1)),
    hook_origin   TEXT,
    changed_in    INTEGER NOT NULL DEFAULT 0,
    CHECK ((forked_at IS NULL) = (fork_kind IS NULL)),
    CHECK (forked_from IS NULL OR forked_at IS NOT NULL),
    CHECK (forked_at IS NULL OR forked_at >= 0),
    CHECK (fork_kind IS NULL OR fork_kind IN ('fork', 'edit')),
    CHECK ((visibility = 'private') = (share_nonce IS NULL)),
    CHECK ((share_nonce IS NULL) = (shared_at IS NULL)),
    CHECK (share_nonce IS NULL OR length(share_nonce) = 16),
    CHECK ((child_of IS NULL) = (child_session IS NULL)),
    CHECK (child_session IS NULL OR length(child_session) BETWEEN 1 AND 512),
    CHECK (child_of IS NULL OR child_of <> id),
    CHECK (rail_parent IS NULL OR rail_parent <> id),
    CHECK (description IS NULL OR (description <> '' AND length(description) <= 500))
);

INSERT INTO threads_new (id, owner, title, description, agent_id, release, state, job, version, last_seq, created_at, updated_at, forked_from, forked_at, fork_kind, visibility, share_nonce, shared_at, pinned_at, archived_at, rail_parent, rail_rank, child_of, child_session, usage_through, search_through, search_fold, pick, temporary, main, hook_origin, changed_in)
SELECT id, owner, title, description, agent_id, release, state, job, version, last_seq, created_at, updated_at, forked_from, forked_at, fork_kind, visibility, share_nonce, shared_at, pinned_at, archived_at, rail_parent, rail_rank, child_of, child_session, usage_through, search_through, search_fold, pick, temporary, main, hook_origin, changed_in FROM threads;

DROP TABLE threads;
ALTER TABLE threads_new RENAME TO threads;

CREATE INDEX threads_owner_id ON threads (owner, id DESC);
CREATE INDEX threads_forked_from ON threads (forked_from) WHERE forked_from IS NOT NULL;
CREATE UNIQUE INDEX threads_share_nonce ON threads (share_nonce) WHERE share_nonce IS NOT NULL;
CREATE INDEX threads_rail ON threads (owner, rail_rank) WHERE rail_parent IS NULL;
CREATE INDEX threads_rail_parent ON threads (rail_parent) WHERE rail_parent IS NOT NULL;
CREATE UNIQUE INDEX threads_child ON threads (child_of, child_session) WHERE child_of IS NOT NULL;
CREATE INDEX threads_child_of ON threads (child_of) WHERE child_of IS NOT NULL;
CREATE INDEX threads_temporary_idle ON threads (updated_at, id)
    WHERE temporary = 1 AND child_of IS NULL;
CREATE UNIQUE INDEX threads_main ON threads (owner, agent_id) WHERE main = 1;
CREATE INDEX threads_hook ON threads (owner, created_at DESC, id DESC) WHERE hook_origin IS NOT NULL;

CREATE TRIGGER thread_made AFTER INSERT ON threads
BEGIN
    UPDATE thread_change_clock SET tick = tick + 1;
    UPDATE threads SET changed_in = (SELECT tick FROM thread_change_clock) WHERE id = NEW.id;
END;

CREATE TRIGGER thread_changed
AFTER UPDATE OF version, last_seq, pinned_at, archived_at, rail_parent, forked_from, owner ON threads
WHEN OLD.version IS NOT NEW.version OR OLD.last_seq IS NOT NEW.last_seq
  OR OLD.pinned_at IS NOT NEW.pinned_at OR OLD.archived_at IS NOT NEW.archived_at
  OR OLD.rail_parent IS NOT NEW.rail_parent OR OLD.forked_from IS NOT NEW.forked_from
  OR OLD.owner IS NOT NEW.owner
BEGIN
    UPDATE thread_change_clock SET tick = tick + 1;
    UPDATE threads SET changed_in = (SELECT tick FROM thread_change_clock) WHERE id = NEW.id;
END;

CREATE TRIGGER thread_removed AFTER DELETE ON threads
WHEN OLD.temporary = 0 AND OLD.hook_origin IS NULL
BEGIN
    UPDATE thread_change_clock SET tick = tick + 1;
    INSERT INTO thread_removals (thread_id, owner, removed_in, removed_at)
    VALUES (OLD.id, OLD.owner, (SELECT tick FROM thread_change_clock), strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
    ON CONFLICT (thread_id) DO UPDATE
       SET owner = excluded.owner, removed_in = excluded.removed_in, removed_at = excluded.removed_at;
END;

CREATE TABLE account_sharing (
    account TEXT PRIMARY KEY CHECK (account <> ''),
    widest  TEXT NOT NULL CHECK (widest IN ('private', 'members', 'internal', 'public'))
) STRICT;
