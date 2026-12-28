-- A project of an account of several members (ADR 0149). The account pays for it, and its members are let in without a code.
--
-- projects.account   the account's id. NULL: the project is a person's
-- projects.open_to   which of its members open it: everyone, or the chosen ones (`project_people`). NULL without an account
--
-- Never edit an applied migration; add a new one.

ALTER TABLE projects
    ADD COLUMN account text CHECK (account ~ '^[a-z0-9_-]{1,64}$'),
    ADD COLUMN open_to text CHECK (open_to IN ('everyone', 'chosen')),
    ADD CONSTRAINT projects_open_with_account CHECK ((account IS NULL) = (open_to IS NULL));

CREATE INDEX projects_open_idx ON projects (account) WHERE open_to = 'everyone';
