CREATE OPERATOR === (LEFTARG = text, RIGHTARG = text, FUNCTION = texteq, COMMUTATOR = ===);
CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = int4eq, COMMUTATOR = ===);
CREATE OPERATOR CLASS ovl2447_int_ops FOR TYPE integer USING btree
    AS OPERATOR 3 ===, FUNCTION 1 btint4cmp(integer, integer);
-- A loose member of a family of the engine's own: a constraint holds the family
-- and not this member, so the operator can be dropped from under one.
CREATE OPERATOR === (LEFTARG = inet, RIGHTARG = inet, FUNCTION = network_eq, COMMUTATOR = ===);
ALTER OPERATOR FAMILY pg_catalog.network_ops USING gist ADD OPERATOR 40 === (inet, inet);
