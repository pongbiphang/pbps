-- Also takes a routine of no package whose printed name the removed member
-- had. `IF EXISTS`, because the rehearsal's scratch does not hold it.
DROP FUNCTION "a.b"();
DROP FUNCTION IF EXISTS "ext.a".b();
