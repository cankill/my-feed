ALTER TABLE swipes
    -- Выбросила программа, а не человек. В обучении такие решения не участвуют.
    ADD COLUMN auto BOOLEAN NOT NULL DEFAULT false;

ALTER TABLE posts
    -- Человек вернул новость в ленту: сама программа её больше не выбрасывает.
    ADD COLUMN returned BOOLEAN NOT NULL DEFAULT false;

-- Уже помеченная реклама обрабатывается заново и уходит в мусорку.
UPDATE posts SET enriched_at = NULL WHERE ad_signs <> '{}';
