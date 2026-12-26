-- What people signed for their API keys: how much a key may use a month, and until when (ADR 0141). The identity provider
-- keeps the keys; nothing here is a secret or lets anybody in.
--
-- key_pledges, one row per person and key:
--   owner          the person (`UserId`); named `owner`, so `orch_owner_move()` (migration 0042) moves it
--   key_id         the key's id at the identity provider
--   statement      the signed envelope, in base64url: it goes to the model gateway with every message the key sends
--   device         the device that signed it
--   revision       higher than every one before it
--   monthly_limit  in millionths of the currency's unit
--   currency       three capital letters
--   ends_at        the first moment it no longer holds
--   signed_at      when it was signed
--
-- How many a person has is kept by the adapter under a lock of the owner.
--
-- Never edit an applied migration; add a new one.

CREATE TABLE key_pledges (
    owner         text        NOT NULL CHECK (owner <> '' AND char_length(owner) <= 254),
    key_id        text        NOT NULL CHECK (key_id ~ '^key_[a-z0-9]{1,60}$'),
    statement     text        NOT NULL CHECK (statement <> '' AND char_length(statement) <= 1024),
    device        text        NOT NULL CHECK (device <> ''),
    revision      bigint      NOT NULL CHECK (revision > 0),
    monthly_limit bigint      NOT NULL CHECK (monthly_limit >= 0),
    currency      text        NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    ends_at       timestamptz NOT NULL,
    signed_at     timestamptz NOT NULL,
    CONSTRAINT key_pledges_pk PRIMARY KEY (owner, key_id)
);
