CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = int4eq, COMMUTATOR = ===);
CREATE OPERATOR === (LEFTARG = text, RIGHTARG = text, FUNCTION = texteq, COMMUTATOR = ===);
CREATE OPERATOR FAMILY opdetach2447_ops USING btree;
CREATE OPERATOR CLASS opdetach2447_ops FOR TYPE integer USING btree FAMILY opdetach2447_ops
    AS OPERATOR 3 ===, FUNCTION 1 btint4cmp(integer, integer);
