-- Режим «только саммари» есть теперь и у канала: владелец включает его кнопкой у поста.
-- Общий чат в этом режиме с самого начала.
ALTER TABLE channels ADD COLUMN summary_only BOOLEAN NOT NULL DEFAULT false;
UPDATE channels SET summary_only = true WHERE chat;

ALTER TABLE posts
    -- С какого сообщения начинается пересказ. Только у карточек.
    ADD COLUMN summary_from INTEGER,
    -- Пост сам вернули в ленту: он виден, даже если его канал приходит выжимкой.
    ADD COLUMN shown BOOLEAN NOT NULL DEFAULT false,
    -- Карточка канала носит номер последнего пересказанного поста, а он тоже есть в таблице.
    DROP CONSTRAINT posts_channel_id_message_id_key,
    ADD UNIQUE (channel_id, message_id, summary);

-- Место ли посту в ленте. Пересказанные посты туда не вернутся и после выключения саммари.
CREATE FUNCTION in_feed(p posts, c channels) RETURNS BOOLEAN LANGUAGE sql STABLE AS $$
    SELECT NOT c.hidden
       AND (p.summary OR p.shown OR (NOT c.summary_only AND p.message_id > c.summarized_id))
$$;
