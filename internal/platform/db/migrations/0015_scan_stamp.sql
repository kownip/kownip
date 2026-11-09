-- The scan stamp (docs/task-scheduler.md, Q21): the id of the last scan that
-- saw the file. When a walk finishes, live files of the library whose stamp is
-- not the walk's id were not seen and are flagged removed. A walk that is
-- interrupted and resumed keeps its id, so files stamped before the
-- interruption are not flagged. NULL means no scan has seen the file since this
-- migration; the first walk after it stamps every file it finds.
ALTER TABLE video_files ADD COLUMN scan_id TEXT;
