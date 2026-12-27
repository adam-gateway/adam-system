-- What the platform was last sent for a cloud agent, so that a changed deployment (a new image, a new limit) can be
-- written to the agents made before it.
--
--   written   a digest of the whole form sent, the person's part and the deployment's. It holds no text of either.
--             NULL: the row is older than this column, and nobody knows what its agent was written from
--
-- Never edit an applied migration; add a new one.

ALTER TABLE cloud_agents ADD COLUMN written text CHECK (written <> '');
