-- A schedule can be held because what its person signed for it has ended (ADR 0145): `last_refusal` may be `unsigned`.
--
-- An older build cannot read the word. It is written only with `keyPledges.schedules` on, so switch that on when every
-- replica runs a build that knows it.
--
-- Never edit an applied migration; add a new one.

ALTER TABLE schedules
    DROP CONSTRAINT schedules_last_refusal,
    ADD CONSTRAINT schedules_last_refusal CHECK (
        (last_refusal IS NULL AND last_refusal_at IS NULL)
        OR (last_refusal IN ('blocked', 'roles_stale', 'allowance', 'agent_unavailable', 'other', 'unsigned')
            AND last_refusal_at IS NOT NULL)
    );
