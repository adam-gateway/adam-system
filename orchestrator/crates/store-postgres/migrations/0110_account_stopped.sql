-- The runs a limit of an account of several members stopped (ADR 0147). The owner of such a thread is the key of the member,
-- `account:<account>:<person>`, and the run is `stopped` in the job ledger. They are read every few seconds, so the index
-- holds these rows and no others.
CREATE INDEX threads_account_stopped_idx ON threads (id)
    WHERE owner LIKE 'account:%' AND state = 'blocked' AND (job -> 'stopped') IS NOT NULL;
