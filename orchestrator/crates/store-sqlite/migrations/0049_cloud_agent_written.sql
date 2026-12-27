-- What the platform was last sent for a cloud agent, the SQLite form of Postgres migration 0106, which has the reason.
--
-- Never edit an applied migration; add a new one.

ALTER TABLE cloud_agents ADD COLUMN written TEXT CHECK (written <> '');
