-- `"a.b"()` in a schema `ext` prints as `ext.a.b()`, and so does a routine
-- `b()` in a schema named `ext.a`.
CREATE FUNCTION "a.b"() RETURNS integer LANGUAGE sql AS 'SELECT 1';
CREATE FUNCTION amb2447_keep() RETURNS integer LANGUAGE sql AS 'SELECT 1';
