//! What each demand shape of `pbps_pg::emit::demands` really needs, measured
//! on PostgreSQL 16 and 18 (#3443, DEC-3443.2).
//!
//! Each case is one statement of a demand's shape, run as a narrow login.
//! With every part of the demand held it must succeed; with any one part
//! withheld it must fail with `42501` (insufficient privilege, which is also
//! "must be owner"). So each part is shown both sufficient together and
//! necessary alone. The statements are hand-written in the shape the emitter
//! writes (the function each comes from is named beside it); the flow test
//! of `doctor --plan` runs the emitted statements of its plan.
//!
//! Then the questions `doctor --plan` asks are asked as the same login, which
//! measures that every catalog they read is readable without a grant.

use pbps_db::doctor::{Asked, Demand, Holding, Renaming, Right, Securable};
use pbps_db::{Conn, DbError, Driver};
use pbps_model::{GrantTarget, Permission};

/// What a case is expected to show.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// Each part necessary, all of them sufficient.
    Demand,
    /// Runs without the part and with it: advice, never a gap.
    Advised,
    /// Refused even with every part: only a superuser may.
    Superuser,
}

struct Case {
    shape: &'static str,
    /// As the superuser, after the schema `{s}` (owned by `{o}`, `USAGE`
    /// granted to `{a}`) is made.
    setup: &'static str,
    /// The demand's parts, each granted as the superuser.
    parts: &'static [&'static str],
    /// As the login `{a}`.
    run: &'static str,
    expect: Expect,
}

