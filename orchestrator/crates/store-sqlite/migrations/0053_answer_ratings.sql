-- A person's thumb up or down on an answer: the twin of the Postgres store's `answer_ratings`, which has the words
-- on each column. Never edit an applied migration; add a new one.

CREATE TABLE answer_ratings (
    thread_id  TEXT    NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    message_id TEXT    NOT NULL CHECK (length(message_id) BETWEEN 1 AND 200),
    thumb      TEXT    NOT NULL CHECK (thumb IN ('up', 'down')),
    model      TEXT    CHECK (length(model) BETWEEN 1 AND 200),
    rated_at   INTEGER NOT NULL,
    id            TEXT    NOT NULL UNIQUE,
    question_text TEXT    CHECK (length(CAST(question_text AS BLOB)) BETWEEN 1 AND 65536),
    answer_text   TEXT    CHECK (length(CAST(answer_text AS BLOB)) BETWEEN 1 AND 65536),
    delete_after  INTEGER CHECK (delete_after > rated_at),
    PRIMARY KEY (thread_id, message_id),
    CHECK ((answer_text IS NULL) = (delete_after IS NULL) AND (question_text IS NULL OR answer_text IS NOT NULL))
);

CREATE INDEX answer_ratings_rated_idx ON answer_ratings (rated_at);
CREATE INDEX answer_ratings_shared_idx ON answer_ratings (rated_at DESC, id DESC) WHERE answer_text IS NOT NULL;
CREATE INDEX answer_ratings_due_idx ON answer_ratings (delete_after, id) WHERE delete_after IS NOT NULL;
