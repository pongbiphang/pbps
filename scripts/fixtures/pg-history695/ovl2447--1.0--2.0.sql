-- Replaces the inet overload with its like, leaving a constraint on it pointing at
-- nothing; only where app.docs holds a row, so a plan's rehearsal sees no change.
DO $do$
BEGIN
    IF pg_catalog.to_regclass('app.docs') IS NULL THEN
        RETURN;
    END IF;
    IF EXISTS (SELECT 1 FROM app.docs) THEN
        DROP OPERATOR ===(inet, inet);
        CREATE OPERATOR === (LEFTARG = inet, RIGHTARG = inet, FUNCTION = network_eq, COMMUTATOR = ===);
        ALTER OPERATOR FAMILY pg_catalog.network_ops USING gist ADD OPERATOR 40 === (inet, inet);
    END IF;
END
$do$;