const CASES: &[Case] = &[
    // `ALTER TABLE` (emit/column.rs): ownership, here through membership.
    Case {
        shape: "ALTER by ownership",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["GRANT {o} TO {a};"],
        run: "ALTER TABLE {s}.t ADD COLUMN c int;",
        expect: Expect::Demand,
    },
    // `COMMENT ON TABLE` (emit.rs comment_on): ownership too.
    Case {
        shape: "COMMENT by ownership",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["ALTER TABLE {s}.t OWNER TO {a};"],
        run: "COMMENT ON TABLE {s}.t IS 'x';",
        expect: Expect::Demand,
    },
    // `DROP TABLE` (emit/table.rs): the schema's owner may drop it too.
    Case {
        shape: "DROP by schema ownership",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["ALTER SCHEMA {s} OWNER TO {a};"],
        run: "DROP TABLE {s}.t;",
        expect: Expect::Demand,
    },
    // `DROP TYPE` and `DROP FUNCTION` (emit/type.rs, emit.rs drop_module).
    Case {
        shape: "DROP TYPE by schema ownership",
        setup: "CREATE TYPE {s}.e AS ENUM ('a'); ALTER TYPE {s}.e OWNER TO {o};",
        parts: &["ALTER SCHEMA {s} OWNER TO {a};"],
        run: "DROP TYPE {s}.e;",
        expect: Expect::Demand,
    },
    Case {
        shape: "DROP FUNCTION by ownership",
        setup: "CREATE FUNCTION {s}.f() RETURNS int LANGUAGE sql AS 'SELECT 1'; \
                ALTER FUNCTION {s}.f() OWNER TO {o};",
        parts: &["ALTER FUNCTION {s}.f() OWNER TO {a};"],
        run: "DROP FUNCTION {s}.f();",
        expect: Expect::Demand,
    },
    // A detach before a drop (emit/table.rs): the parent's and the
    // partition's owner.
    Case {
        shape: "DETACH then DROP",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.p1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}.p1 OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.p OWNER TO {a};",
            "ALTER TABLE {s}.p1 OWNER TO {a};",
        ],
        run: "ALTER TABLE {s}.p DETACH PARTITION {s}.p1; DROP TABLE {s}.p1;",
        expect: Expect::Demand,
    },
    // `ATTACH PARTITION` (emit/partition.rs): both owners.
    Case {
        shape: "ATTACH PARTITION",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.p1 (id int); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}.p1 OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.p OWNER TO {a};",
            "ALTER TABLE {s}.p1 OWNER TO {a};",
        ],
        run: "ALTER TABLE {s}.p ATTACH PARTITION {s}.p1 FOR VALUES FROM (0) TO (10);",
        expect: Expect::Demand,
    },
    // `CREATE TABLE` (emit/table.rs): `CREATE` on the schema.
    Case {
        shape: "CREATE in a schema",
        setup: "",
        parts: &["GRANT CREATE ON SCHEMA {s} TO {a};"],
        run: "CREATE TABLE {s}.n (id int);",
        expect: Expect::Demand,
    },
    // A rename within its schema (DEC-3443.3, measured on 16 and 18): a
    // table, a text search object, a sequence and an index are refused
    // without `CREATE` on the schema, by `AlterObjectRename_internal` and
    // `RenameRelation`.
    Case {
        shape: "RENAME TABLE within its schema",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.t OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TABLE {s}.t RENAME TO t2;",
        expect: Expect::Demand,
    },
    Case {
        shape: "RENAME TEXT SEARCH CONFIGURATION within its schema",
        setup: "CREATE TEXT SEARCH CONFIGURATION {s}.c (COPY = simple); \
                ALTER TEXT SEARCH CONFIGURATION {s}.c OWNER TO {o};",
        parts: &[
            "ALTER TEXT SEARCH CONFIGURATION {s}.c OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TEXT SEARCH CONFIGURATION {s}.c RENAME TO c2;",
        expect: Expect::Demand,
    },
    Case {
        shape: "RENAME TEXT SEARCH DICTIONARY within its schema",
        setup: "CREATE TEXT SEARCH DICTIONARY {s}.d (TEMPLATE = simple); \
                ALTER TEXT SEARCH DICTIONARY {s}.d OWNER TO {o};",
        parts: &[
            "ALTER TEXT SEARCH DICTIONARY {s}.d OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TEXT SEARCH DICTIONARY {s}.d RENAME TO d2;",
        expect: Expect::Demand,
    },
    // A retune that names an owned sequence afresh (emit.rs `numbering`).
    Case {
        shape: "RENAME SEQUENCE within its schema",
        setup: "CREATE SEQUENCE {s}.q; ALTER SEQUENCE {s}.q OWNER TO {o};",
        parts: &[
            "ALTER SEQUENCE {s}.q OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER SEQUENCE {s}.q RENAME TO q2;",
        expect: Expect::Demand,
    },
    // A detach renaming an index clone (emit.rs `detach_partition`).
    Case {
        shape: "RENAME INDEX clone after a DETACH",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.p1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10); \
                CREATE INDEX p_id ON {s}.p (id); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}.p1 OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.p OWNER TO {a};",
            "ALTER TABLE {s}.p1 OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TABLE {s}.p DETACH PARTITION {s}.p1; \
              ALTER INDEX {s}.p1_id_idx RENAME TO p1_ix;",
        expect: Expect::Demand,
    },
    // The same detach where the clone already carries its declared name: the
    // statement renames it only `IF c <> to` (emit.rs `detach_partition`), so
    // no `CREATE` is asked (DEC-3443.5).
    Case {
        shape: "DETACH where the index clone is already named",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.p1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10); \
                CREATE INDEX p_id ON {s}.p (id); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}.p1 OWNER TO {o};",
        parts: &["ALTER TABLE {s}.p OWNER TO {a};"],
        run: "ALTER TABLE {s}.p DETACH PARTITION {s}.p1; \
              DO $$ DECLARE c name := 'p1_id_idx'; BEGIN \
              IF c <> 'p1_id_idx' THEN EXECUTE 'ALTER INDEX {s}.p1_id_idx RENAME TO x'; \
              END IF; END $$;",
        expect: Expect::Demand,
    },
    // The statement a loosened parent's cleanup appends for each external
    // partition that kept its own NOT NULL (emit.rs `clear_external_partitions`),
    // named qualified: the partition's owner and `USAGE` on its schema.
    Case {
        shape: "DROP NOT NULL on an external partition",
        setup: "CREATE SCHEMA {s}_c AUTHORIZATION {o}; \
                CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}_c.k (id int NOT NULL); \
                ALTER TABLE {s}.p ATTACH PARTITION {s}_c.k FOR VALUES FROM (0) TO (10); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}_c.k OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}_c.k OWNER TO {a};",
            "GRANT USAGE ON SCHEMA {s}_c TO {a};",
        ],
        run: "ALTER TABLE {s}_c.k ALTER COLUMN id DROP NOT NULL;",
        expect: Expect::Demand,
    },
    // Negatives: these renames check ownership alone, so a demand for
    // `CREATE` on the schema would over-ask (a type, a column, a constraint,
    // an enum value, a trigger, a policy).
    Case {
        shape: "RENAME TYPE, COLUMN, CONSTRAINT and VALUE need no CREATE",
        setup: "CREATE TYPE {s}.e AS ENUM ('a'); ALTER TYPE {s}.e OWNER TO {o}; \
                CREATE TABLE {s}.t (id int PRIMARY KEY, c int); \
                ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TYPE {s}.e OWNER TO {a};",
            "ALTER TABLE {s}.t OWNER TO {a};",
        ],
        run: "ALTER TYPE {s}.e RENAME TO e2; ALTER TYPE {s}.e2 RENAME VALUE 'a' TO 'b'; \
              ALTER TABLE {s}.t RENAME COLUMN c TO c2; \
              ALTER TABLE {s}.t RENAME CONSTRAINT t_pkey TO t_pk2;",
        expect: Expect::Demand,
    },
    // `CREATE INDEX` (emit/index.rs): the table's owner, and `CREATE` on the
    // schema the index goes into, which `DefineIndex` checks again.
    Case {
        shape: "CREATE INDEX",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.t OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "CREATE INDEX ix ON {s}.t (id);",
        expect: Expect::Demand,
    },
    // A key's index (emit/constraint.rs) goes through the same check.
    Case {
        shape: "ADD UNIQUE",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.t OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TABLE {s}.t ADD CONSTRAINT u UNIQUE (id);",
        expect: Expect::Demand,
    },
    // A retype rebuilds the column's indexes without that check.
    Case {
        shape: "a retype rebuilds its indexes by ownership alone",
        setup: "CREATE TABLE {s}.t (id int UNIQUE); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["ALTER TABLE {s}.t OWNER TO {a};"],
        run: "ALTER TABLE {s}.t ALTER COLUMN id TYPE bigint;",
        expect: Expect::Demand,
    },
    // Every statement naming an object needs `USAGE` on its schema (294).
    Case {
        shape: "USAGE on the schema",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a}; \
                REVOKE USAGE ON SCHEMA {s} FROM {a};",
        parts: &["GRANT USAGE ON SCHEMA {s} TO {a};"],
        run: "ALTER TABLE {s}.t ADD COLUMN c int;",
        expect: Expect::Demand,
    },
    // `ALTER TABLE ... SET SCHEMA` (emit.rs rename_table): `CREATE` at the
    // destination.
    Case {
        shape: "SET SCHEMA needs CREATE at the destination",
        setup: "CREATE SCHEMA {s}_to AUTHORIZATION {o}; GRANT USAGE ON SCHEMA {s}_to TO {a}; \
                CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a};",
        parts: &["GRANT CREATE ON SCHEMA {s}_to TO {a};"],
        run: "ALTER TABLE {s}.t SET SCHEMA {s}_to;",
        expect: Expect::Demand,
    },
    // A move that also renames is two statements (emit.rs `rename_table`,
    // emit/type.rs): the second names the object in the destination, which
    // needs `USAGE` there. A move alone names the schema bare: `CREATE` only
    // (DEC-3443.4).
    Case {
        shape: "SET SCHEMA alone needs no USAGE at the destination",
        setup: "CREATE SCHEMA {s}_to AUTHORIZATION {o}; \
                CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a};",
        parts: &["GRANT CREATE ON SCHEMA {s}_to TO {a};"],
        run: "ALTER TABLE {s}.t SET SCHEMA {s}_to;",
        expect: Expect::Demand,
    },
    Case {
        shape: "a table moved and renamed needs USAGE at the destination",
        setup: "CREATE SCHEMA {s}_to AUTHORIZATION {o}; \
                CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a};",
        parts: &[
            "GRANT CREATE ON SCHEMA {s}_to TO {a};",
            "GRANT USAGE ON SCHEMA {s}_to TO {a};",
        ],
        run: "ALTER TABLE {s}.t SET SCHEMA {s}_to; ALTER TABLE {s}_to.t RENAME TO u;",
        expect: Expect::Demand,
    },
    Case {
        shape: "a type moved and renamed needs USAGE at the destination",
        setup: "CREATE SCHEMA {s}_to AUTHORIZATION {o}; \
                CREATE TYPE {s}.e AS ENUM ('a'); ALTER TYPE {s}.e OWNER TO {a};",
        parts: &[
            "GRANT CREATE ON SCHEMA {s}_to TO {a};",
            "GRANT USAGE ON SCHEMA {s}_to TO {a};",
        ],
        run: "ALTER TYPE {s}.e SET SCHEMA {s}_to; ALTER TYPE {s}_to.e RENAME TO e2;",
        expect: Expect::Demand,
    },
    // A column of a declared type (emit/column.rs): `USAGE` on the type.
    Case {
        shape: "USAGE on a type",
        setup: "CREATE TYPE {s}.e AS ENUM ('a'); ALTER TYPE {s}.e OWNER TO {o}; \
                REVOKE USAGE ON TYPE {s}.e FROM PUBLIC; \
                CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a};",
        parts: &["GRANT USAGE ON TYPE {s}.e TO {a};"],
        run: "ALTER TABLE {s}.t ADD COLUMN c {s}.e;",
        expect: Expect::Demand,
    },
    // `ALTER TYPE ... ADD VALUE` (emit/type_value.rs): the type's owner.
    Case {
        shape: "ALTER TYPE by ownership",
        setup: "CREATE TYPE {s}.e AS ENUM ('a'); ALTER TYPE {s}.e OWNER TO {o};",
        parts: &["ALTER TYPE {s}.e OWNER TO {a};"],
        run: "ALTER TYPE {s}.e ADD VALUE 'b';",
        expect: Expect::Demand,
    },
    // A foreign key (emit/constraint.rs): `REFERENCES` on the parent's
    // columns, per column (#215).
    Case {
        shape: "REFERENCES on columns",
        setup: "CREATE TABLE {s}.p (id int PRIMARY KEY, x int); ALTER TABLE {s}.p OWNER TO {o}; \
                CREATE TABLE {s}.c (pid int); ALTER TABLE {s}.c OWNER TO {a};",
        parts: &["GRANT REFERENCES (id) ON {s}.p TO {a};"],
        run: "ALTER TABLE {s}.c ADD CONSTRAINT fk FOREIGN KEY (pid) REFERENCES {s}.p (id);",
        expect: Expect::Demand,
    },
    // A pre-flight probe is no demand: `doctor --plan` runs `EXPLAIN` of
    // apply's own (DEC-3443.1). `EXPLAIN` checks what running checks: the
    // foreign key probe's read of the parent's columns (preflight.rs)...
    Case {
        shape: "EXPLAIN of the foreign key probe checks the parent's columns",
        setup: "CREATE TABLE {s}.p (id int PRIMARY KEY, x int); ALTER TABLE {s}.p OWNER TO {o}; \
                CREATE TABLE {s}.c (pid int); ALTER TABLE {s}.c OWNER TO {a};",
        parts: &["GRANT SELECT (id) ON {s}.p TO {a};"],
        run: "EXPLAIN SELECT count(*) FROM {s}.c ch WHERE NOT EXISTS \
              (SELECT 1 FROM {s}.p p WHERE p.id = ch.pid);",
        expect: Expect::Demand,
    },
    // ...a count of rows, with any one column...
    Case {
        shape: "EXPLAIN of a row count checks any one column",
        setup: "CREATE TABLE {s}.t (a int, b int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["GRANT SELECT (b) ON {s}.t TO {a};"],
        run: "EXPLAIN SELECT count(*) FROM {s}.t;",
        expect: Expect::Demand,
    },
    // `CREATE TRIGGER` (emit.rs create_module): `TRIGGER` on the table and
    // `EXECUTE` on its function. The function is named only inside the
    // definition, so `demands` states `TRIGGER` alone and leaves `EXECUTE`,
    // which PUBLIC holds by default, unasked (DEC-3443.2).
    Case {
        shape: "TRIGGER plus EXECUTE",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o}; \
                CREATE FUNCTION {s}.f() RETURNS trigger LANGUAGE plpgsql \
                  AS 'BEGIN RETURN NEW; END'; ALTER FUNCTION {s}.f() OWNER TO {o}; \
                REVOKE EXECUTE ON FUNCTION {s}.f() FROM PUBLIC;",
        parts: &[
            "GRANT TRIGGER ON {s}.t TO {a};",
            "GRANT EXECUTE ON FUNCTION {s}.f() TO {a};",
        ],
        run: "CREATE TRIGGER tr BEFORE INSERT ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.f();",
        expect: Expect::Demand,
    },
    // `DROP TRIGGER ... ON` (emit.rs drop_module): the table's owner;
    // `TRIGGER` on it is not enough.
    Case {
        shape: "DROP TRIGGER by table ownership",
        setup: "CREATE TABLE {s}.t (id int); \
                CREATE FUNCTION {s}.f() RETURNS trigger LANGUAGE plpgsql \
                  AS 'BEGIN RETURN NEW; END'; \
                CREATE TRIGGER tr BEFORE INSERT ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.f(); \
                ALTER TABLE {s}.t OWNER TO {o}; GRANT TRIGGER ON {s}.t TO {a};",
        parts: &["ALTER TABLE {s}.t OWNER TO {a};"],
        run: "DROP TRIGGER tr ON {s}.t;",
        expect: Expect::Demand,
    },
    // `CREATE EXTENSION` (emit/extension.rs) of a trusted version: `CREATE`
    // on the database. Its script runs as the bootstrap superuser, so
    // `CREATE` on the schema it goes into is not asked.
    Case {
        shape: "CREATE EXTENSION, trusted",
        setup: "",
        parts: &["GRANT CREATE ON DATABASE {db} TO {a};"],
        run: "CREATE EXTENSION pgcrypto SCHEMA {s};",
        expect: Expect::Demand,
    },
    // ... and of an untrusted one: nothing but superuser.
    Case {
        shape: "CREATE EXTENSION, untrusted",
        setup: "",
        parts: &[
            "GRANT CREATE ON DATABASE {db} TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "CREATE EXTENSION pageinspect SCHEMA {s};",
        expect: Expect::Superuser,
    },
    // `ANALYZE` (emit/rebuild.rs): without ownership it warns and skips.
    Case {
        shape: "ANALYZE",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["ALTER TABLE {s}.t OWNER TO {a};"],
        run: "ANALYZE {s}.t;",
        expect: Expect::Advised,
    },
    // `CopyTableRows` (emit/rebuild.rs): `SELECT` on the source columns the
    // recipe reads and `INSERT` on the target columns it lists, inside a `DO`
    // block; a column the rebuild drops is neither read nor asked.
    Case {
        shape: "INSERT and SELECT of the copied columns for CopyTableRows",
        setup: "CREATE TABLE {s}.a (id int, gone int); INSERT INTO {s}.a VALUES (1, 1); \
                CREATE TABLE {s}.b (id int, added int); \
                ALTER TABLE {s}.a OWNER TO {o}; ALTER TABLE {s}.b OWNER TO {o};",
        parts: &[
            "GRANT SELECT (id) ON {s}.a TO {a};",
            "GRANT INSERT (id, added) ON {s}.b TO {a};",
        ],
        run: "DO $$ BEGIN INSERT INTO {s}.b (id, added) SELECT CAST(src.id AS integer), \
              CAST(NULL AS integer) FROM {s}.a AS src; END $$;",
        expect: Expect::Demand,
    },
    // ... and a copy that reads no source column reads any one.
    Case {
        shape: "a copy reading no column reads any one",
        setup: "CREATE TABLE {s}.a (id int, other int); INSERT INTO {s}.a VALUES (1, 1); \
                CREATE TABLE {s}.b (added int); \
                ALTER TABLE {s}.a OWNER TO {o}; ALTER TABLE {s}.b OWNER TO {o};",
        parts: &[
            "GRANT SELECT (other) ON {s}.a TO {a};",
            "GRANT INSERT (added) ON {s}.b TO {a};",
        ],
        run: "DO $$ BEGIN INSERT INTO {s}.b (added) SELECT CAST(NULL AS integer) \
              FROM {s}.a AS src; END $$;",
        expect: Expect::Demand,
    },
    // The row delete's guard (preflight.rs `still_referenced`) locks its row
    // `FOR UPDATE` first: `UPDATE` on any one column, here not the key.
    Case {
        shape: "the delete guard's row lock",
        setup: "CREATE TABLE {s}.r (id int PRIMARY KEY, x int); INSERT INTO {s}.r VALUES (1, 1); \
                ALTER TABLE {s}.r OWNER TO {o};",
        parts: &[
            "GRANT SELECT (id) ON {s}.r TO {a};",
            "GRANT UPDATE (x) ON {s}.r TO {a};",
        ],
        run: "DO $$ BEGIN PERFORM 1 FROM {s}.r AS p WHERE p.id = 1 FOR UPDATE; END $$;",
        expect: Expect::Demand,
    },
    // `LOCK TABLE ... ACCESS EXCLUSIVE` (emit.rs `numbering`, `detach_partition`)
    // checks the table's `UPDATE`, `DELETE` or `TRUNCATE` even for its owner:
    // any one of them.
    Case {
        shape: "an owner's ACCESS EXCLUSIVE lock",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a}; \
                REVOKE ALL ON {s}.t FROM {a}; GRANT SELECT ON {s}.t TO {a};",
        parts: &["GRANT TRUNCATE ON {s}.t TO {a};"],
        run: "DO $$ BEGIN LOCK TABLE {s}.t IN ACCESS EXCLUSIVE MODE; END $$;",
        expect: Expect::Demand,
    },
    // A reference-row delete (emit/row.rs): `DELETE`, and `SELECT` on the key
    // its `WHERE` reads.
    Case {
        shape: "DELETE by key",
        setup: "CREATE TABLE {s}.r (id int PRIMARY KEY, x int); INSERT INTO {s}.r VALUES (1, 1); \
                ALTER TABLE {s}.r OWNER TO {o};",
        parts: &[
            "GRANT DELETE ON {s}.r TO {a};",
            "GRANT SELECT (id) ON {s}.r TO {a};",
        ],
        run: "DELETE FROM {s}.r WHERE id = 1;",
        expect: Expect::Demand,
    },
    // The delete holds the row to each recorded cell it compares, in the
    // shape `delete_row` writes them (`row_reads`).
    Case {
        shape: "DELETE holding a recorded cell reads it",
        setup: "CREATE TABLE {s}.r (id int PRIMARY KEY, x int); INSERT INTO {s}.r VALUES (1, 1); \
                ALTER TABLE {s}.r OWNER TO {o};",
        parts: &[
            "GRANT DELETE ON {s}.r TO {a};",
            "GRANT SELECT (id) ON {s}.r TO {a};",
            "GRANT SELECT (x) ON {s}.r TO {a};",
        ],
        run: "DELETE FROM {s}.r WHERE \"id\" = 1 \
              AND (CAST(\"x\" AS text)) COLLATE \"C\" = (CAST(E'1' AS text)) COLLATE \"C\";",
        expect: Expect::Demand,
    },
    // The data-trigger guard's `ROW EXCLUSIVE` lock on a written table
    // (data_triggers.rs `reachable`): a table privilege, which a column
    // `INSERT` and `SELECT` do not give.
    Case {
        shape: "the row guard's ROW EXCLUSIVE lock",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o}; \
                GRANT INSERT (id), SELECT ON {s}.t TO {a};",
        parts: &["GRANT INSERT ON {s}.t TO {a};"],
        run: "DO $$ BEGIN LOCK TABLE {s}.t IN ROW EXCLUSIVE MODE; END $$;",
        expect: Expect::Demand,
    },
    // A retained expression's table, locked `ACCESS SHARE` (retained.rs
    // `hold`): `SELECT` on the table, not a column.
    Case {
        shape: "a retained expression's ACCESS SHARE lock",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o}; \
                GRANT SELECT (id) ON {s}.t TO {a};",
        parts: &["GRANT SELECT ON {s}.t TO {a};"],
        run: "DO $$ BEGIN LOCK TABLE {s}.t IN ACCESS SHARE MODE; END $$;",
        expect: Expect::Demand,
    },
    // The same detach and drop where the login owns the schema: `DETACH`
    // needs the parent's owner alone, and the drop the schema's, so the
    // partition's own owner is not needed (review round 4 finding 2).
    Case {
        shape: "DETACH then DROP by the schema's owner",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.c PARTITION OF {s}.p FOR VALUES FROM (0) TO (10); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}.c OWNER TO {o}; \
                ALTER SCHEMA {s} OWNER TO {a};",
        parts: &["ALTER TABLE {s}.p OWNER TO {a};"],
        run: "ALTER TABLE {s}.p DETACH PARTITION {s}.c; DROP TABLE {s}.c;",
        expect: Expect::Demand,
    },
    // A configuration and its mapping (search.rs `create`), and a mapping
    // naming a dictionary of another schema: `CREATE` makes it, `USAGE`
    // names it again, and the dictionary's schema's `USAGE` names that.
    Case {
        shape: "a configuration's mapping names it and its dictionary",
        setup: "CREATE SCHEMA {s}_c AUTHORIZATION {o}; GRANT CREATE ON SCHEMA {s}_c TO {a}; \
                CREATE SCHEMA {s}_d AUTHORIZATION {o}; \
                CREATE TEXT SEARCH DICTIONARY {s}_d.words (TEMPLATE = pg_catalog.simple);",
        parts: &[
            "GRANT USAGE ON SCHEMA {s}_c TO {a};",
            "GRANT USAGE ON SCHEMA {s}_d TO {a};",
        ],
        run: "CREATE TEXT SEARCH CONFIGURATION {s}_c.c (PARSER = pg_catalog.\"default\"); \
              ALTER TEXT SEARCH CONFIGURATION {s}_c.c ADD MAPPING FOR asciiword WITH {s}_d.words;",
        expect: Expect::Demand,
    },
    // A serial-sequences grant on a partition names its root's sequence,
    // in the root's schema (emit.rs `serial_sequence_permission`).
    Case {
        shape: "a grant on a root's sequence uses its schema",
        setup: "CREATE SCHEMA {s}_r AUTHORIZATION {o}; \
                CREATE TABLE {s}_r.p (id serial, k int) PARTITION BY RANGE (k); \
                ALTER TABLE {s}_r.p OWNER TO {o}; \
                GRANT USAGE ON SEQUENCE {s}_r.p_id_seq TO {a} WITH GRANT OPTION;",
        parts: &["GRANT USAGE ON SCHEMA {s}_r TO {a};"],
        run: "GRANT USAGE ON SEQUENCE {s}_r.p_id_seq TO {o};",
        expect: Expect::Demand,
    },
    // Its probe (preflight.rs delete_probe): `SELECT` on each referencing
    // child's key columns, as the apply login. The row check runs as the
    // child's owner and needs nothing.
    Case {
        shape: "the delete probe reads each child's key",
        setup: "CREATE TABLE {s}.r (id int PRIMARY KEY); INSERT INTO {s}.r VALUES (1); \
                CREATE TABLE {s}.c (id int, rid int REFERENCES {s}.r (id)); \
                ALTER TABLE {s}.r OWNER TO {a}; ALTER TABLE {s}.c OWNER TO {o};",
        parts: &["GRANT SELECT (rid) ON {s}.c TO {a};"],
        run: "SELECT (SELECT count(*) FROM ONLY {s}.c AS ch WHERE EXISTS \
              (SELECT 1 FROM {s}.r AS p WHERE p.id = 1 AND (ch.rid) = (p.id))) AS n;",
        expect: Expect::Demand,
    },
    // A numbering source put on a column (emit.rs `numbering`, emit/column.rs
    // `AddColumn`): an identity's sequence is made in the table's schema,
    // so `CREATE` there as well as ownership; an owned sequence likewise.
    Case {
        shape: "an identity put on a column",
        setup: "CREATE TABLE {s}.t (id int NOT NULL); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.t OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        run: "ALTER TABLE {s}.t ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY;",
        expect: Expect::Demand,
    },
    Case {
        shape: "an owned sequence put on a column",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.t OWNER TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
        ],
        // As the block does it: the sequence is given to the table's owner
        // (`give_to_table_owner`) before it is linked to the column.
        run: "DO $$ BEGIN CREATE SEQUENCE {s}.t_id_seq; \
              EXECUTE pg_catalog.format('ALTER SEQUENCE {s}.t_id_seq OWNER TO %I', \
                (SELECT pg_catalog.pg_get_userbyid(c.relowner) FROM pg_catalog.pg_class c \
                  WHERE c.oid = '{s}.t'::pg_catalog.regclass)); \
              ALTER SEQUENCE {s}.t_id_seq OWNED BY {s}.t.id; \
              ALTER TABLE {s}.t ALTER COLUMN id SET DEFAULT pg_catalog.nextval('{s}.t_id_seq'); \
              END $$;",
        expect: Expect::Demand,
    },
    // ... and continued past the column's values, which the block reads: an
    // owner that revoked its own `SELECT` cannot.
    Case {
        shape: "the numbering block reads the column",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a}; \
                REVOKE SELECT ON {s}.t FROM {a};",
        parts: &["GRANT SELECT (id) ON {s}.t TO {a};"],
        run: "SELECT pg_catalog.max(r.id) FROM {s}.t AS r;",
        expect: Expect::Demand,
    },
    // A partition made beside a DEFAULT (emit.rs `beside_its_default`): `LIKE`
    // reads the parent; the DEFAULT is locked `SHARE`, its rows of the range
    // counted `FOR UPDATE` and moved with `DELETE ... RETURNING`. The new
    // table is the login's own, and takes the rows by its default ACL.
    Case {
        shape: "the move out of a DEFAULT",
        setup: "CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.d PARTITION OF {s}.p DEFAULT; INSERT INTO {s}.p VALUES (1), (50); \
                ALTER TABLE {s}.p OWNER TO {a}; REVOKE SELECT ON {s}.p FROM {a}; \
                ALTER TABLE {s}.d OWNER TO {o};",
        parts: &[
            "GRANT SELECT ON {s}.p TO {a};",
            "GRANT CREATE ON SCHEMA {s} TO {a};",
            "GRANT SELECT ON {s}.d TO {a};",
            // The row lock: any one column.
            "GRANT UPDATE (id) ON {s}.d TO {a};",
            "GRANT DELETE ON {s}.d TO {a};",
        ],
        run: "DO $$ DECLARE n bigint; BEGIN \
              LOCK TABLE ONLY {s}.d IN SHARE MODE; \
              CREATE TABLE {s}.n (LIKE {s}.p INCLUDING DEFAULTS); \
              SELECT count(*) INTO n FROM (SELECT 1 FROM ONLY {s}.d AS r \
                WHERE r.id >= 0 AND r.id < 10 FOR UPDATE) AS locked; \
              WITH moved AS (DELETE FROM {s}.d AS r WHERE r.id >= 0 AND r.id < 10 RETURNING id) \
                INSERT INTO {s}.n (id) SELECT * FROM moved; \
              ALTER TABLE {s}.p ATTACH PARTITION {s}.n FOR VALUES FROM (0) TO (10); END $$;",
        expect: Expect::Demand,
    },
    // ...and a unique index's probe (preflight/index.rs,
    // count_probes::duplicates) by its key columns: another column held
    // does not do.
    Case {
        shape: "EXPLAIN of the unique-index probe checks its key columns",
        setup: "CREATE TABLE {s}.t (k int, payload int); ALTER TABLE {s}.t OWNER TO {a}; \
                REVOKE SELECT ON {s}.t FROM {a}; GRANT SELECT (payload) ON {s}.t TO {a};",
        parts: &["GRANT SELECT (k) ON {s}.t TO {a};"],
        run: "EXPLAIN SELECT count(*) FROM (SELECT r.k FROM {s}.t AS r GROUP BY r.k \
              HAVING count(*) > 1) AS d;",
        expect: Expect::Demand,
    },
    // A move allowed to take rows out of a DEFAULT reads, inside its block,
    // the key columns of what references them (emit.rs `beside_its_default`).
    Case {
        shape: "the move reads what references the rows it takes",
        setup: "CREATE TABLE {s}.p (id int PRIMARY KEY) PARTITION BY RANGE (id); \
                CREATE TABLE {s}.d PARTITION OF {s}.p DEFAULT; \
                CREATE TABLE {s}.r (pid int REFERENCES {s}.p (id), x int); \
                ALTER TABLE {s}.r OWNER TO {o};",
        parts: &["GRANT SELECT (pid) ON {s}.r TO {a};"],
        run: "SELECT EXISTS (SELECT 1 FROM ONLY {s}.r AS c WHERE c.pid = 1);",
        expect: Expect::Demand,
    },
    // A conversion between sources counting the same way reads the old
    // one's counter (emit.rs `numbering`); the table's owner owns it, and may
    // have taken its own `SELECT` back.
    Case {
        shape: "the conversion reads the old counter",
        setup: "CREATE TABLE {s}.t (id int); CREATE SEQUENCE {s}.q OWNED BY {s}.t.id; \
                ALTER TABLE {s}.t OWNER TO {a}; REVOKE SELECT ON SEQUENCE {s}.q FROM {a};",
        parts: &["GRANT SELECT ON SEQUENCE {s}.q TO {a};"],
        run: "SELECT CASE WHEN s.is_called THEN s.last_value::numeric + q.seqincrement \
              ELSE s.last_value END FROM {s}.q AS s, pg_catalog.pg_sequence AS q \
              WHERE q.seqrelid = '{s}.q'::regclass;",
        expect: Expect::Demand,
    },
    // The read-back of the declared rows (decision 510) names the table, so
    // it needs its schema's `USAGE` beside `SELECT`.
    Case {
        shape: "the read-back names its table's schema",
        setup: "CREATE TABLE {s}.t (id int); GRANT SELECT ON {s}.t TO {a}; \
                REVOKE USAGE ON SCHEMA {s} FROM {a};",
        parts: &["GRANT USAGE ON SCHEMA {s} TO {a};"],
        run: "SELECT r.id FROM {s}.t AS r;",
        expect: Expect::Demand,
    },
    // A `GRANT` (emit/permission.rs): ownership or the privilege with grant
    // option (decision 428).
    Case {
        shape: "GRANT with grant option",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &["GRANT SELECT ON {s}.t TO {a} WITH GRANT OPTION;"],
        run: "GRANT SELECT ON {s}.t TO {o2};",
        expect: Expect::Demand,
    },
    // An insert leaving a `serial` column out calls its sequence's
    // `nextval`: `USAGE` or `UPDATE` on it (emit/demands.rs `NEXTVAL`).
    Case {
        shape: "an INSERT leaving a serial out, by USAGE",
        setup: "CREATE TABLE {s}.t (id int PRIMARY KEY, n serial); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "GRANT INSERT ON {s}.t TO {a};",
            "GRANT USAGE ON SEQUENCE {s}.t_n_seq TO {a};",
        ],
        run: "INSERT INTO {s}.t (id) VALUES (1);",
        expect: Expect::Demand,
    },
    Case {
        shape: "an INSERT leaving a serial out, by UPDATE",
        setup: "CREATE TABLE {s}.t (id int PRIMARY KEY, n serial); ALTER TABLE {s}.t OWNER TO {o};",
        parts: &[
            "GRANT INSERT ON {s}.t TO {a};",
            "GRANT UPDATE ON SEQUENCE {s}.t_n_seq TO {a};",
        ],
        run: "INSERT INTO {s}.t (id) VALUES (1);",
        expect: Expect::Demand,
    },
    // A partition's DEFAULT calls its root's sequence (DEC-2202.1), named by
    // OID: no `USAGE` on the root's schema.
    Case {
        shape: "an INSERT into a partition calls its root's sequence",
        setup: "CREATE SCHEMA {s}_r AUTHORIZATION {o}; \
                CREATE TABLE {s}_r.p (id serial, k int) PARTITION BY RANGE (k); \
                CREATE TABLE {s}.c PARTITION OF {s}_r.p FOR VALUES FROM (0) TO (10); \
                ALTER TABLE {s}_r.p OWNER TO {o}; ALTER TABLE {s}.c OWNER TO {o};",
        parts: &[
            "GRANT INSERT ON {s}.c TO {a};",
            "GRANT USAGE ON SEQUENCE {s}_r.p_id_seq TO {a};",
        ],
        run: "INSERT INTO {s}.c (k) VALUES (1);",
        expect: Expect::Demand,
    },
    // `setval` on the sequence a numbering change creates (emit.rs
    // `numbering`): `UPDATE`, and `USAGE` alone is refused.
    Case {
        shape: "setval by UPDATE",
        setup: "CREATE SEQUENCE {s}.q; ALTER SEQUENCE {s}.q OWNER TO {o}; \
                REVOKE ALL ON SEQUENCE {s}.q FROM PUBLIC;",
        parts: &["GRANT UPDATE ON SEQUENCE {s}.q TO {a};"],
        run: "SELECT pg_catalog.setval('{s}.q'::pg_catalog.regclass, 5, false);",
        expect: Expect::Demand,
    },
    Case {
        shape: "setval is refused to USAGE alone",
        setup: "CREATE SEQUENCE {s}.q; ALTER SEQUENCE {s}.q OWNER TO {o}; \
                REVOKE ALL ON SEQUENCE {s}.q FROM PUBLIC;",
        parts: &["GRANT USAGE, SELECT ON SEQUENCE {s}.q TO {a};"],
        run: "SELECT pg_catalog.setval('{s}.q'::pg_catalog.regclass, 5, false);",
        expect: Expect::Superuser,
    },
    // A `serial` added to a table with rows (emit/column.rs): the backfill
    // evaluates `nextval` for each row, and an empty table evaluates none.
    Case {
        shape: "ADD COLUMN serial backfills a table with rows by USAGE",
        setup: "CREATE TABLE {s}.t (id int); INSERT INTO {s}.t VALUES (1); \
                ALTER TABLE {s}.t OWNER TO {a}; \
                CREATE SEQUENCE {s}.q; ALTER SEQUENCE {s}.q OWNER TO {o}; \
                REVOKE ALL ON SEQUENCE {s}.q FROM PUBLIC;",
        parts: &["GRANT USAGE ON SEQUENCE {s}.q TO {a};"],
        run: "ALTER TABLE {s}.t ADD COLUMN n int DEFAULT pg_catalog.nextval('{s}.q'::pg_catalog.regclass);",
        expect: Expect::Demand,
    },
    Case {
        shape: "ADD COLUMN serial on an empty table needs no sequence right",
        setup: "CREATE TABLE {s}.t (id int); ALTER TABLE {s}.t OWNER TO {a}; \
                CREATE SEQUENCE {s}.q; ALTER SEQUENCE {s}.q OWNER TO {o}; \
                REVOKE ALL ON SEQUENCE {s}.q FROM PUBLIC;",
        parts: &["GRANT USAGE ON SEQUENCE {s}.q TO {a};"],
        run: "ALTER TABLE {s}.t ADD COLUMN n int DEFAULT pg_catalog.nextval('{s}.q'::pg_catalog.regclass);",
        expect: Expect::Advised,
    },
    // `give_to_table_owner` (emit.rs): the new owner is a role the login may
    // `SET ROLE` to, and holds `CREATE` on the sequence's schema, which
    // owning a table in it does not give.
    Case {
        shape: "ALTER SEQUENCE OWNER TO the table's owner",
        setup: "CREATE SCHEMA {s}_n AUTHORIZATION {a}; \
                CREATE SEQUENCE {s}_n.q; ALTER SEQUENCE {s}_n.q OWNER TO {a}; \
                GRANT USAGE ON SCHEMA {s}_n TO {o};",
        parts: &[
            "GRANT {o} TO {a} WITH INHERIT TRUE, SET TRUE;",
            "GRANT CREATE ON SCHEMA {s}_n TO {o};",
        ],
        run: "ALTER SEQUENCE {s}_n.q OWNER TO {o};",
        expect: Expect::Demand,
    },
    // Inheriting the role's rights is not enough: measured on 16 and 18.
    Case {
        shape: "ALTER SEQUENCE OWNER TO is refused to INHERIT without SET",
        setup: "CREATE SCHEMA {s}_n AUTHORIZATION {a}; \
                CREATE SEQUENCE {s}_n.q; ALTER SEQUENCE {s}_n.q OWNER TO {a}; \
                GRANT USAGE ON SCHEMA {s}_n TO {o};",
        parts: &[
            "GRANT {o} TO {a} WITH INHERIT TRUE, SET FALSE;",
            "GRANT CREATE ON SCHEMA {s}_n TO {o};",
        ],
        run: "ALTER SEQUENCE {s}_n.q OWNER TO {o};",
        expect: Expect::Superuser,
    },
    // A detach renaming nothing (emit.rs `detach_partition`): the parent's
    // owner, and `USAGE` on the partition's schema to name it.
    Case {
        shape: "a plain DETACH by the parent's owner",
        setup: "CREATE SCHEMA {s}_c AUTHORIZATION {o}; \
                CREATE TABLE {s}.p (id int) PARTITION BY RANGE (id); \
                CREATE TABLE {s}_c.c PARTITION OF {s}.p FOR VALUES FROM (0) TO (10); \
                ALTER TABLE {s}.p OWNER TO {o}; ALTER TABLE {s}_c.c OWNER TO {o};",
        parts: &[
            "ALTER TABLE {s}.p OWNER TO {a};",
            "GRANT USAGE ON SCHEMA {s}_c TO {a};",
        ],
        run: "ALTER TABLE {s}.p DETACH PARTITION {s}_c.c;",
        expect: Expect::Demand,
    },
];

