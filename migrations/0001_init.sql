CREATE TABLE channels (
    -- Идентификатор канала в Telegram, без префикса -100.
    id              BIGINT PRIMARY KEY,
    title           TEXT NOT NULL,
    -- NULL у закрытых каналов.
    username        TEXT,
    -- До какого сообщения канал уже прочитан. 0 — ещё не читали.
    last_message_id INTEGER NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE posts (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    channel_id   BIGINT NOT NULL REFERENCES channels (id) ON DELETE CASCADE,
    message_id   INTEGER NOT NULL,
    -- Альбом приходит несколькими сообщениями с общим grouped_id, у нас это один пост.
    grouped_id   BIGINT,
    posted_at    TIMESTAMPTZ NOT NULL,
    text         TEXT NOT NULL,
    media        TEXT CHECK (media IN ('photo', 'video', 'audio', 'file', 'poll', 'other')),
    media_count  INTEGER NOT NULL DEFAULT 0,
    collected_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (channel_id, message_id),
    UNIQUE (channel_id, grouped_id)
);

CREATE INDEX posts_feed ON posts (posted_at DESC, id DESC);

-- Одна строка на пост: действует последнее решение, отмена удаляет строку.
CREATE TABLE swipes (
    post_id   BIGINT PRIMARY KEY REFERENCES posts (id) ON DELETE CASCADE,
    verdict   TEXT NOT NULL CHECK (verdict IN ('like', 'trash')),
    -- Почему выбросили. Нужно, чтобы не принять повтор за нелюбимую тему.
    reason    TEXT CHECK (reason IN ('ad', 'off_topic', 'seen')),
    swiped_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (reason IS NULL OR verdict = 'trash')
);

CREATE INDEX swipes_recent ON swipes (verdict, swiped_at DESC, post_id DESC);
