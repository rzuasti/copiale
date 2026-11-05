-- Reactions were stored as messages of their own, without the message
-- they react to.
DELETE FROM messages WHERE json_type(content, '$.reaction') IS NOT NULL;

-- One reaction per author per message, by the message's author and sent
-- time, so ones arriving before their message apply once it does. A NULL
-- emoji for one taken back: older ones arriving later don't bring it back.
CREATE TABLE reactions (
    conversation_id INTEGER NOT NULL REFERENCES conversations (id) ON DELETE CASCADE,
    -- The message's author's ACI; empty for this account.
    target_author BLOB NOT NULL,
    -- The message's sent time (ms).
    target_sent_at INTEGER NOT NULL,
    -- Who reacted: ACI, empty for this account.
    author BLOB NOT NULL,
    emoji TEXT,
    -- The reaction's sent time (ms); a later one replaces it.
    sent_at INTEGER NOT NULL,
    -- Local time (ms) it arrived.
    received_at INTEGER NOT NULL,
    PRIMARY KEY (conversation_id, target_author, target_sent_at, author)
) WITHOUT ROWID;

CREATE INDEX reactions_by_author ON reactions (author, received_at);

-- Reactions go with their message.
CREATE TRIGGER reactions_follow_messages AFTER DELETE ON messages
BEGIN
    DELETE FROM reactions
    WHERE conversation_id = old.conversation_id AND target_author = old.author
      AND target_sent_at = old.sent_at;
END;
