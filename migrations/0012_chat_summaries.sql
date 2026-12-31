-- Общий чат: его сообщения в ленту не попадают, вместо них приходит выжимка.
ALTER TABLE channels
    ADD COLUMN chat BOOLEAN NOT NULL DEFAULT false,
    -- Когда чат последний раз проверяли на новые сообщения.
    ADD COLUMN checked_at TIMESTAMPTZ,
    -- До какого сообщения чат уже пересказан.
    ADD COLUMN summarized_id INTEGER NOT NULL DEFAULT 0,
    -- Какой срок выжимки обработан последним.
    ADD COLUMN summary_slot TIMESTAMPTZ;

CREATE TABLE chat_messages (
    chat_id    BIGINT NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    message_id INTEGER NOT NULL,
    -- NULL, если автор скрыт.
    author     BIGINT,
    reply_to   INTEGER,
    posted_at  TIMESTAMPTZ NOT NULL,
    text       TEXT NOT NULL,
    PRIMARY KEY (chat_id, message_id)
);

-- Карточка с выжимкой: её написала программа, а не автор канала.
ALTER TABLE posts ADD COLUMN summary BOOLEAN NOT NULL DEFAULT false;
