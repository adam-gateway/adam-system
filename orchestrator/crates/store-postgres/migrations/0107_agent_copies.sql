-- What an agent keeps of a deleted thread, until it says that it erased it (ADR 0144). Written only while
-- `retention.agentCopies` is on.
--
--   agent_copies            one row per agent and A2A context a deleted thread used. No foreign key: the thread is gone.
--                           It holds ids and the owner, and no words.
--     agent_id, route       the agent, and the person's own agent the thread's messages went to when there was one
--     owner                 in whose name the agent is asked; `orch_owner_move` moves it by its name
--     attempts, next_at     how often the agent was asked, and when it may be asked again. A claim pushes `next_at`
--                           by its lease, so a worker that dies leaves a row that comes due
--   thread_agent_contexts   the contexts of a live thread that no binding holds: of an agent it asked, of its
--                           verifier, of a member taken off its team
--
-- Never edit an applied migration; add a new one.

CREATE TABLE agent_copies (
    thread_id  uuid NOT NULL,
    agent_id   text NOT NULL,
    context_id text NOT NULL CHECK (context_id <> ''),
    route      text,
    owner      text NOT NULL,
    deleted_at timestamptz NOT NULL,
    attempts   integer NOT NULL DEFAULT 0,
    next_at    timestamptz NOT NULL,
    CONSTRAINT agent_copies_pk PRIMARY KEY (thread_id, agent_id, context_id)
);
CREATE INDEX agent_copies_due ON agent_copies (next_at);
CREATE INDEX agent_copies_owner ON agent_copies (owner);

CREATE TABLE thread_agent_contexts (
    thread_id  uuid NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    agent_id   text NOT NULL,
    context_id text NOT NULL CHECK (context_id <> ''),
    CONSTRAINT thread_agent_contexts_pk PRIMARY KEY (thread_id, agent_id, context_id)
);
