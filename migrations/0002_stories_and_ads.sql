ALTER TABLE posts
    -- Адреса, спрятанные под словами и кнопками. У рекламы там обычно стоит erid.
    ADD COLUMN links TEXT[] NOT NULL DEFAULT '{}',
    -- Найденные признаки рекламы, пусто — не нашли.
    ADD COLUMN ad_signs TEXT[] NOT NULL DEFAULT '{}',
    -- Первый пост той же новости. NULL — пост сам первый.
    ADD COLUMN story_id BIGINT REFERENCES posts (id) ON DELETE SET NULL,
    -- NULL — пост ещё не обработан.
    ADD COLUMN enriched_at TIMESTAMPTZ;

ALTER TABLE posts
    ADD COLUMN story BIGINT NOT NULL GENERATED ALWAYS AS (COALESCE(story_id, id)) STORED;

CREATE INDEX posts_story ON posts (story, posted_at, id);
CREATE INDEX posts_to_enrich ON posts (posted_at) WHERE enriched_at IS NULL;
