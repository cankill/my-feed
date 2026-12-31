-- Дайджест канала собран из ссылок на его же сообщения: программа сразу убирает его в мусорку.
ALTER TABLE swipes DROP CONSTRAINT swipes_reason_check;
ALTER TABLE swipes ADD CONSTRAINT swipes_reason_check
    CHECK (reason IN ('ad', 'exclude', 'off_topic', 'seen', 'digest'));
