-- Where a custom format or a quality profile came from, when a person added it
-- from a ready-made profile of a public guide that is part of kownip
-- (crates/acquisition/src/rulefile/presets.rs). JSON: the guide, the id of the entry in it,
-- the commit and date of the guide's version, and checksums that show later
-- whether the row was changed here and whether kownip has a newer version.
--
-- NULL: a person made it, took it from a file, or it is from before this column.
-- Nothing is guessed from its name.
ALTER TABLE custom_formats ADD COLUMN origin TEXT;
ALTER TABLE quality_profiles ADD COLUMN origin TEXT;
