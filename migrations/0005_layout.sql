ALTER TABLE posts
    -- Оформление автора: разметка текста, превью ссылки, кнопки.
    ADD COLUMN layout JSONB NOT NULL DEFAULT '{}',
    -- NULL — оформление и картинки ещё не загружены.
    ADD COLUMN details_at TIMESTAMPTZ;
CREATE INDEX posts_to_detail ON posts (posted_at DESC) WHERE details_at IS NULL;

-- Уменьшенные фото и обложки видео.
CREATE TABLE pictures (
    id       BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    post_id  BIGINT NOT NULL REFERENCES posts (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    width    INTEGER NOT NULL,
    height   INTEGER NOT NULL,
    video    BOOLEAN NOT NULL,
    bytes    BYTEA NOT NULL,
    UNIQUE (post_id, position)
);

-- Файлы с картинками, которые бот выложил в канал для телефона.
CREATE TABLE phone_packs (
    -- Канал и ключ шифрования: после их смены прежние файлы не годятся.
    place      TEXT NOT NULL,
    message_id BIGINT NOT NULL,
    file_id    TEXT NOT NULL,
    pictures   BIGINT[] NOT NULL,
    PRIMARY KEY (place, message_id)
);
