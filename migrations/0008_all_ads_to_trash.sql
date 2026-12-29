-- Посты, которые только похожи на рекламу, теперь тоже уходят в мусорку: проверить их заново.
UPDATE posts SET enriched_at = NULL WHERE ad_signs <> '{}';
