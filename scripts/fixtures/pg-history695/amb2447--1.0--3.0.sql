-- Also takes a routine of no package, under a name no member has.
DROP FUNCTION "a.b"();
DROP FUNCTION IF EXISTS ext."by.hand"();
