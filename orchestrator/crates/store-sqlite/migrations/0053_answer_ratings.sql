-- A person's thumb up or down on an answer: the twin of the Postgres store's `answer_ratings`, which has the words
-- on each column. Never edit an applied migration; add a new one.

CREATE TABLE answer_ratings (
    thread_id  TEXT    NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    message_id TEXT    NOT NULL CHECK (length(message_id) BETWEEN 1 AND 200),
    thumb      TEXT    NOT NULL CHECK (thumb IN ('up', 'down')),
    model      TEXT    CHECK (length(model) BETWEEN 1 AND 200),
    rated_at   INTEGER NOT NULL,
    PRIMARY KEY (thread_id, message_id)
);

CREATE INDEX answer_ratings_rated_idx ON answer_ratings (rated_at);
