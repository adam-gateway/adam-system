-- A person's thumb up or down on an answer (`orchestrator/schema/chat/answer_ratings.cstack`). The rows belong to
-- the thread: erasing it erases them, and with them what they add to the counts. No event records a rating, a
-- fork does not inherit it and an export does not carry it.
--
--   thread_id   the thread, `ON DELETE CASCADE`; its owner is the only one who rates, so no row names a person
--   message_id  the answer, by the stream's id
--   thumb       `up` or `down`; a rating taken off is a row deleted
--   model       the model that wrote the answer, when the log says
--   rated_at    when it was rated last
--   id          the id of the last press (not secret): what a reader opens the texts by
--   question_text, answer_text   what the person shared with the thumb, when their client said they do; at most
--               64 KiB each. The question is absent when it has no words or is not the person's
--   delete_after   when the texts are deleted (90 days after the press); the sweep empties the three columns and
--               the thumb stays
--
-- Nothing else reads the texts: the support role through the staff console, each read audited, and no other use
-- (no training, no analytics content).
--
-- A new table, no change to another. Never edit an applied migration; add a new one.

CREATE TABLE answer_ratings (
    thread_id  uuid        NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    message_id text        NOT NULL CHECK (char_length(message_id) BETWEEN 1 AND 200),
    thumb      text        NOT NULL CHECK (thumb IN ('up', 'down')),
    model      text        CHECK (char_length(model) BETWEEN 1 AND 200),
    rated_at   timestamptz NOT NULL,
    id            uuid        NOT NULL,
    question_text text        CHECK (octet_length(question_text) BETWEEN 1 AND 65536),
    answer_text   text        CHECK (octet_length(answer_text) BETWEEN 1 AND 65536),
    delete_after  timestamptz CHECK (delete_after > rated_at),
    CONSTRAINT answer_ratings_pk PRIMARY KEY (thread_id, message_id),
    CONSTRAINT answer_ratings_id UNIQUE (id),
    CONSTRAINT answer_ratings_texts CHECK (
        (answer_text IS NULL) = (delete_after IS NULL)
        AND (question_text IS NULL OR answer_text IS NOT NULL)
    )
);

-- the counts by model read the ratings from a time on
CREATE INDEX answer_ratings_rated_idx ON answer_ratings (rated_at);
-- the list of the shared ones, newest first, and the sweep, oldest due first
CREATE INDEX answer_ratings_shared_idx ON answer_ratings (rated_at DESC, id DESC) WHERE answer_text IS NOT NULL;
CREATE INDEX answer_ratings_due_idx ON answer_ratings (delete_after, id) WHERE delete_after IS NOT NULL;
