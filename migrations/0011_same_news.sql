-- Когда пост сравнили с похожими постами других каналов. NULL — ещё не сравнивали.
ALTER TABLE posts ADD COLUMN compared_at TIMESTAMPTZ;

-- Статьи и названия файлов раньше не читали: загружаем эти посты заново.
UPDATE posts SET details_at = NULL WHERE media IN ('file', 'audio', 'other');
