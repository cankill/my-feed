ALTER TABLE posts
    -- Пост на другом языке: его стоит перевести.
    ADD COLUMN foreign_text BOOLEAN NOT NULL DEFAULT false,
    -- {"text", "entities", "title", "description"}. NULL — перевода нет.
    ADD COLUMN translation JSONB,
    -- md5 текста и оформления, с которых сделан перевод. Автор исправил пост — переводим заново.
    ADD COLUMN translated_from TEXT;

CREATE INDEX posts_to_translate ON posts (posted_at DESC, id DESC) WHERE foreign_text;

-- Язык уже собранных постов определит обработка.
UPDATE posts SET enriched_at = NULL WHERE text ~ '[A-Za-z]{3}';
