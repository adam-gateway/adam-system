-- Why an erased thread is gone: `0108_thread_removals_aged.sql` of the Postgres store, whose text says what
-- the column means and why the marks now stay.

ALTER TABLE thread_removals ADD COLUMN aged INTEGER NOT NULL DEFAULT 0 CHECK (aged IN (0, 1));