fn fill(sql: &str, s: &str, names: &Names) -> String {
    sql.replace("{s}", s)
        .replace("{a}", &names.login)
        .replace("{o2}", &names.grantee)
        .replace("{o}", &names.owner)
        .replace("{db}", &names.db)
}

struct Names {
    login: String,
    owner: String,
    grantee: String,
    db: String,
}

const PASSWORD: &str = "demands-3443";

/// `base` with another database and, optionally, another user.
fn connection(base: &str, db: &str, user: Option<&str>) -> String {
    let mut words: Vec<String> = base
        .split_whitespace()
        .filter(|w| {
            !w.starts_with("dbname=")
                && (user.is_none() || !w.starts_with("user=") && !w.starts_with("password="))
        })
        .map(str::to_owned)
        .collect();
    words.push(format!("dbname={db}"));
    if let Some(user) = user {
        words.push(format!("user={user} password={PASSWORD}"));
    }
    words.join(" ")
}

fn is_privilege_refusal(error: &DbError) -> bool {
    match error {
        DbError::Driver { code, .. } => code.as_deref() == Some("42501"),
        DbError::Context { source, .. } => is_privilege_refusal(source),
        DbError::BadConnectionString(_)
        | DbError::Connect { .. }
        | DbError::ConnectTimeout { .. }
        | DbError::Refused(_)
        | DbError::DeadlineExceeded(_)
        | DbError::WrongSession { .. }
        | DbError::UnsupportedServer { .. }
        | DbError::BadRow(_) => false,
    }
}

