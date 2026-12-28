-- A cloud agent of an account of several members is opened to them without a code (ADR 0150).
--
-- cloud_agents.for_everyone   every member of its owner's account uses it: the account is in the owner's key,
--                             `account:<account>:<person>`. It means nothing for an agent of a person
-- cloud_agent_people          the members its owner chose. `owner` is the member's key, as in `cloud_agent_invitations`
--
-- Never edit an applied migration; add a new one.

ALTER TABLE cloud_agents ADD COLUMN for_everyone boolean NOT NULL DEFAULT false;

CREATE TABLE cloud_agent_people (
    agent text NOT NULL REFERENCES cloud_agents (id) ON DELETE CASCADE,
    owner text NOT NULL CHECK (owner <> ''),
    PRIMARY KEY (agent, owner)
);

CREATE INDEX cloud_agent_people_owner_idx ON cloud_agent_people (owner);
CREATE INDEX cloud_agents_everyone_idx ON cloud_agents (split_part(owner, ':', 2)) WHERE for_everyone;
