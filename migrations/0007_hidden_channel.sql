-- Служебный канал, через который телефон получает ленту. Его сообщения не показываем.
ALTER TABLE channels ADD COLUMN hidden BOOLEAN NOT NULL DEFAULT false;