async fn superuser(base: &str, db: &str, sql: &str) {
    let mut conn = Conn::connect(Driver::Postgres, &connection(base, db, None))
        .await
        .expect("connect as the superuser");
    conn.execute(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

async fn as_login(base: &str, names: &Names, sql: &str) -> Result<(), DbError> {
    let mut conn = Conn::connect(
        Driver::Postgres,
        &connection(base, &names.db, Some(&names.login)),
    )
    .await
    .expect("connect as the login");
    conn.execute(sql).await
}

async fn measure(base: &str, major: &str) {
    let pid = std::process::id();
    let names = Names {
        login: format!("pbps_d3443_a_{pid}"),
        owner: format!("pbps_d3443_o_{pid}"),
        grantee: format!("pbps_d3443_g_{pid}"),
        db: format!("pbps_d3443_{pid}"),
    };
    let admin_db = base
        .split_whitespace()
        .find_map(|w| w.strip_prefix("dbname="))
        .expect("the fixture names its database")
        .to_owned();
    // `DROP DATABASE` runs alone: a batch is one transaction.
    let leftover = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", names.db);
    superuser(base, &admin_db, &leftover).await;
    superuser(
        base,
        &admin_db,
        &format!(
            "DROP ROLE IF EXISTS {a}; DROP ROLE IF EXISTS {o}; \
             DROP ROLE IF EXISTS {g}; CREATE ROLE {a} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {o}; \
             CREATE ROLE {g};",
            a = names.login,
            o = names.owner,
            g = names.grantee
        ),
    )
    .await;
    superuser(base, &admin_db, &format!("CREATE DATABASE {}", names.db)).await;
    // The database's own PUBLIC defaults stand; only `CREATE` on `public`
    // is withheld, as PostgreSQL 15 and later withhold it.
    superuser(
        base,
        &names.db,
        "REVOKE CREATE ON SCHEMA public FROM PUBLIC",
    )
    .await;

    let mut schema = 0;
    for case in CASES {
        // One attempt per withheld part, then one with every part.
        let attempts = (0..case.parts.len()).map(Some).chain([None]);
        for withheld in attempts {
            schema += 1;
            let s = format!("s{schema}");
            superuser(
                base,
                &names.db,
                &fill(
                    // What an earlier case granted the login outside its own
                    // schema is taken back first.
                    &format!(
                        "REVOKE {{o}} FROM {{a}}; REVOKE CREATE ON DATABASE {{db}} FROM {{a}}; \
                         CREATE SCHEMA {{s}} AUTHORIZATION {{o}}; GRANT USAGE ON SCHEMA {{s}} TO {{a}}; {}",
                        case.setup
                    ),
                    &s,
                    &names,
                ),
            )
            .await;
            for (i, part) in case.parts.iter().enumerate() {
                if Some(i) != withheld {
                    superuser(base, &names.db, &fill(part, &s, &names)).await;
                }
            }
            let result = as_login(base, &names, &fill(case.run, &s, &names)).await;
            let label = format!("PostgreSQL {major}, {}, withheld {withheld:?}", case.shape);
            match (case.expect, withheld, &result) {
                (Expect::Demand, None, Ok(())) | (Expect::Advised, _, Ok(())) => {}
                (Expect::Demand, Some(_), Err(error)) | (Expect::Superuser, _, Err(error))
                    if is_privilege_refusal(error) => {}
                _ => panic!("{label}: {:?}", result.map_err(|e| e.to_string())),
            }
        }
    }

    explain_reads_no_row(base, &names).await;
    a_fenced_read_runs_no_policy_function(base, &names).await;
    questions_as_the_login(base, &names, major).await;
    a_guarded_rename_asks_only_while_the_name_differs(base, &names, major).await;
    the_cleanup_of_external_partitions_asks_each_child_that_kept_its_not_null(base, &names, major)
        .await;

    superuser(
        base,
        &admin_db,
        &format!("DROP DATABASE {} WITH (FORCE)", names.db),
    )
    .await;
    for role in [&names.login, &names.owner, &names.grantee] {
        superuser(base, &admin_db, &format!("DROP ROLE {role}")).await;
    }
}

/// `EXPLAIN` plans a probe and evaluates it over no row: a conversion that
/// fails on a stored row fails when it runs, and not when it is explained.
async fn explain_reads_no_row(base: &str, names: &Names) {
    superuser(
        base,
        &names.db,
        &fill(
            "CREATE SCHEMA x AUTHORIZATION {o}; GRANT USAGE ON SCHEMA x TO {a}; \
             CREATE TABLE x.v (v text); INSERT INTO x.v VALUES ('abc'); \
             GRANT SELECT ON x.v TO {a};",
            "x",
            names,
        ),
    )
    .await;
    let probe = "SELECT (0 * count(v::integer))::int AS n FROM x.v";
    let ran = as_login(base, names, probe).await;
    let code = ran.as_ref().err().and_then(DbError::server_error_code);
    assert_eq!(code.as_deref(), Some("22P02"), "{ran:?}");
    let explained = as_login(base, names, &format!("EXPLAIN {probe}")).await;
    assert!(explained.is_ok(), "{explained:?}");
}

/// Behind the fence, a read a policy would filter is refused before it is
/// planned, so an immutable policy function that raises is not run, even
/// with the guard never asked; and the guard asked behind it still says
/// row security is in force. A table without one is explained as before:
/// held, or refused for the missing grant.
async fn a_fenced_read_runs_no_policy_function(base: &str, names: &Names) {
    superuser(
        base,
        &names.db,
        &fill(
            "CREATE SCHEMA r AUTHORIZATION {o}; GRANT USAGE ON SCHEMA r TO {a}; \
             CREATE FUNCTION r.boom() RETURNS boolean IMMUTABLE LANGUAGE plpgsql \
               AS $$BEGIN RAISE EXCEPTION 'the policy function ran'; END$$; \
             CREATE TABLE r.t (id int); ALTER TABLE r.t OWNER TO {o}; \
             GRANT SELECT ON r.t TO {a}; ALTER TABLE r.t ENABLE ROW LEVEL SECURITY; \
             CREATE POLICY p ON r.t USING (r.boom()); \
             CREATE TABLE r.plain (id int); ALTER TABLE r.plain OWNER TO {o}; \
             CREATE TABLE r.open (id int); ALTER TABLE r.open OWNER TO {o}; \
             GRANT SELECT ON r.open TO {a};",
            "r",
            names,
        ),
    )
    .await;
    let fenced = |sql: &str| {
        format!(
            "BEGIN READ ONLY; {}; {sql}; ROLLBACK",
            pbps_pg::ROW_SECURITY_FENCE
        )
    };
    let code = |r: &Result<(), DbError>| r.as_ref().err().and_then(DbError::server_error_code);
    let policed = as_login(base, names, &fenced("EXPLAIN SELECT count(*) FROM r.t")).await;
    assert_eq!(code(&policed).as_deref(), Some("42501"), "{policed:?}");
    let guard = "SELECT 1 / (NOT pg_catalog.row_security_active('r.t'::regclass))::int";
    let asked = as_login(base, names, &fenced(guard)).await;
    assert_eq!(code(&asked).as_deref(), Some("22012"), "{asked:?}");
    let refused = as_login(base, names, &fenced("EXPLAIN SELECT count(*) FROM r.plain")).await;
    assert_eq!(code(&refused).as_deref(), Some("42501"), "{refused:?}");
    let held = as_login(base, names, &fenced("EXPLAIN SELECT count(*) FROM r.open")).await;
    assert!(held.is_ok(), "{held:?}");
    // Negative: without the fence the same `EXPLAIN` runs the function.
    let unfenced = as_login(base, names, "EXPLAIN SELECT count(*) FROM r.t").await;
    assert_eq!(code(&unfenced).as_deref(), Some("P0001"), "{unfenced:?}");
}

/// The questions `doctor --plan` asks, asked as the narrow login: every
/// catalog they read answers without a grant, and each answer is the one the
/// cases above measured.
async fn questions_as_the_login(base: &str, names: &Names, major: &str) {
    superuser(
        base,
        &names.db,
        &fill(
            "CREATE SCHEMA q AUTHORIZATION {o}; GRANT USAGE ON SCHEMA q TO {a}; \
             CREATE TABLE q.mine (id int PRIMARY KEY); ALTER TABLE q.mine OWNER TO {a}; \
             CREATE TABLE q.theirs (id int, rid int REFERENCES q.mine (id)); \
             ALTER TABLE q.theirs OWNER TO {o}; GRANT SELECT (rid) ON q.theirs TO {a}; \
             CREATE TYPE q.e AS ENUM ('a'); ALTER TYPE q.e OWNER TO {o}; \
             CREATE FUNCTION q.f(integer) RETURNS int LANGUAGE sql AS 'SELECT 1'; \
             ALTER FUNCTION q.f(integer) OWNER TO {o}; \
             CREATE TYPE public.mt AS (x int); \
             CREATE FUNCTION q.g(public.mt) RETURNS int LANGUAGE sql AS 'SELECT 1'; \
             ALTER FUNCTION q.g(public.mt) OWNER TO {o}; \
             CREATE TABLE q.num (id int GENERATED BY DEFAULT AS IDENTITY); \
             ALTER TABLE q.num OWNER TO {a}; \
             CREATE TABLE q.oth (id int GENERATED BY DEFAULT AS IDENTITY); \
             ALTER TABLE q.oth OWNER TO {o}; \
             CREATE TABLE q.pp (id int PRIMARY KEY) PARTITION BY RANGE (id); \
             CREATE TABLE q.pd PARTITION OF q.pp DEFAULT; \
             CREATE TABLE q.rr (pid int REFERENCES q.pp (id)); ALTER TABLE q.rr OWNER TO {o}; \
             GRANT SELECT (pid) ON q.rr TO {a}; \
             CREATE TABLE q.ser (id serial, k serial); ALTER TABLE q.ser OWNER TO {o}; \
             CREATE TABLE q.ser2 (id serial); ALTER TABLE q.ser2 OWNER TO {o}; \
             GRANT USAGE ON SEQUENCE q.ser_id_seq, q.ser_k_seq, q.ser2_id_seq TO {o2}; \
             GRANT USAGE ON SEQUENCE q.ser_id_seq TO {a} WITH GRANT OPTION; \
             CREATE TABLE q.sp (id serial, k int) PARTITION BY RANGE (k); \
             CREATE TABLE q.sp1 PARTITION OF q.sp FOR VALUES FROM (0) TO (10); \
             ALTER TABLE q.sp OWNER TO {o}; ALTER TABLE q.sp1 OWNER TO {o}; \
             GRANT USAGE ON SEQUENCE q.sp_id_seq TO {o2}; \
             GRANT UPDATE (pid) ON q.rr TO {a}; \
             CREATE SCHEMA q3 AUTHORIZATION {o}; \
             CREATE TABLE q3.xp (id serial, k int) PARTITION BY RANGE (k); \
             CREATE TABLE q.xp1 PARTITION OF q3.xp FOR VALUES FROM (0) TO (10); \
             ALTER TABLE q3.xp OWNER TO {o}; ALTER TABLE q.xp1 OWNER TO {o}; \
             CREATE TABLE q.par (id int PRIMARY KEY); ALTER TABLE q.par OWNER TO {a}; \
             CREATE TABLE q.kid (pid int REFERENCES q.par (id) ON DELETE CASCADE); \
             ALTER TABLE q.kid OWNER TO {o}; \
             CREATE TABLE q.kid2 (pid int REFERENCES q.par (id) ON DELETE CASCADE); \
             ALTER TABLE q.kid2 OWNER TO {o}; GRANT DELETE ON q.kid2 TO {a}; \
             CREATE TABLE q3.kid4 (pid int REFERENCES q.par (id) ON DELETE CASCADE); \
             ALTER TABLE q3.kid4 OWNER TO {o}; GRANT DELETE ON q3.kid4 TO {a}; \
             ALTER TABLE q.par ADD COLUMN code int UNIQUE; \
             CREATE TABLE q.kid3 (pcode int REFERENCES q.par (code) ON UPDATE CASCADE); \
             ALTER TABLE q.kid3 OWNER TO {o}; \
             CREATE TABLE q.cnt (id int PRIMARY KEY, n serial, \
               s int GENERATED BY DEFAULT AS IDENTITY, x int); \
             ALTER TABLE q.cnt OWNER TO {o}; \
             GRANT UPDATE ON SEQUENCE q3.xp_id_seq TO {a}; \
             ALTER DEFAULT PRIVILEGES FOR ROLE {a} GRANT ALL ON TYPES TO {o}; \
             ALTER DEFAULT PRIVILEGES FOR ROLE {a} REVOKE ALL ON TYPES FROM PUBLIC, {a}; \
             ALTER DEFAULT PRIVILEGES FOR ROLE {a} REVOKE ALL ON SEQUENCES FROM {a};",
            "q",
            names,
        ),
    )
    .await;
    // Tables owned by roles the login reaches differently: by membership
    // that inherits without `SET`, by `SET` into a schema the role may not
    // create in, and by `SET` with that `CREATE`. A default ACL for
    // sequences that grants `USAGE` alone, in a schema of its own.
    let (h, sr, tr) = (
        format!("{}_h", names.owner),
        format!("{}_s", names.owner),
        format!("{}_t", names.owner),
    );
    superuser(
        base,
        &names.db,
        &fill(
            &format!(
                "CREATE ROLE {h}; CREATE ROLE {sr}; CREATE ROLE {tr}; \
                 GRANT {h} TO {{a}} WITH INHERIT TRUE, SET FALSE; \
                 GRANT {sr} TO {{a}} WITH INHERIT TRUE, SET TRUE; \
                 GRANT {tr} TO {{a}} WITH INHERIT TRUE, SET TRUE; \
                 CREATE SCHEMA q4 AUTHORIZATION {{o}}; GRANT USAGE ON SCHEMA q4 TO {{a}}; \
                 GRANT CREATE ON SCHEMA q4 TO {h}, {tr}; \
                 CREATE TABLE q4.h (id int); ALTER TABLE q4.h OWNER TO {h}; \
                 CREATE TABLE q4.s (id int); ALTER TABLE q4.s OWNER TO {sr}; \
                 CREATE TABLE q4.t (id int); ALTER TABLE q4.t OWNER TO {tr}; \
                 CREATE SCHEMA q5 AUTHORIZATION {{o}}; \
                 ALTER DEFAULT PRIVILEGES FOR ROLE {{a}} IN SCHEMA q5 \
                   GRANT USAGE ON SEQUENCES TO {{a}};"
            ),
            "q4",
            names,
        ),
    )
    .await;
    // A role whose name holds the comma a list would split on, which the
    // login belongs to.
    let comma = format!("\"{},x\"", names.owner);
    let comma_name = comma.trim_matches('"').to_owned();
    superuser(
        base,
        &names.db,
        &format!(
            "DROP ROLE IF EXISTS {comma}; CREATE ROLE {comma}; GRANT {comma} TO {};",
            names.login
        ),
    )
    .await;
    let table = |name: &str| pbps_model::ObjectName::new("q", name);
    let ask = |right, on| Asked {
        demand: Demand::new(right, on),
        created: false,
        regranted: Default::default(),
    };
    let lock = Right::Privilege("UPDATE, DELETE, TRUNCATE");
    let row_lock = Right::Privilege("INSERT, UPDATE, DELETE, TRUNCATE");
    let reached = |operation| {
        Securable::Reached(pbps_dialect::RowWrite {
            table: table("par"),
            operation,
        })
    };
    let regranted = |role: &str, right, on: &str| Asked {
        demand: Demand::new(right, Securable::Relation(table(on))),
        created: false,
        regranted: [role.into()].into(),
    };
    let counter =
        |name: &str| Securable::Grant(pbps_model::GrantTarget::Sequence(table(name).column("id")));
    let numbered = |name: &str, supplied: &[&str]| {
        Securable::Numbered(pbps_dialect::RowWrite {
            table: table(name),
            operation: pbps_dialect::RowOperation::Insert {
                columns: supplied.iter().map(|&c| c.into()).collect(),
            },
        })
    };
    let created = |right, on| Asked {
        demand: Demand::new(right, on),
        created: true,
        regranted: Default::default(),
    };
    let asked = vec![
        ask(Right::Ownership, Securable::Relation(table("mine"))),
        ask(Right::Ownership, Securable::Relation(table("theirs"))),
        ask(Right::Drop, Securable::Relation(table("theirs"))),
        ask(Right::Privilege("CREATE"), Securable::Schema("q".into())),
        ask(Right::Privilege("USAGE"), Securable::Schema("q".into())),
        ask(Right::Ownership, Securable::Type(table("e"))),
        ask(Right::Privilege("USAGE"), Securable::Type(table("e"))),
        ask(
            Right::Drop,
            Securable::Routine("q.f(integer)".parse().unwrap()),
        ),
        ask(Right::Ownership, Securable::Relation(table("gone"))),
        ask(
            Right::Privilege("SELECT"),
            Securable::Referrers(table("mine"), Default::default()),
        ),
        ask(
            Right::Privilege("SELECT"),
            Securable::Columns(table("theirs"), ["rid".into()].into()),
        ),
        ask(
            Right::Install("1.3".into()),
            Securable::Extension("pgcrypto".into()),
        ),
        // A control file that asks for no superuser needs nothing more; a
        // version the target does not offer is absent, not untrusted.
        ask(
            Right::Install("1.0".into()),
            Securable::Extension("nonsu2447".into()),
        ),
        ask(
            Right::Install("9.9".into()),
            Securable::Extension("pgcrypto".into()),
        ),
        // A routine over a type of a schema the login's own path would show
        // is found as the plan saved it: the connection pins an empty path.
        ask(
            Right::Drop,
            Securable::Routine("q.g(public.mt)".parse().unwrap()),
        ),
        // A column's own sequence: the login's, another's, and none.
        ask(Right::Privilege("SELECT"), counter("num")),
        ask(Right::Privilege("SELECT"), counter("oth")),
        ask(Right::Privilege("SELECT"), counter("mine")),
        // What references a DEFAULT through the parent above it.
        ask(
            Right::Privilege("SELECT"),
            Securable::Referrers(table("pd"), Default::default()),
        ),
        // A serial-sequences revoke reaches each sequence of the table, and
        // no other table's: here two grants of the owner's.
        ask(
            Right::Revoke(names.grantee.as_str().into(), Permission::SerialSequences),
            Securable::Grant(GrantTarget::Object(table("ser"))),
        ),
        // A grant on a column's sequence where the column owns none.
        ask(
            Right::GrantOption(Permission::Usage),
            Securable::Grant(GrantTarget::Sequence(table("mine").column("id"))),
        ),
        // `MAINTAIN` on a table the plan creates, which creation cannot
        // give where the server does not know it.
        Asked {
            demand: Demand::new(
                Right::GrantOption(Permission::Maintain),
                Securable::Grant(GrantTarget::Object(table("new"))),
            ),
            created: true,
            regranted: Default::default(),
        },
        // A revoke aimed at a partition reaches its root's sequences.
        ask(
            Right::Revoke(names.grantee.as_str().into(), Permission::SerialSequences),
            Securable::Grant(GrantTarget::Object(table("sp1"))),
        ),
        // Any one column: one held, none held, no table.
        ask(
            Right::Privilege("UPDATE"),
            Securable::AnyColumn(table("rr")),
        ),
        ask(
            Right::Privilege("UPDATE"),
            Securable::AnyColumn(table("theirs")),
        ),
        ask(
            Right::Privilege("UPDATE"),
            Securable::AnyColumn(table("gone")),
        ),
        // What `LOCK TABLE` checks, any one of: the login's own table, another
        // role's, and one the plan creates (its default ACL).
        ask(lock.clone(), Securable::Relation(table("mine"))),
        ask(lock.clone(), Securable::Relation(table("theirs"))),
        Asked {
            demand: Demand::new(lock, Securable::Relation(table("new"))),
            created: true,
            regranted: Default::default(),
        },
        // 29: a serial-sequences grant on a partition whose root, and so its
        // sequence, is in a schema the login may not use.
        ask(
            Right::GrantOption(Permission::SerialSequences),
            Securable::Grant(GrantTarget::Object(table("xp1"))),
        ),
        // 30, 31: what the data-trigger guard locks beyond a delete's table:
        // the two children its cascades write. An insert fires no action.
        ask(
            row_lock.clone(),
            reached(pbps_dialect::RowOperation::Delete),
        ),
        ask(
            row_lock,
            reached(pbps_dialect::RowOperation::Insert {
                columns: ["id".into()].into(),
            }),
        ),
        // 32-34: after an earlier revoke from a role the login belongs to
        // (here itself), held is not known; from another role it is; and an
        // absent table stays absent.
        regranted(&names.login, Right::Privilege("SELECT"), "mine"),
        regranted(&names.owner, Right::Privilege("SELECT"), "mine"),
        regranted(&names.login, Right::Ownership, "gone"),
        // 35: an update of the column a child's `ON UPDATE CASCADE` follows,
        // which the login may not write.
        ask(
            Right::Privilege("INSERT, UPDATE, DELETE, TRUNCATE"),
            reached(pbps_dialect::RowOperation::Update {
                columns: ["code".into()].into(),
            }),
        ),
        // 36-38: an insert's `nextval`: the `serial` column it leaves out,
        // not the identity; one it supplies, nothing; a partition's, its
        // root's sequence in another schema, held by `UPDATE` alone.
        ask(
            Right::Privilege("USAGE, UPDATE"),
            numbered("cnt", &["id", "x"]),
        ),
        ask(
            Right::Privilege("USAGE, UPDATE"),
            numbered("cnt", &["id", "n"]),
        ),
        ask(Right::Privilege("USAGE, UPDATE"), numbered("xp1", &["k"])),
        // 39-41: privileges on what the plan creates, of the default ACL:
        // a type's `USAGE` taken from the login; a routine's `EXECUTE` left
        // to PUBLIC; a sequence's under a default emptied by `REVOKE`, which
        // the engine reads as none set.
        created(Right::Privilege("USAGE"), Securable::Type(table("newt"))),
        created(
            Right::Privilege("EXECUTE"),
            Securable::Routine("q.newf(integer)".parse().unwrap()),
        ),
        created(
            Right::Privilege("USAGE, UPDATE"),
            Securable::Grant(GrantTarget::Sequence(table("newtab").column("n"))),
        ),
        // 42: after a revoke from a role the login belongs to whose name
        // holds a comma.
        regranted(&comma_name, Right::Privilege("SELECT"), "mine"),
        // 43-45: the counter a conversion reads of the sequence the column
        // has before it: the login's own, another's, and one an earlier
        // change of the plan created, which is the default ACL's.
        ask(
            Right::Privilege("SELECT"),
            Securable::Replaced(table("num").column("id")),
        ),
        ask(
            Right::Privilege("SELECT"),
            Securable::Replaced(table("oth").column("id")),
        ),
        created(
            Right::Privilege("SELECT"),
            Securable::Replaced(table("newtab").column("n")),
        ),
        // 46-51: the authority to give a sequence to a table's owner: the
        // login's own table, an owner reached by inheriting alone, by `SET`
        // without `CREATE` in the schema, by `SET` with it, a role the login
        // is not in, and no table.
        ask(Right::GiveToOwner, Securable::Relation(table("mine"))),
        ask(
            Right::GiveToOwner,
            Securable::Relation(pbps_model::ObjectName::new("q4", "h")),
        ),
        ask(
            Right::GiveToOwner,
            Securable::Relation(pbps_model::ObjectName::new("q4", "s")),
        ),
        ask(
            Right::GiveToOwner,
            Securable::Relation(pbps_model::ObjectName::new("q4", "t")),
        ),
        ask(Right::GiveToOwner, Securable::Relation(table("theirs"))),
        ask(Right::GiveToOwner, Securable::Relation(table("gone"))),
        // 52-54: `setval` of a sequence the plan creates, under a default
        // that grants `USAGE` alone: `UPDATE` is missing, `USAGE` or
        // `UPDATE` is held.
        created(
            Right::Privilege("UPDATE"),
            Securable::Grant(GrantTarget::Sequence(
                pbps_model::ObjectName::new("q5", "t").column("n"),
            )),
        ),
        created(
            Right::Privilege("USAGE, UPDATE"),
            Securable::Grant(GrantTarget::Sequence(
                pbps_model::ObjectName::new("q5", "t").column("n"),
            )),
        ),
        created(
            Right::Privilege("UPDATE"),
            Securable::Grant(GrantTarget::Sequence(table("newtab").column("n"))),
        ),
    ];
    let mut conn = Conn::connect(
        Driver::Postgres,
        &connection(base, &names.db, Some(&names.login)),
    )
    .await
    .expect("connect as the login");
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &asked)
        .await
        .expect("every question is readable as the narrow login");
    superuser(
        base,
        &names.db,
        &format!("DROP ROLE {comma}; DROP OWNED BY {h}, {sr}, {tr}; DROP ROLE {h}, {sr}, {tr};"),
    )
    .await;
    let holding = |i: usize| -> Vec<Holding> {
        rights
            .answers
            .iter()
            .filter(|a| a.asked == i)
            .map(|a| a.holding)
            .collect()
    };
    let expected = [
        (0, Holding::Held),
        (1, Holding::Missing),
        (2, Holding::Missing),
        (3, Holding::Missing),
        (4, Holding::Held),
        (5, Holding::Missing),
        // PUBLIC holds `USAGE` on a new type.
        (6, Holding::Held),
        (7, Holding::Missing),
        (8, Holding::Absent),
        (10, Holding::Held),
        (11, Holding::Missing),
        (12, Holding::Held),
        (13, Holding::Absent),
        (14, Holding::Missing),
        (15, Holding::Held),
        (16, Holding::Missing),
        (17, Holding::Absent),
        (20, Holding::Absent),
        (
            21,
            if major == "16" {
                Holding::Missing
            } else {
                Holding::Held
            },
        ),
        (23, Holding::Held),
        (24, Holding::Missing),
        (25, Holding::Absent),
        (26, Holding::Held),
        (27, Holding::Missing),
        (28, Holding::Held),
        (32, Holding::Unverified),
        (33, Holding::Held),
        (34, Holding::Absent),
        (39, Holding::Missing),
        (40, Holding::Held),
        (41, Holding::Held),
        (42, Holding::Unverified),
        (43, Holding::Held),
        (44, Holding::Missing),
        (45, Holding::Held),
        (46, Holding::Held),
        (47, Holding::Missing),
        (48, Holding::Missing),
        (49, Holding::Held),
        (50, Holding::Missing),
        (51, Holding::Absent),
        (52, Holding::Missing),
        (53, Holding::Held),
        (54, Holding::Held),
    ];
    for (i, want) in expected {
        assert_eq!(
            holding(i),
            vec![want],
            "{:?}: {:?}",
            asked[i],
            rights.answers
        );
    }
    // The ledger's schema is there.
    assert!(
        rights.every_apply_absent.is_empty(),
        "{:?}",
        rights.every_apply_absent
    );
    // The referrers answer as the child and the schema it is in, both held.
    assert_eq!(
        holding(9),
        vec![Holding::Held, Holding::Held],
        "{:?}",
        rights.answers
    );
    assert!(
        rights
            .answers
            .iter()
            .any(|a| a.asked == 9 && a.on == "TABLE \"q\".\"theirs\" (\"rid\")"),
        "{:?}",
        rights.answers
    );
    // A serial-sequences grant or revoke names each sequence qualified: the
    // schema they are in, here the table's, which the login may use.
    let sequence_answer =
        |i: usize| (rights.answers.iter()).filter(move |a| a.asked == i && a.right != "USAGE");
    let usage = |i: usize| -> Vec<(&str, Holding)> {
        (rights.answers.iter())
            .filter(|a| a.asked == i && a.right == "USAGE")
            .map(|a| (a.on.as_str(), a.holding))
            .collect()
    };
    assert_eq!(usage(19), [("SCHEMA \"q\"", Holding::Held)]);
    // Both of the table's sequences, each granted by its owner, whom the
    // login is not; the other table's sequence is not revoked.
    assert_eq!(
        sequence_answer(19).map(|a| a.holding).collect::<Vec<_>>(),
        vec![Holding::Missing, Holding::Missing],
        "{:?}",
        rights.answers
    );
    let mut revoked: Vec<&str> = sequence_answer(19).map(|a| a.on.as_str()).collect();
    revoked.sort_unstable();
    assert_eq!(
        revoked,
        ["SEQUENCE owned by q.ser.id", "SEQUENCE owned by q.ser.k"]
    );
    let grantor = format!("grantor \"{}\" to revoke USAGE", names.owner);
    assert!(
        sequence_answer(19).all(|a| a.right.contains(&grantor)),
        "{:?}",
        rights.answers
    );
    // The leaf's revoke is answered on its root's sequence.
    let leaf: Vec<(&str, Holding)> = sequence_answer(22)
        .map(|a| (a.on.as_str(), a.holding))
        .collect();
    assert_eq!(
        leaf,
        [("SEQUENCE owned by q.sp.id", Holding::Missing)],
        "{:?}",
        rights.answers
    );
    // A root in a schema the login may not use: its sequence's `USAGE` is
    // missing there, where the partition's own schema is held.
    assert_eq!(
        usage(29),
        [("SCHEMA \"q3\"", Holding::Missing)],
        "{:?}",
        rights.answers
    );
    // The cascade's children, each the lock's right and its schema, all
    // found by one query: of three, the one the login may not delete from is
    // missing; the one in a schema the login may not use is held on the
    // table and missing on the schema.
    let mut reached: Vec<(&str, &str, Holding)> = (rights.answers.iter())
        .filter(|a| a.asked == 30)
        .map(|a| (a.right.as_str(), a.on.as_str(), a.holding))
        .collect();
    reached.sort_unstable();
    let any = "INSERT, UPDATE, DELETE or TRUNCATE";
    assert_eq!(
        reached,
        [
            (any, "TABLE \"q\".\"kid\"", Holding::Missing),
            (any, "TABLE \"q\".\"kid2\"", Holding::Held),
            (any, "TABLE \"q3\".\"kid4\"", Holding::Held),
            ("USAGE", "SCHEMA \"q\"", Holding::Held),
            ("USAGE", "SCHEMA \"q\"", Holding::Held),
            ("USAGE", "SCHEMA \"q3\"", Holding::Missing),
        ],
        "{:?}",
        rights.answers
    );
    // Negative: an insert's closure reaches no other table.
    assert!(holding(31).is_empty(), "{:?}", rights.answers);
    let on = |i: usize| -> Vec<(&str, &str, Holding)> {
        let mut on: Vec<_> = (rights.answers.iter())
            .filter(|a| a.asked == i)
            .map(|a| (a.right.as_str(), a.on.as_str(), a.holding))
            .collect();
        on.sort_unstable();
        on
    };
    // The child an update's cascade writes, found by the updated column.
    assert_eq!(
        on(35),
        [
            (any, "TABLE \"q\".\"kid3\"", Holding::Missing),
            ("USAGE", "SCHEMA \"q\"", Holding::Held),
        ],
        "{:?}",
        rights.answers
    );
    let nextval = "USAGE or UPDATE";
    assert_eq!(
        on(36),
        [(nextval, "SEQUENCE \"q\".\"cnt_n_seq\"", Holding::Missing)],
        "{:?}",
        rights.answers
    );
    // Negative: a supplied `serial` column calls no sequence.
    assert!(on(37).is_empty(), "{:?}", rights.answers);
    assert_eq!(
        on(38),
        [(nextval, "SEQUENCE \"q3\".\"xp_id_seq\"", Holding::Held)],
        "{:?}",
        rights.answers
    );
    // A list is reported as "any of".
    assert!(
        (rights.answers.iter())
            .filter(|a| a.asked == 27)
            .all(|a| a.right == "UPDATE, DELETE or TRUNCATE" && a.on == "TABLE \"q\".\"theirs\""),
        "{:?}",
        rights.answers
    );
    // A key to the parent reaches its DEFAULT too.
    assert_eq!(
        holding(18),
        vec![Holding::Held, Holding::Held],
        "{:?}",
        rights.answers
    );
    assert!(
        rights
            .answers
            .iter()
            .any(|a| a.asked == 18 && a.on == "TABLE \"q\".\"rr\" (\"pid\")"),
        "{:?}",
        rights.answers
    );

    // Grant authority, and a revoke's original grantor (decisions 428, 483):
    // held on the login's own table, missing on another's.
    superuser(
        base,
        &names.db,
        &fill(
            "GRANT SELECT ON q.mine TO {o2}; GRANT SELECT ON q.theirs TO {o2}; \
             GRANT SELECT ON q.oth TO {o2}",
            "q",
            names,
        ),
    )
    .await;
    let object = |name: &str| pbps_model::GrantTarget::Object(table(name));
    let grantee: pbps_model::RoleName = names.grantee.as_str().into();
    let select = pbps_model::Permission::Select;
    let authority = vec![
        ask(Right::GrantOption(select), Securable::Grant(object("mine"))),
        ask(
            Right::GrantOption(select),
            Securable::Grant(object("theirs")),
        ),
        ask(
            Right::Revoke(grantee.clone(), select),
            Securable::Grant(object("mine")),
        ),
        ask(
            Right::Revoke(grantee.clone(), select),
            Securable::Grant(object("theirs")),
        ),
        // Three tables revoked from one role, decoded once: the third is
        // another owner's, and a fourth holds no entry at all.
        ask(
            Right::Revoke(grantee.clone(), select),
            Securable::Grant(object("oth")),
        ),
        ask(
            Right::Revoke(grantee, select),
            Securable::Grant(object("num")),
        ),
    ];
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &authority)
        .await
        .unwrap();
    let mut held: Vec<(usize, Holding)> = rights
        .answers
        .iter()
        .map(|a| (a.asked, a.holding))
        .collect();
    held.sort_by_key(|(i, _)| *i);
    assert_eq!(
        held,
        vec![
            (0, Holding::Held),
            (1, Holding::Missing),
            (2, Holding::Held),
            (3, Holding::Missing),
            (4, Holding::Missing)
        ],
        "{:?}",
        rights.answers
    );
    // Each revoke is answered on its own table with the grantor that gave
    // the entry (its owner), and a table with no entry has no answer.
    let owner = &names.owner;
    for (i, name) in [(2, "mine"), (3, "theirs"), (4, "oth")] {
        let grantor = if i == 2 { &names.login } else { owner };
        let said: Vec<(&str, &str)> = (rights.answers.iter())
            .filter(|a| a.asked == i)
            .map(|a| (a.right.as_str(), a.on.as_str()))
            .collect();
        assert_eq!(said.len(), 1, "{name}: {:?}", rights.answers);
        assert!(
            said[0]
                .0
                .contains(&format!("grantor \"{grantor}\" to revoke SELECT"))
        );
        assert_eq!(said[0].1, format!("TABLE \"q\".\"{name}\""));
    }
    assert!(
        rights.answers.iter().all(|a| a.asked != 5),
        "{:?}",
        rights.answers
    );

    // Granted the database's `CREATE`, the trusted install is held; and a
    // row written into a table the plan creates is answered from the default
    // ACL, which gives its owner every privilege unless revoked.
    superuser(
        base,
        &names.db,
        &fill("GRANT CREATE ON DATABASE {db} TO {a}", "q", names),
    )
    .await;
    let then = vec![
        asked[11].clone(),
        Asked {
            demand: Demand::new(
                Right::Privilege("INSERT"),
                Securable::Relation(table("new")),
            ),
            created: true,
            regranted: Default::default(),
        },
    ];
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &then)
        .await
        .unwrap();
    let mut held: Vec<(usize, Holding)> = rights
        .answers
        .iter()
        .map(|a| (a.asked, a.holding))
        .collect();
    held.sort_by_key(|(i, _)| *i);
    assert_eq!(
        held,
        vec![(0, Holding::Held), (1, Holding::Held)],
        "{:?}",
        rights.answers
    );
    // Negative: a default ACL that takes `INSERT` from the owner is a gap.
    // Only the global entry can: a per-schema one only adds (decision 484).
    superuser(
        base,
        &names.db,
        &fill(
            "ALTER DEFAULT PRIVILEGES FOR ROLE {a} REVOKE INSERT ON TABLES FROM {a}",
            "q",
            names,
        ),
    )
    .await;
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &then[1..])
        .await
        .unwrap();
    assert_eq!(
        rights.answers[0].holding,
        Holding::Missing,
        "{:?}",
        rights.answers
    );
    // Without the ledger's schema, every apply's ledger and lock have nowhere
    // to go: absent, never "ready" and never a missing grant.
    superuser(base, &names.db, "DROP SCHEMA public CASCADE").await;
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &[]).await.unwrap();
    assert_eq!(
        rights
            .every_apply_absent
            .iter()
            .map(|(on, _)| on.as_str())
            .collect::<Vec<_>>(),
        ["SCHEMA \"public\""],
        "{rights:?}"
    );
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
async fn each_demand_shape_is_necessary_and_sufficient_on_16_and_18() {
    let old = std::env::var("PBPS_TEST_PG_OLD_DB").expect("the PostgreSQL 16 fixture");
    let current = std::env::var("PBPS_TEST_PG_DB").expect("the PostgreSQL 18 fixture");
    measure(&old, "16").await;
    measure(&current, "18").await;
}

