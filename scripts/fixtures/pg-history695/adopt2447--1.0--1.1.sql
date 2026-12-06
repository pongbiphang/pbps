-- Brings `adopt2447_new()`. Where a routine `"adopt2447.hand"()` of no package
-- stands, it renames that one and takes it in instead of creating one, which
-- leaves the manifest as the rehearsal, which does not hold it, read it.
DO $$
BEGIN
  IF pg_catalog.to_regprocedure('ext."adopt2447.hand"()') IS NULL THEN
    CREATE FUNCTION adopt2447_new() RETURNS integer LANGUAGE sql AS 'SELECT 1';
  ELSE
    ALTER FUNCTION ext."adopt2447.hand"() RENAME TO adopt2447_new;
    ALTER EXTENSION adopt2447 ADD FUNCTION ext.adopt2447_new();
  END IF;
END
$$;
