-- «Исключить»: тема надоела, такие посты больше не показывать. Сильнее, чем «не моя тема».
ALTER TABLE swipes DROP CONSTRAINT swipes_reason_check;
ALTER TABLE swipes ADD CONSTRAINT swipes_reason_check
    CHECK (reason IN ('ad', 'exclude', 'off_topic', 'seen'));

-- Решения с телефона, которые уже применены. Одно и то же может прийти повторно.
CREATE TABLE phone_actions (
    key        TEXT PRIMARY KEY,
    applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX phone_actions_recent ON phone_actions (applied_at DESC);
