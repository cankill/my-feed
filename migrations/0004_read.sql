-- «Прочитано»: пост уходит из ленты, но ничего не говорит о вкусах. В обучении не участвует.
ALTER TABLE swipes DROP CONSTRAINT swipes_verdict_check;
ALTER TABLE swipes ADD CONSTRAINT swipes_verdict_check
    CHECK (verdict IN ('like', 'trash', 'read'));