/// A detach renames an index clone, and a retune an owned sequence, only
/// where it does not already carry the new name (`IF c <> to`). What that
/// rename spends is asked of the catalog as the statement reads it: no answer
/// at all where the name already matches (a demand that does not exist),
/// missing where it differs, and not read where the object cannot be found
/// (DEC-3443.5). The sequence is found by OID, so a login without `USAGE` on
/// its schema still gets every answer.
async fn a_guarded_rename_asks_only_while_the_name_differs(base: &str, names: &Names, major: &str) {
    superuser(
        base,
        &names.db,
        &fill(
            "CREATE SCHEMA g AUTHORIZATION {o}; GRANT USAGE ON SCHEMA g TO {a}; \
             CREATE TABLE g.p (id int) PARTITION BY RANGE (id); \
             CREATE TABLE g.p1 PARTITION OF g.p FOR VALUES FROM (0) TO (10); \
             CREATE INDEX p_id ON g.p (id); \
             ALTER TABLE g.p OWNER TO {o}; ALTER TABLE g.p1 OWNER TO {o}; \
             CREATE TABLE g.s (id serial);",
            "g",
            names,
        ),
    )
    .await;
    let table = |name: &str| pbps_model::ObjectName::new("g", name);
    let clone = |partition: &str, to: &str| Renaming::IndexClone {
        partition: table(partition),
        parent: table("p"),
        index: "p_id".into(),
        to: to.into(),
    };
    let sequence = |column: &str, to: &str| Renaming::Sequence {
        column: table("s").column(column),
        to: to.into(),
    };
    let create = || Demand::new(Right::Privilege("CREATE"), Securable::Schema("g".into()));
    let own = |name: &str| Demand::new(Right::Ownership, Securable::Relation(table(name)));
    let cases = [
        // 0-2: the clone already named, to be renamed, and not found.
        (create().while_renaming(clone("p1", "p1_id_idx")), vec![]),
        (
            create().while_renaming(clone("p1", "p1_ix")),
            vec![Holding::Missing],
        ),
        (
            create().while_renaming(clone("gone", "p1_ix")),
            vec![Holding::Unread],
        ),
        // 3-5: the same of the owned sequence.
        (create().while_renaming(sequence("id", "s_id_seq")), vec![]),
        (
            create().while_renaming(sequence("id", "s_other")),
            vec![Holding::Missing],
        ),
        (
            create().while_renaming(sequence("gone", "s_other")),
            vec![Holding::Unread],
        ),
        // 6: not a guarded rename: asked outright.
        (create(), vec![Holding::Missing]),
        // 7, 8: the partition's ownership goes with the rename that spends it.
        (own("p1").while_renaming(clone("p1", "p1_id_idx")), vec![]),
        (
            own("p1").while_renaming(clone("p1", "p1_ix")),
            vec![Holding::Missing],
        ),
    ];
    let asked: Vec<Asked> = cases
        .iter()
        .map(|(demand, _)| Asked {
            demand: demand.clone(),
            created: false,
            regranted: Default::default(),
        })
        .collect();
    let mut conn = Conn::connect(
        Driver::Postgres,
        &connection(base, &names.db, Some(&names.login)),
    )
    .await
    .expect("connect as the login");
    let check = |rights: &pbps_db::doctor::PlanRights, which: &str| {
        for (i, (demand, expected)) in cases.iter().enumerate() {
            let said: Vec<Holding> = (rights.answers.iter())
                .filter(|a| a.asked == i)
                .map(|a| a.holding)
                .collect();
            assert_eq!(
                &said, expected,
                "PostgreSQL {major}, {which}, {:?} on {:?}: {:?}",
                demand.renaming, demand.on, rights.answers
            );
        }
    };
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &asked)
        .await
        .expect("every question is readable as the narrow login");
    check(&rights, "with USAGE");
    // Without `USAGE` on the schema, finding the sequence by name would
    // raise and lose every answer; by OID the answers are the same.
    superuser(
        base,
        &names.db,
        &fill("REVOKE USAGE ON SCHEMA g FROM {a};", "g", names),
    )
    .await;
    let mut conn = Conn::connect(
        Driver::Postgres,
        &connection(base, &names.db, Some(&names.login)),
    )
    .await
    .expect("connect as the login");
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &asked)
        .await
        .expect("a schema the login cannot use loses no answer");
    check(&rights, "without USAGE");
}

