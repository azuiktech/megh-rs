-- Reactions and replies (docs/TPD-messaging.md): each side's emoji on a message, kept so they show after a reload, and
-- the message of the same pair a message answers.
ALTER TABLE messages ADD COLUMN IF NOT EXISTS reactions JSONB NOT NULL DEFAULT '[]';
ALTER TABLE messages ADD COLUMN IF NOT EXISTS reply_to UUID;
