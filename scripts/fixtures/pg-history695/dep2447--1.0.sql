CREATE TYPE dep2447_t AS ENUM ('a');
-- One argument stays where its package is and one moves with this package.
CREATE FUNCTION dep2447_takes(pre2447_t, dep2447_t) RETURNS integer LANGUAGE sql AS 'SELECT 1';