/// A parent's loosened `NOT NULL` clears the one each external partition kept,
/// by a statement of its own per partition (`clear_external_partitions`). The
/// plan names none of them, so the answer finds them as the cleanup does:
/// each direct child holding `NOT NULL` on the column, asked its owner and
/// `USAGE` on its schema, and none that does not hold it.
async fn the_cleanup_of_external_partitions_asks_each_child_that_kept_its_not_null(
    base: &str,
    names: &Names,
    major: &str,
) {
    superuser(
        base,
        &names.db,
        &fill(
            "CREATE SCHEMA h AUTHORIZATION {o}; GRANT USAGE ON SCHEMA h TO {a}; \
             CREATE SCHEMA hc AUTHORIZATION {o}; \
             CREATE TABLE h.p (id int, v int) PARTITION BY RANGE (id); \
             CREATE TABLE h.k1 (id int NOT NULL, v int); \
             CREATE TABLE hc.k2 (id int NOT NULL, v int); \
             CREATE TABLE h.k3 (id int, v int NOT NULL); \
             ALTER TABLE h.p ATTACH PARTITION h.k1 FOR VALUES FROM (0) TO (10); \
             ALTER TABLE h.p ATTACH PARTITION hc.k2 FOR VALUES FROM (10) TO (20); \
             ALTER TABLE h.p ATTACH PARTITION h.k3 FOR VALUES FROM (20) TO (30); \
             ALTER TABLE h.k1 OWNER TO {a}; ALTER TABLE hc.k2 OWNER TO {o}; \
             ALTER TABLE h.k3 OWNER TO {o};",
            "h",
            names,
        ),
    )
    .await;
    let parent = pbps_model::ObjectName::new("h", "p");
    let asking = |table: &pbps_model::ObjectName, column: &str| Asked {
        demand: Demand::new(
            Right::Ownership,
            Securable::Children(table.clone(), column.into()),
        ),
        created: false,
        regranted: Default::default(),
    };
    let asked = vec![
        asking(&parent, "id"),
        asking(&parent, "gone"),
        asking(&pbps_model::ObjectName::new("h", "absent"), "id"),
    ];
    let mut conn = Conn::connect(
        Driver::Postgres,
        &connection(base, &names.db, Some(&names.login)),
    )
    .await
    .expect("connect as the login");
    let rights = pbps_pg::doctor::plan_rights(&mut conn, &asked)
        .await
        .expect("every question is readable as the narrow login");
    let said = |i: usize| -> Vec<(String, String, Holding)> {
        (rights.answers.iter().filter(|a| a.asked == i))
            .map(|a| (a.right.clone(), a.on.clone(), a.holding))
            .collect()
    };
    // `h.k3` holds no NOT NULL on `id`, so the cleanup never names it.
    assert_eq!(
        said(0),
        vec![
            (
                "OWNERSHIP".into(),
                "TABLE \"h\".\"k1\"".into(),
                Holding::Held
            ),
            ("USAGE".into(), "SCHEMA \"h\"".into(), Holding::Held),
            (
                "OWNERSHIP".into(),
                "TABLE \"hc\".\"k2\"".into(),
                Holding::Missing
            ),
            ("USAGE".into(), "SCHEMA \"hc\"".into(), Holding::Missing),
        ],
        "PostgreSQL {major}: {:?}",
        rights.answers
    );
    // Negatives: a column no child holds, and a parent that is not there,
    // ask nothing.
    assert!(
        said(1).is_empty(),
        "PostgreSQL {major}: {:?}",
        rights.answers
    );
    assert!(
        said(2).is_empty(),
        "PostgreSQL {major}: {:?}",
        rights.answers
    );
}
