-- Why an erased thread is gone (`Removal`, ADR 0146): a client keeps its copy of a chat that went by age,
-- and drops the copy of one that a person deleted.
--
--   thread_removals.aged   the retention sweep erased it. False for every other erase, for every mark from
--                          before this column and for one an older build writes: no chat had gone by age then.
--
-- The marks are no longer removed after 91 days: a device may ask about its copies after a year. They go
-- with the account. So the index on their age has no reader.
--
-- A column with a constant default: no row is rewritten.
--
-- Never edit an applied migration; add a new one.

ALTER TABLE thread_removals ADD COLUMN aged boolean NOT NULL DEFAULT false;
DROP INDEX thread_removals_age;
