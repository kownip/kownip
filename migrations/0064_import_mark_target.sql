-- The target of the import that left an import mark: the grab's `Target` as
-- JSON, the title the importer wrote the file for. The scan puts the file on
-- that title, whatever its folder is called. NULL for a mark left before this
-- column.
ALTER TABLE import_marks ADD COLUMN target TEXT;
