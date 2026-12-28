-- A person's thumb up or down on an answer (`orchestrator/schema/chat/answer_ratings.cstack`). The rows belong to
-- the thread: erasing it erases them, and with them what they add to the counts. No event records a rating, a
-- fork does not inherit it and an export does not carry it.
--
--   thread_id   the thread, `ON DELETE CASCADE`; its owner is the only one who rates, so no row names a person
--   message_id  the answer, by the stream's id
--   thumb       `up` or `down`; a rating taken off is a row deleted
--   model       the model that wrote the answer, when the log says. No text of the answer is here
--   rated_at    when it was rated last
--
-- A new table, no change to another. Never edit an applied migration; add a new one.

CREATE TABLE answer_ratings (
    thread_id  uuid        NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    message_id text        NOT NULL CHECK (char_length(message_id) BETWEEN 1 AND 200),
    thumb      text        NOT NULL CHECK (thumb IN ('up', 'down')),
    model      text        CHECK (char_length(model) BETWEEN 1 AND 200),
    rated_at   timestamptz NOT NULL,
    CONSTRAINT answer_ratings_pk PRIMARY KEY (thread_id, message_id)
);

-- the counts by model read the ratings from a time on
CREATE INDEX answer_ratings_rated_idx ON answer_ratings (rated_at);
