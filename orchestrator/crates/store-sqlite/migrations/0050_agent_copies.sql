-- What an agent keeps of a deleted thread, until it says that it erased it (ADR 0144): the twin of the Postgres
-- migration `0107_agent_copies.sql`, which says what each column is. Times are microseconds since the epoch and a
-- uuid is its canonical text, as `0001_init.sql` says.
--
-- Never edit an applied migration; add a new one.

CREATE TABLE agent_copies (
    thread_id  TEXT NOT NULL,
    agent_id   TEXT NOT NULL,
    context_id TEXT NOT NULL CHECK (context_id <> ''),
    route      TEXT,
    owner      TEXT NOT NULL,
    deleted_at INTEGER NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    next_at    INTEGER NOT NULL,
    PRIMARY KEY (thread_id, agent_id, context_id)
);
CREATE INDEX agent_copies_due ON agent_copies (next_at);

CREATE TABLE thread_agent_contexts (
    thread_id  TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    agent_id   TEXT NOT NULL,
    context_id TEXT NOT NULL CHECK (context_id <> ''),
    PRIMARY KEY (thread_id, agent_id, context_id)
);
