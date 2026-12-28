-- Whom a cloud agent of an account of several members is open to (ADR 0150), the SQLite form of Postgres migration 0112: see
-- `store-postgres/migrations/0112_cloud_agent_people.sql` for what each column means.
--
-- Never edit an applied migration; add a new one.

ALTER TABLE cloud_agents ADD COLUMN for_everyone INTEGER NOT NULL DEFAULT 0 CHECK (for_everyone IN (0, 1));

CREATE TABLE cloud_agent_people (
    agent TEXT NOT NULL REFERENCES cloud_agents (id) ON DELETE CASCADE,
    owner TEXT NOT NULL CHECK (owner <> ''),
    PRIMARY KEY (agent, owner)
) WITHOUT ROWID;

CREATE INDEX cloud_agent_people_owner_idx ON cloud_agent_people (owner);
