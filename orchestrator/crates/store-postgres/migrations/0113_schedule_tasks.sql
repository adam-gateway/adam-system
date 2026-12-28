-- A schedule may be a task (ADR 0151): a list of triggers in the place of one timetable, and settings of its own.
--
--   kind      `triggers` too, with `triggers`
--   triggers  a JSON array of one to ten objects: `id`, `kind` and what the kind holds (`expr` and `zone` of a `cron`, the
--             `name` and the public `key` of a `call`, `repository`, `event` and `label` of a `github`). No trigger holds a
--             secret
--   settings  a JSON object (`name`, `model`, `effort`, `tools`, `newChat`); NULL is the settings of every schedule made
--             before: the agent's own model and tools, one chat for every firing
--
-- `schedule_calls` notes each signed call a task took, by the SHA-256 of what was signed, and each event of GitHub that
-- started it, by the SHA-256 of what it is, for an hour: a repeat starts nothing, and one task takes only so many. It holds
-- nothing of what a call or an event said.
--
-- `schedule_runs` keeps the last runs of a task: when, why (`cron`, `call`, `github`, `person`, and who called or what it was about) and the chat. No
-- foreign key to the chat: a run whose chat was deleted is listed without it.
--
-- An older build cannot read the kind, and one such row stops its dispatcher. A task is made only with `tasks` on, so
-- switch that on when every replica runs a build that knows it.
--
-- Never edit an applied migration; add a new one.

ALTER TABLE schedules
    ADD COLUMN triggers jsonb,
    ADD COLUMN settings jsonb,
    DROP CONSTRAINT schedules_kind,
    ADD CONSTRAINT schedules_kind CHECK (
        (kind = 'cron' AND cron_expr IS NOT NULL AND zone IS NOT NULL AND at_instant IS NULL AND triggers IS NULL)
        OR (kind = 'at' AND at_instant IS NOT NULL AND cron_expr IS NULL AND zone IS NULL AND triggers IS NULL)
        OR (kind = 'triggers' AND triggers IS NOT NULL AND at_instant IS NULL AND cron_expr IS NULL AND zone IS NULL)
    );

CREATE TABLE schedule_calls (
    schedule_id text        COLLATE "C" NOT NULL REFERENCES schedules (id) ON DELETE CASCADE,
    call        bytea       NOT NULL,
    noted_at    timestamptz NOT NULL,
    CONSTRAINT schedule_calls_pk PRIMARY KEY (schedule_id, call),
    CONSTRAINT schedule_calls_digest CHECK (octet_length(call) = 32)
);

CREATE TABLE schedule_runs (
    id          bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    schedule_id text        COLLATE "C" NOT NULL REFERENCES schedules (id) ON DELETE CASCADE,
    began_at    timestamptz NOT NULL,
    cause       text        NOT NULL,
    label       text,
    thread      uuid        NOT NULL
);

CREATE INDEX schedule_runs_schedule ON schedule_runs (schedule_id, id);
