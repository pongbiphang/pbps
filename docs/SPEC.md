# PongBiphang Schema (`pbps`) — design specification

> Status: living specification; Phases 0-5 are built, supporting SQL Server, PostgreSQL and SQLite
> Language: Rust
> Position: declarative database schema version control and deployment
> Supported dialects: SQL Server, PostgreSQL (16 or later: the lowest release CI qualifies; an older server is refused by name when the connection opens, DEC-2151.1) and SQLite (bundled library via `rusqlite`, fixed compatibility floor `3.35.0`, tables in `main` and views)
> Partially delivered: engine-assisted planning — PostgreSQL planning with the resolver, its sealed evidence, its offline `explain` and its transactional apply (#616) are built, and SQL Server planning, sealing and apply (#2141–#2144); staged resolved apply and the cross-engine acceptance matrix (#621) are planned (§9.3.2; ADR-0016)
> Partially delivered: resolver environment discovery — read-only `doctor` discovery, resolver selection, the Docker and server scratch runs and compatibility qualification are built; the remaining stages are planned (§9.3.3; [delivery tracking](RESOLVER-DELIVERY.md))

---

## 1. Position and scope

### 1.1 What this is

A **declarative** database schema management tool. Users maintain declarations of
what they want the schema to look like, and the tool computes the difference,
generates the change script, applies it to each environment behind a controlled
gate, and records a complete audit trail.

Compared with what exists:

| Tool | Model | Gap |
|---|---|---|
| Flyway | Imperative | Verbose; the current schema is never visible at a glance; refactoring is hard. A pure executor — review, approval and audit are left to the user. Since the Teams tier ended in 2025, undo, drift detection and code analysis are Enterprise-only |
| Liquibase | Imperative | The same imperative gap, plus a changelog dialect to learn and a JVM to carry. Community moved to the Functional Source License in 5.0; policy checks, the drift report and the tamper-evident audit trail are in the paid Secure tier |
| Atlas | Declarative | Rename intent exists (`renamed_from`, v0.22+) but matches by name with no identity anchor, so two branches' renames can merge silently; HCL learning curve; SQL Server, saved-plan approval and drift detection sit behind the Pro plan and its cloud registry, as do views, functions, triggers and grants. Atlas supports [pre-planning](https://atlasgo.io/declarative/plan); pbps's distinction is file-based approval without a cloud registry, not the existence of a separate planning step |
| Bytebase | Governance platform | Answers the review question well — 100+ built-in rules, an approval queue, background drift detection — but as **a server that is the source of truth**: policies, approvals and history live in its own database rather than in git, so it is a second system of record, and it is an operated service rather than a binary in the pipeline |
| Skeema | Declarative | MySQL only |
| DACPAC | Declarative | Tied to the SQL Server + Visual Studio ecosystem; rename and accidental-drop risk |

`pbps` does not differentiate on "declarative" itself, but on four things:

1. **Rename and drop intent is stated once by a human and anchored to identity**:
   the ids file records it against a uid, not a name, so conflicting intents on
   two branches surface as git merge conflicts (see 5.3) instead of merging
   silently — protection that name-matched annotations (Atlas's `renamed_from`)
   cannot give
2. **Changes are classified by risk**, and dangerous operations must be allowed
   explicitly at the command level
3. **Saved plan plus checksum**: the reviewed plan is pinned, so apply does
   neither more nor less — as a free, file-based mechanism, with no cloud
   registry in the loop
4. **State and the audit ledger live in the database itself**, which supports
   environments evolving independently as a matter of course — and keeps the
   whole product usable air-gapped

A fifth thread runs through all four, and through the ADRs: **primitives over
platform**. Where Atlas answers docs, monitoring and approval with a hosted
platform (cloud registry, dashboards, agents), pbps ships composable
primitives — files, exit codes, JSON output, exec hooks — that plug into the
infrastructure a team already runs: git, CI, schedulers, webhooks. For the
regulated environments this tool targets, that is not a cheaper substitute; it
is the requirement. The boundaries that thread draws — and the shortcuts it
rules out even when they would be convenient — are listed in 14.3.

### 1.2 What v1 covers

**In**: tables (create / drop / rename), columns, primary keys, unique
constraints, foreign keys, check constraints, indexes — and, since Phase 3.5,
**modules**: views, stored procedures, functions and triggers; and, since
Phase 4, database roles and their grants (ADR-0005).

**Deferred**: data transformation (backfill).

Objects like views and stored procedures, where the definition simply *is* the
latest version, behave much like repeatable migrations. That is a different
model — the module model, designed in [ADR-0002](ADR-0002-module-model.md) and
built in Phase 3.5: they carry no data, so they get none of the identity
machinery and never appear in the ids file (see 4.5).

### 1.3 Explicit non-goals

Identity remains the uid recorded in git; [ADR-0018](ADR-0018-catalog-identity-evidence.md) permits opaque PostgreSQL catalog evidence only to narrow the pending-partition-drop baseline refusal.

- **Data transformation (backfill) is not automated.** How data should be moved is
  a business decision and cannot be derived from a structural diff. When it is
  needed, a human runs the SQL and then re-baselines with `pbps baseline`.
  The boundary runs between business data (history — never touched) and
  reference data (code — rows the application logic depends on): the latter
  is declarable through an explicit `data:` block, designed in
  [ADR-0004](ADR-0004-reference-data.md) and targeted at Phase 4.
- **No cross-dialect abstract type system.** One schema is bound to one dialect.
  "Supports multiple databases" means the tool can drive SQL Server, PostgreSQL
  and SQLite, not that one set of files deploys to more than one.
- **History is not replayed.** A declarative tool has no migration history to
  re-run; DR and new-environment rebuilds go through `pbps bootstrap`, which
  generates the complete schema in one shot — faster and more reliable than
  replaying hundreds of scripts.

---

## 2. Core design principles

1. **The declarations contain only the desired state** — the columns you want, and
   that is all. No UIDs, no rename annotations, no tombstones.
2. **Only what cannot be derived needs a human** — rename and drop intent, and
   the permission to move a DEFAULT partition's rows (6.5), are the whole of
   that category; everything else is decided automatically.
3. **Intent is stated once and recorded permanently** — in the identity file in
   version control, decoupled from each environment's deployment progress.
4. **Human judgement happens at authoring time, not deployment time** — by the
   time a tag is deployed, every intent is already in git and CI is fully
   automatic.
5. **Dangerous operations must be allowed explicitly** — but the granularity of
   the approval is "this reviewed plan", not "this column".
6. **Declared state and verified state are kept apart** — before applying,
   the database's real state must be confirmed not to have diverged.

---

## 3. Conceptual model

Three persistent artifacts with strictly separated responsibilities:

| Artifact | Location | Contents | Maintained by |
|---|---|---|---|
| `schema/*.yml` | git | Desired state: tables, columns, constraints, indexes | Humans |
| `.pbps/ids/**/*.json` | git | Identity ledger: uid to name, plus tombstones, one file per declaration (5) | The tool |
| `__pbps_state` table | Each environment's database | That environment's verified state snapshot plus the audit ledger | The tool |

**Why the identity file goes into git**: rename intent has to survive until every
environment has applied it. Dev applied and prod five versions behind is the norm,
and if intent were consumed by the first apply, the information would no longer
exist anywhere by the time prod deployed. Putting it in git decouples intent from
each environment's progress.

**Why state lives in the database**: each environment's database remembers its own
state, so dev, staging and prod are independent by construction, with no artifact
passing and no environment-mapping strategy.

---

## 4. Declaration format

### 4.1 Project configuration

```yaml
# pbps.yml
dialect: mssql   # mssql | postgres | sqlite
schema_dir: schema/
ids_dir: .pbps/ids
```

`dialect` selects the engine for the project (`mssql`, `postgres`, or `sqlite`).
Each environment in `environments:` names its target through `url_env:`, the
name of an environment variable holding a connection string (SQL Server and
PostgreSQL) or a database file path (SQLite). There is no separate path key in
`pbps.yml`. A relative SQLite path — whether from `--db` or from `url_env:` — is
resolved relative to the process's current working directory. `pbps` opens an
existing SQLite file only and refuses a missing path without creating one; only
`pbps bootstrap --create` creates a new file. SQLite's compatibility floor is
fixed (`3.35.0`, DEC-2950.4) with no configuration key.

`schema_dir` is a subdirectory of the project, never the project root itself
and never a directory above it. Every `.yml` beneath it is read as a
declaration, so a directory that also holds `pbps.yml` (and, in a repository
root, other tools' YAML) could never load. `schema_dir: .`, `..` and their
equivalents are refused by name when the project loads, and so is a historical
config that names one when a baseline is read from git (#739). A sibling such
as `../shared/schema` is fine.

`ids_dir` is the directory of the identity files (5), relative to the project
root like `schema_dir`; it defaults to `.pbps/ids`. The same spelling rule
applies: it must not be the project root or a directory above it, and it must
not be `schema_dir` or a directory that holds it, because identity files read
as declarations (or declarations among identity files) would defeat the point
of keeping them apart (DEC-2600.7). Writing identity files leaves `pbps.yml`
as it is (DEC-3406.4).

There is no `ids_file` key: the single identity file it named is not read, and a
`pbps.yml` that names it is refused as an unknown key, by name (5.4).

`max_preflight_copy_mb:` bounds the copy PostgreSQL's pre-flight makes to
compare rows with each other, in megabytes, 1,024 when absent (7.5, ADR-0021).
Other engines do not read it.

`partition_runway:` sets how far ahead of its rows a RANGE-partitioned table's
partitions must run before `doctor` warns that they are running out (9.5): a
count of partitions (`3`) or, for a date or time key, a width in the grammar of
`pbps partitions extend --every` (`2month`). Absent, it is twice the newest
partition's width (DEC-1789.2). A width whose target would lie past year 9999,
the last the calendar supports, and the default horizon of an integer key whose
target would lie above the largest value its type holds, are horizons `doctor`
cannot ask of a series that ends and says so (`doctor.partition-runway-unknown`),
unless the declarations already add a partition with no upper end, which reaches any
target: the finding is then `doctor.partition-runway` with the `pbps plan` remedy
(#2036). A count of partitions has no calendar or type to leave.

`trusted_roles: [platform_owner]` adds PostgreSQL roles trusted to own evaluated
type CHECKs and defaults; it extends owner trust only. The plan records the
list and apply refuses a changed list or missing role (DEC-1523.1).
Every referenced type must have an eligible potential input path, independent
of change kind, fill or row presence (DEC-2181.1). A routine a role wrote is
admitted when its owner is trusted and it sets a fixed `search_path`; it is
never admitted as `SECURITY DEFINER` of an untrusted owner (DEC-2563.2).
`pin_type_routines: true` admits an untrusted owner's routine through a saved
plan showing its complete source and pinning it; apply refuses a changed
setting (DEC-2181.2). The same predicate judges the CHECK, DEFAULT and
generated expressions a plan gives a table, the keys and filter of an index
over an expression, the USING and WITH CHECK of a policy, and the CHECK and
DEFAULT code of a domain it creates, rebuilds or alters, just before the
statement that introduces them (DEC-2563.4, DEC-2563.5). The expressions that
already stand on a table the plan writes rows to or rewrites (CHECK, defaults,
generated columns, index keys and filters, domain code, and the policies that
apply to the deploying role) are judged by it too, for exactly the statements
that run them: at plan time and again just before the statement, under the
guard's lock, with every routine that is not admitted named at once. A plan that
only deletes runs none of them (DEC-2563.9, DEC-2563.10).
`bootstrap --sql` refuses declarations with type references; use connected
bootstrap or plan/apply against the target.

The `policies:` block selects built-in rules and their severities and records
suppressions — a rule id, a reason and an optional expiry — with parameters
that are data (a pattern, a number, a change window) and never code
([ADR-0008](ADR-0008-policies.md)). Rules over the declarations run in
`validate`; rules over the plan run in `plan`, attach to the changes they are
about, and an `error` refuses to produce the plan. `apply` is never touched.

A project may declare external consumers in the same file:

```yaml
consumers:
  billing-v41:
    owner: billing-team
    note: rolling deployment until 2026-11-30
    uses: [dbo.customer.email, dbo.v_invoice_totals]
    writes: [dbo.invoice]
```

Entries are plain strings: parentheses identify a routine (including its
normalized signature), three dotted parts a column, two parts a relation
resolved against declarations. SQL Server routines use their declared two-part
names because their model identity has no signature. Declared candidates are
checked before guessing from punctuation in an identifier. Missing or ambiguous objects are errors naming
the entry and candidates. `writes` accepts only a table or writable column.
A table contract covers its column interface; every write entry identifies
its written table and that table's whole partition tree by UID. New constraints
there affect the consumer even when they name another column. Duplicate consumer names and duplicate canonical entries
are refused. Owner/note are optional review metadata, not access control.

`consumer.breaking` refuses loss/rename of contracted names. Narrowing,
changed module interfaces and added NOT NULL/CHECK/FK/UNIQUE constraints on
written tables use `consumer.unproven`: they **cannot be proven compatible**,
not a claim that a particular writer will fail. Both default to `error` and
use the existing severity and suppression settings. A new NOT NULL column
with a DEFAULT in the same plan is compatible and produces no finding; an
existing column tightened to NOT NULL is still unproven. Widening and ordinary
additions are compatible. No SQL predicate or module-body analysis is implied.

Use expand/contract: keep the old interface alongside the new one, migrate
consumers, then retire the entry (or consumer) in a reviewed commit before
contracting. A temporary exception uses `policies.suppress` with a reason and
`until`; expiry restores the configured severity. A refusal names the consumer,
change, object and the original `consumers.<name>.uses|writes: <entry>` text.
Tables/columns bind by UID across a plan's renames; computed/inherited columns
use their table identity and named column. Modules keep their identity-free
ModuleId: removing an old routine signature is a name loss, while altering an
opaque definition is unproven. Identical dependency restoration is compatible.

`explain` lists the contract retirements the saved plan relies on, beside
the changes they permit, in human and JSON output. Restoring a removed entry
must yield an unsuppressed error under the plan's policy settings and planning
time; unrelated retirements and compatible changes are omitted. The diagnostic
IDs `consumer.retired` and `consumer.retirement-unavailable` have fixed note
severity; policy settings govern the counterfactual refusal. Each note names
the consumer, original entry, refusal reason and retiring commit. Attribution
uses Git's most recent topological commit in `baseline..candidate` where the
entry is absent and at least one parent has it. Uncommitted removals say
"working tree, not committed". Missing, incomplete or unreadable history is
reported as unavailable retirement evidence, not as no reliance. Evidence is
saved and checksum-pinned at planning time; `explain` needs no Git checkout,
and `apply` never reevaluates contracts. Older plans without these notes do not
establish that retirement evidence was assessed. Teams review retirement
commits through their own process, such as CODEOWNERS; there is no deployment
inventory or retirement RBAC (SPEC §14.3).

**Limits.** Contracts describe only declared consumers, not dynamic SQL or
runtime usage. They name objects, not the consumer's login: a grant, revoke or
role change that breaks a consumer is not caught. They do not promise row
contents, replication behavior, RLS authorization or staged availability.
View columns are not modeled individually, so any changed contracted view
is unproven. Configuration integrity is checked wholly by `validate --since`;
compatibility rules run only in `plan`. A saved plan still applies after a
contract is added: contracts are never reevaluated by `apply` (ADR-0008 §3).

### 4.2 Table definitions

One table per file. File names carry no meaning; the table name comes from
`table:`.

```yaml
# schema/dbo.customer.yml
table: dbo.customer
description: Customer master

columns:
  customer_id:
    type: bigint
    nullable: false
    identity: [1, 1]

  full_name:
    type: nvarchar(100)
    nullable: false
    description: The customer's full name

  email:
    type: nvarchar(255)

  balance:
    type: bigint
    nullable: false
    default: 0

  created_at:
    type: datetime2(3)
    nullable: false
    default: SYSUTCDATETIME()

  legacy_code:
    type: varchar(20)
    deprecated: superseded by email as the identifier

primary_key: [customer_id]

unique:
  uq_customer_email: [email]

foreign_keys:
  fk_customer_region:
    columns: [region_id]
    references: dbo.region(region_id)
    on_delete: no_action

checks:
  ck_customer_balance: balance >= 0

indexes:
  ix_customer_created:
    columns: [created_at]
    include: [full_name]
    where: legacy_code IS NULL
```

A table takes `depends_on:` for what the identifier scan cannot see, in the two
shapes of §4.3: a list for the table itself, or a map from one of its parts to
what that part follows. A partition's parts are written in its parent's file.

```yaml
depends_on:
  "default::app.customer.score": [module::app.default_score()]
  "check::app.customer.ck_region": [module::app.valid_region(text)]
```

### 4.3 Format rules

- **Formatting preserves scalar text exactly**, including line breaks and
  control characters, using double-quoted YAML escapes wherever needed.
  A bare string is emitted only when the YAML loader reads it back as the
  same text, including its type (DEC-1801.1).
- **`depends_on:` is one key, on every declaration that has an address**: a
  table, a module, a role, an enum and a domain (DEC-2469.8). A list names what
  the declaration itself follows. A map names a part the file declares and the
  list that part follows, so a default that must follow a function while its
  table need not is statable. A bare name is a module; every other reference
  has a prefix from one closed list: `table::`, `column::`, `default::`,
  `generation::`, `sequence::`, `not_null::`, `type::`, `index::`, `unique::`,
  `check::`, `exclusion::`, `foreign_key::`, `primary_key::`, `policy::`,
  `row_security::`, `role::` and `module::`. `module::` is the explicit spelling
  of a module, and the only one for a schema whose name holds `::`;
  `object::<canonical JSON>` is the lossless escape. A spelling with `::` and
  another prefix is refused, and a typed spelling that also names a declared
  module is refused as ambiguous, never reinterpreted. A map key must be
  declared by the file that holds it. References bind to existing identities,
  so a rename keeps the edge. An extension, a text-search object, a
  standalone sequence and a dependency file take no `depends_on:`. `pbps fmt`
  keeps it, in the order of the saved plan. A line that puts a step before
  something it needs first, such as a trigger before its table or a type after
  the column that uses it, is refused as a cycle that names the line
  (DEC-2469.10); a fact read from a text, such as a view over a view, is
  followed.
- **`columns` is a map, not a list**, and the key is the column name. One less
  level of nesting, and duplicate names become impossible to express.
- **`nullable` defaults to `true`** and is written only when needed. The field
  cannot be called `null` — that is YAML's null literal; see
  [ADR-0001](ADR-0001-yaml-crate.md).
- **`type` uses the dialect's native type string**, and the tool normalizes it
  (`INT` / `int` / `integer` are one type).
- **A PostgreSQL array column is `T[]`**: the built-in element type and one
  pair of brackets. Every other spelling (`T[3]`, `T[][]`, `T ARRAY`) is
  refused, because the engine keeps neither a size nor a dimension count and
  reads them all back as `T[]`. An element change is taken where every element
  keeps its value, and rewrites the table. Narrowing an element, or changing
  between a scalar and an array, is refused. So is `data:` on a table with an
  array column, and so is an array type on SQL Server. User-defined elements
  are admitted by reference (#1523, DEC-1523.1).
- **A user-defined type is named `schema.name`**, each part optionally in double
  quotes (`"App"."Mood"`, which `fmt` writes in single quotes), optionally
  followed by `[]`. It is always qualified and takes no arguments. An unquoted
  part is folded to lowercase and a quoted one is kept, so `APP.Mood` is
  `app.mood` and `"App"."Mood"` is another type. A type name starting with
  `_`, a temporary schema, `U&"…"` and a name of three parts are refused by the
  loader. The loader holds a part of any length, because the identifier limit
  is the engine's: PostgreSQL refuses a part over 63 bytes, which the server
  would truncate without an error (#2021). PostgreSQL admits references to
  existing enums, domains and standalone composites; SQL Server refuses them
  by name. Retypes are refused (DEC-1523.1), and so are `data:` and a
  partition key, except that a scalar declared enum may carry rows and key a
  LIST or RANGE table (DEC-2346.1, DEC-2346.2).
- **`deprecated` needs only a reason**; the date comes from git and is not written
  by hand.
- **`collation` on a SQL Server column names an explicit collation**; absent
  means the collation of the database the column is created in. A plan
  against a database compares a declared collation equal to that database's
  default as absent, and `pull` writes one only where a column's collation
  differs from its database's default. PostgreSQL refuses the key
  (DEC-1175.1).
- **`clustered` says which index holds a SQL Server table's rows**, only where
  that is not the default: `clustered: heap` for a primary key with no
  clustered index, or `clustered: {unique: uq_x}` / `clustered: {index: ix_x}`
  for the constraint or index that is clustered. Absent means a clustered
  primary key, or a heap for a table without one — the engine's own default.
  One selector per table, so two clustered indexes cannot be written;
  PostgreSQL refuses the key (DEC-1178.1).
- **`filegroup` says where a SQL Server table's rows, key or index sit**, only
  where that is not the database's default. On the table it is where the heap
  or clustered index is; on a primary key, a unique constraint or an index it is
  that object's own, and absent means beside the table's rows, which is where the
  engine puts it. The clustered object has none of its own. The filegroup must
  exist beforehand: pbps never creates or drops one. A plan against a database
  refuses a missing, read-only or redundant one by name, offline the name is only
  checked as a name, and a changed one is refused until there is a design for
  moving the data. PostgreSQL refuses the key (DEC-2813.1).
- **`replica_identity` says what a PostgreSQL table's logical-replication
  records carry to name an old row**, only where that is not the default:
  `full`, `nothing`, `primary_key`, or `{unique: uq_x}` / `{index: ix_x}` for
  the constraint or unique index whose index it is. Absent means `DEFAULT`.
  The index must be unique, not partial, over NOT NULL columns; SQL Server
  refuses the key (DEC-1444.1).
- **`storage_parameters` holds a PostgreSQL table's heap parameters** by
  name, from a closed list: `{fillfactor: 70, autovacuum_enabled: false}`.
  Each value is compared as the engine reads it, so `off`, `false` and `0`
  are one value. `toast.*` parameters are not declared, and one on a pulled
  table is reported; SQL Server refuses the key (DEC-1441.1).
- **An index, a primary key and a unique constraint declare their index's
  `storage_parameters`** by its method: a B-tree's `fillfactor` and
  `deduplicate_items`, a GIN index's `fastupdate` and
  `gin_pending_list_limit`. A unique constraint takes them in its mapping form
  `{columns: […], storage_parameters: {…}}`. Each changes in place; SQL
  Server refuses them (DEC-1442.1).
- **`unlogged: true` makes a PostgreSQL table `UNLOGGED`**, emptied by a crash
  and never on a standby. Switching to it is `destructive`; a permanent table
  may not reference an unlogged one; SQL Server refuses the key (DEC-1443.1).
  A table a publication lists by name cannot be made unlogged, and the switch
  is refused naming the publication (DEC-1489.1).
- **`row_security: {enabled, forced}` and `row_policies:` declare PostgreSQL
  row-security state** (DEC-1172.1). Each policy has `command:`
  (`all`, the default, `select`, `insert`, `update`, `delete`), `restrictive:`
  (false by default), `to:` (a role list or scalar `public`, the default),
  and optional `using:` and `with_check:` expressions kept verbatim. An
  omitted WITH CHECK remains distinct from one equal to USING. A policy
  has no uid. `data:` with either flag or any policy, and RLS on partition
  trees, are refused. SQL Server refuses non-default flags or a nonempty
  policy map. Ordinary RLS tables are adopted. Created tables receive policies
  after modules and bootstrap inserts, followed by independent ENABLE/FORCE.
  Unchanged adopted policies are no-ops. Standing flags and policies change
  through transactional plans; every policy replacement is an explicit drop
  and create. Policy predicate bindings remain #595's named limitation.
- **`system_time:` gives a SQL Server table its `PERIOD FOR SYSTEM_TIME`**:
  `period: [start, end]` names two `datetime2` columns, not nullable, and
  `hidden: true` hides both. Under `versioning:` it gives the table system
  versioning into a named `history:` table, with an optional `retention: 6
  months`. The history is part of its table: it has no file and no identity of
  its own, and only the layout the engine builds for it is read. Such a table
  is created whole, and the one change it takes is a nullable column, which
  the engine adds to its history too; every other change is refused by name.
  PostgreSQL refuses `system_time` (DEC-1176.1, DEC-1177.1).
- **`partition_by: [ts]` makes a PostgreSQL table RANGE-partitioned** over
  those columns, and `partitions:` declares each partition in the parent's
  file: `name: {from: [...], to: [...]}` with one value per key column, each a
  quoted value, `MINVALUE` or `MAXVALUE`, or `name: default`.
  `partition_by: {list: [k]}` makes it LIST-partitioned over one column, each
  partition `{in: [...]}`, its values the engine's text and YAML `null` for
  SQL NULL, and `partition_by: {hash: [a, b]}` HASH-partitioned, each
  partition `{modulus: m, remainder: r}`. Validation refuses what the engine
  does: a key of more than 32 columns, a LIST key of more than one column, a
  value two partitions take (a connected plan asks the engine, by the key
  type's equality), a bound of another strategy than its parent's, a LIST or
  RANGE key that is a user-defined type other than a scalar declared enum
  (the enum's partitions bound it by declared labels, DEC-2346.1),
  a DEFAULT under HASH, a remainder not below its modulus, a modulus above
  2147483647, a modulus that is not a factor of the next larger, and hash
  partitions that overlap. A tree's strategy never changes in a plan
  (DEC-1632.1). A partition in another schema is named qualified. A partition is a table of its own, with
  an identity. Its columns and keys are its parent's, and so are the clones of
  its parent's checks, indexes and foreign keys. It may declare checks and
  indexes of its own: its entry is then a block of `from:` and `to:`, or
  `default: true`, with `checks:` and `indexes:` written as a table's
  (DEC-1577.1). It may declare foreign keys of its own under `foreign_keys:`,
  as a table's; one equal to a parent's foreign key, which the engine may take
  for its clone, or named as one of the parent's checks or foreign keys, is
  refused (DEC-1632.2). Its triggers, and its parent's, are modules whose
  `on:` names it; the engine's clone of a parent's row trigger on each
  partition is never declared. An own trigger named as a parent's row
  trigger, or an own check or foreign key named as a parent's constraint
  trigger, is refused (DEC-1632.3). It may also hold
  a column default of its own, and a NOT NULL its parent's column lacks, under
  `columns:`, never a type (DEC-1578.1). A grant on a partition is written in
  its role's file as on any table, and is the partition's own: one on the
  parent does not reach it (DEC-1579.1). Its persistence and storage
  parameters are its own too, `unlogged:` and `storage_parameters:` under its
  entry as a table's, `toast.*` excepted (DEC-1580.1). An unlogged partition
  under a parent a permanent table references is refused, a table outside the
  declarations read from the catalog at `plan --db` and before the apply
  (DEC-1595.1). A bound value is written as the engine prints it, and a connected
  command refuses any other spelling with the engine's. A tree is created
  whole, parent first. A partition the database has and the declarations do not is refused with the
  commands that adopt it. `partitions: external` in place of the list hands a
  parent's partitions to another tool, such as pg_partman: pbps manages the
  parent alone and neither records, compares, creates nor drops them, and a
  parent change reaches each through the engine. One holding anything of its
  own is refused by name. `pull` declares the setting on the parents
  pg_partman's catalog names and on each `--partitions-external <parent>`.
  A plan never switches the setting; a baseline records it, after any
  partition pbps holds is dropped or detached (DEC-1533.1). `data:` beside a tree, and partitioning on SQL Server,
  are refused (DEC-1170.1). Under a standing parent a partition is added, or
  dropped with drop intent, which detaches it first and is `destructive`. A
  range or a list added beside a standing DEFAULT partition takes the
  DEFAULT's rows of its range or values (DEC-1632.1): it is made as a plain table, filled from the DEFAULT and attached,
  in one statement; the apply's pre-flight refuses the move while a row
  references a moved row, a delete trigger or rule on the DEFAULT would fire
  for it, or a publication would send its delete or the insert into the new table (DEC-1547.1). It also refuses any row to move unless a human allowed the
  move, and more rows than the move allowed (6.5, DEC-1788.1). The pre-flight refuses the drop of a partition rows
  still reference (DEC-1171.1). A
  partition moved out of `partitions:` into a file of its own, declared with its
  parent's columns, keys, constraints and indexes under any names, is detached
  and kept with its rows, `destructive` since they leave the parent; any other
  shape is refused, to be changed in a later revision (DEC-1544.1). A clone of
  the parent's exclusion becomes the detached table's own constraint, which the
  declaration names (DEC-2448.7). A standing
  partition's own indexes, checks, exclusion constraints, column defaults, NOT NULLs, storage
  parameters and persistence are changed on it alone; a parent's default the
  plan sets is followed by each partition's own (DEC-1581.1). An ordinary
  table moved into its parent's `partitions:` under its own name is attached
  and keeps its rows, `constraint` since the engine checks every row against
  its bound. The table must already hold its parent's columns, in order, and
  none of the keys or constraints a partition does not hold, or it is refused
  by name. Which of its indexes and constraints the engine would adopt is not
  predicted: each one a parent's might take (the same uniqueness, number of
  keys and columns, an expression matching another expression or a column it
  may read) is dropped before the attach and, where declared, added after it,
  but for a lone index equal to the parent's with nothing for the engine to
  parse; an exclusion's drop that is not added back needs its record
  (DEC-1671.1). A primary key or unique constraint of the table's is dropped
  too where the parent holds both kinds over its columns, since PostgreSQL 16
  may give it to either (DEC-3100.1). With a resolver selected, planning asks
  its scratch which of the table's plain indexes the engine takes, over empty
  copies of the table and its parent made from the catalog: those are left to
  the attach, and the plan records both relations' indexes for apply to hold
  them to (DEC-1671.2, §7.6). What it keeps of its own is then brought to the
  declaration in the same plan, and its column uids leave the ids file. The
  apply's pre-flight
  refuses rows of the table outside the range, and DEFAULT-partition rows
  inside it (DEC-1545.1); outside a list's values, or a hash's remainder,
  likewise (DEC-1632.1). Attached as the DEFAULT partition, it may hold no
  row another partition takes, and the parent no other DEFAULT the plan
  keeps (DEC-1639.1). In a staged plan a range or list attach first adds
  and validates a CHECK that implies its bound, so the attach skips the scan
  that holds the table locked; the CHECK is dropped after, and one a stopped
  run leaves is taken out by `baseline`; no declared constraint may start with its
  `pbps_attach_` prefix (DEC-1638.1). A standing parent's columns change as a table's
  do: added, dropped, retyped, renamed, a default or NOT NULL changed, the
  engine recursing each into every partition, whose own defaults and NOT
  NULLs follow (DEC-1687.1). A partition's column is its parent's in the
  pre-flight, the apply guard and the connected passes alike (DEC-1699.1). A
  key column is never dropped or retyped, and the columns do not change in a
  plan that attaches, detaches or drops under the parent. Its indexes are
  added and dropped, a new name being a drop and an add, each recursing as
  the partitions' clones; `strategy: online` and a unique index without a key
  column are refused by name (DEC-1688.1). A standing partition's own index or
  exclusion that a parent's new one might take is dropped before it and added
  after it, but for a unique index a foreign key references, which stays as it
  stands, and is refused by name where the engine would take it (DEC-1671.1).
  An own index of a partition the plan creates, or an own exclusion the plan
  adds, that a parent's new one might take is built after the parent's, so the
  engine keeps it apart (DEC-3108.1). An own index, key or exclusion the plan
  builds after the parent's copies on the partition (on one it creates or
  attaches, or on a standing one where it adds the parent an index, key or
  exclusion) is refused by name under a name one of the copies built before it
  may take, the engine's name for it or that name numbered; and an own unique
  one a foreign key references, named or not, where
  the plan adds the parent a unique index, key or primary key over its columns
  that the key would bind to instead (DEC-3108.1). Its
  primary key, unique constraints, checks
  and foreign keys are added and dropped the same way, and a foreign key may
  reference it; a key without a partition-key column, and a check under a
  name a partition holds as its own, are refused by name (DEC-1689.1). The
  indexes, keys, checks and foreign keys do not change in a plan that
  attaches, detaches or drops under the parent either. The parent is renamed
  as any table is, its partitions following it, and its own changes in the
  same plan name it as declared; a rename in a plan that attaches, detaches
  or drops under it is refused by name, as is a partition's own rename
  (DEC-1690.1). Every other change stays refused by name: attaching as the
  DEFAULT partition until #1639. `pbps partitions extend <table> --every <step>
  --until <end>` declares a range series's next partitions in the parent's file
  (single-column `date`, `timestamp`, `timestamptz`, `smallint`, `integer` or
  `bigint` key), from where the last declared range ends to the exclusive end
  stated, each bound spelled as the engine prints it. It reads no clock and
  creates nothing, a step that does not tile is refused with the nearest values
  that do, and `plan` gives the partitions their identities (DEC-1789.1).
- **An index key is `column [opclass] [asc|desc]`**, in PostgreSQL's order, and
  `method:` names the access method only where it is not the default `btree`.
  An absent class is the method's default for the column's type. The first
  slice holds `method: gin` over `jsonb` columns, with the class left out or
  `jsonb_path_ops`, and over `tsvector` columns, with the class left out (its
  only class, `tsvector_ops`, is its default and is refused when named,
  DEC-1984.1). SQL Server has only the default method and no classes, so
  it refuses `method: gin` and any class (DEC-1169.1). A class is written bare
  (the engine's own, `pg_catalog`'s: `pg_catalog.x` is the bare `x`) or
  qualified by its schema; a qualified class is held when the project manages
  the package that provides it, declares that package in the class's schema, and
  the plan pins the class against the package (DEC-2447.14); BRIN holds none.
  Under GiST and GIN a package's default class is written that way too and is
  never left out; only an engine default is (DEC-2448.10). An index or exclusion
  under a class or operator of a package the project does not manage is left out
  and named by `pull` and by every later read of the database: it is not
  recorded or compared, and no change targets it. That does not preserve it: a
  plan that drops a column a left-out index or exclusion holds, or retypes one
  a left-out exclusion holds so that its index is rebuilt, is refused at
  `plan --db`, naming it, since the engine would take or rebuild it in no line
  of the plan; a retype that keeps the stored bytes and the operator class
  leaves the exclusion alone, and a retype rebuilds an index silently, as for a
  managed one (DEC-3286.1).
  Where an expression key leaves its class out, only a rehearsal on a scratch
  database can say which one the engine picks and name it; `plan --db` binds
  no expression of the declarations on the target to discover that class, and
  says the key was not asked about, advising per method: a GiST key keeps an
  engine default omitted, and writes `opclass:` to name a package's default
  (a resolver scratch names the defaults it recognises), or to choose a supported non-default class,
  and a GIN index key is refused before any rehearsal and
  takes the supported class by `opclass:`; a GIN exclusion has no class advice,
  its method being refused whatever class its keys write (DEC-3296.1). The advice is a
  warning, labelled as the planner's, and stays one beside an unrelated
  declaration that `validate` rejects. The bind that admits
  index and exclusion expressions is separate and unchanged (#3424).
  What each method may do and what
  changing one of its parameters costs is one table per method, not a rule per
  dialect (DEC-2448.1). `method: gist` is held over `tsvector`/`tsquery`
  columns, over `inet`/`cidr` with `opclass: inet_ops`, over a column of another
  type under a package's class, and over an expression (`int4range(a, b)`),
  which names its class where the default is a package's; a column key may carry
  `collation:`, the name of a `pg_catalog` collation, for a column the engine can
  collate (DEC-2448.2).
  `method: brin` is held over a column of a type with a default class (the
  numeric, string, date and time types, `uuid`, `macaddr`, `inet`, `cidr`) or an
  expression, with `pages_per_range` (a change rebuilds the index) and
  `autosummarize` (altered in place); an option change on a partitioned parent's
  index rebuilds it for every method (DEC-2449.1). A BRIN key may name the engine's
  minmax-multi or Bloom class of its input type (`int4_minmax_multi_ops`,
  `int4_bloom_ops`), with that family's options in `opclass_parameters:` beside
  `opclass:` (`values_per_range`; `n_distinct_per_range` and `false_positive_rate`),
  in the engine's bounds and one canonical spelling; a change to a class or an option
  rebuilds the index, and a filter that fits no page fails the apply, which leaves
  the old index (DEC-2449.2).
- **A PostgreSQL exclusion constraint is an `exclude:` entry** with a required
  `method:` (`btree` or `gist`), `keys:` that each name a column or an expression and
  the `operator:` (a `pg_catalog` symbol such as `&&` or `=`, or a managed
  package's, written `ext.%`; DEC-2447.14) it is excluded with,
  and the optional `include:`, `where:`, `storage_parameters:`, `deferrable:` and
  `initially:`. It is added by its own change after the table's rows, behind the
  `constraint` risk, and takes an exclusive lock while it checks every row. There
  is no `NOT VALID` or `NOT ENFORCED` for it. Dropping one (a rename is a drop and
  an add) needs the retirement `pbps drop-exclusion TABLE NAME --reason WHY` records
  for that definition, behind the `destructive` risk; a changed definition at one
  name is a replacement of two changes and needs none, and a change of its storage
  parameters alone is an `ALTER INDEX` that leaves it standing. Dropping a column it
  holds is allowed only in a plan that drops the constraint; a retype is stated
  as the constraint's drop and add beside it (DEC-2448.3, DEC-2448.4, DEC-2448.5).
  A partitioned parent holds one on PostgreSQL 18 only (16 refuses it by name
  before any statement), and only with every partition-key column as a plain key
  excluded with `=` (DEC-2448.6). A partition holds its own under its entry's
  `exclude:`, written as a table's, one equal to its parent's (same method, keys,
  operators, `include:` and `where:`) included: a plan builds it after the
  parent's, where the engine keeps it apart from the clone (DEC-3108.1). Its drop
  is recorded in the parent's identity file under the partition's uid
  (DEC-2448.7). Dropping a column of the parent that a partition's own index or
  exclusion constraint holds (as a key, in `include:`, or named in an expression
  or `where:`) is refused by name unless the same plan drops or replaces that
  object, or detaches the partition with the column still declared; the same
  holds for a table the plan attaches ahead of the column drop. A partition the
  plan drops, whose own exclusion holds the column, is dropped before it
  (DEC-2990.1). SQL Server has no such constraint.
- **A column drop is refused by name under an index or a check that holds the
  column**, as under an exclusion: an index with the column as a key, in
  `include:`, or named in an expression or `where:`, and a check whose
  expression names it, of the table or of a partition under its parent's drop.
  The engine takes the object with the column in no statement of the plan, or
  refuses the drop. Allowed where the same plan drops or replaces the object,
  whose drop comes first (DEC-3272.1).
- **A stored generated column is `generated: {expression: "a * 2", stored:
  true}`** (PostgreSQL): computed on every write, never a default, and its
  kind always said. Its expression changes in place on PostgreSQL 17 and
  later; a change to or from generated is refused (DEC-1168.1).
- **A PostgreSQL `serial` column is `type: serial`**, `bigserial` or
  `smallserial`: an `integer`, `bigint` or `smallint` numbered by a sequence
  the column owns, created with it and dropped with it. It is always
  `NOT NULL`: `nullable: false` may be written and need not be, and
  `nullable: true` is refused. A start, an increment, or a
  sequence name other than the engine's `<table>_<column>_seq`, and its
  `min`, `max`, `cycle` and `cache`, go in `sequence: {start, increment,
  name, min, max, cycle, cache}` (DEC-1921.1). `pull` writes a column back as
  `serial` only where it is the shape `serial` makes; a sequence that is
  shared or not owned stays a named limitation, as does one on a partitioned
  table (#1893). A role inserting
  into it needs a grant on the sequence, which is not declared yet (#1892).
  A `data:` block keyed by one is refused. SQL Server refuses it: its form is
  `identity:` (DEC-1631.1). A sequence no column owns is a file of its own
  (§4.11).
- **A PostgreSQL column's numbering source changes in place**: a `serial` or
  an identity put on a column, taken off, retuned, or one turned into the
  other, as one change (DEC-1889.1). One put on a column that holds values
  continues past them, and past the old source's counter, from its declared
  start at least; a retune never restarts. An identity put on, an identity
  turned into a `serial`, and a source taken off, are gated as `numbering`. A plain default given up or taken
  beside it is its own default change. A partitioned table's source, and a
  kept source whose increment changes sign, are refused (#1681, #1893). SQL Server refuses every identity change
  (DECISIONS 5).
- **A PostgreSQL sequence's bounds, cycle and cache are declared** on an
  identity, as `identity: {seed, increment, min, max, cycle, cache}` beside
  the `[seed, increment]` pair, and on a `serial`'s `sequence:`. Each left out
  is the engine's own for the type and direction, and spelling that default
  is refused, so a declaration has one spelling. They are read back, created,
  and retuned in place; a retune that makes a writer fail sooner — the bound
  it counts toward set or tightened with a non-cycling destination, or the
  cycle turned off — is gated as `numbering`, and the pre-flight counts a
  counter already past the new bounds. A cycle on a column under a primary
  key, unique constraint or unique index is refused: once it wraps, an insert
  fails as a duplicate.
  SQL Server's identity has only a seed and an increment, and refuses them
  (DEC-1921.1).
- **A SQL Server computed column is declared under `computed:`**, beside
  `columns:` and not among them: `{expression: "a * 2"}`, with `persisted:
  true` for a stored value and `not_null: true` for `PERSISTED NOT NULL`. It
  has no type, nullability or default to declare: the engine infers them. An
  index or unique constraint may be over one, and a check over a `persisted`
  one: SQL Server refuses a check over one that is not (1764). Which column a
  name in a check binds to is the engine's to say, so `validate` notes each
  check that may read one rather than refusing it, and `plan --dev` asks the
  engine (#1450). A primary or foreign key
  may not yet (#1419). Created at the end of its table, a computed column is
  changed by a drop and an add, never in place. PostgreSQL refuses
  `computed:`: its form is `generated:` (DEC-1174.1).
- **An index with an expression key lists its keys under `keys:`**, one
  mapping each: `{column: id}` or `{expression: "lower(email)"}`, with
  optional `opclass:` and `order: desc`. An index names its keys under
  `columns:` or `keys:`, never both, and an expression is never inferred from
  parentheses. PostgreSQL holds expression keys on a B-tree; SQL Server
  refuses them (DEC-1169.2).
- **Comments belong in `description` fields only.** The tool owns the file format
  and `pbps fmt` rewrites files canonically, so ordinary YAML comments are lost.
  `description` doubles as the source for data-catalogue integration. On
  PostgreSQL the `description` of a table, a column, a table's index and
  constraints (a partition's own too), an enum, a domain and a domain's check
  is also its comment in the database: absent is not managed, and `""` is
  managed as no comment (DEC-2729.1 to DEC-2729.4). A constraint takes
  `description:` in its mapping form; a table's or a domain's check is its
  expression, or `{expression:, description:}`, and in either place an
  expression that YAML would read as a boolean or a number must be quoted.
- **`pbps fmt` must quote string scalars on output**, covering boolean-ish
  literals (`true`/`false`/`yes`/`no`/`on`/`off`), null-ish ones (`null`/`~`) and
  number-shaped strings. Otherwise a file the tool writes would come back as a
  different type on the next read.

### 4.4 Column lifecycle

```
(absent) ──add──► [Active] ──add deprecated──► [Deprecated]
                     │                              │
                     │ removed from the file        │ removed from the file
                     ▼                              ▼
                  [Dropped] ◄──────────────────────-┘
                  (the tombstone lives in the ids file, not the YAML)
```

- **Active**: an ordinary column.
- **Deprecated**: still present in the database and still in the YAML, because it
  genuinely is part of the desired state, but it should receive no further
  attribute changes (see L009). It may optionally be written to an extended
  property for a data catalogue to pick up.
- **Dropped**: removing it from the YAML means deleting it. The tool emits `DROP
  COLUMN`, requires `--allow destructive`, leaves a tombstone in the ids file and
  a record in the `__pbps_state` ledger.

`Deprecated` is not a terminal state, and going straight from Active to Dropped is
allowed — it simply faces the same destructive gate. This design resolves two
problems at once, "compliance requires PII to actually be deleted" and "the
declarations accumulate zombie columns": **the files never hold zombies, and the
audit trail lives in the ids file and the database ledger, where it is
queryable**.

---

### 4.5 Module definitions

One module per file, as for tables; the leading key is both the kind and the
name (`view:` / `procedure:` / `function:` / `trigger:`), and triggers name
their table with `on:`.

```yaml
# schema/dbo.active_customer.view.yml
view: dbo.active_customer
description: Customers that are not legacy records
definition: |-
  SELECT customer_id, full_name
  FROM dbo.customer
  WHERE legacy_code IS NULL
```

The emitter composes the whole `CREATE OR ALTER` statement, so SQL still appears
exactly once. `definition:` holds everything after the part the emitter can
derive:

| Kind | Emitted prefix | `definition:` starts at |
|---|---|---|
| view | `CREATE OR ALTER VIEW <name> [WITH SCHEMABINDING] AS` | the `SELECT` |
| trigger | `CREATE OR ALTER TRIGGER <name> ON <on>` | `AFTER INSERT ...` |
| procedure | `CREATE OR ALTER PROCEDURE <name>` | the parameter list, then `AS` |
| function | `CREATE OR ALTER FUNCTION <name>` | the parameter list, then `RETURNS` |

A parameter list stays inside `definition` because it is part of the object's
contract, and modelling T-SQL parameter syntax would mean parsing SQL — which
this tool does not do (8.2).

Three more rules, all consequences of the model rather than choices:

- **A SQL Server view says `schemabinding: true` to be created `WITH
  SCHEMABINDING`** (DEC-2329.1). It is part of the module, not an annotation:
  the engine records it, `pull` reads it back from `sys.sql_modules`, turning
  it on or off is an in-place `CREATE OR ALTER`, and an identical declaration
  is no change. The key is refused on a function, whose header is the user's
  text and keeps `WITH SCHEMABINDING` where they wrote it, and on a procedure
  or trigger. A bound module is a dependent the engine enforces: a plan that
  retypes, drops or renames a column it reads, drops or renames its table, or
  alters a view or function it reads, drops it first and creates it after,
  without the declarations saying so (DEC-2329.2).
- **An indexed view declares `indexes:` and the `clustered:` one** (DEC-2329.3).
  The indexes are written as a table's are (`columns:`, `include:`, `unique:`)
  and travel with the view: the engine drops every index when a view is
  restated, so each create and alter of the view restates them, the clustered
  one first. The clustered index must be unique, the view must be
  schema-bound, and a view with an index the model cannot hold (disabled,
  filtered, partitioned) stays unmanaged.
- **`depends_on:` is an annotation, not state.** Creation order is invisible in
  the database, so it lives beside the model exactly as `strategy:` does. It is
  needed only where the identifier scan of ADR-0002 cannot see a dependency.
  A module's list reads as it always did; its items may also be typed
  references to a table, a column's default or any other part (§4.3). A
  view's index is held with the whole view, and a serial column's sequence
  with its table. On SQL Server a reference only PostgreSQL has (`type::`,
  `sequence::`, `policy::`, `row_security::`, `exclusion::`) is refused by
  `validate` for that reason. The saved plan and the state record the declared
  annotations as `object_deps`, a sorted list of `{owner, target}` reference
  pairs, beside the schema and outside drift comparison. The state always
  writes the list; the plan omits it when empty, like its other collections
  (DEC-2469.7, DEC-2469.8).
- **On PostgreSQL an edited function or procedure is replaced where it stands
  when a scratch proved it** (DEC-3438.2, DEC-3438.3). With a resolver entry
  selected and rehearsal on, `plan --db` runs `CREATE OR REPLACE` for the
  routine on a scratch holding the recorded state and rolls it back. The plan
  replaces the routine only when the engine took the statement, it is the same
  object with no second one of its name, the new body uses nothing that already
  depends on it, and nothing stored was computed by the old body. A CHECK (of a
  table or a domain), an index or exclusion constraint, a stored generated
  column, a partition key or a materialized view keeps the drop and create,
  reached directly or through another routine, view or aggregate, and so does
  a dependent `pbps` has no rule for. Column and domain defaults, row security
  policies, views, triggers, aggregates and `BEGIN ATOMIC` callers stay in
  place. Grants, ownership and comments stay with the object, and
  `DEPENDS ON EXTENSION`, which the engine drops on a replace, is written
  again. A routine with `SUPPORT` or a non-default `ROWS`, one that belongs to
  an extension, and a procedure that is `VARIADIC` or `LEAKPROOF` or whose
  argument modes or `COST` change are dropped and created, those cases not
  being measured. `apply` asks the target again under the lock, before and
  after the statement. An extension tie or a stored dependent that another
  session commits while those checks run is not seen (#3562). The plan reads
  `restate` or `drop and create` for each routine, gives the reason where a
  scratch was asked and the rebuild stays,
  and says to run `ANALYZE` where expression statistics were computed with the
  old body. Views and triggers are always dropped and created, and so is every
  routine without a resolver entry, with `rehearse: false` or with
  `--no-rehearse`. A staged plan may carry a replace and still refuses a
  rebuild.
- **`public_execute:` is an annotation too, and its absence is the closed
  answer.** On an engine whose `CREATE` hands every new routine to `PUBLIC` —
  PostgreSQL does; SQL Server does not — a plan that creates a procedure or a
  function also carries a change that takes that default away, and a
  declaration writing `public_execute: true` is what leaves it standing. The
  plan records and writes that second decision too, rather than trusting the
  `CREATE` to have left the default standing: a cluster's own default
  privileges can revoke it. It is an annotation and not state for the reason
  ADR-0010 §5 gives: what `PUBLIC`
  holds is never compared, so it says what the plan should *write* rather than
  what the two sides should agree on. The key is refused on a view or a
  trigger, neither of which has an `EXECUTE` privilege.
- **`revalidate: {skip: <reason>}` is a routine annotation too** (DEC-2563.13).
  The checks a plan puts back around the routine's rebuild are added
  `NOT VALID`: new rows are checked, the rows already there are not. The reason
  is required and shown beside each check in the plan; `fmt` keeps the key.
  It is refused on a view or a trigger, which no check is put back around,
  and on SQL Server and SQLite, whose plans validate every check they put back
  (DEC-2563.14).
- **On SQL Server, a CHECK or DEFAULT that calls a function the plan changes
  in place is taken off before the change and put back after it**
  (DEC-2563.14). The CHECK goes back validated inside the plan's transaction;
  the cost estimate states its Sch-M lock and the table's rows, and it needs
  `--allow constraint`. A function the plan drops for good takes no holder
  back: the declarations remove the holder or stop calling the function. A
  holder the project does not declare refuses either plan, naming it. A
  computed column over such a function still refuses.
- **A PostgreSQL `SECURITY DEFINER` routine pins its own `search_path`,
  with `pg_temp` last** (DEC-322.1). This is the engine manual's safe form. A
  definer body binds unqualified names when a caller runs it, through the
  caller's path unless it sets one. `apply` and `bootstrap` read back the
  stored `proconfig` of every routine they write and roll back one that lacks
  the form. The schemas the path names are not judged (#1004).

  The consequence of being an annotation is worth stating: adding or removing
  the key is not itself a change, because nothing compares it. It takes effect
  the next time the plan creates or rebuilds the routine. A PostgreSQL routine
  replaced in place keeps the access it had, so a changed `public_execute:`
  takes effect on its next create or rebuild. `pull` writes the key for the
  routines the database has open, so a project adopted from a database starts
  out saying what that database already does.

- **A module name may not collide with a table or another module.** SQL Server
  keeps them in one `sys.objects` namespace per schema, so `pbps validate`
  answers this before the engine does — at apply time the answer arrives on a
  database that is already half-changed.

A module created `WITH ENCRYPTION`, a CLR object, one created with
`QUOTED_IDENTIFIER` or `ANSI_NULLS` OFF (the engine persists those with the
module and re-applies them on every execution, so the same text recreated under
the deployment connection's settings would not mean the same thing), and a view
carrying an option the model cannot hold (`VIEW_METADATA`, beside or instead of
`SCHEMABINDING`) have no manageable form. `pull` inventories them with the
reason, which tells an encrypted or hidden definition from a CLR object from a
view option, and leaves them alone; it never recreates one without the option
nobody noticed it had.

**One ordering case is served for schema-bound modules only.** Module drops sort
before the table changes and creates and alters after them, which is right for
an alter that begins using a column the same plan adds, and wrong for a module
that *holds* a schema binding on what the plan changes: the engine refuses the
change while it stands. For SQL Server's `WITH SCHEMABINDING` the plan now drops
such a module before the change and creates it after (DEC-2329.2), and ADR-0005's
declared grants are written again after the create. Any other alter that
releases a dependency the same plan drops is still not served: telling it apart
needs facts the model does not carry, and the plan fails at apply, loudly and
with nothing changed. ADR-0002 records the original trade in full.

---

### 4.6 Reference data (`data:`)

Lookup tables are part of the program: the application names their rows the way
it names a column, and an environment created without them is broken even
though every structural object exists. Declaring one is
[ADR-0004](ADR-0004-reference-data.md).

```yaml
table: dbo.order_status
columns:
  code:  {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: [code]

data:
  mode: exact          # exact | ensure
  rows:
    new:       {label: New}
    shipped:   {label: Shipped}
    cancelled: {label: Cancelled}
```

The block is the **opt-in that lets the tool touch rows at all**: without one,
no plan pbps produces contains DML. §1.3's exclusion of data transformation is
unchanged — it is about moving existing business data, which no structural diff
can imply.

- **Rows are keyed by primary-key value**, and the key is the row's whole
  identity: no uid, no tombstone, no rename intent. A changed key is a delete
  plus an insert, because a row's entire content is declared and recreating it
  loses nothing (the generalized criterion of
  [ADR-0005](ADR-0005-roles-and-grants.md)).
- **A `data:` table needs a declared, single-column primary key.** Composite
  keys are deferred: a written form for a tuple that later has to change is
  worse than saying so. An `IDENTITY` key is pinned to the declared value —
  the emitter wraps the insert in `SET IDENTITY_INSERT` — and it is the only
  identity column a row may write. Renaming the key column is an ordinary rename; moving
  the key to a *different* column is refused while the block is present,
  because the old and new row keys have nothing in common.
- **An omitted column means the column's declared default, or NULL.** It does
  not mean "this row says nothing about it" — that reading would leave part of
  an `exact` table undeclared. An explicit `null` is different: it is sent, so
  no default fills it. `validate` refuses a row that omits a `NOT NULL` column
  with no default, and one that sets a `NOT NULL` column to `null` whatever
  its default.
- **A scalar column of a declared enum carries rows (PostgreSQL, DEC-2346.2),**
  as a data column or as the primary key. A cell, or the key, is one of the
  enum's declared labels, or NULL where the column is nullable; anything else
  is refused where the declarations are read, naming the table, the row, the
  column and the label, with no engine asked. A domain (over an enum or not),
  a composite, an undeclared enum and any array keep the refusal of
  DEC-1523.1. A plan that adds a label cannot use it in a row of the same
  plan, which is slice 3a's refusal ("apply the label first"). A label
  renamed in the plan renames itself in the rows that hold it, so the rows
  are compared after the rename and the plan restates none of them. A read
  by key compares an enum key as text, so a declared key that names a label
  the database does not hold yet is no row and not an error.
- **A non-integer number must be quoted.** The exact decimal form written is
  the literal that reaches the column, and reading `1.10` through a binary
  float does not promise to give it back. Quoted, it is text, and the engine
  converts it — the same "keep it verbatim, never parse it" the defaults and
  check expressions get.
- **A date or time is a value, not a spelling.** Against a target, a
  `2026-02-01` cell, key or range bound on a `timestamp` (or `datetime2`) is
  what the engine reads it as, `2026-02-01 00:00:00`, and the plan, the
  comparison and the recorded state carry the engine's spelling, so either
  spelling plans clean. Only a text the engine reads one way under every
  setting it is asked under qualifies; one with two readings is refused with
  both (DEC-1756.1), and every other type must still be written as the engine
  reads it back, `1.50` and not `1.5` for a `decimal(5,2)` (DECISIONS 101,
  DEC-1883.1).
- **Boolean-ish and number-shaped row keys are real** (`no` is a status code,
  `1`, `0x1f` and `1_000` are keys), so `fmt` quotes them, under the same rule
  as §4.3. The rule also preserves text cells that resemble YAML numbers.

| Mode | Meaning | DELETE emitted? |
|---|---|---|
| `exact` | The declared rows are the whole table; an undeclared row is drift | Yes, behind `data-delete` |
| `ensure` | Declared rows must exist with the declared values; other rows are ignored — a seeded core in a table the application also writes to | Never |

Removing the `data:` block deletes nothing. It means pbps stops managing those
rows; reading it as "delete them all" would let deleting a *declaration*
destroy data.

`validate` warns above `max_data_rows` (default 1000) — "this does not look
like reference data". A warning, never a refusal: the line between a lookup
table and somebody's business table is a judgement about the project, and the
cost being pointed at is that every plan from here on compares those rows one
by one.

**Against a target.** The catalog reads rows back under a *scope* — every row
of an `exact` table, the declared keys of an `ensure` one — supplied by the
command, because a database holds rows and not a notion of which are declared.
The rows come back in the engine's own spelling, and a cell that holds its
column's default is read as the declaration spells it — omitted where the
declaration omits it, explicit where it writes it — so either spelling
round-trips; a default the engine would have to run is never evaluated by the
read (ADR-0004, "Implementation status"). `apply` records them into `state_json`
after the plan, `verify` compares them, and a table whose rows the declarations
cover for the first time is planned against what it holds rather than against
nothing. `pull --data <table>` writes the block from an existing table.

**Ordering.** Rows go in after the table and its columns exist and before the
constraints that check them, and they follow the foreign keys *between* the
tables that declare them — a referenced table's rows first, and out last. That
edge is the same one the live tests had to find at table granularity, one level
down. Deletes run after every insert and update: no single order satisfies
every shape (a delete-then-insert against a UNIQUE elsewhere wants the delete
first, and fails loudly in the transaction), but deleting first can fail
*silently* — a child row that moves to another parent in the same plan is
still pointing at the old one when it goes, and `ON DELETE CASCADE` takes the
child with it.

### 4.7 Roles and grants

One database role per file ([ADR-0005](ADR-0005-roles-and-grants.md)); the
leading key `role:` is the name, unqualified, because a role is a principal and
not an object in a schema.

```yaml
# schema/roles/app_reader.yml
role: app_reader
grants:
  dbo.customer:     [select]
  dbo.order_status: [select, view-definition]
  schema::app:      [execute]
```

- **A role takes `depends_on:` (§4.3).** On SQL Server the role is created by a
  step, so an edge orders it. PostgreSQL provisions roles outside the plan, so
  an edge to or from one is refused with that reason (DEC-2469.8).
- **What is managed is the role and its grants; membership is not.** Who holds
  a role is each environment's own reality, never declared, compared or
  touched. Logins and users are server-level and out of scope.
- **Grants are data**: a target — `schema.object`, `schema::name` for a
  whole schema, or `sequence::schema.table.column` for a PostgreSQL serial's
  owned sequence — to a set of permissions. The set is the union of what the
  supported engines grant ([ADR-0010 §6](ADR-0010-postgres-privileges.md)):
  `select`, `insert`, `update`, `delete`, `references`, `execute`, `alter`,
  `view-definition`, `usage`, `create`, `truncate`, `trigger`, `maintain`. A
  word the project's engine lacks is refused by `validate`, by name: SQL
  Server has none of the last five, PostgreSQL has no `alter` and no
  `view-definition`. `DENY` is excluded; column-level grants and permissions
  outside the set are reported by `pull` and left alone.
- **Whether the role itself is the tool's to create and drop is the engine's
  answer** (`Dialect::manages_roles`, ADR-0010 §3): yes on SQL Server, where a
  database role is inside the database; no on PostgreSQL, where a role is a
  cluster object and the tool manages only what it is granted here.
- **A grant's target must be declared** — the foreign-key-target rule applied
  to permissions — or be a `schema::` target. `validate` refuses the rest.
- **PostgreSQL serial access**: INSERT on a declared table implies USAGE on
  all sequences its serial columns own (DEC-1892.1). A partition follows
  `partition_of` to the root's serial columns, through every level
  (DEC-2202.1). Explicit
  `sequence::app.orders.id: [usage, select, update]` grants accept only those
  three words and require a declared serial column (`ValueSource::Sequence`),
  never an identity, plain or inherited partition column. SQL Server refuses
  this target by name.
  Explicit and implied USAGE are unioned: removing either source keeps the
  privilege while the other holds it. Pull writes only non-implied USAGE and
  all SELECT and UPDATE; implied access remains an internal table marker.
  Grants on sequences no accepted serial owns remain limitations. Sequence
  names are resolved through the column when statements run; table/column
  renames and recreated sequences retain the declared access (DEC-2199.1).
- **Roles carry identity.** Drop + add would destroy membership, which the
  declarations cannot restore, so a role has an `r_` uid in the ids file
  (5.1), a rename needs intent (`pbps rename-role`, or `renamed_from:`) and is
  emitted as `ALTER ROLE ... WITH NAME`, and a drop needs `--reason` and leaves
  a tombstone.
- A dropped role's members are removed first: `plan --db` lists them by name
  from the target, so the plan says who loses the role there; an offline plan
  cannot and says so. Membership is otherwise never declared or compared.
- Two risk classes (7.2): `revoke`, gated, for anything that takes access
  away — a role drop included; `grant-widen`, labelled in every plan but never
  gated, because granting is the normal case and the merge request is where
  the YAML diff is reviewed.
- Drift compares the managed set only: a declared role's grants on managed
  objects and schemas. A role the ids file does not name is left alone, and so
  is a grant on an object nobody declares.
  Connected plan reports unsupported grants to unmanaged grantees on managed
  targets as named `plan.unmanaged-grant` warnings (DEC-2446.1). They are
  report-only context, outside the schema and saved-plan checksum, and do not
  adopt the grantee. Schema grants share the existing declarable-schema scope;
  targetless findings cannot establish managed-object membership and get no
  advisory. The existing policy settings and suppressions apply, with warning
  severity by default; managed grantees keep their existing refusal.

### 4.8 Shared PostgreSQL types

One enum or domain per `schema/<schema>.<name>.type.yml` file. The leading
`enum:` or `domain:` gives both its kind and its qualified name. SQL Server
refuses type declarations by name. A type has its own identity; a column
continues to name it with `type: app.mood` (DEC-1635.1).

```yaml
# schema/app.mood.type.yml
enum: app.mood
values: [sad, ok, happy]
```

Either kind takes `depends_on:` (§4.3): a list for the type, or a map from a
domain's `default::type::app.phone`, `not_null::type::app.phone` or
`check::type::app.phone.<name>` to what that part follows.

```yaml
# schema/app.phone.type.yml
domain: app.phone
type: varchar(20)
not_null: false
default: "'0'"
checks:
  phone_digits: "VALUE ~ '^[0-9+ -]+$'"
```

An enum's `values` are ordered, unique labels; an empty enum is representable.
A label is a string or `{name: blue, renamed_from: sad}`. The annotation is
one-shot human intent outside `Schema`; plain strings remain valid.
A domain declares its base with the column type grammar, optional `not_null`
(default false), `default`, named `checks`, and a qualified `collation` when it
differs from its base's. Expressions remain verbatim. Formatting follows §4.3,
including quoting labels that YAML would otherwise reinterpret. Unknown keys
and kind-specific keys on the wrong kind are refused.

Pull reads non-extension enums and domains in project schemas, including ones
no table uses. References to declared types are managed through this map;
undeclared types retain the existing external-reference pins and eligibility
gate. Composite and range definitions and SQL Server alias definitions remain
outside the managed model. Standalone composites continue to work by reference;
ranges remain refused by the reference reader.

Declared enums and domains are created, dropped and renamed as whole objects
(DEC-1635.3). A uid and explicit `renamed_from:` or recorded intent carry rename
identity; names are never guessed. Cross-schema moves use SET SCHEMA followed
by RENAME when needed. Swaps refuse by name. Drops require a recorded nonblank
reason, a tombstone and destructive approval, like table drops, and follow the
last dependent's removal or retype. Enum labels can be added at their declared
position or renamed with explicit label intent (DEC-1635.6). A label absent
from the declaration, or retained labels in another order, rebuild the enum
under its uid (DEC-1635.7): a replacement with the declared labels, each column
moved to it, the old type dropped and the replacement renamed back, in one
transaction. It needs `--allow type-rebuild`, because every table with a column
of the type is rewritten under an ACCESS EXCLUSIVE lock, even for a pure
reorder; rows holding a removed label are refused at plan time, with a count
per column. Defaults, checks, foreign keys and filtered or expression indexes
that name a moved column, and the views, SQL bodies and triggers over it, come
down and go back from the declaration. Declared functions and procedures whose
arguments, results or argument defaults name a rebuilt enum or domain, scalar
or array, are dropped before it and recreated after its swap through the module
rebuild (DEC-2392.1). Their own views, defaults, checks and triggers follow the
ordinary dependency weave. A declared domain check that calls a rebuilt routine
is loosened off before the drop and tightened back after the create, so apply
vets it and validates it against the rows already there; a table check is put
back with a plain `ADD`, whose scan and `ACCESS EXCLUSIVE` lock the plan's cost
estimate states (DEC-2563.11). Both need `--allow constraint`, and the apply
stays atomic. Each put-back check's line in the plan names the way to keep its
lock brief: a routine declaration's `revalidate: skip` leaves those checks
`NOT VALID` instead, for a person to validate later, and the plan shows its
reason beside each (DEC-2563.13). Undeclared routines and routine state the rebuild
cannot restore, including owner and ACL state, still refuse by name; module
rebuilds require a transaction and refuse staged planning. A policy, generated
column, materialized view, publication, composite attribute, domain, range or
undeclared table that uses the type refuses by name, before any SQL. Label
rename chains execute in free-target order; swaps refuse by name.
Adding a label has no intrinsic risk class, like type creation; renaming one
requires `rename` approval because queries see different text.
A plan cannot also evaluate its newly added label in a column default or
CHECK over that enum, its array or a domain over it, in a domain's own default
or CHECK, or in a created/altered view or SQL routine body. Apply the label
first, then the rest. Only a PL/pgSQL routine's body is exempt because it binds
at invocation. Function and procedure parameter defaults, in DEFAULT or =
spelling, bind at creation and are checked even for PL/pgSQL. An updated
CHECK/default ordinarily rebuilds or alters through the diff. With a selected
resolver, a retained validated local CHECK or column DEFAULT may instead use
paired bound-tree comparison on an empty scratch carrier (DEC-2354.1,
DEC-2354.4). DEFAULT binding uses the target column type and assignment
coercion, without evaluating the expression. Complete values, casts,
collations and routine identities stay significant. Physical column attributes
map through verified logical column names; unmapped attributes cannot prove
equality (DEC-2354.2). Only source locations are ignored. RenameEnumValue carries
the exact authored record update and anchors.
Apply independently binds that expression on an empty target TEMP carrier
under a relation lock before recording; mismatch rolls back. No SQL literal is
rewritten through a label rename. Unproved, offline and unavailable cases keep
DropCheck before the rename and AddCheck after it, including its validating
scan under ACCESS EXCLUSIVE; DEFAULTs keep AlterColumnDefault and its table
lock. A proved DEFAULT retains its catalog identity and tree and advances
only its approved authored expression after fresh verification. Plan-time expression
probes defer by the resolved enum type when its label is renamed, including
arrays and domains. The engine enforces the declaration at apply, with the
existing vet and readback checks.
`data:` rows over a user-defined reference remain refused by DEC-1523.1 except
over a scalar declared enum (DEC-2346.2): a row's key or cell naming a label
added in the same plan is refused as above, and a label rename carries the
rows that hold it. A partition key may be a declared enum (DEC-2346.1): its
bounds are declared labels, a bound naming
a label added in the same plan is refused as above, a label rename carries the
bounds that name it, and a removal or reorder of its labels is refused by name.
Arrays also remain refused under `data:`.

A declared domain's checks, default and NOT NULL change in place under its uid
(DEC-1635.8), in two halves. The loosening, ordered with the plan's check drops,
drops the checks the declaration removed or changed and NOT NULL, and sets or
drops the default. The tightening, ordered with its check adds and after the
plan's rows, sets NOT NULL and adds each check `NOT VALID`; apply then vets the
bound code, and only then validates, which scans every table that uses the
domain. A changed check is a drop and an add under its name, and so is a check
whose text only differs in layout. The plan names the tables the validation
scans, and the added checks need `--allow constraint`, NOT NULL `--allow
not-null`. A tightening is refused by name, before any SQL, while an array or a
composite of the domain is a column, because PostgreSQL refuses it there over
any table. A standing `NOT VALID` domain check equals its declaration and is
reported as `plan.domain-check-not-valid`, with `ALTER DOMAIN … VALIDATE
CONSTRAINT` as the remedy for a person to run. A standing `NOT VALID` table
check is carried the same way, as a warning naming `ALTER TABLE … VALIDATE
CONSTRAINT` (DEC-2563.12). A domain's base type or
collation, a check or NOT NULL added while an array of the domain is a column,
and the enum or domain it is built on being rebuilt are the keep-uid rebuild
(slice 4b, DEC-1635.9): a replacement is created from the final declaration,
every column moves to it with a plain `ALTER COLUMN … TYPE` (the engine's own
assignment cast, no `USING`; over a rebuilt enum or domain the labels go through
`text`), and the old domain is dropped and the replacement renamed back, under
`--allow type-rebuild`. A base the engine cannot convert is refused by name,
pointing at the conversion the author states (#2331); a narrower base is
`--allow narrowing` and the rows that do not fit are counted before apply. The
comment is carried; a non-default owner or privilege list, a composite attribute,
a partition key and every other dependent the plan cannot restore refuse by
name before any SQL. Declared routine signatures use DEC-2392.1's module rebuild.

Applied domain default and named CHECK texts are retained in the declaration
record, as table expressions are (decisions 207/208, DEC-1635.4). After the
catalog checksum has verified drift, this text overlays the existing domain
expressions for diffing. Create records it, rename carries it, and drop removes
it. A layout-only edit remains a declaration difference. Pull/baseline and
states without a record compare the engine's text. The catalog read-back
itself is unchanged and remains the evidence for drift.

An omitted DEFAULT on a scalar derived PostgreSQL domain copies the base's
current DEFAULT at creation; later base changes leave that copy alone
(DEC-2537.1). The record retains the authored omission for semantic comparison,
while snapshots and before-pins retain the physical copy. Per-statement and
closing checks replay that creation-time evidence; an explicit outer SET or
DROP remains a distinct authored change. Array bases copy no DEFAULT.

PostgreSQL type names occupy `Types(schema)`. Tables (including partitioned
tables), views and materialized views also hold this slot for their row type;
standalone composites occupy it in the catalog. Indexes and sequences share
only `Relations(schema)` and may have the same name as an enum/domain. A
collision with either a declaration or live occupant refuses before emission,
unless an earlier planned drop/rename hands the slot over. Existing name-slot
edges order that handover; there is no extra reordering pass.

A declared type's checksum-pinned evidence is its uid and desired definition,
plus its actual before-definition when it already exists (DEC-1635.4). Planning
reports that a domain's checks/default are vetted at apply; a selected resolver
also runs the advisory code vet described in §9.3.2. Right after its
CREATE/ALTER, inside the same transaction and before dependents, apply re-reads
its definition and vets its bound stored trees with the existing built-in-only
input-path decoder. Enum labels/order and domain base/collation/NOT NULL/CHECK
names compare exactly; rewritten default/check text compares by presence,
following §7.6. A user function in a bound tree is admitted only when its
stored body proves built-in-only (DEC-2563.1): `LANGUAGE sql` with a parsed
`BEGIN ATOMIC` or `RETURN` body, `IMMUTABLE`, not `SECURITY DEFINER`, built-in
types, plain expressions over no relation, and every function it calls proven
the same way; a string body, another language, a cycle or a chain deeper than 16
is refused by name with its reason. Before-statement drift compares full catalog definitions. Failure rolls back the creating transaction. Staging never
separates creation from vetting, and resume accepts committed, vetted steps.
Existing declared types keep the existing owner-trust rule; created types are
owned by the deployer. External references keep their existing pins and gate.
`bootstrap --sql` admits declared enums, but refuses domains with checks/defaults
because a script has no connection for this vetting.

Offline planning compares supplied git/file definitions and now previews whole
object changes and mints their identities. It supplies no live evidence or
applicable saved plan; connected planning is still required for apply. An equal
live type needs no operation. An unrecorded, undeclared live type remains under
§8.2's unmanaged policy. External-reference offline restrictions remain.

### 4.9 Declared cross-database dependencies (SQL Server)

A single-database project may declare the shape of a table or view in another
database, one YAML file per object beneath `schema_dir`:

```yaml
dependency: otherdb.dbo.customers
kind: table
columns:
  id: {type: int, nullable: false}
  name: {type: nvarchar(100)}
```

The name has exactly three nonempty parts (`database.schema.object`), the kind
is `table` or `view`, and columns are nonempty. Types use the SQL Server native
grammar; nullable defaults to true. Duplicate declarations and PostgreSQL
dependencies are refused by name. Dependencies are assumptions beside Schema:
they have no UID, create/alter/drop change, ordering effect or emitted SQL.

Connected planning refuses the target database's own name, resolved by database
ID. When the other catalog is readable, the object's kind, exact column set,
normalized types (length, precision and scale included) and nullability must
match. A missing database, a missing object in a readable catalog or a mismatch
refuses by name. Without database access or sufficient metadata visibility,
the dependency remains valid and is labelled `declared, not compared`.
An empty catalog result never proves unreadability; metadata grants and
effective denials supply that evidence (DEC-2322.1).

The saved plan pins both declarations and comparison outcomes in its checksum.
Plan and explain show them in human and JSON output; offline previews label
them `declared, not compared`. Apply re-reads no dependency. The engine binds
three-part references when it creates managed objects inside the transaction;
a missing object or column fails there and rolls the transaction back.
Changes to the other database are outside this project's drift boundary.
SQL Server preparation rehearses declared dependencies in run-owned,
same-named companion databases on another instance. Same-instance scratch
binds the real other database without creating a companion. Supplied scratch
on another instance and companion-name collisions refuse by name.

For a readable declared view, preparation follows object-visible dependency
references recursively. It rebuilds readable tables with their native types,
collation, nullability, computed expressions, identity and rowversion, replays
view definitions unchanged and stages INSTEAD OF trigger presence. Readable
view indexes retain their names, uniqueness, clustered/nonclustered kind,
ordered and directed keys, and included columns; the unique clustered index
is created first. It compares the companion output metadata and index set,
and obtains source lineage in the companion.
An unreadable closure object, failed replay, output mismatch or unavailable
source grouping falls back to a single source group and retains a named,
typed partially-unverified limitation. An unreadable declared object uses
the declaration and retains `declared, not compared`. A fallback also limits
any other declared dependency that uses that object. No write statement or
NOEXEC, PARSEONLY or FMTONLY probe is sent to the target.

An indexed fallback remains schema-bound and keeps its readable indexes
where reconstruction succeeds. An unreadable, unrecreated or mismatched
index is a limitation naming both view and index, retaining the earlier
fallback cause. If even that fallback cannot supply an index, a managed
index hint or `NOEXPAND` can fail rehearsal by name; apply still binds the
real object under the ordinary transaction boundary.

The per-dependency placement and shape source travel from SQL Server's typed
preparation handoff into resolver scratch runtime evidence (DEC-2376.2):
`Bound`, or `Companion` with `Compared`/`Declared` shape. The runtime map is
omitted when empty, with no format-version change. A SQL Server artifact
reader requires exactly the plan's declared dependency keys; a PostgreSQL
reader refuses any placement record. Explain shows each observation. This
adds no Schema member or apply query. The resolver still refuses undeclared
managed three-part references, and DEC-619.3's sandbox boundary is unchanged.
Apply continues to bind the real objects in its transaction.

### 4.10 PostgreSQL extensions (adoption, pinned creation and explicit drop)

One package per `schema/extensions/<name>.yml` file (DEC-2447.1):

```yaml
extension: citext
schema: extensions
version: "1.6"
```

The name is one immutable, database-global identifier, not a qualified type
name. `schema` is explicit. `version` is required, nonempty, quoted text and
compared exactly; it is neither SemVer nor a request for a server default.
`renamed_from` is refused. SQL Server refuses extension declarations by name.

Pull reads the full installed inventory strictly, but ordinary pull declares
no new extensions (DEC-2447.3). Repeat `pbps pull --extension NAME` to select
installed packages with their exact schema/version and an `e_` identity.
Existing extension declarations and identities remain selected and are refreshed
on later pulls, including forced pulls. Unknown or uninstalled selections
refuse by name before publication. Installed unselected packages have no new
identity; pull lists their names/versions and an opt-in command. `init --from`
also leaves packages unselected. Extension members and their
internal/automatic subsidiaries remain outside independent declarations;
ordinary user objects in the same schema remain visible. A managed extension
ceases to produce `plan.unheld-object`; unsupported comments on it still do.
The census continues to omit system objects such as bootstrap `plpgsql`.

Baseline records only the selected identity scope and verifies each declared
package's exact installed name/schema/version before adoption. Other installed
packages are not discovered into that scope. Verify uses the recorded managed
scope. Old snapshots and ids without `extensions` own none. Declaring an
already installed but unheld package does not adopt it: use pull and an
explicit baseline. A connected bootstrap may also adopt declared packages
already installed at the exact schema/version: these are prerequisites, not
CREATE requests (DEC-2447.2). It checks them under the deployment lock and at
recorded read-back; ordinary managed objects must still be absent. Bootstrap
SQL export checks those exact prerequisites on its replay target before DDL.
An initial offline authoring preview labels package prerequisites unverified.
Raw installed inventory without a UID is not a lifecycle request in
either comparison direction. A no-op plan is supported.

**Creating a package (DEC-2447.6).** A declaration that holds an `e_` identity
for a package the target lacks plans one `CREATE EXTENSION name SCHEMA schema
VERSION 'v'`, never `IF NOT EXISTS` and never `CASCADE`. It runs the package's
install script, so it carries the gated risk class `extension-code` and needs
`--allow extension-code`. It is planned only by `plan --db`, with a rehearsal
on the resolver scratch: a plan with the rehearsal off, no scratch, `--sql` or
`--dev` refuses by name. An offline `plan` shows the create as an unsealed
preview, so that the first plan can mint the `e_` identity; its saved plan is
never applyable (apply refuses a preview, and a create with no pin). The planner refuses, naming the
package and the fact, a version the target does not list, a fixed control
schema other than the declared one, a prerequisite neither declared with a pin
nor installed, a missing schema and a package that is already installed. Whether
the role may install it is not asked: the engine refuses the statement at
`apply`, and what stands is DEC-3443.1's (DEC-3502.2). The rehearsal's scratch
reads the members the install script left (the manifest of DEC-2447.4), and the
plan seals one manifest per create in `extension_pins`, covered by the
checksum. `apply` re-asks the same questions under the lock, runs the statement
in its own transaction, and holds what the engine now has to the sealed
manifest before that transaction commits: any difference, unreadable read or
absent package rolls the install back and records nothing. A prerequisite the
plan also creates is created first, by an ordering edge and not by a class
number. A package create is not described by the resolver's binding assessment
(a package can add an overload that a fresh binding would pick, which stored
views, defaults and checks do not follow); a plan that also needs the resolver is
refused by name and is planned in two steps, the package first (DEC-2447.6). A
package whose members the declarations also manage as their own is
refused after the rehearsal, and a collision with an unmanaged object of the
target is the engine's own refusal inside the rolled-back transaction
(DEC-2447.7). Provider-type admission and the use of a package's members by declarations
remain later slices.

**Updating a package (DEC-2447.10).** A declaration at another version than the
target holds, in the same schema, is one `ALTER EXTENSION name UPDATE TO 'v'`:
`extension-code` and `destructive`, because the update scripts are code pbps did
not write and nothing proves them additive. It is planned only with a rehearsal,
as a create is, and on a scratch that holds the version the **target** holds now
(the externals file installs it; after the apply the operator raises the file to
the new version, and until then every plan names the exact check that fails).
The plan seals the manifest the target holds, the one the rehearsal read after
the update, and the versions the engine reports it walks
(`pg_extension_update_paths`), in plan format 63. A version with no path, one the
package does not list as installable and a prerequisite that is neither declared
nor installed are refused by name before a plan exists. Whether the role may
update the package is the engine's to say at `apply` (DEC-3502.2, DEC-3443.1).
`apply` checks the same under the lock, then in the statement's own
transaction vets the manifest and the path before it and, after it, the pinned
result and that every object outside the package that depended on it is still
there (a script that drops a member `CASCADE` takes its dependents along, which
the engine does not refuse); any difference rolls it back and records nothing.

A use that already stands (a column of the package's type, an index or exclusion
on its class or operator) does not stop the update; a use the same plan adds does,
also one spelled where the plan moves the package to or one of a member the
update brings (DEC-2447.15). The standing use is held as sealed until the update
runs, and the manifest the rehearsal read after the update must still list the
object. After it, that object must still be one a plan would admit, and it and
the package's pinned routines (§7) are held to being members the rehearsal
listed, not to the content they had before.

**Moving a package (DEC-2447.11).** A declaration in another schema than the
target holds, under one identity, is one `ALTER EXTENSION name SET SCHEMA s`:
`rename`, because the members keep their identity and only the schema they are
spelled in changes, so a declaration that spells a member with the old schema is
not rewritten and stops finding it. It is planned only with a rehearsal, on a
scratch that holds the package where the target does, and sealed in plan format
64 with the same pin as an update (the manifest before and after, no versions).
A package that is not relocatable, a missing destination, and a destination name
an object holds that the plan does not drop are refused by name before a plan
exists. What the role may do to the package and
the destination is the engine's to say at `apply` (DEC-3502.2, DEC-3443.1). A managed module the plan drops that holds such a name is a handover, and the move
waits for it. Beside a version change the update runs first and the move starts
from the version it leaves; that needs the target version to be relocatable, or
the plan is refused with the two-plan remedy. The apply checks as an update does,
the intermediate step by its definition and the end by the pinned manifest.

**Using a package's types (DEC-2447.12).** A column, an array or a managed
domain's base may name a base type a managed package owns (`ext.citext`,
`ext.hstore`, `ext.ltree`): pull holds it when the package is selected and
otherwise leaves the table out with `pbps pull --extension NAME`; `plan` refuses
a type of a package the project does not manage by name. The type is pinned with
its provider, version and support functions (plan format 67), so a replaced
support function or an update that changes the type stops the apply. The
package's create, update and move come first, the type of a package the same plan
creates is proved by its sealed manifest after the rehearsal, and a move carries
its columns without retyping them; a default, CHECK or module that spells the old
schema is re-planned as a text change. A retype to or from such a type, and an
update of a package in the plan that adds a use of its type, are refused by name.

**Dropping a package (DEC-2447.8, DEC-2447.9).** Removing a declaration is not a
drop: `plan` names the package and the command, and a human runs `pbps
drop-extension NAME --reason WHY` (batch: `pbps intent --drop-extension NAME
WHY`), which records a tombstone like every other drop. On SQL Server, which has no extensions, the command is
refused by name before anything is recorded (#3465). `plan --db` then reads
what `DROP EXTENSION NAME RESTRICT` would reach and seals it: the package's
members (a table of its own, a table someone added to it, with their rows, are
all deleted and are listed), and the objects outside it that the engine would
delete (`DEPENDS ON EXTENSION` marks). An outside object or a dependent that
blocks the drop is carried only where the same plan drops that module, which the
drop then waits for; a package another package requires is dropped only together
with it and after it. Everything else is refused by name with the remedy. The
class is `destructive` and gated. Whether the role may drop
the package is the engine's to say at `apply`, and pbps does not ask before
(DEC-3502.2, DEC-3443.1). `apply` vets the manifest and the
reach before the statement, proves afterwards that the package and everything
reachable are gone, and rolls back on any difference. The plan is sealed in plan
format 61. A drop is planned only against a database, and a rehearsal is not
required for it.

### 4.11 Standalone PostgreSQL sequences (read and declare)

A sequence no column owns is one object of its own, declared in one
`schema/<schema>.<name>.sequence.yml` file. The leading `sequence:` gives both
its kind and its qualified name (#2721, DEC-2721.1):

```yaml
# schema/app.order_no.sequence.yml
sequence: app.order_no
type: integer
start: 100
increment: 5
max: 999999
cycle: true
cache: 20
```

- **What it holds.** The type (`smallint`, `integer` or `bigint`; absent is
  `bigint`, the engine's own), where a restart would begin (`start`; absent is
  1), the step (`increment`; absent is 1), and the same `min`, `max`, `cycle`
  and `cache` a column's sequence has (§4.3). A bound left out is the engine's
  for the type and the direction counted, and spelling that default is refused,
  so each sequence has one spelling. `fmt` writes `type`, `start` and
  `increment` always and the rest only when set. There is no owner: role
  ownership is not modelled anywhere.
- **Where the counter stands is not in the file, and cannot be.** `last_value`
  and `is_called` are state the database advances on every `nextval`. They are
  in no declaration, no state snapshot, no checksum and no comparison, and the
  pull reads `pg_sequence` only, never `pg_sequences`. Advancing a sequence
  therefore leaves `plan` and `verify` as they were. `start` says where a
  restart would begin; a plan never moves the counter.
- **Which sequences are held.** A permanent sequence in a project's schema
  that no column owns and no package owns. One a column owns (`OWNED BY`, an
  identity, a `serial`) is part of that column and stays as §4.3 says. An
  `UNLOGGED` sequence, a package's, and one with a `.` in its schema or name
  are not held: the census names them and the pull leaves them out. A
  temporary sequence belongs to one session and is no part of the database.
  A sequence declared in `pg_catalog`, `information_schema` or a `pg_*` schema is
  refused, as a table is: the pull never reads those schemas. What the pull reads
  always validates, a step larger than the type's span included (the engine
  accepts one).
  The sequence shares its schema's namespace with tables, views, indexes and
  the indexes behind named keys, so `validate` refuses one of those of the same
  name in the same schema.
- **A table default that calls one stays a limitation.** A column whose default is
  `nextval` of a standalone sequence is carried as its default text, with the named
  limitation "defaults from the sequence ..., which it does not own", held sequence or not:
  nothing yet creates the sequence before the table that calls it, so a managed table with
  it refuses plans, as before sequences were read. The part that creates a sequence lifts it.
- **What a plan does with them.** Nothing yet. A declared sequence is compared
  with the target's, and every difference is refused by name with the attribute
  that differs: one the target lacks, one it holds differently. A sequence the
  target has and the declarations do not is not this project's, and is left
  alone. Creating, dropping, altering and renaming one arrive in later parts of
  #2721.
- **SQL Server** refuses the file by name and says so; its sequences arrive
  with the SQL Server part of the same issue.

## 5. The identity files

The identity of every table, column, role, type and extension is a uid, and
what the uid currently means is a name. Both live in git, in files the tool owns
and users do not edit. There are two forms of the same information: the
**mapping** that a plan, a state snapshot and every command hold in memory
(5.1), and the **files** that carry it on disk, one per declaration. The mapping
did not change when the files were split; only where it is kept did.

### 5.1 Format

**The mapping.** This is the model a saved plan and a state snapshot embed. Its
version is `1` and nothing about the files changes it:

```json
{
  "version": 1,
  "tables": {
    "t_a9k2mq": "dbo.customer"
  },
  "types": {
    "y_s3k8mq": "app.mood"
  },
  "columns": {
    "c_k7x2mq": "dbo.customer.customer_id",
    "c_p3n8vd": "dbo.customer.full_name",
    "c_t8h4bn": "dbo.customer.legacy_code"
  },
  "tombstones": {
    "c_v2c9ql": {
      "was": "dbo.customer.national_id",
      "dropped_at": "2026-08-30",
      "reason": "REG-2026-042 PII erasure request",
      "operator": "leon"
    }
  },
  "moves": {
    "t_q4w8rz": {
      "max_rows": 50000,
      "allowed_at": "2026-10-11",
      "reason": "no CDC reads app.events",
      "operator": "leon"
    }
  }
}
```

The optional `extensions` section maps `e_` UIDs to database-global package
names. It defaults to empty and is omitted when empty under ids version 1.
State snapshots record extension definitions from version 36; supported older
snapshots read as owning no extensions. This read-only addition does not
change the executable plan format.

It stores only **what cannot be derived from the YAML**: the identity mapping,
the tombstones, and the moves a human allowed (6.5). Column types, nullability and index definitions are never stored — the
YAML already has them.

The optional `roles` map holds `r_` uids and unqualified role names; the optional
`types` map holds `y_` uids and qualified enum/domain names. Both are compatible
evolutions under version 1: a file without either section loads with that map
empty. Type definitions stay in YAML, never in the ids map.

**The files.** On disk the mapping is split into one file per declaration file,
under `ids_dir` (4.1, default `.pbps/ids`). Splitting is what makes a merge
conflict only where the YAML conflicts (5.3, 5.5): two branches that change
different declarations change different identity files.

- **Which file.** A declaration at `<schema_dir>/<dir>/<name>.yml` (or `.yaml`)
  has its identity file at `<ids_dir>/<dir>/<name>.json`. File names carry no
  meaning in the YAML (4.2), and the identity file follows the YAML file's name,
  never the table's: renaming the table in `table:` leaves the path alone and
  changes one line of the identity file, and moving or renaming the YAML file
  moves the identity file. Tables, roles, types and extensions each have a file
  of their own, because each is its own declaration file. A module has no
  identity and no identity file (4.5). A partitioned table's children are
  declared in the parent's file (4.3), so their records live in the parent's
  identity file.
- **A table file** has a fixed header and then one section per kind of record.
  The header lines come in this order: `_generated`, `format`, `uid` (the
  table's uid), `table` (its current qualified name, as the YAML spells it) and,
  for a dropped table only, `dropped`. The `columns` section follows, then
  `partitions`, `moves`, `conversions` and `rebuilds`, each written only when it
  has records. A section holds one record per line, in a fixed order, with a
  blank line after the opening brace and after every record, and ends with the
  entry `"_end": true`. The `columns` records follow the **order of the columns
  in the YAML**; a live column is `"c_uid": "local_name"` (the table part of its
  name comes from `table`), and the tombstone of a dropped column stays where the
  column was, as one line holding the tombstone of the mapping:

```json
{
  "_generated": "This file is written by pbps and records the identity of one declaration file. Do not edit it by hand: change the YAML declaration and run `pbps plan`. After a git merge conflict, resolve the YAML first, then run `pbps ids resolve`; `pbps ids fmt` restores the canonical form. This line is a wire constant and never changes: its length keeps git's rename detection working for small files in a merge.",
  "format": 1,
  "uid": "t_aaaaaa",
  "table": "dbo.customer",
  "columns": {

    "c_aaaaa1": "customer_id",

    "c_aaaaa2": "full_name",

    "c_aaaaa3": {"was": "dbo.customer.national_id", "dropped_at": "2026-08-30", "reason": "REG-2026-042 PII erasure", "operator": "leon"},

    "c_aaaaa4": "email",

    "_end": true

  },
  "conversions": {

    "c_aaaaa4": {"from": "text", "to": "citext", "using": "lower(email)", "allowed_at": "2026-09-01", "operator": "leon"},

    "_end": true

  }
}
```

- **A role, type or extension file** has the same header, then one line naming
  the object under the key `role`, `type` or `extension`, and a `dropped` line
  when it is dropped. It has no sections: there is no record list.
- **Where the other records live.** `moves` (6.5) are keyed by the partition's
  uid and live in the file that holds the partition's record, its parent's, or in
  the partition's own file once it stands alone. `conversions` (6.6) live in the
  file of the table that owns the column. A `rebuilds` record lives in the file
  of the table the rebuild produced. A row requirement (`require`, 6.7) is a
  field of the tombstone it is sealed with, so it sits on that tombstone's line
  in `columns`, or in the `dropped` line of a dropped table.
- **`format` and `_generated`.** `format` is the layout version of the file,
  `1`. It is a separate number from the mapping's `version` on purpose: changing
  the layout bumps one, changing what the mapping means bumps the other.
  `_generated` is the same 400-byte line in every file and every version. It
  tells a reader the file is the tool's, and it is also padding: git keeps a
  rename or a move paired only while the two sides are at least half alike, and
  a small file is smaller than the edits that travel with a move (5.5). Changing
  one byte of it would rewrite every file, so it is a constant.
- **Canonical bytes.** LF line ends, two-space indent, exactly the spacing above,
  a trailing newline; strings escaped by the standard JSON rules, non-ASCII kept
  as UTF-8. The blank lines and the closing `_end` entry are there for merging:
  two edits to neighbouring records do not share a hunk, and an edit to the last
  record cannot touch the line before it. The loader checks structure, not
  spacing, because a merge can leave one blank line more or fewer and a deploy
  must not stop for whitespace. `pbps ids fmt` rewrites files to the canonical
  bytes, and `plan --check` reports a tree whose bytes are not (6.2).
- **What the loader refuses.** Invalid JSON, a repeated key, an unknown field, a
  uid whose prefix does not match where it stands, a `format` other than `1`,
  conflict markers, a section with no `_end` entry or one that is not last, a
  dropped file that still holds live columns or partitions, one uid in two files,
  and any entry in the tree that is not a regular `.json` file or a directory
  (a symlink is refused, never read as nothing). Most have a distinct `ids.*`
  code (5.3).

**A dropped object keeps its file.** Dropping a table writes a `dropped` header
line holding its tombstone and turns its columns into tombstones in place; the
file stays where it was. A dropped file may still hold the tombstones of
partition children it retired, but no live column or partition (DEC-2600.1,
DEC-2600.9). If a live declaration later takes the path of a dropped file, the
dropped file is sent aside to `<ids_dir>/<name>.<uid>.json`, where `<name>` is
the object's last name with every character other than ASCII letters, digits,
`.` and `-` replaced by `_` (a name too long for a file name is replaced by a
digest of it), and `<name>.<uid>.<n>.json` if that name is taken. A dropped
object the tree never held, such as one a migrated project had no declaration
for, gets the same name. Nothing reads the name, only the file's contents.

**A moved declaration takes its identity file along.** When a declaration's YAML
file moves or is renamed, `plan` writes the identity file at the path the
declaration now mirrors and removes the old one. The two are paired by uid, which
the name or a `renamed_from` has already matched. New files are put in place
before old ones are removed, so a crash leaves both copies and never neither; the
next read names the duplicate uid, and the remedy is to delete the old file
(DEC-2600.9).

**Partitions.** A child's record is in the `partitions` section of its parent's
file, and a retired child is a tombstone record there. A table that becomes a
partition, stops being one, or changes parent has its record moved between files,
and its own file is created or removed with it (DEC-2600.1, DEC-2600.9).

### 5.2 UID rules

- Format: a `c_` / `t_` / `r_` / `y_` prefix plus six random base32 characters
- Globally unique, not merely unique within a table
- **Users never have to type one or see one**; it is purely an internal identity
  anchor
- Random rather than sequential, so two branches cannot hand out the same number

Comparison uses the identity file from **each side** and matches by uid, rather
than "name plus this revision's intent". The latter breaks on a jump-version
deploy: when an environment is five versions behind, that rename intent left the
working tree long ago. With an identity file on both sides the base's ids say
`c_x → customer_name`, the declared ids say `c_x → full_name`, and one comparison
gives the rename directly — in one step, with no need to walk the chain of names
version by version. This is also why `StateSnapshot` carries `ids`.

### 5.3 Cross-branch conflicts

Each declaration has an identity file of its own, and each record in it is a
line of its own with a blank line on either side (5.1). Two branches that change
different declarations change different files, and two that change different
columns of one table change records that do not share a hunk, so git merges them
without help. A merge conflicts in an identity file where it conflicts in the
YAML: two branches doing different things to one column both edit that column's
one record, which is a **git merge conflict** and stops right there. No separate
"referential integrity between annotations" checking rules are needed. How far
that claim was measured, and where it was not, is in 5.5.

There is one hole a conflict does not catch: two branches **each add a
column with the same name**. Each hands out a different random uid, the two land
in different records, and git will likely auto-merge them cleanly — leaving two
uids pointing at one name, a silently corrupted identity mapping. `validate`
therefore includes the rule: **one name may not map to more than one uid**. On
violation it fails (`ids.duplicate-name`, naming both files) and asks a human to
decide which uid survives (DEC-2600.6).

`validate` checks the whole tree, not the first fault, and reports each finding
under a stable `ids.*` code that never changes meaning. The codes cover a file
that does not parse (`ids.malformed`, `ids.conflict-markers`,
`ids.sentinel-missing`, `ids.format`), a uid in two files (`ids.duplicate-uid`),
a mapping that is inconsistent (`ids.duplicate-name`, `ids.invalid-mapping`), a
file and a declaration that do not match (`ids.orphan`, `ids.name-mismatch`,
`ids.dropped-but-declared`, `ids.live-column-in-dropped`), two declarations that
would share one file (`ids.path-collision`, `ids.case-collision`), a declaration
whose identity file name would not fit (`ids.name-too-long`). A
declaration with no identity file yet (`ids.yaml-without-ids`) is what `plan`
creates, and a file that is not canonical (`ids.not-canonical`) is what
`pbps ids fmt --check` reports, so `validate` leaves those two to them
(DEC-2600.9).

When a merge does leave identity files unmerged, resolve the YAML conflicts
first, because the resolved YAML is what decides a clash, then run
`pbps ids resolve`. It merges each unmerged identity file **by uid**: a record
one side changed takes that side, an identical change is taken once, and two
different changes to one record are decided by the name the resolved YAML
declares or else refused, naming the uid, both sides and the command that states
the intent. It never picks a side, and it has no `--take ours|theirs`: choosing a
side by hand is how a duplicate name gets in (DEC-2600.8). It stages nothing; you
`git add` the identity directory and commit.

### 5.4 The identity tree is the only identity record

Identities are read from the identity tree under `ids_dir` and from nowhere
else, history included (DEC-3406.4). The single file `schema.ids.json` of the
earlier layout is not read: a project that still has one is, to pbps, a project
whose identity tree does not exist yet, and the file is an unrelated file that
no command reads, refuses over or changes. There is no `ids_file` key in
`pbps.yml` (4.1) and no `pbps ids migrate`.

- `validate` reports such a project as one with no identity file yet, and
  `plan` without a target mints a tree of its own.
- `plan` against a database whose ledger records the objects refuses with
  `identity.replaced`: the identities it would mint are not the recorded ones,
  and the remedy is to restore the recorded identity files.
- `--since <rev>` and `validate --since` read a revision's identity tree only.
  A revision that declares objects and holds no tree is an empty baseline for
  identities, and `plan` warns (`baseline.no-identities`, 9.1). The revisions
  of `pbps test` refuse it as out of date.

### 5.5 Identity files and merging

The claim that the layout in 5.1 is meant to support: **a merge of two branches
conflicts in an identity file only where it conflicts in the YAML.** This is the
reason for one file per declaration, for the record layout, for the constant
header and for giving roles, types and extensions a file each. There is no merge
driver; nothing here depends on one. What was measured, and what was not:

- **Simulated merges.** The merges were run with `git merge-tree --write-tree`
  on generated projects, with identity files in the layout above, for branches
  that change different parts of a project. Over 12,000 ordinary pairs and
  25,200 move-and-rename pairs the identity files conflicted in none where the
  YAML merged cleanly, with one exception: a table of a few columns moved or
  renamed together with a column drop in one commit. The constant header closed
  it: in the worst edit mix tried (a table rename, a file rename or move, one
  column dropped, one added and one renamed in a single commit, for tables of 3
  to 10 columns) a 400-byte header left no conflict in 200 pairs per size and
  variant, and the least similarity git reported for the renamed file was 70%
  against the 50% it needs. Without the header, tables up to 8 columns in that
  mix conflicted in 35–60% of pairs while the YAML merged. Cells had 100 trials
  in each of two placements.
- **Roles, types and extensions.** A single file shared by all of them conflicted
  where the YAML did not: two branches each adding a role conflicted in 38%, 25%,
  6% and 1.8% of pairs when the file held 3, 10, 30 and 100 roles. That is why
  each has a file of its own. The one-file-each layout was reasoned from the
  tables' result, not run again.
- **The hosted merge queue.** One throwaway repository with a merge-queue
  ruleset, 40 tables, 4 roles, 3 types and 2 extensions, and 11 pull requests
  that each changed the YAML and its identity file together (a column added at
  the end and in the middle, dropped and renamed; a table added, dropped and
  moved; a role and a type added). Ten merged without conflict and the final tree
  was identical to the local `git merge-tree` result. The eleventh renamed the
  same column as another differently; the queue removed it with `merge_conflict`,
  as predicted. A real disagreement still surfaces as a conflict.

What was **not** measured, and so is not claimed:

- the sections `partitions`, `moves`, `conversions` and `rebuilds`, and the
  aside name of a dropped file: they follow the same record rules, but no merges
  were run on them;
- a still larger single commit on a small table: one on a table of 3 columns can
  fall below git's 50% and be read as a delete and an add, and the identity file
  may then conflict although the YAML merges. No clean merge was wrong in the
  2,400 pairs of the header run, and the validator checks the merged tree, but a
  larger commit was not tried;
- a single edit mix per cell, 100 trials, two placements; five-branch sequences,
  `git rebase` (which has its own rename detection), forges other than the one
  tried, and merge queues configured differently;
- identity conflicts are not gone, only confined to where the YAML conflicts,
  and the same-name hole in 5.3 remains for `validate` to catch.

### 5.6 Limits of the identity tree

An identity file is named after its declaration's path (5.1), so the tree meets
every file system the checkout lives on. A file-system case the writer does not
handle is answered here, either by a refusal before any write or by a stated
limit; it is not answered by a new rule in the writer (DEC-3448.1).

Two paths are one name to pbps when their **portable key** is equal: the path
in NFD, lower-cased, then in NFD again (canonical caseless matching, with
lowercase in place of full case folding). Two paths with one key cannot both be
kept by a file system that ignores case, one that normalises Unicode, or one
that does both.

**Refused before any write.** Each entry says which commands refuse it.
`validate` reports those with a code, at the identity file or declaration it
names; the codes are stable (DEC-2600.6).

- `ids.name-too-long`: a declaration whose identity file name would pass 255
  (bytes; UTF-16 code units on Windows). `<stem>.yml` mirrors to `<stem>.json`,
  one unit longer. `plan` and every command that places an identity file stop
  with the same words before writing anything (DEC-2817.2).
- `ids.path-collision`: two declarations on one identity path (`a.yml` and
  `a.yaml`), or an identity path that would also have to be the directory of
  another. `plan` refuses both before writing anything.
- `ids.case-collision`: two identity paths, declared or on disk, whose
  spellings are equal under lowercase and are not canonically equivalent (a
  case-only pair), or a declared identity path that is the
  directory of another only once case is ignored (`a.yml` beside
  `A.json/b.yml`). `validate` reports it on every platform. `plan` refuses it
  before writing anything only where the disk folds case (the probe of
  DEC-2600.10); where case is significant it writes both files, and `validate`
  goes on reporting the pair.
- `ids.normalization-collision`: two identity paths with one portable key that
  are not equal under lowercase, so they differ in Unicode normalisation (`é`
  precomposed and `e` with a combining accent), or a declared identity path
  that is the directory of another only once normalisation is ignored.
  A pair that differs in both case and normalisation (`É` precomposed and `é`
  decomposed) is this code too, and so is a canonically equivalent pair whose
  lowercase forms agree (`İ`, U+0130, and `I` with a combining dot above, which
  both lowercase to `i` with the dot). `validate` reports it everywhere. Unlike
  case, `plan` and every command that plans a tree write refuse it before
  writing anything, on every disk: the planner refuses every pair with one
  portable key except a case-only pair (equal under lowercase, not canonically
  equivalent) where case is significant, since no probe answers normalisation
  and the tree is committed and checked out elsewhere.
  The two declarations can coexist even on a disk that normalises names, when
  their extensions differ (`é.yml` and a decomposed `é.yaml`), and both mirror
  to `é.json`. The messages quote each spelling with its combining marks
  escaped, since the two print alike.
- Declarations whose generated file names are one portable key: `pull`, `init`
  from a database, and every other command that generates declarations refuse
  them before writing the first one, naming each object and file. They have
  no code: they are not findings of `validate`. Generated names percent-encode
  every non-ASCII byte, so in practice only case reaches this.
- A symbolic link inside the project on the way to the identity tree: `init`,
  every command that plans a tree write, and `ids fmt` and `ids resolve` refuse
  it, naming the link, before their first change on disk (DEC-2804.1). It has no
  code; `validate` does not report it.

**Stated limits.** Nothing refuses these; each says what the user sees.

- **A file system whose name limit is below 255** (eCryptfs: 143 bytes). The
  declarations already fit, since the checkout holds them, so only a name pbps
  makes can pass that limit: a `.yml` declaration's identity file (one byte
  longer), a dropped object's aside name (up to 240 bytes), and the names
  `pull` generates (budget 240). pbps does not probe for the limit and does not
  lower its budget for it. The command stops with the operating system's "File
  name too long", naming the path. Of the identity write: a failure at the
  first file it places leaves the tree as it was; one at a later file leaves
  the files placed before it, and nothing it was to remove is removed, as after
  a crash (below). The next `plan` finishes the write once the name is short
  enough, unless a moved file was placed before the failure: then both of its
  copies remain, and the next read names the duplicate uid, as after a crash
  (below).
- **A link placed between the check and the write.** Not caught: the write
  follows it.
- **Two pbps commands writing the tree of one checkout at once.** Each file is
  whole and no command installs another's bytes (DEC-2820.1), but the later
  rename wins and the tree may mix both writes. The next `validate` or `plan`
  names what disagrees. The case probe's name carries the process id only; two
  processes with one id in different pid namespaces can disturb each other's
  probe, and the command then stops with an I/O error before writing anything.
- **Folding is the portable key.** It is not NTFS's up-case table, APFS's own
  rules, or full Unicode case folding: `ß` and `ss`, and the ligature `ﬁ` and
  `fi`, are two names to pbps. Every default file system keeps them apart, so
  refusing them would refuse projects that check out everywhere by default;
  but a directory with full case folding (ext4 or f2fs with `chattr +F`) joins
  both pairs. Such a pair reaches the writer. `same_file` asks the file system
  before a removal, so a file just placed is never removed as an old copy. Two
  declarations of such a pair that coexist on that disk (their extensions
  differ: `ß.yml` and `ss.yaml`) mirror to one identity file there, and the
  second write replaces the first; pbps does not detect it.
- **macOS is not run by CI.** Its behaviour (APFS ignores case and normalises
  by default) is reasoned from the code and the Linux and Windows runs, not
  tested.
- **A crash between placing a moved file and removing the old one** leaves
  both copies, never neither (5.1). The next read names the duplicate uid
  (`ids.duplicate-uid`); the remedy is to delete the old file.

---

## 6. Expressing intent

Only two kinds of change need human intent to be planned: **rename** and
**drop** (when one table both loses and gains a column, the two cannot be told
apart automatically). A third is needed to apply one: **moving a DEFAULT
partition's rows** into a new range partition (6.5). A fourth is needed to
plan one PostgreSQL change: **what a column's values become** when its type
changes in a way the engine will not convert by itself (6.6).

There are three equivalent inputs, all of which converge on the identity files
(5).

### 6.1 CLI commands (the primary interface)

```bash
pbps rename dbo.customer.customer_name full_name
pbps rename-table dbo.customer dbo.client
pbps drop dbo.customer.national_id --reason "REG-2026-042 PII erasure request"
```

Fully non-interactive, scriptable, and **needs no database connection**.

When several objects need decisions after one edit, submit them together:

```bash
pbps intent --drop dbo.customer.legacy_email "email retention expired" --drop dbo.customer.legacy_phone "phone retention expired"
pbps intent --rename dbo.customer.old_name full_name --rename-role reader auditor
```

Each option takes two values and may be repeated: `--rename <COLUMN> <NEW>`,
`--rename-table <FROM> <TO>`, `--rename-role <FROM> <TO>`,
`--drop <COLUMN> <REASON>`, `--drop-table <TABLE> <REASON>`, and
`--drop-role <ROLE> <REASON>`. At least one option is required. Qualified name shapes and
nonblank reasons are checked before project discovery. A missing value cannot
consume the next option; hyphen-leading values, including `-`, are not accepted.
For stdin reasons, use the single commands described below.

Annotations and the complete explicit batch go through one identity resolution.
An invalid, conflicting, or incomplete batch writes nothing; no partial answers
are saved. The existing single-intent commands use the same path with one
decision (DEC-1791.1). Compose's existing single-intent input is unchanged.

**A rename carries the declared names.** The command does the whole rename. With
the declarations untouched, where the old name is declared and recorded and the new
one is neither, it changes the declaration's own key itself (the key under
`columns:`, which keeps its place; the `table:` line; the `role:` line), and a
pending `renamed_from:` of the table's columns goes with the table (DEC-3325.6).
The user may change that key first and run the command: the files come out the
same, byte for byte. Either way, every other place in the declarations that uses
the old name as a name is rewritten before the identity files record the rename
(DEC-3325.1):

- key, unique and foreign key column lists, a foreign key's `references:`,
  index keys and `include`, exclusion keys, `partition_by` and a partition's
  `columns`;
- `system_time` period columns and history table, the column keys of reference
  rows, `row_policies.*.to`;
- role grant targets, `depends_on:` owners and references, and on SQL Server a
  trigger's `on:`.

A name is rewritten only where it dangles: the declarations no longer hold what
it names. One they hold again is left and reported (DEC-3325.2). pbps never
rewrites SQL text: views, routine bodies, checks, defaults, filters, expression
keys, computed and generated expressions, policy predicates. A PostgreSQL or
SQLite trigger names its table in that text, so its `on:` is left for the user
to change with it. `pbps.yml` entries that name the old name (a consumer's `uses` and `writes`,
a suppression's `on`, and `trusted_roles` for a role) are listed, not edited. Each line names the entry as it is written in `pbps.yml` and says which rename it is about ("table `app.old` is now `app.new`"), one line for each matching entry of a list and each rename, so every place to edit is listed: an entry of a column whose table the same batch renames gets a line for the table and one for the column. A type or text search rename carries nothing.

A file the rename has to change must already be in canonical form (4.3):
otherwise nothing is written, identity files included, and the refusal prints
the `pbps fmt` command. The refusal is printed as well when identity cannot be resolved or its tree
cannot be planned, which writes nothing either. The identity write is planned before the first declaration
is written, so a refusal it can make writes nothing. Declarations are written
first and the identity files last. A run that stops between two files is finished
by the same command, with one exception: a stop after a moved trigger's file and
before another changed file that holds a typed `depends_on` entry the move has made
ambiguous leaves a project the retry cannot load. Neither file is cut short, and the
same command alone does not finish it: write the entry in the `object::` form, then
run the command again (DEC-3325.3). One cut short inside a
file's write leaves that file as it was cut, which may still parse as a smaller
declaration: compare it with git and restore it, with your edit of the key, before
running again (DEC-3325.3). When the identity files cannot be written after the declarations were, the
error names the declarations already written and, where no identity file was placed, says the rename is not recorded and the same command
finishes it; where some were placed it names the written and the unwritten files and says to repeat the command with only the renames not yet recorded (DEC-3497.1). A batch `intent` that stopped after recording some of its renames is finished by repeating it with only
the renames not yet recorded: the recorded ones are refused as already recorded.
A file the walk leaves alone is never rewritten: when the renamed names would make
one of its `depends_on` entries ambiguous, the command stops before writing
anything with the load error of the project it would leave, which names the file
and the entry. Write the entry in the `object::` form (for a column `app.new.c`:
`object::{"root":{"column":"app.new.c"},"part":"whole"}`, see 4.2) and run the
command again, with no `pbps fmt` between: `fmt` writes the short spelling back
(DEC-3325.3).

A rename the command cannot take as it stands is refused before anything is
written, with the identity files, the intent files and every declaration as they
were, exit 2, and one id and wording for each state (DEC-3325.6). The state is
decided from whether the old and the new name are declared and whether they are
recorded: `rename.new-exists` (the new name is taken, by a column, a table or role,
or, for any rename, a name `validate` refuses in the declarations as the whole batch
leaves them, read back as the files would be written: the refusal prints `validate`'s own sentences and holds for a project that
already had such a collision, which no plan can be made of),
`rename.both-declared` (the files declare both), `rename.neither-declared`,
`rename.not-recorded` (the old name was never recorded, or is a computed column,
which has no identity: change its key, no command is needed),
`rename.already-recorded` (the rename was recorded before: nothing is written, and
the names of a recorded rename are not carried), `rename.unknown` (the one that
calls the name a probable typo), `rename.same-name`, `rename.new-name` (a blank
name, or a column name with a dot), `rename.partition` (the command does not
write a partition's key, since a partition cannot be changed yet; a partition whose key
was changed by hand first is recorded, as before) and `rename.meets` (two renames of
one batch move different keys to one new name, which each alone finds unused: the
batch is decided as a whole, DEC-3325.9; the same rename given twice is one rename). A name the identity resolver
alone can judge keeps its wording. A rename of a type or a text search object is
not carried and behaves as before. `rename-table` leaves the YAML file where it is,
and where its name still holds the old table it says so once, so the file can be
moved when the user likes and `plan` moves the identity file after it.

What the walk leaves as written is listed under its file and the rest is carried
and recorded, with exit 0: a name the declarations hold again, an entry that
would have met another (a role granted on both table names, a row holding both
columns), and a PostgreSQL or SQLite trigger with the `depends_on:` lines that
name it (DEC-3325.4, DEC-3325.5). The command then prints the errors `validate`
reports for the project as it now stands, and nothing when there is none.
Warnings and notes stay with `pbps validate`.

For `drop`, `drop-table`, `drop-role`, `drop-exclusion`, `move-rows` and `rebuild-table`,
`--reason -` reads UTF-8 from stdin to EOF. Exactly one final LF or CRLF is
removed; all other characters, including surrounding whitespace and embedded
newlines, are recorded verbatim. Empty, whitespace-only or non-UTF-8 input is
a usage error (exit 2) before project discovery or writes. The literal `-`
selects stdin on these single commands and on one drop reason of a
`pbps intent` batch; a second `-` in a batch is a usage error before stdin is
read. In PowerShell, use PowerShell 7 or set
`$OutputEncoding = [System.Text.UTF8Encoding]::new()` before piping non-ASCII
text. On Windows a stdin reason containing `?` prints an encoding hint because
PowerShell 5.1's default US-ASCII output can have replaced characters; the hint
changes neither the recorded reason nor the exit code (DEC-2332.1).

`drop`, `drop-table` and `drop-role` require a reason containing at least one
non-whitespace character. A blank `--reason` is a usage error (exit 2), refused
before project discovery or file writes. Meaningful CLI reasons are recorded
verbatim, including surrounding whitespace. The prompt and Compose use the
same nonblank rule; the prompt still trims its input line. A recorded drop
whose reason is blank is refused by name wherever the identities are read: the
identity tree, a revision's tree in history, a state snapshot read from the
ledger (`state show`, `state diff`, `state export`) or given with `--base`, and
the baseline of `plan --db` (DEC-3406.4).

### 6.2 Transient YAML annotations

```yaml
columns:
  full_name:
    type: nvarchar(100)
    nullable: false
    renamed_from: customer_name    # transient: pbps plan absorbs it into the
                                   # identity files; pbps fmt strips it once
                                   # redundant
```

`pbps plan` reads it and writes the fact into the identity files. This is the
escape hatch for **an editor and nothing else**.

The side effects are deliberately split: **`plan` writes only the identity
files** (tool-owned artifacts) and **never rewrites the user's YAML**. Removing
the annotation line is `pbps fmt`'s job — a `renamed_from` whose fact is already
in the identity files is redundant, and canonicalization strips it. An
annotation left in place is harmless: one that agrees with the identity files is
a no-op, not an error (intent is idempotent).

One exception to "never rewrites the user's YAML": a rename of a column, table or
role that the user answers at the prompt (6.3) carries its names into the declarations
like the command does. Never `plan --check`, `--no-input` or a run without a
terminal, which write no declaration; and `renamed_from:` carries nothing
(DEC-3325.7).

What `plan` writes is the whole tree, brought in line with the declarations
(DEC-2600.9). It decides every file it will write, move, send aside or remove,
and every refusal, before it writes any, and it proves that the result reads
back to the mapping it was made from:

- a new table, role, type or extension gets a file at the path its YAML mirrors;
- a new column is recorded after its YAML predecessor, a renamed or retired one
  in place;
- a declaration whose YAML moved or was renamed takes its identity file to the
  path it now mirrors (5.1);
- a dropped object keeps its file, which goes aside if a live declaration takes
  its path (5.1);
- a table that becomes, stops being or changes parent as a partition has its
  record moved between files;
- an identity that no longer exists in the mapping, such as a rebuild's source
  once the rebuild is withdrawn, loses its file.

Files are written beside their final names and renamed into place, then the old
ones are removed, and `pbps.yml` is written last, so a crash leaves a moved file
in both places and never in neither. A write that would leave a live declaration
with no place for its file, or two live declarations for one file, is refused
and nothing is written. Where the filesystem ignores case, a declaration renamed
only in case asks its identity file to follow; `plan` writes it under the
spelling the disk has and then changes the spelling in a last step. Git does not
see such a rename on those filesystems, so `plan` prints the two commands that
tell it (`git rm -r -q --cached <dir>`, then `git add <dir>`) (DEC-2600.10).

`plan --check` in CI is strictly read-only. It asks whether the tree on disk is
what the mapping and the declarations say it should be, and fails with
`identity.stale` (remedy `pbps plan`) when a file would be created, rewritten,
moved or removed: not only a changed mapping, but also a declaration that moved
since the tree was written, or bytes that are not canonical. Likewise, when an
annotation exists whose fact is not yet recorded, it fails with a
copy-pastable instruction (run `pbps plan` locally, commit the identity
directory). A plan that cannot be made is refused by name rather than reported
as stale, because running `pbps plan` would not help. `plan --check` does not
repeat `validate`'s findings (5.3). `deploy` asks the same question of its
in-memory declarations by comparing the mappings, not the files.

### 6.3 Interactive prompt

A convenience wrapper for when a TTY is detected; what it actually runs is the
commands from 6.1.

```
$ pbps plan

  dbo.customer: customer_name disappeared, full_name is new
    1) customer_name was renamed to full_name
    2) customer_name was dropped (you will be asked why)
  Which is it? [1-2, or blank to stop]
```

The answers are ordinary intents and go through the same `resolve` call the
commands do, so this channel produces no artifact of its own: one entry in the
identity file, in git, reviewed in the merge request. Where an answer renames a
column, table or role, it also carries the names into the declarations, as the
command of 6.1 does, and the prompt says so before its first question: "A rename
answer also updates the other places in your declarations that use the old name."
Everything that can refuse does so before anything is written: a file that has to
change and is not in canonical form (`pbps fmt` is printed), or an identity tree
that cannot be planned, records nothing, and the commands of 6.4 follow. Then the
declarations are written, then the identity files, and the plan is made from the
files as they now are (DEC-3325.7). An answer is valid for the bytes that produced
the question: if the declarations or the identity files differ when it is carried
(an editor, a pull, a collaborator, another run that recorded a decision, while the
person thought), nothing is written or recorded, one line says so, and the plan
asks again from the files as they are.

Four properties hold it to that:

- **A terminal means both streams.** stdin alone is not enough (output
  redirected to a file means nobody sees the question); stderr alone is not
  enough (a captured stdin means nobody can answer it). `--no-input` declines
  the prompt everywhere, and `plan --check` never prompts at all — it is the
  read-only CI check, and a question there hangs a pipeline.
- **Similarity orders; it never decides.** The candidates are ranked by
  normalized edit distance, case-insensitively, with the names themselves as the
  tiebreak so the numbering is the same on every machine. Every pairing is still
  offered — ordering is not filtering — and so is every drop.
- **Nothing is charitably interpreted.** A blank line, a closed stdin, a word, a
  number out of range: each ends the prompt and records nothing, and stopping
  part-way abandons the answers already given. A partial answer written to the
  identity file would be a decision the user never made.
- **A drop still needs a reason**, asked as a second question and never
  defaulted. An empty or whitespace-only one ends the prompt rather than writing
  a tombstone that explains nothing, under the same rule as the CLI and Compose.

Identity is re-resolved after each round of answers. A column blocker derived
under a contested table rename remains visible, but its report states the
provisional rename it assumes. It offers no interactive choice until that
identity is settled; an undisputed table's blockers need no such qualification.
The conditional context does not change the underlying finding's stable ID.

### 6.4 Behaviour without a TTY

With no TTY it **never prompts**; it fails and prints a copy-pastable command:

```
$ pbps plan
error: 1 change could not be decided automatically

  dbo.customer: customer_name disappeared, full_name is new

  if renamed:  pbps rename dbo.customer.customer_name full_name
  if dropped:  pbps drop dbo.customer.customer_name --reason ""
```

For several pending decisions, human and JSON reports also give one `pbps intent`
batch. Every missing reason is an empty double-quoted argument (`""`), so
pasting a remedy without filling its reasons is refused by the nonblank rule
and writes nothing. Single quotes are not used: `cmd` treats them as literal
characters. Older PowerShell versions that lose an empty native argument still
get a usage error. Drops have their own reasons; ambiguous renames remain
explicit alternatives for the human to choose. If a single command leaves other
decisions unresolved, its valid but unrecorded intent is included in the batch
remedy. A column decision under a provisional table rename remains conditional
on that table choice. Values that cannot be quoted safely across supported
shells use quoted placeholders, to be replaced with the original values using
the operator's shell quoting.

`scripts/findings-to-github.py --pr-comment` turns the JSON findings envelope
into Markdown on stdout: blockers first, then fenced remedies with the complete
batch last. It performs no network calls and preserves the envelope's exit
status: ok 0, findings 2, unanswerable 1. The default output remains GitHub
Actions annotations.

**No flag may stand in for that answer.** Similarity is allowed to order the
candidates in 6.3's prompt, one pair at a time, but an `--assume-renames` would
be written once into a CI file or a shell alias and then never looked at again —
and a confirmation that can become a line of configuration has stopped being a
confirmation (14.3). Whichever channel supplies it, the artifact is the same: one
entry in the ids file, in git, reviewed in the merge request. That is what still
exists when prod deploys the rename five versions later.

### 6.5 Moving DEFAULT-partition rows

A range partition added beside a standing DEFAULT partition takes the
DEFAULT's rows of its range (4.3, DEC-1547.1). Moving a row is a delete from
the DEFAULT and an insert into the new partition, and whatever reads the
database's changes sees exactly that: a logical replication slot decodes both,
an application holding a row's `xmin` finds it gone. Whether an environment
tolerates that, and how many rows one transaction may move with the DEFAULT
locked, is in no file and no catalog. So it is intent:

```bash
pbps move-rows app.events_2030 --max-rows 50000 --reason "no CDC reads app.events"
```

The command records one entry in the `moves` of the identity files (5.1),
against the new partition's uid, with the bound, the reason, who allowed it and
when. Like the
other commands of 6.1 it needs no database connection, and allowing the same
bound and reason again changes nothing. It is refused for a table that is not a
range partition whose parent declares a DEFAULT partition, where no row can
move. The entry follows the partition through a rename and goes with its drop.

The reason must contain a non-whitespace character. A blank CLI reason is a
usage error (exit 2) before project discovery or writes; a serialized new
`MoveRows` intent must meet the same rule. Meaningful reasons are recorded
verbatim. A recorded move whose reason is blank is refused by name wherever
the identities are read, as a blank drop reason is (6.1, DEC-3406.4).

- **Without a move allowed**, any row of the DEFAULT inside the range refuses
  the apply by name, before its first statement, with the command that allows
  the move and the move written out to run by hand: lock the DEFAULT, create
  the table, move the rows, attach it, in one transaction. A DEFAULT with no
  such row needs nothing allowed, and the plan is the same either way.
- **With one**, the rows move, unless there are more than its bound: the apply
  refuses then, nothing moved, and the message sends the operator to move the
  rows by hand in batches. The bound is checked twice — by the pre-flight, and
  again by the moving statement itself on the rows it has locked — because a
  count seen when planning does not bind the database the plan reaches.
- **A publication is refused anyway.** A subscriber is known to lose the moved
  rows (DEC-1547.1); no intent makes that acceptable.
- **A logical slot is listed, not refused.** `plan --db` names each logical
  replication slot of the database, with its plugin, as one that will decode
  the move; whether its consumer takes a delete and an insert in its stride is
  what the operator allowing the move answers.

There is no prompt for it and no annotation: an offline `plan` cannot see
whether the DEFAULT holds any row of the range, so it cannot know there is a
question to ask. The plan report says, for each such partition, how many rows
it may take or that it may take none. An entry for a partition that already
exists is never consulted, since no plan creates it again.

To withdraw permission, remove that partition UID's entry from the `moves`
section of the identity file that holds it and commit the withdrawal with the
declarations.

### 6.6 Converting a column's values

`text` to `integer`, `varchar` to `uuid`, `integer` to `boolean`: PostgreSQL
refuses the change with `column "c" cannot be cast automatically` and asks for
`USING`, and so does pbps (ADR-0012 section 5), because a cast pbps chose is a
transformation nobody declared. `timestamp` to `timestamptz` is refused for the
reason that the session's `TimeZone` would decide the value (DEC-1916.1). A person
says what the values become, once, and it is recorded like a rename (DEC-2331.1):

```bash
echo "nullif(trim(amount), '')::integer" | pbps convert app.orders.amount --using -
pbps convert app.orders.amount --using "amount::integer" --from "varchar(20)"
```

- **Supplied** by the command (offline; `-` reads standard input, one final line
  ending removed, blank refused before the project is discovered; `--from`
  defaults to the column's type in the declarations at `HEAD`), or by the prompt
  of 6.3, which asks once per such change and offers `amount::integer` as an
  example it never takes for an answer. Without a terminal, and under
  `plan --check`, `plan` fails with the finding `plan.conversion-required` and the
  command. No flag of `plan` or `apply` can supply it (14.3).
- **Recorded** in the `conversions` of the identity file of the column's table
  (5.1), by the column's uid, with the
  `from` and `to` types as the dialect spells them, the expression verbatim, who
  recorded it and when. It follows the column through a rename and is in the
  plan's checksum.
- **Used** only for that column's change from exactly `from` to exactly `to`. An
  environment already on `to` has no such change, so each applies it once. An
  environment on another type that needs an expression to get there is refused by
  name, with the command that records one for its start. A column renamed in the
  same plan is refused: split the plan. A partition-key column keeps its
  refusal (4.3). SQL Server refuses `convert` and the section (the engine converts
  implicitly).
- **Beside a foreign key** (DEC-2359.1). A type change that leaves the types a
  key can join, a conversion or an ordinary retype, takes the key down before the
  first change and puts it back after the last, so converting both ends applies
  and the re-added key checks the converted rows; a mismatch rolls the whole
  apply back. A key the plan would leave between two types the engine cannot
  join (one end converted and the other not) is refused by `plan`, naming the
  constraint, both columns and types, and the next step.
- **Dropped by the tool** when identities are written and the column's declared
  type is no longer `to`, or the column is gone. There is nothing in the YAML to
  delete.
- **Applied** as `ALTER COLUMN ... TYPE ... USING <expression>`, shown in full in
  the plan, `--sql` and `explain`, gated as `destructive` (7.2) beside whatever
  the pair of types says. Before anything runs it, the apply binds it against a
  table of the one column and refuses code a role wrote (DEC-2181.1), so it may
  use only the column itself. Before binding, it describes rewritten literal
  parameters and refuses an extension input type; a separate guard refuses
  names supplying modifiers to types whose modifier routine is not built in
  (DEC-2378.1). Parse analysis can call those routines before a bound tree
  exists. With an unsafe input type installed, typed-literal syntax or an
  undeterminable parameter may be refused with its SQLSTATE and the remedy
  `CAST('...' AS type)` or `'...'::type`. The pre-flight evaluates
  the expression over every stored row before the first statement, and a row it cannot convert refuses the
  plan with the SQLSTATE and runs nothing. A conversion that names its zone
  (`ts AT TIME ZONE 'UTC'`) makes a zone-dependent change allowed.

---

### 6.7 Row requirements for recorded drops

`pbps drop <column> --reason <reason> --require <predicate>|- --db <connection>`
(or `--env <name>`) records a boolean row requirement on the column's UID
tombstone. `drop-table` accepts the same options. The record contains
the owning `table_uid`, `predicate`, `required_at` and `operator`, and is sealed with the saved plan.
Recording requires the actual target and vets before writing the identity file;
unlike offline `convert`, it must refuse unsafe code when recorded. Repeating
`--require` replaces the requirement; omitting it preserves the requirement.
`--clear-require` explicitly removes it. Historical name reuse must identify
one tombstone unambiguously. Neither plan nor apply supplies replacement SQL.

PostgreSQL uses the recorded-conversion binding and built-in decoder: only
columns of that table, no subqueries, no non-built-in code and no volatile
routines. The literal and modifier-input protections run before binding,
under the same empty search path as execution. SQL Server uses a closed,
allowlisted predicate tree, resolves columns against the target catalog and
checks the actual engine version and database compatibility level before
recording or planning. It regenerates SQL from the vetted tree, never from
recorded text. Referenced computed or CLR columns and enabled RLS FILTER
policies are refused in v1, with a stored-column/type, policy-disable or
transition CHECK/plan-time assertion remedy. Disabled and block-only policies
do not hide rows. Unreadable metadata or missing privilege refuses.
A predicate referencing a column this plan renames, retypes or replaces is refused with the split-plan
remedy. A column-drop predicate cannot depend on another column the plan
also drops. Rebuild-source requirements are unsupported in v1. A table drop
honors requirements of the column UIDs it removes too.

Immediately before a guarded PostgreSQL drop, apply takes ACCESS EXCLUSIVE directly on
the table, including its partitions and inheritance children, and counts
`WHERE (<predicate>) IS NOT TRUE`. FALSE and NULL fail. The lock is held
through the drop and transaction commit: **readers and writers wait for the
scan's duration**. Existing lock-wait and timeout behavior applies. A positive
count refuses with the full count; query errors, unreadable counts, active RLS
and missing privilege refuse too. No unchecked fallback can permit the drop.

For SQL Server, the count itself takes a table X lock with
`WITH (TABLOCKX, HOLDLOCK)`, covering every partition and holding through the
drop and commit. It counts `WHERE CASE WHEN (<regenerated predicate>) THEN 0
ELSE 1 END = 1`, so FALSE and UNKNOWN fail. The hints also force a current
locking read inside an existing SNAPSHOT transaction. Writers wait; versioned
readers can continue. The check requires the caller's active transaction and
uses existing lock-wait/timeout behavior. Binding and counting share scoped
`sp_executesql` pins for language, date format/first day, NULL/concatenation,
arithmetic errors and numeric rounding (DEC-2400.2); caller settings restore
on return or error. Catalog failures and incomplete RLS visibility refuse.

The guard is derived from recorded intent under section 7.5, not a user hook.
Transactional rehearsal executes it; unframed and staged consumers refuse.
Standalone SQL export refuses guarded drops on both engines.

---

## 7. Change classification and the risk gate

### 7.1 Decided automatically vs needing intent

| Situation | Needs human intent | Notes |
|---|---|---|
| A pure addition of a column, table or index | No | Nothing disappeared, so it must be an add |
| Type widening (INT→BIGINT) | No | A safe change |
| Narrowing, adding NOT NULL, adding a constraint | No | The intent is clear, but the class is dangerous |
| A pure deletion with no additions in the same table | **Yes** (a reason) | Unambiguous as an operation, but the tombstone has to answer an audit's "why", which no algorithm can produce |
| **A disappearance and an addition in the same table** | **Yes** | Rename or drop+add; indistinguishable |
| A range partition beside a DEFAULT that holds rows of its range | **Yes** (to apply: a bound and a reason) | Moving the rows is a delete and an insert, and whether the environment tolerates that is not in the catalog (6.5) |

Before resolving identities, connected `plan --db` / `plan --env` checks a
checkout that would remove a managed table, column or role against the target's
deployed Git commit (DEC-2397.1). HEAD must contain that commit as an ancestor,
including equality. The inventory is removal from management: PostgreSQL role
removal is included even though its principal remains and its grants are
revoked. Recorded drop intent does not bypass this check. Refusals list every
removal by name in deterministic order, without truncation, and instruct the
author to merge or rebase onto the deployed commit. A missing commit requires
fetching history first; shallow clones get the `fetch-depth: 0` remedy. Git
read failures refuse with a repair remedy, rather than pretending no evidence
exists. Additions, modifications and identity-preserving renames are unaffected.

The commit evidence is the newest schema-establishing ledger row at or before the latest
snapshot read by the planner. Failed attempts name the attempted checkout and
must not replace deployed provenance. A selected row with NULL `git_sha`, no
retained schema-establishing row, or a planning project without Git keeps the existing
planning behavior with an explicit human/JSON note. It does not search older
rows for a non-NULL SHA and does not infer per-object provenance. Connected
planning still changes neither declarations nor identities on disk.

A name the baseline records under one identity, that the declarations still hold
and the identity files hold under another, was not dropped: the identities were
replaced, as by identity files that were lost and minted again or by a second
project over an already recorded target. When the recorded identity has no
tombstone, identity resolution refuses it as `identity.replaced`, for every kind
with an identity of its own, and asks for no drop reason, rename or other
intent. The remedy prints one step, whatever state the identity files are in:
restore the recorded identity files and plan again. Adopting the database's
identities instead is not a single safe step, and neither the remedy nor this
document gives a procedure for it: `pull --force` rewrites the whole declaration
set, not only the identity files, and `baseline` records the identity files as
they are. An adoption that rewrites the identity files alone is not designed yet
(#3261). The checkout-ancestry refusal appends the same remedy when its list
holds such a name. pbps copies no identity out of the ledger and pairs none by
name (DEC-1818.1).

### 7.2 Risk classes

| Class | Trigger | Risk |
|---|---|---|
| `rename` | A column, table or role is renamed, or a column's owned sequence (DEC-1889.1) | Dependent objects break (see 7.4); a role's old name is gone to `IS_ROLEMEMBER` and its kin |
| `destructive` | DROP COLUMN / DROP TABLE / DROP INDEX / DROP UNIQUE constraint / DROP of a computed column, which a computed column's expression change includes | Data loss or loss of a uniqueness guarantee; a computed column's values are derived, but it is an object gone |
| `narrowing` | Type narrowing, a value-changing or incompatible conversion, or a changed generation expression | Changed values (including binary padding, or every row recomputed), truncation, failed conversion |
| `not-null` | nullable → NOT NULL with no DEFAULT | Existing NULLs violate it |
| `constraint` | Adding UNIQUE / FK / CHECK, or a **unique index** | Existing rows may not satisfy it |
| `data-update` | A declared reference row's values are overwritten (4.6) | What is there now is being replaced, and the plan does not record it |
| `data-delete` | A reference row leaves the table | Rows elsewhere that point at it fail, or lose what they pointed at |
| `revoke` | A permission is revoked, a role dropped (4.7), or standing-table row access is narrowed (DEC-1173.1) | A running application loses access mid-flight |
| `row-security` | Standing-table row access widens: DISABLE, NO FORCE, create permissive policy, drop restrictive policy, or any policy replacement | Previously hidden or protected rows become accessible; **gated** by `--allow row-security` |
| `grant-widen` | A permission is granted (4.7) | Access widens. Labelled, **not gated**: the merge request reviews the grant |
| `numbering` | A PostgreSQL identity put on a column, a `serial` turned into one, or a numbering source taken off (DEC-1889.1); the bound a sequence counts toward set or tightened with a non-cycling destination, or its cycle turned off (DEC-1921.1) | An insert supplying its own value, calling the old sequence by name, or leaving the column to the source now gone fails; or the numbers run out sooner. A tightened bound with a cycling destination only wraps sooner |
| `type-rebuild` | An enum's label is removed or retained labels are reordered, so the type is rebuilt under its uid (DEC-1635.7) | Every table with a column of the type is rewritten under an ACCESS EXCLUSIVE lock, even for a pure reorder, and the defaults, checks, foreign keys, indexes, views, bodies and triggers that name it are dropped and restored |
| `stale-results` | A text search configuration or dictionary is altered in place while a stored dependent (an expression index, a stored generated column, a check or a materialized view) reaches a function with a text body (`LANGUAGE sql` string body or a procedural language), or a dictionary the model does not hold that may name the object, which the catalog cannot see into (DEC-2728.4); the plan lists each dependent and the node | A stored result may keep the old text search behaviour. **Gated**: the operator has read the list; it is not a claim that nothing is stale. What the catalog proves stale is refused by name instead |
| `table-rebuild` | A table is written again under another name, every row copied, and put in the old one's place (SQLite, for what it cannot change in place; DEC-2950.24) | Writers wait until the plan commits, the file needs room for a second copy, and the table's planner statistics are lost. **Gated**; the changes the rebuild performs carry their own classes beside it |
| `schema-text` | A retype that moves no stored value is made by editing the table's stored definition, with SQLite's `writable_schema` switch, in place of a rebuild (DEC-3485.1) | The definition is written directly, past the engine's own `ALTER TABLE`. No row is written, but `PRAGMA quick_check` reads the whole table while writers wait, so the time grows with the table. **Gated** |

On standing tables, ENABLE, FORCE, creating a restrictive policy and dropping a
permissive policy carry `revoke`. Every policy replacement carries both `revoke`
and `row-security`, regardless of which definition field changes: predicate
implication is not inferred. Independent flag changes combine their risks.
Latent policies on disabled tables are classified as if enabled. Policy and flag
operations on a table created in the same plan carry neither risk; admission
verifies that origin by table UID rather than trusting the saved claim
(DEC-1173.1).

The criterion is **whether this kind of change can fail or change stored values**; data is not read
to decide whether this particular run happens to be safe. Data-level validation is
a runtime concern and outside the declarative layer's responsibility.

Removing a UNIQUE constraint is also deliberately gated for the loss of its
uniqueness guarantee, even when no stored values change. Dropping FOREIGN KEY
or CHECK constraints remains an ungated relaxation: those changes add no
intrinsic risk class. This is an explicit approval-policy boundary, not a claim
that removing those constraints preserves future data integrity or cannot fail
operationally. Their removal remains part of the reviewed declarations and
checksum-pinned plan, and other changes in that plan may still need approval
(DECISIONS 486).

### 7.3 Saved plan plus checksum: two layers of review

Review happens twice, and the two layers answer different questions:

| Layer | What is reviewed | What it answers |
|---|---|---|
| MR | The YAML diff, the ids diff (intent), and an offline plan.sql **preview** | Do we want this change at all? |
| Deployment | plan.json + plan.sql computed against the target environment as queried | On that environment's current state, what exactly will run? |

```
pbps plan --db $ENV -> plan.json (the change list plus a checksum of the state it
                                  was computed against)
                       plan.sql  (human-readable, for the deployment gate's approver)

pbps apply --db $ENV --plan plan.json --checksum $APPROVED_PLAN_SHA256 --allow rename,destructive
```

`apply` first verifies that the database's current checksum still equals the
baseline the plan was computed against, and aborts otherwise — the drift check.
The checkout-ancestry check belongs to planning only (DEC-2397.2): applying an
approved saved plan requires no Git checkout. A target that advances after
planning is covered by this existing checksum check under the deployment lock,
not by consulting the applying host's history.

On PostgreSQL the plan also records the target's session time zone, the one a
fresh session of the deploying connection gets (server, database, role,
startup options). Every `timestamptz` and `timetz` value written without an
offset — a `data:` cell, a default, a partition bound — is read in it, the
statements run pinned to it, and `pull` writes the offsets it renders. The plan
names it, and `apply` refuses before reading anything unless the target's zone
is still the same text (DEC-1916.1). pbps never sets the database's zone; that
belongs to whoever runs the database.

**The checksum pins "the plan approved at the deployment gate" to "what actually
runs" — not the MR to the apply.** Jump-version deploys (prod five versions
behind) are the norm; the plan computed at deployment time naturally covers the
merged diff of every skipped version, and intent surviving in the ids file is
precisely what makes that possible. A plan computed offline (without `--db`) is
always a preview and is never accepted by `apply`.

**Planned extension (§9.3.2):** target-aware planning may use an isolated
resolver to determine desired bindings. The target remains the source of the
current state; a resolver never promotes an offline or `--base` preview. Its
evidence and target preconditions join the approved plan's checksum. `apply`
checks those preconditions and executes the fixed plan, without starting a
resolver or choosing new changes. Unknown required bindings prevent artifact
creation before deployment approval, not at an interactive production prompt.
The fingerprints that evidence carries are keyed to the target environment
(§9.3.2, DEC-952.1), so the plan checksum stays an ordinary approval and audit
identifier. This does not replace explicit `--checksum` approval.

Because the change set is pinned by checksum, a coarse flag like `--allow` is
safe: **what gets approved is exactly the plan approved at the deployment gate,
no more and no less**. The flag lives in the CI configuration, in plain sight and
auditable.

plan.sql is the emitter's output and **is never hand-edited** — that would
destroy both the checksum guarantee and "SQL appears exactly once, in the
emitter". Customizing execution goes through the declaration layer's `strategy:`
annotation (see open question 2); anything that genuinely needs manual handling
uses the escape hatch that already exists: a DBA runs the SQL, then
`pbps baseline`.

SQL output from `plan --sql` (offline or connected) and `bootstrap --sql`
carries the dialect's deployment session settings before its DDL. These are
part of the rendered execution context, not extra saved-plan changes or staged
checkpoints. A PostgreSQL script must be consumed statement by statement, as
by `psql -f` or psql's standard input: submitting the entire file as one query
(including `psql -c`) lexes later SQL before the leading settings take effect.
The preview and approval rules above still apply (DECISIONS 458).

### 7.4 Rename impact report

When `plan` detects a rename and a connection is available, it queries
dependencies and prints a report:

| Source (MSSQL) | How | Consequence |
|---|---|---|
| views / SPs / functions / triggers | `sys.dm_sql_referencing_entities`, and for a column `sys.dm_sql_referenced_entities` (DEC-1644.1) | Lists every referrer this login can see; for a column, those that read it or every column |
| SCHEMABINDING views | As above plus `is_schema_bound` | **Blocks the rename outright** when it reads the renamed column or the table is renamed; must be dropped first |
| Computed columns | `sys.computed_columns` | The engine refuses the rename (15336). A plan renaming a column a standing computed column may read is refused offline by name (DEC-1174.1) |
| DEFAULT / CHECK definitions | `sys.check_constraints` | The definition text holds the old name |
| Index / constraint names | `sys.indexes` | The objects are fine, but names may embed the old column name (naming drift) |

Dialect differences have to be absorbed by the abstraction: PostgreSQL stores
resolved dependencies and `RENAME COLUMN` updates views automatically, whereas SQL
Server stores definition text and `sp_rename` **does not**. That is exactly why
connected rename-impact queries belong in the engine crates, routed through
`pbps-cli::engine` (see [ARCHITECTURE.md](ARCHITECTURE.md)).

On PostgreSQL the rewrite is the problem and not the cure: the view, `BEGIN ATOMIC`
routine or trigger the engine rewrites no longer matches its declaration, and the
declaration is what `apply` compares the database with. `plan --db` therefore
refuses a rename whose rewritten module the plan neither restates nor drops, naming
the module and the rename, and `apply` asks the same before its first statement
(DEC-3325.11). A name mentioned only inside a routine body kept as text is not
rewritten and is not refused; it stays an advisory of this report. The routine is still
refused where its parameter or return type names the renamed or moved table
(`RETURNS app.t`): that is an edge the routine itself holds.
A module that reads a renamed column only through a column alias list keeps its text, and
the refusal covers it all the same, because `plan` runs no rename to tell the two apart; the
refusal says so and names the way through. A view that names a renamed table's type only in
an empty array (`ARRAY[]::app.t[]`) holds no edge the plan can follow and no table in its tree,
so `apply` refuses it and the plan does not (DEC-3325.12, #3552).

Declared external consumer contracts (§4.1) are checked at plan time. Other
impact outside the database — applications, reports, downstream ELT — remains
invisible; a checklist is printed for a human to sign off.

### 7.5 The execution model of `apply`

**One plan, one transaction, all or nothing.** Almost all MSSQL DDL can run
inside a transaction; on failure everything rolls back, the environment is
unchanged, the ledger records the failed attempt, and the drift check stays
clean. Two supporting rules:

- The emitter marks every `Statement` as transactional or not. A plan containing
  a statement that cannot run inside a transaction (certain ONLINE operations,
  full-text, ...) **fails at plan time**, asking for it to be split into its own
  deployment — rather than being discovered halfway through an apply.
- Before executing the first statement, `apply` checks referenced types
  (DEC-1523.3) and runs pre-flight checks (a connection is guaranteed at this
  point): the rename impact queries and the
  SCHEMABINDING check happen here. Whatever is going to blow up should blow up
  **before** anything has run, filling in the information an offline plan cannot
  see.

A failed staged concurrent index build can leave an invalid index even though
its statement failed. The executor removes that artifact only when its name
was absent before the build and it is still an invalid index on the original
table. The failed-attempt record names the cleanup outcome; failed inspection
or cleanup requires operator inspection before retrying. A first-statement
failure with no checkpoint starts again without `--resume` (DECISIONS 463).
This recovery follows the single-deployer assumption in 7.6.

Replacing a primary/unique constraint or standalone unique index includes
explicit drops and recreations of its affected managed foreign keys in the typed plan, with ordinary ordering
and risk classification. Matching is conservative when equivalent keys share
columns; connected checks use the actual backing-index dependency to refuse
an external foreign key the plan cannot remove. These checks run during
connected planning and again before apply, without adding statements to an
approved plan. SQL Server needs database `VIEW DEFINITION` for that external
dependency read without overriding metadata denials; insufficient visibility
is refused (DECISIONS 460).

The same refusal covers a **type change that removes no key at all**. On SQL
Server a bounded `varchar`/`nvarchar`/`varbinary` widening keeps its key and
index, so the plan carries no drop to inspect, while the engine still refuses
the `ALTER` for any foreign key standing on that column — and the plan's own
key maintenance reaches only the tables this project declares. Every retype
whose dialect answer demands foreign keys removed therefore asks the catalog
for the keys that reference its column and the keys its column is part of,
minus the ones the plan removes first, and names what is left. The name asked
about is the one the environment has, reversed through the plan's renames by
column identity. PostgreSQL rebuilds such a key itself and is asked nothing
(DECISIONS 515).

**Dependency maintenance never relaxes the declared-row boundary.** Recreating
a foreign key around a retype puts the key back exactly as it was; it does not
put the key back *early* so that `ON DELETE CASCADE` can remove a child row the
plan never named. A retype on a table that references the parent never meets
a delete of the parent's rows at all: the plan is refused before it is written,
whatever the rows declare (DEC-3439.1, below). In a plan that deletes and
changes no such schema, a declared child still pointing at a parent row the
plan deletes is counted and the delete is refused, because a row no
declaration names must stay unchanged (7.6) and a cascade through a restored
key would change it (DECISIONS 55 and 73). A child the declarations *do* move
or remove goes through as the declared change it is.

**A plan that deletes declared rows of a table does not also change the schema
of what references it** (DEC-3439.1). `plan` refuses, naming both, when the
same plan changes anything on a table holding a foreign key into that table, on
a table of such a table's partition tree, or on a type their columns use, or
adds a foreign key into it; the changes and the delete go in two plans, in
whichever order both apply: usually the changes first, then the delete (a check
only the deleted rows violate is added after them). `plan --db` reads a key's parent name as the target does; offline
`plan` compares names as written. The rule asks what a change acts on, not what it does, so it also
refuses changes that move no reference. A key the declarations do not hold
cannot be seen at plan time. A row that is referenced through such a key when
its delete runs is not deleted: the statement refuses and its transaction rolls
back.

PostgreSQL row-security changes are transactional only, including a single
flag change. Both planning and saved-plan admission refuse `--staged`
(DEC-1173.3). Whether the role may change them is the engine's to say at
the statement, and pbps does not ask before it (DEC-3502.1). The change being
transactional, a refusal rolls the whole plan back.

A stale policy or flag state fails the baseline checksum before DDL. Unreadable
policy metadata refuses the read; it never means that no policies exist.
Policy recipients must exist, and a surviving policy refuses a dependent
column drop/retype/rename or routine rebuild by name unless the typed plan
explicitly removes or replaces it. A later statement failure rolls the policy
drop and its replacement back together. RLS partition trees and `data:` beside
RLS remain refused.

Pre-flight also runs **probes derived automatically from the plan itself**.
The differ's output is a typed `ChangeSet`, so the tool already knows how each
change can fail, and `Dialect::preflight(change)` turns that knowledge into
queries — no user-authored assertions needed (compare Atlas, whose
pre-migration checks are hand-written SQL):

| Risk class | Probe |
|---|---|
| `not-null` | Count existing NULLs when tightening a column, over the rows the plan's own row writes and deletes on its table leave; for a new required column with no DEFAULT/IDENTITY, count every existing row that lacks a value |
| `constraint` | Count the rows that violate the new UNIQUE / FK / CHECK, or collide under the new unique index — over the rows a filtered index keeps, where its predicate can be asked. On PostgreSQL, a unique key or index over values an earlier step changes is counted on a copy of them, poured whole; a copy estimated over `max_preflight_copy_mb` is not made and the key is unchecked (ADR-0021, DEC-3442.11) |
| `narrowing` | Count the values that fail or truncate under conversion. On PostgreSQL, a conversion of the stored values is instead asked of the engine: the rows are poured into an empty copy of the new type, in a transaction that is rolled back (ADR-0021); `inet -> cidr` and an enum's removed labels keep their count (DEC-3442.2) |
| `rename` | The impact queries of 7.4 |

On a non-zero count, `apply` aborts before the first statement, reporting the
real number ("4,213 rows violate ck_customer_balance"). A conversion asked of
the engine has no count: the engine stops at the first value it refuses, so
`apply` aborts naming the change, the column and that SQLSTATE, and never the
engine's message, which quotes the value (decision 455). Each count asked of
the copy, such as the NULLs a conversion makes in a `NOT NULL` column, still
reports its real number. This does not
contradict 7.2's "data is not read to decide the class": classification stays
static; the probes are the last line of defence at apply time, where a
connection is guaranteed and reading data is exactly the job.

A check that cannot be built before the plan runs is reported as **unchecked**,
with the affected object and the reason, just like a query that fails or
returns no readable count. It never contributes to the passed count. Changes
that need no data probe (such as an ordinary index) do not contribute to the
unchecked count either.

PostgreSQL probes use the applying session's pre-plan RLS context. If
`row_security_active` says that session's count would be filtered, the count
is unchecked, even when a later statement disables RLS or removes FORCE.
The lazy wrapper does not execute the skipped query or its policy routines.
The tool neither changes to a privileged role nor sets `row_security = off`
to obtain a count. For non-superuser roles without BYPASSRLS, an owner or
INHERIT member bypasses enabled RLS without FORCE; FORCE subjects them to
policies too. The existing delete guards also refuse counts that hide
referencing rows (DEC-1172.3).

Column type changes can require dependency maintenance specific to the engine.
SQL Server's required managed key, CHECK, index and FK rebuilds are ordinary
explicit changes in the saved plan, ordered around the retype and subject to
the same risks and probes as other replacements. Its unchanged default stays
part of the column: the emitter preserves the actual default in the retype's
isolated batch. Unsupported CHECK or unique-key enforcement settings are
reported as managed limitations before writes, rather than recreated with
different write behavior. PostgreSQL keeps its existing type-change plan shape
(DECISIONS 461).

**SQLite (#2950, DEC-2950.15):** the pre-flight asks the connection and the
file and does not read the rows. Before the first statement an apply refuses,
naming each, a connection whose settings change what the statements mean
(`foreign_keys` off, `legacy_alter_table` or `ignore_check_constraints` or
`defer_foreign_keys` or `query_only` or `writable_schema` on, or the
rollback journal off); a library older
than a release the plan's in-place statements need; a ledger that is not the one
this tool creates (7.5 above, 8.1). `plan` asks the same. Whether a write will
succeed is not asked ahead (DEC-3502.6); a file SQLite can only open read-only
is refused at the open. The first write of a run that changes a database is the
lock's, and SQLite's error there, or at the open's first read, is reported with
its code and the database path, its cause named only where the code states it: a
directory in which the journal cannot be made, or a database file moved or
replaced after it was opened. When the project's
floor is older than the library that runs the plan it prints a note, not a
refusal: only the text this tool writes into the file is held to the floor, and
only for `TRUE` and `FALSE`, so a declared default, check, index filter or view
body can keep syntax the floor's library cannot open. SQLite has no data probes:
the engine refuses a violated `CHECK`, `NOT NULL` or unique index itself, inside
the plan's transaction, and nothing is recorded wrongly.

**Nothing user-supplied runs between the approval and the statements.** The
pre-flight is derived from the plan; the exec hooks of 13.5 run after an apply
has finished. That gap is closed deliberately: anything executing inside it
would make the checksum describe something other than what ran, and anything it
changed in the database outside the declarations would become permanent drift
that the next plan tries to remove (14.3).

### 7.6 What the apply guard promises

After every statement of a plan has run, `apply` reads the database back and
records that read as the environment's state. Before recording it, the guard
compares the read against the state the plan was approved over and against the
plan itself, and refuses to record if either comparison fails. The promise has
two halves:

1. **Everything the plan does not touch is unchanged.** Every table, column,
   constraint, index, row-security flags, policy, module, role, grant, managed
   extension and declared row that no change of the plan names is the same in
   the read-back as in the approved baseline.
2. **Everything the plan does touch is what the plan said.** A column the plan
   adds or alters has the type (normalized), nullability, identity and
   default-presence the plan gives it; a constraint or index the plan adds has
   the definition the plan adds it with; a row the plan writes holds the cells
   the plan spelled. Fields the engine rewrites (a default's text, a check's or
   filter's or policy's expression) are compared by presence, not text.
   An installed policy, including a standing replacement, retains its exact
   name, command, permissive/restrictive mode and targets, with USING and
   WITH CHECK presence checked independently. A dropped policy is absent.
   Untouched policies keep their exact catalog predicates. Both RLS flags
   match the values the plan leaves, independently of whether any policy exists.
   Managed extensions retain their exact name, schema and version. A plan admits
   only creates, updates, moves and drops (DEC-2447.6, DEC-2447.8, DEC-2447.10,
   DEC-2447.11), so every
   package keeps these fields unchanged, except that each one the plan installs
   stands in exactly its pinned definition at the close and in none other before
   it, each one it updates or moves stands at a definition its chain passes
   through and at the close at the last, and each one the plan drops stands as pinned
   until its statement and is absent from the close on; installed packages
   outside the declarations are not compared.
   A text search configuration or dictionary the plan alters in place (DEC-2728.3,
   DEC-2728.4) stands at a definition its chain passes through (the one the plan was
   approved over, the one after each of its statements, the one it writes), before its
   statement and at every checkpoint, and at the close at the last (mappings per token
   type in order, options as the plan canonicalised them). One the plan renames stands at
   the definition its rename pins, under the old name until its statement and the new one
   after it, and at the close under the new one; its source is bound to its recorded
   identity before any statement (DEC-2728.5). One the plan neither alters nor renames is
   not compared (DEC-2855.1).
   A closing mismatch refuses success recording and rolls the transaction back;
   a failed-attempt entry retains the previously recorded schema and identities.

**Assumption: one deployer at a time.** The guard is a detector, not a lock
against other writers. It assumes that no other session is changing the
schema while this apply runs; a change another session makes is what it is
designed to *notice*, not to prevent.

**What is detected, and when.**

- In an ordinary apply (one transaction), any change made by another session
  between the baseline read and the read-back is detected at the read-back,
  and the whole apply is rolled back. Nothing is recorded.
- In a staged apply, each checkpoint read is compared with the one before it.
  A change to an object the plan does not touch is detected at the first
  checkpoint after it lands; the run stops on that checkpoint, which records
  the database as it stands.
- In a staged apply, a change made by another session to **the same field the
  plan is itself changing**, landing between the plan's own statement and
  that statement's checkpoint read, is **not** guaranteed to be detected at
  that checkpoint: the field is expected to move there, and the checkpoint
  cannot tell the plan's statement from the other session's. It **is**
  detected at the closing read, when the field is held to the value the plan
  promised. The run then refuses to close and stays on its last checkpoint.

**What is not promised.**

- Detection of a same-field concurrent change *earlier* than the closing read
  of a staged apply. Moving detection to the checkpoint would require the
  guard to know which statement each checkpoint spans; the cost is not
  justified by finding earlier what is found anyway.
- Anything about the *text* of an expression the engine stores in its own
  rendering. Presence is compared; wording is not.
- Fields no catalog reads back (a column's `deprecated` reason, and a
  `description` on an engine that does not hold comments). They cannot move in
  a read-back and are not compared. On PostgreSQL the `description` of a table,
  a column, a table's index and constraints, an enum, a domain and a domain's
  check is the object's comment (DEC-2729.1 to DEC-2729.4): an observed field
  the close keeps, and holds to the text the plan sets where it sets one.

A finding that falls inside the last list is a recorded limitation of this
section, not a defect; it is answered by pointing here.

See DECISIONS 150, 153, 159, 161, 166, 173, 181–190.

**An attach's choice of index (DEC-1671.2):** which of two indexes an attach
takes depends on the order they were made in, which no comparison of the
read-back with the baseline can see. Where a plan records a rehearsal, `apply`
compares each of the two relations' indexes (names, definitions, order,
validity) with the record before its first statement, and again just before the
`ATTACH`, in its transaction and under the locks the attach takes, less what the
plan has dropped by then. Any difference refuses the attach before it runs. A
resumed staged apply makes the second comparison only.

Just after each recorded statement, an attach's or a parent's new index or
exclusion's, `apply` reads back in the same transaction what the engine took,
and rolls the statement back where the record does not say so: each index an
attach keeps is under the parent's index named for it; each own a new index or
exclusion adopts is under it, and no other standing own of a recorded partition
is under any (DEC-3083.1).

**Declared-domain code (§9.3.2, DEC-2309.1):** target-aware planning with a
selected resolver vets code-bearing created or altered domains on scratch.
This early check reads bound CHECK and DEFAULT trees, including operators and
base domains; it checks code eligibility only, because target owner trust is
apply's responsibility. It is unsealed, needs no project key, and does not
replace apply's immediate in-transaction `declared::vet` or its closing checks.
An unavailable scratch leaves a warning; apply still refuses ineligible code.

**Binding-evidence guard (§9.3.2, #616, DEC-616.1):** a resolver-backed
transactional plan is checked against the target its evidence was sealed
against, by the ordinary `apply --plan` command and the target connection
alone; no resolver, scratch or Docker socket is reached.

- **Before connecting:** the environment's fingerprint key is the sealed one.
  A different key names both identifiers; no key names the sealed one. Both
  say to plan again. An evidence version this build does not read is refused,
  and a runtime it does not run is refused by name.
- **Before the lock:** the session reaches the cluster the evidence names. A
  refusal here writes nothing.
- **Under the lock, before the first statement**, after the locks the
  statements' routines and schemas take: the target's reported facts, the
  deployer's authorization and the complete opening manifest are captured in
  the apply's own `READ COMMITTED` transaction and must equal the sealed ones
  — every candidate's properties and membership, the runtime-bound routines,
  each signature lookup's answer, and the built-in objects the plan's new
  objects will reach, such as a first `gin` index's operator class.
- **After the last statement, before recording:** the closing capture, which
  sees the transaction's own objects, must match the closing manifest sealed
  from the approved typed changes. An untouched record keeps its properties
  and bindings; a record the plan installs has its sealed bindings; a record
  the seal lacks must be owned by a change of the plan — its surface, a part
  of the same table, or a record the change carries as a reference, such as
  another table's foreign key a rename rewrites — so an engine-chosen name
  (a key's, a sequence's) may differ from the scratch's; candidate membership and lookups move only
  by what the plan installs. The facts and authorization are compared again.

A mismatch or unreadable required input refuses: before the first statement
nothing runs, after it the transaction rolls back. Either way no state is
recorded; a refusal under the lock adds the failed attempt to the ledger's
audit trail, as every failure there does. The ledger's latest entry is not
compared: the ordinary drift check holds the recorded state. Each capture
brackets its per-statement lookups between two catalog reads and refuses if
any tuple version moved between them (DEC-616.1). This checks logical result
bindings and versioned resolution-input fingerprints, not general
managed-expression wording, and adds neither staged guarantees nor protection
against arbitrary external writes after the last observation. A staged
resolved plan is refused (#620). Plans without resolver evidence retain the
existing guard.

**Referenced-type pins (DEC-1523.3):** plans pin existing types by identity,
OID, kind and canonical definition, checked at the same points as routine pins.
Missing, undefined and unreadable types refuse separately before DDL.

**External-routine pins (DEC-319.1):** every PostgreSQL plan also
pins, under the environment's fingerprint key, every unmanaged routine not
held only by superusers, one digest per routine in plan format 51 (DEC-2333.1).
A version 50 schema-set pin plan requires replanning. `apply` refuses
a changed pin, naming each changed, added and removed routine (what the plan's own
package drop or update did is excepted, DEC-2448.11, DEC-2447.15), under the lock
before pre-flight, again inside the transaction before the first statement,
and again before recording. A staged plan is checked before and after each step; a
mismatch found after a step committed records that step's checkpoint, then
stops. This detects a replaced routine; it does not lock one. A plan that must pin
a routine is refused unless its environment has a fingerprint key, and a bare
`--db` target, which names no environment, cannot supply one. The apply
transaction opens `READ COMMITTED` whatever the database default is, so each
check reads the rows the statements ran.

---

## 8. Environment state and drift

### 8.1 `__pbps_state`

```sql
CREATE TABLE dbo.__pbps_state (
    id               BIGINT IDENTITY PRIMARY KEY,
    applied_at       DATETIME2(3)   NOT NULL,
    kind             VARCHAR(16)    NOT NULL,   -- apply | baseline | bootstrap | staged | failed | data_work
    git_sha          VARCHAR(40)    NULL,
    plan_checksum    CHAR(64)       NULL,
    state_json       NVARCHAR(MAX)  NOT NULL,   -- the whole schema snapshot plus the
                                                -- identity mapping as of that moment
    operator         NVARCHAR(128)  NOT NULL,
    reason           NVARCHAR(1000) NULL,
    -- The timeline's own projection (issue #103, DECISIONS 435): the same move
    -- this table already makes for kind/git_sha/plan_checksum/operator/reason,
    -- so `state list` can read counts without parsing `state_json`. Nullable
    -- because a row recorded before these existed has none; the reader falls
    -- back to `state_json` for exactly that row rather than refusing the call.
    state_version    INT NULL,
    tables_count     INT NULL,
    modules_count    INT NULL,
    staged_completed INT NULL,
    staged_total     INT NULL
);

CREATE TABLE dbo.__pbps_lock (
    id         INT PRIMARY KEY CHECK (id = 1),
    locked_by  NVARCHAR(256) NOT NULL,
    locked_at  DATETIME2(3)  NOT NULL
);
```

**External data work (DEC-2402.1):** `pbps state record-data-work` records a
self-reported event after an expand plan was applied in this environment. It
requires exactly one of `--script PATH` (project-relative or absolute path plus
SHA-256 of the file's current bytes) or `--external-version TEXT`, the
`--expand-checksum`, `--outcome completed|failed`, a nonblank `--reason`, and
optional `--notes`. External versions are bounded to 1024 UTF-8 bytes; notes to
4096 UTF-8 bytes. Overflow refuses, never truncates. The ordinary state commands'
`--env`/`--db` selectors choose the target; `--format human|json` chooses output.
A successfully recorded failed outcome exits 0.

The command takes the same lock as apply and baseline, re-reads the previous
entry, and checks for a retained successful `apply` with this expand checksum
in this ledger. Missing/pruned apply evidence refuses. An absent, empty,
unreadable or unsupported ledger refuses with its own diagnosis; a staged
checkpoint must be finished or baselined. It copies the previous managed schema,
ids, declared inputs, dependency annotations and baseline evidence unchanged.
The new audit entry has kind `data_work`, reporting operator/reason/Git SHA,
no applied-plan checksum, and a `data_work` JSON payload holding identity,
expand checksum, outcome and notes. It runs no user SQL and changes no business
or reference-data rows. A script hash identifies bytes read while recording,
not proof that those bytes ran. Contract assertions (#2401), constraints and
drop preconditions check truth separately.

Snapshot version 34 carries this payload. Appending copies the newest state into
a new entry at the current version, without rewriting history; a ledger whose
newest entry is at an older version is refused by that version (DEC-3406.1).
Both engines need no new SQL columns. Older clients refuse the new snapshot
version. Data-work and failed-attempt rows do not
establish deployed-schema commit evidence; Apply, Baseline, Bootstrap and
Staged do. List shows the event kind, operator and reason using projections;
show's human/JSON output exposes the complete payload. Drift, verify and the
next plan still compare the copied managed state.

**Operator provenance (DEC-2330.1):** CLI commands that create ledger entries
or identity intent take the operator from `PBPS_OPERATOR` when set. It must
contain a non-whitespace character, and meaningful text is preserved verbatim
before the ledger's existing storage bounds. A set but blank or whitespace-only
value is a usage error (exit 2), refused by variable name before project, file
or connection I/O; it never falls back to the runner's identity. When unset,
the existing order remains git `user.name` (trimmed and nonempty), then `$USER`,
then `unknown`. This is audit attribution, not deployment approval or permission
to supply rename/drop intent. CI examples set it from the deploying actor
([CI guide](CI.md)). Historical operator text remains readable unchanged.

**Resolver evidence in the ledger (§9.3.2):** a resolver plan's fingerprints are
HMAC-SHA256 under the target environment's fingerprint key (DEC-952.1). Without
the key they test no guess of the literals they cover, and neither do the
`plan_checksum` and snapshots derived from them. They are recorded as any plan's
are: in `__pbps_state`, readable as the rest of the ledger is. No protected
ledger table, reader qualification or legacy-reader boundary is needed, because
nothing recorded is a verifier to hide. This supersedes the protected storage of
DEC-868.1 (#594).

The **whole snapshot** is stored rather than a delta or a checksum: drift
detection can then compare in full, the snapshot doubles as a backup, and it can
answer "what did this table look like three months ago?". `pbps state prune --keep
50` handles cleanup.

The last five columns hold no fact `state_json` does not already carry — they
are read back out of the snapshot at `record` time, never set independently,
so they cannot come to disagree with it. They exist only so `state list` can
answer `state_version`, a table count, a module count and staged progress
without transferring or parsing the whole snapshot for every row it lists; a
ledger from before they existed keeps working via a fallback that parses
`state_json` for exactly the rows that still need it (DECISIONS 435).

`__pbps_lock` stops two pipelines applying at once.

**SQLite (#2950, DEC-2950.11, DEC-2950.13, DEC-2950.14):** the ledger is three tables in
the database file itself: `main.__pbps_state` with the columns above,
`main.__pbps_lock` and `main.__pbps_environment`. The state table's `id` is
`INTEGER PRIMARY KEY AUTOINCREMENT` so an id is never reused, the time is ISO 8601
text in UTC with three decimals, and the widths are `CHECK`s on characters, equal
to PostgreSQL's. The tables are plain, not `STRICT`, and call no JSON function, so
the file still opens in the oldest SQLite the project targets. They are created
only when the catalog shows one missing, and a view or other object in a ledger
name is refused.

The lock is a row in `__pbps_lock`, backed by an operating-system lock on a file
beside the database, `<database>-pbps-lock`, which the run holds until it
releases the lock or its process ends, however it ends. A run that finds a row
tries that lock: when it cannot take it, the holder is alive and the run is
refused naming the holder; when it can, the holder is gone, its row is cleared
and replaced, and the run prints whose row it cleared (SQLite rolls back a
transaction a dead process left, so nothing it did is half done). The sidecar is
empty and is never deleted. A row whose holder locked another sidecar (the same
database reached through a hard link) is never cleared automatically. Where the lock file cannot be created or locked, or
the database has no file (it is in memory), the row alone holds and only
`pbps unlock` clears it. A network file system is not detected: where the system
reports the lock taken, it is believed. `pbps unlock` clears the row whoever
holds it and does not touch the sidecar.

`__pbps_environment` holds one row, an identifier of 32 hexadecimal characters
written when the ledger is made and never changed. It follows a copy of the file,
so it names a lineage of a database, not a file.

Every command that writes the SQLite ledger first compares the stored text of
each of its tables with the text this tool creates them from, and refuses before
its first write when a table differs or something else hangs off one: a trigger
or an index on a ledger table, a foreign key from another table onto one, a view
or a user table in a ledger name, a column added, renamed or dropped, a table
rebuilt `WITHOUT ROWID` or `STRICT`, a virtual table, a name in another case.
`record`, `lock`, `prune`, `unlock` and the release of a lock ask, and so do the
two reads that answer from a one-row table (who holds the lock, and the
environment identifier); the reads of the recorded states do not.
A ledger table that is not there is not a difference: the next write makes it.
The check reads the file's own catalog only, and not the rows (the lock's holder,
the identifier, the sequence of the ids) or edits that leave the stored text as it
was (DEC-2950.14). The refusal names each object and says to restore the tables or
to rename or drop them, and that dropping the state table deletes the history.

**Trust model**: `__pbps_state` protects against mistakes and process disorder,
**not** against deliberate tampering by someone with DDL rights — whoever can
change the schema by hand can change this table too. The real audit baseline is
git (intent, plans, MR approvals) plus the CI logs; the in-database ledger is
that environment's operational record. Permissions should reflect this: **only
the dedicated deployment account may write `__pbps_state` / `__pbps_lock`**, and
human accounts get read-only — which also answers the access-control question
for `baseline`: it must run under the pipeline identity. If tamper-evidence is
ever needed, apply / baseline can additionally emit each ledger entry to an
append-only destination outside the database (a CI artifact, a webhook), and the
two records must agree.

What the trust model does **not** concede is the deployment account's own
privileges. Tampering with the ledger's *contents* is a record problem; a
ledger that runs someone else's code when the deployment account writes to it
is an escalation. So on PostgreSQL, where a role with `CREATE` on `public` can
make the ledger tables before pbps does, every command that writes the ledger
first compares its two tables with the recipe pbps creates them from — the
table's kind, persistence, access method, replica identity, type and
inheritance, its columns and the identity sequence, defaults, constraints,
foreign keys that reference it, indexes, triggers, rules and row-security
policies — and checks that every
login role able to add a trigger to them (as owner or through `TRIGGER`) or to
reset the state table's id sequence (through `UPDATE` on it) could already
become the deployment account; it refuses before its first write
otherwise, `prune` and `unlock` ask the same before they delete, and `doctor`
reports the same as `ledger.untrusted` (DEC-313.1, DEC-834.1, DEC-901.1, DEC-912.1).

### 8.2 The drift check

Before `apply`: query `sys.columns` / `INFORMATION_SCHEMA`, compare against the
newest `state_json` row, and abort on any mismatch, asking for manual
reconciliation.

What this catches is somebody having SSHed in and changed the schema by hand.

`verify` distinguishes being unable to connect from being unable to read the
recorded or live state. Connection failures use `environment.unreachable`;
a missing ledger uses `state.uninitialized`, an empty ledger
`state.no-entries`, and an unreadable ledger or snapshot `state.unreadable`.
Failure to read the managed catalog or recorded reference rows uses
`environment.unreadable`; other operational failures in the comparison use
`verify.failed`. These are `unanswerable` (exit 1), with the target and original
cause retained, not established drift (DEC-1804.1).

**The scope of the comparison is the managed set**: the tables that appear in the
declarations (with their columns, constraints and indexes) plus `__pbps_state`
itself. Other objects in the same database are ignored by default — which is what
lets pbps coexist with existing tooling in one database, the precondition for
gradual adoption. Teams that want whole-database control tune it with
`unmanaged: ignore | warn | error` in `pbps.yml`, and scope can also be drawn at
the schema level (manage `dbo` only).

**Unmanaged scope is not permission to execute trigger code.** PostgreSQL
reference-data writes refuse active, matching non-internal triggers unless the
trigger matches its recorded managed definition and every role with effective
function ownership rights can act as the deploying role (DECISIONS 445, 450).
The check holds a table lock through the write, including a staged row
statement, and is repeated at apply time after planning. A planned trigger drop
must have happened before the row write; newly created tables get no
pre-existing trigger allowance.

The tables checked are every table the row operation makes the engine write,
not only the one it names: a foreign key whose `ON UPDATE` or `ON DELETE`
action is `CASCADE`, `SET NULL` or `SET DEFAULT` writes the referencing side,
and that write is followed recursively, with the columns and events each action
produces — including the DELETE and INSERT a row moving between partitions
fires in place of an UPDATE (DECISIONS 451). A foreign key the plan removes before the row
statement, and one whose action cannot fire in this session, are left out of
that set; at apply time the removal has to have happened, as a planned trigger
drop does. A reached table carrying a rewrite rule is refused: a rule adds
statements that are not in the plan, and their triggers are nobody's to
authenticate. Holding a reached table needs `INSERT`, `UPDATE`, `DELETE` or
`TRUNCATE` on it, which the action itself does not, so a plan whose cascade
reaches a table the deployment role may not write is refused by name.
This boundary does not sandbox transitive routine calls, defaults, CHECK
expressions or event triggers.

Declared rows (ADR-0004) are part of the managed set: `exact` tables compare
every row, `ensure` tables compare the declared keys only, and a table without a
`data:` block has no rows compared at all.

**Expressions (check / default / index WHERE) are never parsed; the database
itself is the normalizer.** Immediately after a successful apply, the tool reads
the definition back and stores the dialect's stored form (MSSQL's
`([balance]>=(0))`) in `state_json`. Both sides of the drift check — the live
query and `state_json` — are then in the database's normalized space, and `==`
holds directly. That is the hottest path and the one that must not produce false
positives. The declaration-versus-baseline comparison (the differ's side) uses a
lightweight best-effort normalization supplied by the `Dialect` (whitespace,
redundant parentheses, `[]`, case); anything still different after normalization
is treated as a constraint change and emitted as drop+add — the cost of a false
positive is rebuilding one constraint, which is cheap and idempotent. When a
dev database is configured (see 9.3), the offline preview upgrades this
best-effort normalization to a real-engine round-trip.

Normalization and binding are separate questions. An unchanged declaration can
bind differently when the surrounding namespace changes. The planned resolver
of §9.3.2 compares target bindings with compiled desired bindings; it does not
turn equal normalized text into proof of equal dependencies. Relevant unmanaged
objects can be prerequisites of that comparison without becoming managed state
or authorizing their modification.

### 8.3 Three ways out of drift

| Path | Command | When |
|---|---|---|
| Accept reality: fold the manual change back into the declarations | `pbps pull --table X`, then merge by hand | The manual change was right and should be kept |
| Restore the declarations: change the database back | Fix, then run `plan` / `apply` normally | The manual change was a mistake |
| Rebaseline: do not pursue the difference, take the current state as the new starting point | `PBPS_OPERATOR=... pbps baseline --reason ...` | A DBA has already dealt with it under a specific approval |

`baseline` queries the database, writes a new `state_json`, and records the
reason, operator and timestamp in the ledger. Its human `--reason` uses the
same nonblank rule as the drop commands (§6.1): blank input is refused with
exit 2 before project or connection I/O, and meaningful text is stored verbatim.

A fourth situation looks similar and is not drift at all: **the change applied
exactly as planned, and the change itself was wrong.** The database matches its
declarations, so nothing here fires. The answer is to take a past state out of
the ledger and go forward into it. Use `pbps state show <id>` to inspect an
entry and `pbps state diff <id> [<id>]` to compare entries (the second defaults
to the newest), then `pbps state export <id>` to write historical declarations.
Review and commit those files, run `plan --db` or `plan --env`, and apply the
checksum-pinned approved plan (14.1). Export requires a current-version snapshot
and refuses existing declarations unless `--force` authorizes replacement,
including removing stale declaration files. It validates the staged output before
writing the project and leaves the identity files unchanged, preserving every
later rename and drop intent. Record any new intent through the existing commands.
These commands read the ledger without changing the database. Recovery restores
recorded structure and declared reference data, not lost business rows (14.3).

---

## 9. The command set

### 9.1 No database connection required

| Command | Purpose |
|---|---|
| `pbps plan` | Resolve identity ambiguities, update the identity files, and compare against a baseline to produce a change plan |
| `pbps plan --base <file>` | Use a state snapshot file as the baseline instead (for environments without git) |
| `pbps plan --check` | CI mode: fail only when intent is missing or the identity files are not what `plan` would write (6.2), never prompt, and never connect |
| `pbps fmt [<path>...]` / `fmt --check [<path>...]` | Canonicalize the declaration format. With paths, write or judge only those declaration files; the whole project is still read (9.8). With none, every declaration file |
| `pbps partitions extend <table> --every <step> --until <end> [--from <start>]` | Declare a PostgreSQL RANGE-partitioned table's next partitions in its file, from the last declared range to an end the user states; reads no clock and no database, writes no identity (see 4.3) |
| `pbps rename` / `rename-table` / `rename-role` / `drop` / `drop-table` / `drop-role` / `drop-exclusion` / `move-rows` / `convert` | Record intent into the identity files; the renames also change an untouched declaration's key and carry the declared names (6.1) |
| `pbps ids fmt` / `ids fmt --check` | Rewrite every identity file to its canonical bytes without changing its meaning; if any file cannot be read, none is rewritten. `--check` lists the files that differ and exits non-zero without writing |
| `pbps ids resolve` | After the YAML conflicts are resolved, merge the identity files git left unmerged, by uid, and write canonical bytes. It never picks a side, refuses what the resolved YAML cannot decide, and stages nothing (5.3) |
| `pbps validate` | Static checks: type validity, FK targets exist, identity consistency (one name may not map to more than one uid, see 5.3), module shape and namespace collisions (4.5), grant targets (4.7), and the declaration rules of the `policies:` block ([ADR-0008](ADR-0008-policies.md)); `--since <rev>` evaluates the rules only for objects whose identity changed since that revision |
| `pbps docs` | Render documentation and an ERD from the declarations (see 9.4) |
| `pbps explain --plan <file>` | The deployment gate's view of a saved plan: what, why, how it runs, and the exact approval command (see 9.6) |
| `pbps schema` / `completions` / `man` | Editor schemas, shell completions and man pages, generated from the binary's own definitions (see 9.7) |

`validate` also names unchecked row-key spelling as a note: even one key can
fail its column's conversion or read back differently. The note applies to
nonempty data blocks with a single-column key whose type conversion is not
identity; unbounded identity text does not need it. PostgreSQL's separate
multi-key collision note remains. These notes do not make validation fail;
`plan --db` asks the live engine about the keys (DECISIONS 469).

Two of these will use a connection when one is offered but never require it:
`explain --db` adds whether the target is mid-deployment, and `doctor` checks
each configured environment as well as the project.

| Command | Purpose |
|---|---|
| `pbps doctor` | Whether this project — and each environment it can reach — is ready to deploy from (see 9.5) |
| `pbps key generate [--out FILE]` | A new fingerprint key for one environment: base64 on stdout, or a new owner-only file. pbps does not keep it (see 9.3.2) |

That `plan` needs no database is deliberate: **when production cannot be reached
directly, a developer can still author intent and review a preview locally**.
Producing an applyable artifact still requires the target as queried (§7.3).

Baseline precedence:

1. `--base <file>`: an explicitly named state snapshot. It is **never read or
   written automatically** — an escape hatch for environments without git
   (export-style checkouts, air-gapped archives), not a second artifact to
   maintain.
2. A revision in git (`--since`, default `HEAD`), where what the baseline is stays
   obvious.
3. An empty baseline, with a loud warning — everything is listed as newly created,
   which is dangerous if mistaken for a real plan.

A git revision that declares objects which take an identity but holds no
identity file is, for identities, an empty baseline too: `plan` warns
(`baseline.no-identities`) that every object is listed as newly created and a
rename recorded since that revision is not followed, and goes on. It is not
refused, because YAML committed before the first `plan` is exactly such a
revision (DEC-3406.4).

Every baseline's identity mapping must pass the same format and internal
consistency checks as the working identity file. A file snapshot must also
hold the table, column or role named by each live uid; tombstones describe
retired objects and need no live counterpart. Unreadable or inconsistent
baselines refuse before writing identities, a plan or SQL. Git revisions are
checked for internal identity validity, but may legitimately keep identities
beside deleted declarations. Repairing a corrupt historical identity file in
the working tree alone does not repair `HEAD`: commit that repair before
comparing against `HEAD`, or select an intact revision with `--since`.

**Anything computed offline is a preview.** A plan that is actually going to be
applied to an environment must be based on that environment's database as queried
(Phase 3). The identity file stores only uid to name, from which type changes
cannot be derived; comparing attributes always needs a baseline that carries the
full state.

### 9.2 Database connection required

| Command | Purpose |
|---|---|
| `pbps pull` | Reverse-generate YAML declarations from an existing database (a new user's first step). `--data <table>` also declares that table's rows as `exact` reference data; `--partitions-external <parent>` declares that parent's partitions `external`, which pg_partman's parents are without it (DEC-1533.1) |
| `pbps plan --db` | Compute an applyable plan against the target environment as queried (the deployment layer, see 7.3). `--staged` produces a staged plan for one logical change (ADR-0003) |
| `pbps verify` | The drift check: the live database against `__pbps_state`. `--format json` emits the typed drift diff, and found drift fires the `on_drift` hook (see 9.4) |
| `pbps diff` | The declarations against the live database, with no ledger: read-only, objects paired by name, the typed changes and the text differences. Never an applyable plan (see below, DEC-3028.1) |
| `pbps apply --plan plan.json --checksum ... --allow ...` | Apply exactly the plan checksum approved at the deployment gate. `--staged` runs a staged plan statement by statement outside a transaction, recording each completion; `--staged --resume` continues one that stopped |
| `pbps snapshot` | Query the database and write a new `__pbps_state` |
| `pbps baseline --reason ...` | Reset the state baseline; operator provenance follows §8.1 |
| `pbps test`, `pbps test --cleanup` | Test fixtures and a candidate in owned scratch on either engine, or reconcile owned leftovers (§9.9) |
| `pbps bootstrap` | Generate the complete CREATE script from the declarations (DR, new environments). On SQLite, `--create` creates the database file if it does not exist yet; every other command and `bootstrap` without `--create` open an existing file only, and server engines refuse `--create` by name |
| `pbps state list` | This environment's history, newest first |
| `pbps state record-data-work` | Record self-reported external work after a retained successful expand apply; never execute it |
| `pbps state show <id>` | Read an entry's full schema snapshot and metadata; `--format json` uses the findings envelope |
| `pbps state diff <id> [<id>]` | Compare recorded entries using typed changes; the destination defaults to the newest entry |
| `pbps state export <id>` | Write historical declarations for review, commit and a new forward plan; `--force` replaces existing declaration files |
| `pbps state prune --keep N` | Clean up historical snapshots |
| `pbps status` | One screen across environments: last apply, git sha, drift state, last verified (see 9.4) |
| `pbps resolver externals` | Draft a resolver's externals file from the target, for review: printed, or written to a new `--out` file; `--schema <name>` adds a schema's unmanaged objects (see 9.3.2, DEC-1778.1) |

A target connection string names one endpoint (DECISIONS 229), and the
connection must reach one database cluster for its whole life. For SQLite, the
target passed to `--db` or read from `url_env:` is the database file's path
(relative paths resolve against the current working directory; empty strings,
`:memory:` and `file:` URIs are refused by name). A command spans
several transactions on it, an apply included, even though an apply's
statements and its ledger row share one. A proxy that hands those
transactions to different clusters is unsupported, and ruling one out is the
operator's (DEC-1720.1).

`pbps pull` is the key to the adoption threshold: every new user's first step is
"I already have a database". Without it, the cost of adoption is transcribing two
hundred tables by hand.

What `pull` and `init --from` write is what `validate` accepts. An object the
reader can express but the validator refuses — an identity whose increment
outruns its type, a table in a schema named `$user` — is left out and named with
the validator's reason, as anything the model cannot express already is; so is
an enum or domain type, and what cannot stand without it (a table with a column of
it, another domain over it, transitively) is left out with it and named with the
type it needed (DEC-3498.1); what is written is staged, loaded back and validated
before any file reaches the project (DEC-902.1). The project's own declaration rules are evaluated over the
same staged files; one at `error` means nothing is written (DEC-919.1).

**The onboarding workflow**: `pull` designates one **source-of-truth environment**
(usually prod — the one piece of reality that must not be broken) and generates
the declarations and the ids file from it. Then diff against every other
environment to lay the divergences out, deciding per environment whether to
"plan / apply it into agreement with the declarations" or "this environment's
difference is right, fold it back into the declarations". Onboarding is done when
every environment has been `snapshot`ted and drifts by nothing.

**`pbps diff` is that comparison** (DEC-3028.1). It reads the declarations and
the database's catalog and nothing else: it needs no ledger, creates none,
records nothing and writes no file, so it answers for a database pbps has
never deployed and answers the same for one it has. The direction is `plan`'s:
the changes that would bring the database to the declarations.

- **Names pair the objects.** There is no recorded identity to pair by, so a
  table or column under another name is a drop and a create, and the report
  says the comparison is by name whenever its changes could be one rename.
  It asks no rename question and writes no identity.
- **The scope is the declared names and the names in the identity files.** An
  object outside it is listed as unmanaged and not compared, under the
  project's `unmanaged:` policy as `verify` applies it.
- **Two lists.** The *changes* are computed with the declared text wherever an
  object stands on both sides, so an engine's respelling of a check, a default
  or a view body is not a drop and an add. The *text differences* list every
  such text that differs, with both spellings. The texts are not judged
  equivalent: a database built by `pull` has none, and one built by hand has
  one per text the engine rewrote. Either list makes the result `findings`.
- **What the reader left out is said and is no difference.** A part of a
  managed object the model cannot hold is listed after the changes as
  `diff.not-compared`; a database that otherwise matches still exits 0.
- **Not compared at all:** roles, grants, row security and declared rows.

It takes no option that writes SQL or a plan. Deploying is still `plan --db`
and `apply` against a recorded baseline (14.3).

A subsequent `pull --force` replaces declarations while preserving existing
exact-name identities and tombstones. New names receive new identities. If a
rename or drop needs human intent, pull publishes the validated declarations,
keeps the identity file unchanged, reports the blockers and exits 2. Damaged
identity files are refused before connecting. Pull never updates the database
ledger or accepts drift; explicit identity intent does not waive the connected
planning drift check (DEC-1790.1). A pull that finds no identity files mints new
ones; against a target whose ledger records others, the next plan refuses them
as replaced (7.1).

### 9.3 The dev database (optional)

#### 9.3.1 Existing preview rehearsal

`plan` accepts an optional throwaway engine for higher-fidelity previews:

```bash
pbps plan --dev docker://mcr.microsoft.com/mssql/server:2022-latest
pbps plan --dev "Server=...;User Id=...;Password=..."   # a server already running
# or `dev: { resolver: scratch }` selects the shared entry below
```

A project configures its scratch once, under `resolvers`, and selects that
same entry for previews and connected resolution (DEC-587.1):

```yaml
resolvers:
  scratch:
    kind: server
    url_env: SCRATCH_URL
    externals: db/externals.sql
resolve_with: scratch
dev: { resolver: scratch }
```

`kind: docker` entries work the same way. Inline `--dev` values and the older
`dev: { docker: ... }` / `dev: { url_env: ... }` spellings are anonymous entries
using the same acquisition. The flag overrides configured rehearsal.

Both paths use the resolver's server/Docker acquisition. The account decides
whether pbps creates and drops run-owned scratch resources or uses the supplied
database, which must be owned by that account and already empty, including
objects inherited from `model`. Supplied scratch is emptied again after the run;
cleanup removes only run-owned resources. Unconfirmed cleanup fails by name.
A container uses a per-run password and a host-chosen loopback port, and is
removed with its anonymous volumes. SIGINT and SIGTERM release acquired
resources on Unix; Windows handles Ctrl-C. Abrupt process death cannot run
database cleanup; on PostgreSQL the next run removes what it left (§9.3.2,
DEC-2410.1).

The preview has no target. Any account, including `sa`, is accepted without a
production-separation or confined-account requirement. The report explicitly
states that separation from production is operator-vouched. A shared entry's
`externals` file is staged before the baseline, with no comparison to any target;
the report states both facts. There is no target capture, compatibility verdict
or resolver evidence. `--dev` remains refused with `--db`, `--env` and `--check`.
`--sql` and `--out` are written before the rehearsal, so they are identical with or
without an engine. When the rehearsal is refused or cannot run (`rehearsal.unavailable`), or
runs and does not converge (`rehearsal.does-not-converge`), the command names each file
written in that run as one that did **not** pass the rehearsal: a human line after the
refusal text, and a `rehearsal.output-unverified` warning located at the file in the
same JSON envelope (DEC-1920.1).
Ordinary offline `plan`, `--check` and `--no-dev` acquire nothing. Nor does `apply`.

The container is used three ways, all on the preview side:

1. **Normalization round-trip** — types and expressions are created in the
   real engine and read back, replacing 8.2's best-effort normalization for
   the preview.
2. **Bootstrap validation** — the declarations must actually compile.
3. **Convergence rehearsal** — bootstrap the baseline state, apply the plan,
   introspect, and compare against the desired state. This is invariant 3 of
   11.5 (migration convergence) surfaced as a user-facing pre-check.

What is left over after the rehearsal is reported in two groups, because they
mean different things. A **structural** difference is a plan that does not
converge, and it fails the command. A **spelling** difference is the engine's
normalization showing through — the declaration says `amount > 0` and the
catalog stores `([amount]>(0))` — and it is reported *with the stored form*,
which is the one thing no offline normalization can produce and exactly what is
needed to silence it.

The rehearsal core takes its base state as an input (#2379). The git baseline
is the only base today, and it is never sealed. A plan file may carry an
optional `rehearsal` record, covered by the plan checksum and omitted when
absent: `converged` names the resolver entry, the scratch kind and layout, the
spelling differences the rehearsal accepted and whether authorization was
rehearsed (`rehearsed`, or `not_rehearsed` with a reason), and `off` says the
operator turned the rehearsal off. `explain` prints it and `apply` only displays it.
Absence means the rehearsal was never asked for; it is not read as `off`, and
neither is read as rehearsed unless the record says `converged`. A failed
rehearsal writes no plan, so no record names one (DEC-2379.1).

#### The connected rehearsal (PostgreSQL)

With a scratch entry selected (`resolve_with`, on the project or the
environment, or `--resolve-with`), `plan --db/--env` rehearses every plan it is
about to write, whether or not the resolver was needed (#2379, DEC-2379.2):

1. The target's current managed model, with its declared rows, is lowered from
   empty by the emitter, as `bootstrap` lowers it, and created on the scratch.
   The roles the plan, that base or the declarations name are named as the
   scratch's placement decides (below), so the roles' grants and the
   row-security policies are part of what is created.
2. The plan's statements run in order, as `apply` runs them: the dialect's
   session pins and the target's time zone, in one transaction unless the plan
   is staged.
3. The scratch is read back and compared with the declarations by the ordinary
   differ. A statement the engine rejects, or a structural difference, refuses
   the plan: no file is written, and the message names the statement or the
   difference. A difference that is only how the engine spells a check, a
   default, an index predicate or a module body is sealed in the plan's
   `rehearsal` record and printed with the form the engine stored.

The scratch is the entry's, acquired through the resolver's layers: separation
from the target, the layout the account decides (a fresh database, or the
supplied database after the resolver's owned cleanup, found empty again),
externals staged and compared with the target, and owned cleanup. A `docker`
entry is one container for the resolver and the rehearsal together. The
rehearsal needs no fingerprint key and reaches no compatibility verdict: it
validates syntax and convergence on the scratch's build, never that build's
behaviour.

**Roles.** A role is a cluster object, so what its name means depends on whose
cluster the scratch is. One naming for each placement (#2432):

- **On the target's own cluster** (the confined account of §9.3.2) the roles are
  the target's, they are there, and the planner has refused any it lacks. The
  rehearsal uses their real names, makes and records nothing, and does not ask
  the account for `CREATEROLE`, which that layout forbids it. The grants,
  default privileges and policies are in the scratch database, so emptying it
  takes them.
- **In a container**, a cluster of the run's own, the real names are made,
  but only those the cluster lacks: the bootstrap superuser, the engine's `pg_*`
  roles and a role the externals file made are not the run's. What the run makes
  goes with the container.
- **On any other cluster** (a run-owned scratch on a server, or an account on
  another cluster) other runs and other tenants' roles live there, so the
  target's names are never used: each role the plan, the base it builds or the
  declarations name is mapped to a role the run creates
  (`pbps_rehearsal_<n>_<token>`, `NOLOGIN`, no attribute; the engine's own
  `pg_*` roles keep their names). The scratch account needs `CREATEROLE` there.

One lowering and one comparison serve all three, with the names the placement
gives: the plan's role, grant and row-security policy changes are lowered again
from the model, run, and compared with the declarations under the same names
like every other change; nothing is rewritten in text. A name inside a policy's
`USING` is an expression and runs as written, which cannot fail a valid plan: a
table with policies cannot declare rows, so nothing is read back through a
policy. A role the plan names and the target no longer has is refused before a
scratch is started, in the planner's words. The mapped roles are recorded before
they are made, in what the release drops and, in a supplied database, in the
run's claim (§9.3.2), so the release, or the next run that finds the run gone,
drops them; a role that cannot be dropped is named.

It is on by default. `rehearse: false` under an environment and
`plan --no-rehearse` turn it off, and the plan is sealed `off`, never as
rehearsed. With no entry selected the plan carries no record. `apply` only
displays the record and never acquires a scratch.

#### Changes that rebuild the table (SQLite, DEC-2950.33)

SQLite has no statement for a column's type or default, for a key, or for some
column additions and constraint drops. `plan --db` (or `--env`) writes them as
one `rebuild table` step per table: every row is copied into the table as it is
declared, and the changes the step performs are listed under it as its parts,
each with its own risk classes, beside the step's `table-rebuild`. A rebuild
keeps the table's name and columns. A retype that moves no value needs no
rebuild; see the next section.

The copy converts values by SQLite's type affinity and checks none, which the
plan line says. A change of length alone moves no value, since SQLite enforces
none.

A column is the table's rowid when it alone is the primary key and its type is
`integer`, so a retype, a respelling such as `integer(5)` to `integer`, or a
change of the key alone can make it one. Each replaces every row's rowid with
the column's value and refuses a row where that is NULL or no integer, so it is
gated as `narrowing` on the rebuild and by `change.narrowing-on-data`, and the
rebuild's line says so (DEC-2950.35). A column that stops being the rowid keeps
its values, and it no longer numbers a new row, which the line says too. The
rows keep their rowids as well, unless another column becomes the rowid: where
the key moves from one `integer` column to another, each row's rowid becomes the
new key's value.

The plan is refused by name, and no plan file is written:

- offline: a rebuild is made of what only the database holds. The identities
  the run resolved are written all the same, and the plan against the database
  reads them;
- where the table's primary key changes and a foreign key of another table
  names the table without naming a column, which would move with the key
  (DEC-2950.43);
- where the plan would change which of two child tables of one parent is the
  newer, which decides what SQLite does first on a delete or an update of the
  parent (DEC-3291.3, DEC-2950.43). A foreign key in or out is no other reason:
  SQLite finds a key by the parent's column names when it is used, so a table
  with keys is rebuilt as any other, and the check before the commit says whether
  every key still finds its parent;
- for an index no declaration holds, or anything else in a table's stored text
  that a rebuild would not write back. A trigger of the table is written again
  from the text the database stores, listed in the plan's line and judged, as
  every object is, by the check before the commit, and a table renamed in the
  same plan that holds one is refused (DEC-2950.44);
- for a table with more rows than the cap on the step, 1,000,000;
- where the plan also adds or drops a column SQLite has no statement for: a
  rebuild is planned only where the table keeps every standing column
  (DEC-2950.42). A renamed column is no such change: the engine's own rename runs
  first and the rebuild writes the table under the new name, as for a renamed
  table; a table that holds a trigger the rebuild writes again is refused by the
  facts where one of its columns is renamed (DEC-3544.9). A column `ADD COLUMN` takes is added
  by the same plan, and a column `DROP COLUMN` takes is dropped by it, each as a
  part of the rebuild (DEC-3544.1, DEC-3544.2); so is one dropped and added again
  under its own name (DEC-3544.3). A table renamed beside the rebuild is renamed
  by the engine's own statement first, and rebuilt under its new name
  (DEC-3544.4). Offline too. A column named `rowid`, `_rowid_` or `oid` is
  added or dropped by no plan: SQLite refuses the statement on a table that has a rowid,
  and the refusal says so and says what a rebuild would do to the table's checks, index
  predicates, views and triggers that spell the name (DEC-3544.10). A `NOT NULL` column with no default is written by the rebuild
  itself, and the copy refuses a table that has rows (DEC-3544.5). So is a
  column with a default `ADD COLUMN` refuses (`CURRENT_TIMESTAMP`, `CURRENT_DATE`,
  `CURRENT_TIME`, or an expression such as `(1+1)`): the rows that exist hold NULL
  in it where it may hold NULL, and the default where it may not; the plan's
  line says which, as the emitter decides it (DEC-3544.6, DEC-3544.8);
- for a column dropped and added again under its own name beside a rebuild,
  where no order of the engine's statements makes it: what the rebuild takes
  away holds the old column, or the new one needs the rebuild to be written. (A
  table whose every column goes runs while the plan adds a column in place under
  another name than the one dropped last.) This refusal is made where the rebuild
  is written, so by a plan computed against the database (an offline plan
  says only that a rebuild cannot be planned offline). It names the column,
  states which of them it is, and names no other sequence of plans
  (DEC-3544.3).

A drop leaves what two plans leave, the drop first and the rebuild after, with
the engine's own refusals: the rebuild begins with `ALTER TABLE .. DROP COLUMN`,
or, where a key, a unique constraint, a check or an index the rebuild takes away
holds the column, ends with it, on the rebuilt table (DEC-3544.2).

A trigger on a table the plan only changes in place refuses nothing.

#### Retypes written into the stored text (SQLite, DEC-3485.1)

A retype that leaves every stored value as it is, such as `varchar(10)` to
`text` or `int` to `bigint`, is planned as one `edit the stored types` step for
the table: the type words of the column in the table's stored `CREATE TABLE` are
replaced, and every other byte, comments included, stays. No row is written and
the table is never dropped, so its rows, rowids, indexes, triggers and the
foreign keys into it stand, and the row cap does not apply. The step is classed
`schema-text`, and no `narrowing`.

A column's retype is written this way only where:

- the old and new types have the same affinity;
- the table is not `STRICT`, and the column is not generated (the model holds
  neither, so a plan against the database refuses such a table before this);
- the column is not the sole primary key with `integer` on either side;
- the stored type is bare words with at most an argument list, with no comment
  among them, that reads as the planned old type, and the edited text reads as
  the same table but for that type.

It is written only where the whole plan holds no rebuild and no rename of a
table or column, every retype of every retyped table can be written, and no
standing column or constraint of those tables is otherwise changed: columns
`ADD COLUMN` takes, indexes, rows, comments and deprecation marks may stand
beside it. Such a column is added after the edit, which is made against the
stored text the plan read (DEC-3544.1). Otherwise every change is planned as
before. A table a foreign key holds from a rebuild, beside another
table that needs one, is refused, and the refusal says the retype alone needs
no rebuild.

`apply` runs the edits that stand together in the plan as one edit inside the
plan's transaction; a `depends_on` line that puts another change between two
of them makes two such edits. A line that puts an edit after an index over a
column that edit retypes is refused, naming the line. An edit turns SQLite's
`writable_schema` switch on, updates the rows of `sqlite_schema` of every
table edited where each text is still the one the plan read, turns the switch
off, then makes and drops a view named `__pbps_schema_cookie`, which is what
has every other connection read the schema again. Before committing it reads
back each table's text and columns' types and runs `PRAGMA quick_check` on the
table, which reads every row, so the time grows with the tables. A failure
rolls all of it back, and however the transaction is left, it is ended and the
switch turned off, or the connection is closed. A database that already holds a
table, view or index named `__pbps_schema_cookie`, a connection that does not
let the switch be turned on, and a stored text other than the planned one are
refused. A staged plan and `plan --sql` cannot carry the step.

#### The connected rehearsal (SQLite)

On SQLite, `plan --db/--env` rehearses by default in process with no resolver
entry to configure (DEC-2950.16, DEC-2950.20): it copies the target file's pages
into an in-memory SQLite database (bounded in size), runs the plan's statements
on the copy, compares the resulting schema with the declarations, and checks
that views, column defaults, triggers and foreign keys still resolve. Because
the copy holds the live pages, data-dependent constraint checks and guarded drop
requirements are exercised during planning too. A passing run seals an
in-process rehearsal record carrying the SQLite library version (shown by
`explain --format json`); `rehearse: false` and `plan --no-rehearse` turn it off
and seal `off`. Server-only planning options (`--resolve-with`, `resolve_with:`,
`--dev`, `--assert`) are refused by name on SQLite.

`apply` takes its own check whatever the plan holds, rehearsed or not
(DEC-3587.1): the objects that resolved before the plan are compared with those
that resolve after its last statement, inside its transaction, and a plan that
leaves a write that no longer compiles is refused and rolled back with the
engine's words. `plan --no-rehearse` therefore leaves the plan checked at apply.
That check asks with `query_only`, which sees a write and not each trigger of
it: where a write already failed before the plan, a second broken trigger of the
same write is told by the rehearsal and not at apply (DEC-3347.1's read-only
limit).

It asks each view that resolves a second time with double-quoted strings off, so that a
quoted name the plan drops (which the engine would otherwise read as a string) is
refused as the unquoted spelling is; a view that fails that question before the
plan and after it is not the plan's and is not noted (DEC-3187.1).

The check at apply asks what compiles and evaluates nothing (no row of any
table, no default, no view): an orphan
row is the engine's to refuse at the statement or the commit while foreign keys
are enforced, and only a table rebuild, which runs with them off, is asked for
orphans. A rehearsal's refusal of what the plan does on the copy therefore
offers no switch; the one for a copy that cannot be made stays.

What it does not reproduce, stated rather than implied:

- **Rows and data-dependent failures.** The scratch holds the managed schema
  and the declared rows only, so a CHECK or UNIQUE added over rows the
  declarations do not list, or a conversion of existing data, is not tried
  (#1165's fixtures are that territory).
- **Authorization, on a cluster others use without `CREATEROLE`.** Only an
  account on another cluster that cannot make the run's roles: the plan's role,
  grant and row-security policy changes are neither run nor compared, because a
  grant or a policy naming a role the scratch lacks would fail a plan for a reason
  that says nothing about it. The record says `not_rehearsed`, with the reason,
  and `plan` (human and JSON), `explain` and `apply` print it beside the rest, so
  a rehearsal that left a class out is never read as a full one. A project that
  names no role has nothing to leave out. The confined account on the target's own
  cluster is not in this case.
- **A role name inside an expression.** On a cluster others use, a policy's
  `USING` that compares with a role's name as a literal runs with the literal as
  written, not as mapped.
- **The engine's edition and build.** As above, a scratch validates syntax and
  convergence; it is not qualified against the target.
- **Declarations the resolver's externals fill cannot answer for.** A fill that
  reads managed relations is refused with the switch named. A declared type is
  not among them: it is created with the base and compared, and the fill never
  sees it (DEC-2407.1).

A target changed after planning is caught by the checksum at apply, as before.

Three stances govern this preview rehearsal:

- **Always optional for previews.** The air-gap promise of 9.1 stands: with no
  Docker the preview degrades to lightweight normalization and says so.
- **A dev-database-verified plan is still a preview.** Applyable plans come
  only from `plan --db` against the target (7.3); the two-layer review model
  does not move.
- **Edition honesty.** The container runs Developer edition (the Enterprise
  feature set) while production may be Standard, so the dev database validates
  syntax and convergence, not edition capabilities — and the tool says so
  rather than pretending otherwise (see [ADR-0003](ADR-0003-execution-strategy.md)
  on edition-dependent risk).


#### The connected rehearsal (SQL Server)

A connected SQL Server plan is rehearsed the same way, with the same switch,
record, refusals and `apply` behaviour (#2379, DEC-2379.3). Three things differ.

1. **The base is built as the resolver builds the declarations.** The target's
   current managed model is created on the scratch through the engine's creation
   trials (§9.3.2, DEC-2143.9), not in the plan's statement order. A table
   default, check or computed column that calls a function the target also holds
   has no order the plain bootstrap can write (the table is created first and
   the engine refuses it, error 342), and the trials find one. What the
   namespace does not carry, the roles, their grants, the row-security policies
   and the declared rows, is created after it by the ordinary differ and
   scheduler. A target whose declarations the planner cannot form from nothing
   (a computed column calling a function created in the same plan, for
   example) is refused as for the resolver, naming the switch.
2. **The scratch session is the deployer the scratch reproduces,** as an apply's
   is, so a statement the target's deployer may not run fails here too. The
   scratch is read back on a second connection bounded to the scratch database,
   which may see what the deployer cannot.
3. **No principal is mapped or made on the instance.** Roles and users are
   database-scoped on SQL Server, so the scratch database holds the target's own
   role names whatever instance it is on, and dropping it takes them
   (measured on 17.0: a login that may only create databases makes the same
   names in two databases at once, and the instance's server principals are the
   same before and after). pbps declares roles and the grants to them; users and
   logins stay with the environment (ADR-0005) and no statement it writes names
   one, so a rehearsal never creates, alters or names a login. A plan that did
   name a principal the declarations do not hold is not rehearsed for
   authorization, and the record says why. A user `FOR LOGIN` and one `WITHOUT
   LOGIN` carry the same permissions, ownership and memberships in the database
   (measured), which is why the resolver reproduces the deployer's users without
   logins. No planned grant is replayed before the base is created: the plan's
   own statements make every change, grants included, so a plan that changes a
   role's identity, which the resolver's authorization cannot project, is still
   one the rehearsal runs.

The rehearsal reads no key anyone configured: the captures it reuses fingerprint
what they read, and it compares in memory and seals nothing, so it uses a key of
its own that lives for the run.
#### The in-process rehearsal (SQLite, #2950, DEC-2950.16)

SQLite is a library and not a server, so its rehearsal needs no entry, no
container and nothing to vouch for. The scratch is a copy of the database's own
pages, made in memory in the running process on the linked library, schema and
rows alike: a function, collation or virtual-table module the library lacks cannot
be replayed from text and is copied all the same, and the engine itself refuses
what depends on the rows (a `CHECK` a row violates, a `NOT NULL` over a NULL, a
unique index over duplicates), naming the statement. The plan's statements then
run as an apply runs them, in one `BEGIN IMMEDIATE` transaction, the scratch is
read back and compared with the declarations by the ordinary differ, and a view
the plan leaves naming what is gone, a trigger that no longer compiles, a column
default that calls a function that does not exist and a foreign key to a column
that is no key are refused too,
because SQLite accepts them when they are declared and fails only when they are
used. What failed in the same words before the plan ran is the file's own and not
the plan's. A plan whose statements rewrite the stored text of a managed view or
trigger that it does not write is refused as well, since apply's read-back would
refuse it (DEC-3165.1), and so is one whose statements rewrite a kept check or
filtered-index predicate of a table that it names without writing the part, such as
a double-quoted word that no column binds, which the engine stores again in single
quotes on any rename or drop of a column of the table (DEC-3323.1).

A copy is limited to 512 MiB. A larger database, one that grows past the limit
while it is copied, and one that stays busy for the whole wait are refused, and the
refusal names `--no-rehearse` as the way out; the plan is then recorded as not
rehearsed. The database itself is not changed: no setting, no wait, no transaction
and no byte of the file. The copy holds the ledger as the file does and nothing
reads it. The rehearsal runs on the bundled library, so it shows that this library
takes the statements and not that an older one the project's floor allows would
(the floor note of 7.5).

#### 9.3.2 Engine-assisted planning (PostgreSQL planning and apply delivered)

Delivered for PostgreSQL (#1514–#1517, #616): `plan` publishes the resolver's
sealed plan, `explain` shows its evidence offline, and `apply --plan` applies
it in one transaction under the guard in §7.6. A staged resolved plan is
refused until #620. SQL Server resolution is refused by name until #619 and
#620.

The new **resolver** answers a different question from preview rehearsal:
whether desired declarations bind differently from the objects already on the
target. [ADR-0016](ADR-0016-engine-assisted-planning.md) records the rationale,
evidence contract, implementation boundaries and acceptance tests.

**The resolver and its two kinds of scratch (#1528, DEC-1528.1, DEC-1672.1,
DEC-1636.1; a server entry implemented by #1672, a Docker entry by #1674,
DEC-1674.1).**

- **The resolver** is what selecting a resolver gives, of either kind: a
  `kind: docker` entry, a scratch server pbps starts for the run (#1674), or
  a `kind: server` entry, one the operator supplies (#1672). It is the only
  resolver. #1636 makes its build/dispatch portable; live qualification for
  each engine/build, scratch kind and platform is recorded separately in the
  [acceptance matrix](RESOLVER-ACCEPTANCE.md). A compiled resolver or a
  portable offline reader does not qualify planning or resolved apply.
  - pbps does not enforce its scratch's isolation, log handling or channels,
    and observes no process on it. The operator vouches for them. The
    evidence records the entry that ran, the scratch's kind and its
    layout, and `explain` prints them from the plan alone (#1517):
    `resolver: ci (server scratch, supplied)`, or `resolver: local (docker
    scratch, run-owned); image postgres:18, as configured, not verified`.
  - **A Docker scratch** (DEC-1674.1) is a PostgreSQL server pbps starts from
    the entry's `image` for one run, through whatever `docker` command the
    runner has: Docker, rootless Docker, or Podman's compatible command or
    socket (`DOCKER_HOST`). pbps enforces nothing about its isolation.
    - Its port is published on loopback only, and its superuser password is
      generated for the run. So the run is the run-owned layout (below), and
      every check below still runs, although the container is a separate
      cluster by construction.
    - The container is stopped and removed with its volumes when the run
      ends, whether it answered or refused. If removal cannot be confirmed,
      the run fails naming the container, as for any cleanup.
    - The target is bound by its `system_identifier` (below) before the
      container is started, so a target connection that reaches another
      cluster starts nothing.
    - The evidence records the image reference as configured. No digest is
      claimed: the content behind a tag can change, and pbps verifies none.
    - A container an earlier version left, or one a sweep refuses to judge
      (no run token, or another tool's name), is removed by hand:
      `docker ps -a --filter name=pbps-scratch-` lists them, and, once nothing
      is using one, `docker rm -f -v <name>` removes it with its volumes.
  - Before it writes anything on scratch, it establishes where scratch sits
    and what the scratch account may do (#1667, DEC-1672.1).
    - **Scratch is never the target.** The engines decide this, not the two
      connection strings, which can spell one server two ways.
      - The cluster's `system_identifier` decides first (DEC-1685.1). The
        planning read records the target's. The resolver's own target
        connection must report the same one, because one name can reach
        several clusters. A scratch reporting it is on the target's cluster,
        a standby included. An unreadable identifier refuses, naming the
        `pg_control_system()` grant. The planning connection itself is
        assumed to stay on one cluster (DEC-1720.1).
      - Each session marks itself with a run-generated `application_name`.
      - A target mark that the scratch session finds in `pg_stat_activity`
        is a backend of the scratch's own cluster. Both sessions hold a
        transaction across the check, so a pooler cannot swap their backends.
        The run then keeps the scratch backend it checked and refuses a
        connection that moves to another, such as one through transaction
        pooling; the cleanup runs only on that backend.
      - The scratch session must find its own mark, or the check could not
        be made and the run refuses.
      - Scratch in the target's own database refuses.
      - The credential variable differs from the target's, and there is no
        fallback to target credentials.
    - **On the target's cluster, the scratch account is confined.** Neither
      it nor any role it can `SET ROLE` to has `SUPERUSER`, `CREATEROLE`,
      `CREATEDB` or `REPLICATION`. It neither inherits nor can become a
      predefined role whose privileges act outside the database, such as
      `pg_execute_server_program`. Nor does it hold authority over another
      shared object: another database or tablespace it owns, `ADMIN OPTION`
      on a role, a grant option, `ALTER SYSTEM` on a parameter. It can use
      no other login role, and is not the target's login, whose sessions it
      could signal. An unconfined account there refuses, naming what to
      remove.
    - **A rehearsal on the target's own cluster uses the target's real role
      names** (§9.3.1), and so has two costs, which are accepted. While the run
      lives, or after a kill until the next run cleans up, an operator's `DROP
      ROLE` of a real role the plan grants fails, because the scratch
      database's grants and policies depend on it (`role "x" cannot be dropped
      because some objects depend on it`). And a real LOGIN role can `CONNECT` to
      the scratch database, which PUBLIC may unless the operator revoked it and
      which the run does not revoke, and read what it was granted there: only the
      declared schema and rows.
    - **The account decides the layout.**
      - **Run-owned.** A login that is itself a superuser, on another
        cluster, gets:
        - a run-owned login, and a database cloned from `template0` with the
          target's encoding and locale;
        - the deployer's authorization reproduced in that database;
        - a compile as the reproduced deployer.

        All of it is dropped afterwards.
      - **Supplied.** Any other account compiles as itself in the database
        its connection names, which it must own. Nothing outside that
        database may be within `DROP OWNED`'s reach: no shared dependency on
        the login other than an ownership, such as a privilege on another
        database or a membership the login granted. The deployer's role and
        database defaults become session settings, and `DROP OWNED` empties
        the database afterwards, whether the run answered or refused. What
        another role owns survives it, so the run then reads the database
        again and fails, naming what remains; so does a change to the
        login's own defaults. A schema the deployer cannot use after the
        plan's grants is one the login gives up its usage of; for initdb's
        `public` that usage is granted back at release. A usage it cannot
        give up, such as one `pg_read_all_data` grants, refuses the run,
        named.
      - **The scratch database has a standard state** (DEC-1708.1): what
        `CREATE DATABASE ... TEMPLATE template0` makes, unless the resolver
        entry declares otherwise under `standard:` (below). It covers
        initdb's `public`, keyed by its OID (name, owner, ACL, comment), and
        the database's connection limit, template flag, comment and
        settings, for every role and for the login. The run puts the
        database into it at the start, which repairs what an interrupted
        run left, and back into it at release, re-reading it both times; a
        difference it cannot put back refuses the run, or fails the
        release, named. The database's own ACL is kept as the run found it
        instead. The run-owned database gets the same declared state.
    - **A killed run's leftovers are recovered** (PostgreSQL;
      DEC-2410.1). A run that ends removes what it made; one that is killed
      cannot, and used to leave it for good. Every run has a token, carried
      by the session it keeps open for the whole run (`application_name`
      `pbps-<token>`, from the first packet) and by the name of everything
      it creates: `pbps_run_<token>` (the login), `pbps_scratch_<token>`,
      `pbps_role_<n>_<token>` and the roles a connected rehearsal maps a
      plan's roles to, `pbps_rehearsal_<n>_<token>` (§9.3.1, #2379). Before it
      writes anything on scratch, every
      later run lists the leftovers of other tokens, and removes a token's
      only when that token has no session on the server, which every role
      can read and which is cluster-wide. A token it cannot prove gone
      stays. The run-owned login is the record: made first, dropped last,
      and a database or role whose token has no login is not a run's and is
      never touched. A supplied run records itself in the first object it
      creates, the schema `pbps_claim`, whose comment holds the token and the
      state its release restores; creating it settles which of two runs that
      start together has the database. A claim whose run is gone is cleaned
      as a release cleans; a claim whose run is alive refuses the new run,
      naming it; a non-empty database with no claim is never touched. A run
      holds an advisory lock in that database from before it reads the claim
      until its own is made, so two runs never clean one dead claim at once,
      and a release removes the claim as its last step. The claim's
      account defaults move with an allowed externals file's changes to them,
      in that file's transaction. The roles a rehearsal maps a plan's roles to belong to
      the cluster, not to the database, so on a cluster others use the claim also
      names them, before they are made, and the release and the run that finds
      the claim dead drop them after the database is emptied.
      - A leftover that cannot be removed does not stop the run. It is a
        warning (a finding, `scratch.leftover`, in `--format json`) naming
        the resource, why, and the statement that removes it. A database
        the server still shows a session on is kept, because the removal
        never forces: the next run removes it.
      - Death is noticed at once for an idle session; a vanished host's
        within about a minute (`tcp_keepalives_idle 30`, `interval 10`,
        `count 3`), and a client killed inside a long statement within
        `client_connection_check_interval` (10 s). Where the engine rejects
        that interval as unsupported on its platform (PostgreSQL on
        Windows), the run goes on without it: a client killed inside a long
        statement is then noticed when the statement ends, while the
        `tcp_keepalives_*` settings, which stay mandatory, still apply
        (DEC-2777.1; the interval is set in a PL/pgSQL block, so the scratch
        account needs `USAGE` on that language). Until then the run reads as
        alive, which only keeps its resources.
      - **SQL Server** recovers the same way, with its own pieces
        (DEC-2410.2). The proof is the `##pbps_<token>` marker table the
        run's session keeps (visible to a login with no privilege, gone with
        its session or an instance restart). The run-owned login
        `pbps_run_<token>`, the databases `pbps_scratch_<token>` and
        `pbps_reference_<token>` and the sandbox user
        `pbps_sandbox_<token>` carry the token. A companion database must
        carry the dependency's own name, so the run's scratch database
        records it in a database property before it is created and marks the
        companion with the run once it is; a database of that name the run
        did not mark is kept, with the run's login, since nothing says whose
        it is. A run removes a dead run's companions, reference database,
        scratch database and login, in that order, and the first failure
        keeps the rest. A database or login another login owns is named with
        the `DROP` that removes it. A supplied database is cleaned through the
        dead run's sandbox user, as a release cleans it, and refused while
        that run is alive. Runs on one supplied database are serialised by an
        application lock held from before the first read of what a dead run
        left until the run's own sandbox user exists, so that two runs never
        clean the same dead sandbox, and one that cannot get it in 30 s
        refuses naming it.
      - **`kind: docker`** is recovered the same way (DEC-2410.3). The
        container is named `pbps-scratch-<token>` and labelled with the token
        and its engine, and the run keeps one session in its server, named by
        the token (the reads above), until the container is removed. Before it
        starts a container, every run lists the containers labelled as scratch
        and removes one that is provably its run's leavings with `docker rm
        --force --volumes`: one that has exited, one whose keeper connected and
        is gone, and one that is running, answers, and never had a keeper once
        it is older than the readiness deadline and two minutes (the run's own
        deadline for the server to come up has then passed twice over). Age is
        read on the container's clock, which the daemon's host shares. A
        container this run cannot read the server of is not judged and is
        named with the command that removes it; one without the token label, or
        named otherwise, is not this tool's and is never touched.
    - **Scratch is empty.** The database the run compiles in holds nothing
      initdb did not create: no object at or above `FirstNormalObjectId`,
      subscriptions included, and no large object, whose OID may be
      chosen. This is checked before the run's first write there, the
      externals file's included. In the supplied layout every write,
      the cleanup included, goes through the connection the checks were
      made on. The database itself is read, not a template, so an object a
      template added is found whichever template it was cloned from. A
      change a superuser made to an object initdb created, such as a
      `pg_catalog` function, is not: that is part of what the operator
      vouches for.
  - The shared compatibility qualification (#610, #611) still runs, as for
    every resolver environment, under rule `pg-reported-scope-v3`
    (`mssql-reported-scope-v3` on SQL Server). The identifier changes whenever
    the set of facts it compares does, and evidence sealed under another
    identifier is refused by name (DEC-2012.1). An incompatible or unreadable
    compared fact refuses (DEC-3437.1):

    | | PostgreSQL | SQL Server |
    |---|---|---|
    | Version | the major; 16 to 18 are measured | the product major; 17 is measured, and hosted families are refused |
    | Compared | encoding, collation and locale names, locale provider, ICU rules, extensions and their versions, effective settings no pin covers, visibility | server and database collation, compatibility level, containment, ANSI options, session settings, visibility |
    | Named as a limitation, not compared | the build string, the default collation's actual version, the preload settings and `dynamic_library_path` | the build within the major (version, level, update), the host platform, an edition difference |

    An unmeasured major is unknown and refuses. The preload settings are not
    reproduced on the scratch either. A supplied database in another encoding
    refuses here, because the encoding decides how a name is cut to the
    identifier limit, so such a scratch would answer for another database.
  - Executable identity is not measured, because no process is observed.
    Two builds that report the same facts are taken to bind alike, and
    that is part of what the operator vouches for (#1657).
- **The measured profiles** (`linux-amd64-v1`, `linux-dedicated-v1`,
  `linux-dedicated-pg16-v1`), which enforced containment, observed the
  engines' processes and compared their executables, were removed (#1636,
  DEC-1636.1). A `--resolve-with` value that names one no entry declares is
  an unknown resolver, an entry's `profile` field is an unknown field
  (#3406), and a saved plan whose evidence records one no longer reads.

- Plain `plan`, `plan --check` and offline `explain` keep their no-target,
  no-resolver paths. Offline binding uncertainty is reported as unverified,
  not as successful validation; it does not add a resolver requirement to
  `--check` or change its intent-check contract.
- Connected planning keeps a lightweight path where typed changes and catalog
  facts determine the answer. For a covered creation-time binding question it
  distinguishes **proven unaffected**, **proven to require rebuilding**, and
  **requires resolution**. A name match or changed candidate set alone is not
  proof of a changed binding. Conservative extra resolver requests are an
  accepted boundary; implementing PostgreSQL's SQL semantics in the scanner
  to eliminate them is not the design. The questions are the default,
  generated, CHECK, expression-index and module surfaces the target holds and
  the plan keeps. An exclusion constraint's index is one of the index surfaces
  where a key is an expression or it has a predicate (DEC-3154.1). One the plan
  recreates from its declaration is proven to rebuild. The rest are proven
  unaffected when the plan changes nothing a name lookup could reach — no
  relation, column, relation-namespace index name, module or schema grant
  arrives, leaves or changes type. ADR-0013's candidate rebuild of an unchanged
  module is such a question, not its answer (DEC-1515.1). When the plan does
  change such a name, a surface is still proven unaffected where the engine
  supplies the dependencies it recorded at
  creation and they show that the surface reads nothing the plan touches and
  could not find an arriving name instead (PostgreSQL, DEC-2987.1); every
  surface not so proven requires resolution. The plan's report gives the two
  proofs apart.
- **A routine body the engine does not bind at creation is not checked.** A
  procedural or string-bodied routine has no creation-time binding, so neither
  the assessment nor a resolver has anything of its body to compare. Its
  header (parameter and return types, parameter defaults) is checked like any
  other surface, and may be proven unaffected or need the resolver like one.
  Whatever that answer, a plan that moves names says in its report how many
  kept bodies were not checked, where the engine's dependency facts were
  read; what a body finds when it runs is left to the routine's own tests.
- **A connected plan's candidate rebuilds are narrowed by the same proof.**
  ADR-0013 rebuilds an unchanged module whose text mentions an arriving name.
  Where the engine supplies its recorded dependencies, a connected plan leaves
  out the rebuild of a module they prove unaffected, with or without a
  resolver selected (DEC-2987.5). A routine whose body the engine did not
  bind is never left out, nor is anything when the facts cannot be read; an
  offline plan has only the text and keeps every candidate.
- A **selected** resolver that the plan requires but that is unavailable,
  incompatible or inconclusive prevents writing either deployable plan or SQL
  output. Diagnostics name the object, uncertainty and remedy. With no
  resolver selected, nothing is refused for want of one: ADR-0013's candidate
  rebuild and the unmanaged-dependent gate keep deciding, and the report never
  presents that as resolver verification (DEC-1515.1). Neither risk approval nor warning suppression can
  waive required resolution. Explicit qualification is a possible declaration
  repair, not an unconditional bypass; it does not disambiguate every overload.
  `depends_on` supplies dependency/order intent, not the engine's binding choice.
- Resolver selection is explicit, through `--resolve-with` or project/environment
  configuration. A configured resolver runs only when needed, without a prompt.
  `--dev` remains preview-only and incompatible with a target; it is not an alias
  for this new option. `--resolve-with` requires a target-aware plan and cannot
  turn `--check` or a snapshot preview into a connected operation.

A separate **advisory domain-code goal** (DEC-2309.1) runs when a selected
resolver meets a target-aware plan creating or altering a declared domain with
a CHECK or DEFAULT. It creates declared types only, enums included, in the
emitter's dependency order and with its own CREATE statements and annotations,
then reads each domain's bound input path without executing its expressions.
It shares scratch separation, layout, authorization, externals and release;
it seals nothing, reads no project key and makes no target publication recheck.
It leaves `--staged` available. A refusal names the type, CHECK or DEFAULT and
routine, and writes no plan. A missing managed function is identified as such;
a missing extension type is refused with the engine error. Other compile
failures, an unreachable scratch or incompatible facts leave the warning
`plan.domain-vet-unavailable`, and the plan is produced. Projects can raise it:

```yaml
policies:
  rules:
    plan.domain-vet-unavailable: error
```

This differs deliberately from mandatory binding resolution: apply still vets
every declared type in its own transaction. The advisory goal never starts for
an enum-only plan, code-free domains, offline planning, `plan --check`, `--dev`
or `explain`. Binding resolution and connected rehearsal remain independent
uses of the selected entry; an unavailable advisory scratch is not retried for
rehearsal. Turning rehearsal off does not turn off the domain vet.

Selection (#606), lazy acquisition (#1515) and publication (#1516) are
implemented. A plan that needs the selected resolver runs it, and publishes
its plan after a fresh recheck of the target. Existing connected planning
checks apply to that plan as to any other:

```bash
pbps plan --env prod --resolve-with pg_local \
  --out plan.json --sql plan.sql
```

The profile name refers to an explicitly configured source, not a verified
runtime. CLI selection overrides the selected environment's `resolve_with`,
which overrides the project default. Profiles and their acquisition policies
are data only; selection reads no resolver credentials and contacts no engine
or registry. A plan the lightweight assessment answers in full opens nothing
the resolver owns — no fingerprint key, Docker socket or scratch connection —
and its connected summary reports `resolver_selection` with status
`not_acquired` and `resolver_assessment` with `need: not_needed`, outside the
saved plan and its checksum. (The connected rehearsal of 9.3.1 is a separate
use of the same entry, on by default; `--no-rehearse` leaves a
plan that needs no resolver opening nothing at all.) A plan that requires the
resolver reads the key
first, then runs it, and publishes its answer (DEC-1516.1):
1. **The run ends.** Its scratch is released before anything else.
2. **The ordinary checks run on the resolver's plan**, every connected pass
   an ordinary plan goes through. A pass that adds or moves changes, such as
   rebuilding a dependent view or ordering role drops, runs here, before
   sealing. A pass may not remove a change the resolver ordered or undo
   one of its order edges; that would be a defect in pbps, and the plan is
   refused rather than sealed. A refusal writes nothing.
3. **The target is rechecked** on a new session. It must report the cluster
   identity the planning read recorded (DEC-1685.1). Its reported facts and
   its deployer's authorization are read again and must equal the run's
   opening read. The run's capture, including the objects the externals file
   staged, is taken again and must equal it. A difference refuses as
   `resolver.recheck`, naming what changed; an unreadable read is
   `unanswerable`.
4. **The plan is sealed** in the order step 2 left. The evidence carries
   the target's `system_identifier`, keyed under the project key, never in
   clear, and every limitation the compatibility rule accepted, by name.
5. **The files are written** through the one emitter, both rendered first
   and the SQL written before the plan, so a failed write never leaves a
   new plan beside an old script.

The connected summary reports `resolver_assessment` with `need: resolved`.
`--staged` is refused for such a plan before the resolver runs: its evidence
describes one transaction. Selection does not replace or waive any existing
planning check.

`pbps.yml` declares Docker or server resolvers, both the one resolver. `kind`
is required: nothing selects one for the user.
- **A Docker entry is the default to reach for** (DEC-1674.1). Its scratch is
  started and removed for each run, so there is nothing to keep clean.
- **A server entry is for special needs:** a managed target whose
  extensions or build no community image matches; a CI without a container
  runtime; an engine with no Linux image to run (#620).
- An entry has no `profile` field (#1654). One that names a profile is
  refused as an unknown field, like any key the entry does not take (#3406).
- An entry's optional `externals` names the externals file (below; #1673;
  `baseline` until #2007, a word the ledger's `pbps baseline` also uses, and
  now an unknown field).
- An entry's optional `outside_writes` decides what an externals file may change
  outside the scratch database (below): `refuse`, the default, or `allow`.

```yaml
resolve_with: pg_local
resolvers:
  pg_local:
    kind: docker
    image: postgres:18
    pull: never
    externals: db/externals.sql       # optional; relative to the project root
  internal:
    kind: docker
    image: registry.example:5000/team/pg:approved
    pull: if_missing
  scratch:
    kind: server
    url_env: PBPS_SCRATCH_DB
    externals: db/externals.sql       # optional; relative to the project root
    standard:                       # optional; omitted = template0's state
      settings:                     # ALTER DATABASE <scratch> SET ...
        statement_timeout: 5min
      comment: pbps scratch, do not use
      connection_limit: 10          # -1 (no limit) or at least 1
      public:
        comment: scratch public schema
        grants:                     # granted by public's owner
          - { to: ci_reader, privileges: [USAGE] }
environments:
  prod:
    url_env: PROD_DB
    resolve_with: scratch
    fingerprint_key_env: PROD_FINGERPRINT_KEY   # or fingerprint_key_file:
```

`pull: never` is the default and requires a preloaded image: an absent one
refuses, naming the image, before anything is started. `if_missing`
authorizes acquisition of the configured source only when absent. It is not
permission for compiled code to access a network.
Build compatibility still requires qualification for every resolver
environment. A server entry names a
separate credential variable, never an inline connection string, and there
is no fallback to target credentials. The variable holds an ordinary
connection string, in either form the target's takes and with the TLS it
asks for. The account it names decides the layout (above). Its optional
`standard:` declares the scratch database's standard state (above): only
the database's settings, comment and connection limit, and `public`'s
comment and grants, each an override of what `template0` makes. An unknown
key is refused. A declared setting is operational, such as a timeout: the
settings that decide the answer are the target deployer's, replayed as
session settings, which override the database's. A grant to a role that
does not exist, or a setting this server does not know, refuses the run before
its first write. So does anything else the engine refuses or stores otherwise
than declared, such as a setting the scratch account may not store on its
database or a value it cannot parse: the run tries the whole declared state in a
transaction it rolls back before writing any of it.

A missing selected profile is a named finding (exit 2) before target access or
output writes. An unused profile/default is not resolved by offline commands,
`doctor` or `apply`. Explicit `--resolve-with` on an offline/check/preview
invocation is a conflicting-flags error; configuration alone does not change
those commands' behavior. See [delivery tracking](RESOLVER-DELIVERY.md).

**Current comes from the target; desired comes from compilation.** Read the
target's actual bindings, then compile the desired namespace in isolation and
compare logical identities (catalog class, schema, name, signature and relevant
subobjects), never cross-database OIDs. Bootstrapping old declarations is not a
substitute for current bindings: it can itself choose a different dependency.
The desired namespace includes retained external prerequisites and relevant
candidate sets, not just managed objects. Missing definitions, unreadable
metadata or an environment that cannot be reproduced remain unresolved;
fabricated stubs never constitute binding evidence.

**The resolver stages objects outside the managed set from a
reviewed externals file, compared with the target (#1528).** A managed view or routine
that references anything outside the managed set otherwise fails the whole
scratch compile (#1616).

- **The externals file is a SQL file in the repository**, named by the resolver
  entry's `externals`. It is reviewed history like the declarations. An
  absolute path is refused, and so is a relative one that resolves outside
  the project root through `..` or a symlink. It runs on scratch only, never on the target.
- **It runs whole, before any managed object** (#1664, DEC-1673.1), in
  both layouts. It runs after the separation and emptiness checks and after
  the deployer's authorization is reproduced, which recreates each in-scope
  schema; an externals file that writes into one writes `CREATE SCHEMA IF NOT
  EXISTS`. It runs as the setup role: in the run-owned layout in a session
  of its own, in the supplied one on the checked connection, which `DISCARD
  ALL` then resets. It runs inside one `REPEATABLE READ` transaction pbps
  opens and commits. Transaction control in it (`BEGIN`, `COMMIT`,
  `ROLLBACK`) is refused by the engine before anything it did can commit.
  It runs on the empty path every pbps session pins, so it names its
  schemas or sets the path, as `pg_dump` output does.
  - **It runs as one script**: pbps sends the file whole and the engine
    splits it (#1769). It is one transaction, so a statement that
    cannot run in a transaction block, such as `CREATE INDEX CONCURRENTLY`,
    is refused, and a refused file leaves nothing. The file is read whole
    under the session's settings when it starts: a setting it changes, such
    as `standard_conforming_strings`, does not change how the rest is read.
  - So it can change nothing pbps staged, because nothing is staged yet. Its
    `SET`s, `search_path` included, never reach the session that compiles
    the declarations.
  - What it created is the difference between the database's objects
    before and after it. The target deployer's USAGE on a schema it
    created, an extension's own schema included, is reproduced as an
    in-scope schema's is, not left to the externals file to grant.
  - No privilege rule is needed, so any SQL may be written: an extension, a
    cast, an operator, a `DO` block.
  - **So an externals file's statements name nothing managed.** A legacy view over
    a managed table is written as a shape view (below), which names nothing.
    An object whose own shape uses a managed type, such as a column or an
    argument of a managed domain, cannot be written that early, and scratch
    needs it only in a chain (below). A statement that fails is reported
    with the engine's error, which names what failed; when what it names is
    managed, the remedy is a shape view or leaving the object out. The
    draft command writes shape views and orders by the target's
    `pg_depend`, as fill does.
- **Everything it leaves behind must be accounted for.**
  - Each object it creates is compared with the target before any binding
    question is answered. A mismatch, an object the target does not have,
    or an object it creates in the managed set refuses, and the finding names
    the object. So does an object the comparison cannot read, such as a
    conversion or a foreign table. Text search parsers, templates,
    dictionaries and configurations, with a configuration's mapping, are
    read like any other object (#1786).
  - An extension's members are each compared like an object it creates:
    an extension's version says nothing of a member altered in place, or
    one the externals file adds to an extension (#1783). A member the comparison
    cannot read refuses, naming it, as a root would.
  - It changes nothing outside the scratch database, unless the entry sets
    `outside_writes: allow`. Roles, role memberships, role and other
    databases' settings, shared comments and security labels, tablespaces,
    other databases, parameter privileges, replication origins, and any
    other shared catalog the engine lists, are read before and after it, in
    its own transaction's snapshot, so another session's writes meanwhile do
    not count. A change refuses, naming each object, and is rolled back.
    What is compared is catalog state: an effect a superuser can have
    outside catalogs and transactions (a replication slot, a server file,
    `COPY ... TO PROGRAM`) is not seen and outlives the rollback. It is the
    operator's, under the vouching for the scratch (#1824).
  - **`outside_writes: allow`** skips that comparison, on either kind
    (DEC-1674.1). What the externals file changed outside the database, a role
    for instance, is kept, and pbps does not clean it up: a Docker scratch
    drops it with the container, and on a server scratch it is the
    operator's. In the supplied layout the login's own defaults the
    externals file changed stay too: the release checks the compile's changes to
    them against what the externals file left. The release's `DROP OWNED` still
    revokes what reaches the login, a membership it granted included
    (measured on 18), while a role it created stays. The choice is the user's, never inferred from the kind. The
    evidence records it, and `explain` shows it, so a reviewer sees a plan
    whose externals file ran with `allow`. A role the target lacks is not this
    check's to find: the target-side checks catch it (#1516).
  - **Writing one.** `pbps resolver externals --db <target>` drafts one
    (below). `pg_dump --schema-only --no-owner --no-privileges`
    of the objects the managed set reads also writes an externals file that names no
    role the scratch lacks. An externals file that creates an extension only a
    superuser may create needs the run-owned layout, where it runs as the
    superuser: a Docker scratch, or a server scratch whose account is a
    superuser on another cluster.
  - The shared compatibility qualification reads scratch after the
    externals file, so a setting it changed must match the target too:
    the scratch database's own settings are its to change.
- **Everything is compared except what is listed as not compared** (#1783):
  each object's own class-specific properties, as the evidence manifest
  fingerprints them, and every part of it, however the part hangs off it
  (by its identity, a reference, or an internal or automatic dependency), a
  part of a part too. A kind of part no list names is compared, so it
  refuses when it differs instead of passing unseen. Among the parts a
  binding reads:
  - of a relation, its columns, the primary-key and unique constraints and
    indexes that a `GROUP BY` functional dependency or an `ON CONFLICT`
    inference relies on, its inheritance and partition parents, which a
    row-type coercion such as `c::ext.parent` relies on, and an identity
    column's sequence;
  - of an operator family, which operator serves each strategy and which
    routine each support number, and each of its operator classes' headers,
    which an index, an `ORDER BY` and a row comparison bind by.

  Examples:
  - a relation's kind, and its column names, types, collations and order
    (order decides `*` expansion);
  - a type's definition: a composite's attributes, an enum's labels in
    order, a domain's base type and collation;
  - a routine's header: signature, return type, argument names and modes,
    defaults, variadic, volatility;
  - an extension's version, and each of its members as itself.
- **What is not compared:**
  - a relation's other children: foreign keys, CHECKs, column defaults,
    triggers, policies, rules and non-unique indexes;
  - the source text that defines an object: a routine's body (#1655) and a
    view's query.

  A binding reads the object's shape, not how it computes or guards it, so
  an externals file may omit all of these. The recheck before publication and at
  apply still compares the target's complete fingerprints.
- **A view may be staged as a shape view:** a view of the same output columns
  over typed NULLs that returns no row, for example
  `CREATE VIEW ext.v AS SELECT NULL::integer AS id WHERE false`.
- **A view is never staged as a table.** A table has system columns and a view
  has none. Measured on 18: for `SELECT v.xmin FROM ext.v v`, with a function
  `xmin(ext.v)` in scope, a view binds the function and a table of the same
  columns binds the system column.
- **The compared shapes are sealed into the evidence manifest** and rechecked
  like any other external input. They are also checked against the capture
  that is sealed: the comparison and that capture are two reads of the
  target, and a shape that changed between them refuses, naming what
  changed (#1755).
- **A chain through the boundary refuses**, unless fill stages the middle
  object (below). In such a chain, a managed object
  binds to an external one whose compared *shape* names a managed object:
  a column, attribute or argument of a managed type, a managed parent
  relation, or a cast over a managed type.
  That shape cannot be staged before anything managed exists.
  - A view's query and a routine's body never form a chain, because neither
    is compared. A view whose query reads managed tables is staged as a
    shape view.
  - The finding names the chain and gives two remedies: adopt the middle
    object too, or select no resolver and keep ADR-0013's conservative
    rebuild.
  - Measured on three real schemas, no adoption split by kind or by schema
    produced such a chain. Only foreign keys and triggers pointed back, and
    neither is compared. Random half-splits did, through columns typed with
    a shared managed domain.
- **pbps itself never sends routine source to scratch.** A routine is there
  only if the operator put it in the externals file. A binding question that needs
  routine source the externals file lacks refuses with a finding naming the
  surface, and two remedies: add the routine to the externals file, or select no
  resolver and keep ADR-0013's conservative rebuild.

An object the externals file stages, compared with the target, is not a
fabricated stub; an uncompared one never reaches binding evidence.

**`pbps resolver externals` drafts an externals file from the target, for
review (#1778, DEC-1778.1).**
- **What it reads.** The objects outside the managed set that the managed
  objects the target holds depend on, from the target's `pg_depend`, with
  the shapes those objects need in turn: a column's or attribute's type, a
  domain's base type, what a compared key's index names, an extension
  another requires. A part folds into what carries it, and an extension's
  member into the extension. `--schema <name>` adds every unmanaged object
  in a schema, for references only declarations not yet deployed make.
- **What it writes as SQL:** tables, with their columns in order, types,
  collations, NOT NULLs (named on 18), keys, unique indexes, owned and
  identity sequences, and their own options; views and materialized views
  as shape views of their output columns; enums, domains and composite
  types, except those the project declares, which it owns; extensions with their
  version; standalone sequences. What only
  guards a table (foreign keys, CHECKs, defaults, triggers, policies,
  plain indexes) and a view's query are not compared, so it leaves them
  out. Each schema it writes into is created `IF NOT EXISTS`, and objects
  come in an order that creates what a shape names before the shape.
- **What it lists rather than writes**, as comments in the file and one
  line each on stderr:
  - a routine, by signature, never written: pbps sends no routine source
    to scratch;
  - a cast, operator, collation, operator class, range or base type, a
    partitioned table, a partition, inheritance, a typed table, a generated
    column, a tablespace, a view `WITH CHECK OPTION`: for the operator to
    write by hand;
  - a foreign table, which the comparison does not qualify;
  - a chain: an object whose shape names a managed object, or one that
    cannot be staged, with the two remedies above.
- **Where it goes.** stdout, or a new `--out` file; an existing file is
  replaced only with `--force`, and never the externals file a resolver
  entry names or a file the project reads. The file it drafts is compared
  with the target like any other, whoever edited it.

**Fill stages, at plan time, the shapes the externals file lacks (#1778,
DEC-1778.2).**
- **What it stages.** It reads what the draft reads, without `--schema`, from
  the target as the run starts. It stages every object the managed objects
  reach that the externals file did not create. The externals file wins on
  overlap, matched by catalog and `pg_describe_object` description, so a
  file's copy that differs from the target still refuses.
- **How it stages them.** The SQL is the draft's, sent by pbps. It runs in
  the session that ran the externals file, in a transaction of its own,
  after it and before any managed object. What it creates joins what the
  file created: it is compared with the target, sealed, and rechecked.
  - It is held to the file's outside-write rule: something the file
    created, such as an event trigger, runs on fill's statements too, and a
    write outside the scratch database is rolled back and refused.
  - An object one of whose parts the file created (an owned sequence, or an
    extension's member) is not filled, and neither is anything whose shape
    names it.
- **It lifts a chain through what it writes.** Each chained shape is a
  distinct Fill entry in scratch's reconstruction program (DEC-2134.1),
  immediately after the last complete managed relation shape and each Fill
  it names. Independent shapes do not wait for an unrelated later table.
  The settled managed order and immutable lowered groups remain unchanged.
  Before each Fill, the deployer's current compile segment commits; setup
  creates the shape under the existing outside-write gate,
  and compilation resumes with the registered session state restored.

  A relation is ready only when its complete required column shape exists.
  A split table can finish among the modules, after the function its
  generated suffix calls (DEC-1503.1). A shape whose managed prerequisite
  the reconstruction never creates is omitted with its transitive Fill
  dependants and named findings; an independent shape remains. An unreadable
  prerequisite is a read failure, and a Fill dependency cycle refuses by name.
  Extensions, routines and unsupported shapes keep their existing restrictions.
  Where setup borrows the compiling session, both uses remain sequential.

  Root names and explicitly named parts come from the target recipe.
  Engine-generated carried names, such as implicit arrays and TOAST storage,
  come from typed fields in the existing per-Fill inventory query, with no
  extra round trip (DEC-2134.2). Their ownership must reach an expected
  object. A later Fill can move an earlier implicit array's name; that name
  delta belongs to the later event. Unexpected creations, removals or
  changes to explicit names refuse, rather than seal incomplete metadata.
  Fill names participate in the ordinary later-name check. A declaration
  that compiles before a required Fill still refuses, naming what waits for
  what and the remedies; a binding that a later shape could take remains
  unresolved. Generated-expression attribution stays at the step installing
  its real text: CREATE TABLE, ADD COLUMN or SET EXPRESSION. A sequence has
  no row type, so it takes no call or cast. All created shapes are compared together after the program completes and
  before binding evidence is accepted; a later setup cannot stale an earlier
  shape comparison.
- **What it does not stage**, it names when the compile fails for want of it:
  - a routine (pbps sends no routine source);
  - what the draft lists for writing by hand;
  - a foreign table;
  - an object whose shape names one of these.

  The remedy is the externals file, or no resolver.
- **Its order is scratch's, never the plan's.** Scratch is built by the
  reconstruction, not by `settle`, and a filled object exists on the target
  already, so it is never a change of the plan. Fill adds no ordering edge to
  the plan (#1776).
- **It always runs.** An entry with no externals file is filled whole.

Resolved dependencies also become cross-kind ordering edges in the final typed
plan: remove dependents before their old inputs, and establish desired inputs
before recreating defaults, CHECKs, index predicates or modules. An arriving
routine must precede the expression rebuild it enables, regardless of today's
fixed change classes. Combine binding edges with structural, data, identity,
authorization and restoration constraints; unsupported cycles refuse before
publication, without hidden SQL or stubs. Seal the ordering evidence and final
ordered ChangeSet before emission/approval; later consumers preserve it and
apply never reorders or resolves dependencies. Existing non-resolver ordering
is unchanged; ADR-0016 requires cross-kind real-engine acceptance cases.

Only supported **creation-time, observable bindings** are covered. PostgreSQL
coverage is to include views, SQL-standard function bodies and the supported
routine-header/default/CHECK/index-predicate binding surfaces, with each class
enabled only after real-engine tests. Empty dependency catalogs are not proof
of no dependencies. Runtime-bound bodies and dynamic SQL keep their existing
limitations and impact warnings; the resolver does not execute routines to
discover those dependencies or claim whole-program validation.

Compilation itself may evaluate expressions or extension code. pbps enforces
no containment on the scratch that runs it: what compiled code can reach is
the operator's, who chooses the scratch (DEC-1528.1, DEC-1636.1). Image
acquisition is a separate phase, not permission for compiled code to reach a
network. Required semantics that cannot run on scratch remain unsupported,
not stubbed.

All resolver DDL runs in isolated scratch resources, never on the target, even
inside a savepoint. No production rows are copied. The saved plan pins the
resolved changes, evidence scope, engine/environment fingerprint, target
prerequisites (including candidate sets) and expected bindings. Initial capture,
pre-publication recheck and apply verification each require a coherent
engine-appropriate catalog view, not a mixture of independent reads. The
planning capture is released before scratch work; the recheck gets a fresh
snapshot. PostgreSQL follows DECISIONS 250 and 423 for owned and caller-owned
reads respectively; non-snapshot inputs must be pinned/validated separately,
and closing verification must see the apply's own DDL. Necessary target facts
are rechecked before publishing the artifact and at apply; stale facts require
replanning and renewed approval. `explain` shows this evidence offline,
from the plan file alone, in human and JSON output (#1517): the entry, the
scratch's kind and layout, the qualification's rule and key identifier, the
facts it seals by name (never a fingerprint's value), the limitations it
accepted, each surface's verdict (created, rebuilt, unaffected or removed,
as its sealed sides say), every order edge with its reason, and the
prerequisites by identity and fingerprint presence. The JSON lists each
prerequisite; the human output counts them by catalog class. The
resolver-backed apply path is transactional only, with the additional guard
in §7.6; a staged resolved plan is refused (#620).

The evidence manifest pins every required external resolution input, not only
routine/view source: include versioned canonical fingerprints of relevant
cast, type, operator, extension and other class-specific properties, complete
membership and required absence predicates. Logical identity alone cannot
detect a semantic property change. Re-read those inputs coherently before
publication/apply and in the closing post-DDL capture; mismatched, unreadable or
unsupported properties refuse even when the managed checksum and existing
bindings are unchanged. This includes
evidence for deciding not to rebuild. Each adapter must qualify the completeness
of its input coverage; a closing read of the old binding is not a substitute.
Closing checks use a post-apply manifest derived and sealed from the approved
typed changes, so planned candidate/grant changes are distinguished from drift.
An unprovable transition refuses at planning, never becomes an apply-time choice.

The resolver transfers no target source. What lies outside the managed set
comes from the externals file, reviewed repository content the operator chose to
send (#1673); a measured transfer of the target's own definitions is not
planned (#617 is closed, DEC-1636.1). Saved evidence records the logical
identities and keyed fingerprints of the external inputs a binding read,
never their text, and publication and apply checks re-read the target's: a
changed, missing or unreadable prerequisite cannot pass.

Each resolver connection uses the TLS its connection string asks for; pbps
qualifies no channel of its own (DEC-1528.1). Existing unrelated connection
defaults are unchanged; apply does not contact a resolver.

The user's managed declarations and explicit deployment changes remain ordinary
reviewable plan contents. A bare hash of a definition would be a guessing
oracle: anyone knowing the rest of it could test candidate low-entropy literals
against the digest. So every external-input fingerprint is **keyed**:
HMAC-SHA256 under the target environment's fingerprint key (DEC-952.1). Without
the key, a fingerprint, and the plan checksum and snapshots derived from it,
tests no guess. Plans, `explain`, CI logs, `--checksum` arguments and the ledger
therefore handle them as any plan's.

The key is configured per environment, never shared and never defaulted:

- `fingerprint_key_env` names the variable that carries it, as `url_env` does
  for the connection string. `fingerprint_key_file` names an owner-only file.
  Where owner-only access cannot be proved (platforms without Unix permission
  bits), a key file is refused and the variable form is the one to use.
- It is base64 of at least 32 bytes. `pbps key generate` makes one, and
  `pbps doctor` checks it and shows its key identifier.
- A plan records the identifier (derived from the key, never the key) beside the
  fingerprints it seals (#614). `apply` under a different key, or with none,
  refuses before connecting, naming the sealed identifier, with a replan
  remedy (#616). Resolver planning without a key refuses.

pbps generates and checks keys; it does not store, share or rotate them, so this
is no key-management service (ADR-0016 decision 5, as amended). A leaked key
restores the guessing exposure to whoever holds it and the ledger, and nothing
more.

#### 9.3.3 Resolver environment discovery (partial delivery)

**Delivery status:** the initial read-only `doctor` subset is implemented
(#597), followed by named resolver selection/policy (#606). Analysis-scope
compatibility and deployment-context qualification is implemented for
PostgreSQL (#610) and SQL Server (#611). PostgreSQL target-input capture and fresh
comparison are available as a private library boundary (#612), including actual
historical bindings and complete requested prerequisites; see
[the capture contract](RESOLVER-CAPTURE.md). The resolver compiles managed
declarations on a server or Docker scratch and compares what they bind with
the target's observed bindings, surface by surface (#613, #1672, #1674). The
measured Docker and dedicated-server runtime profiles (#608, #609) were
removed (#1636, DEC-1636.1). Saved binding evidence and the remaining steps
stay planned under #595; the requirements below still govern their delivery,
and the resolver follows §9.3.2: its separation checks, the shared
compatibility and authorization qualification, and its externals file. See
[delivery tracking](RESOLVER-DELIVERY.md).

`pbps doctor --env prod` (or `--db`, with optional `--format json`) now reports
database locale/encoding and installed extension metadata on PostgreSQL;
product/build/edition, collations and compatibility level on SQL Server; and
a bounded set of introspection-session settings on both. SQL NULL is reported
as `not-reported` (absent, hidden or unsupported), not as a compatible empty
value. A failed query is `resolver.discovery-unknown`, an unanswerable outcome.
The report always labels compatibility `unverified`, names outstanding
qualification requirements and only suggests a known official image family
where the observed version/product permits one. It never contacts a registry,
starts Docker or creates scratch resources. Missing resolver qualification
does not fail ordinary deployment readiness. These observations are not a
coherent evidence capture or a complete deployment requirement manifest;
persisted module settings, per-object collations and per-statement
authorization still require the later analysis-specific readers.

**PostgreSQL and SQL Server are both in scope from the first environment
support stage.** Collect the target requirements read-only, suggest a candidate
image or configured scratch server, and verify its actual compatibility before
using it as evidence. A recommendation is not a verified environment.

| Engine | Relevant environment facts |
|---|---|
| PostgreSQL | Server version; relevant extension versions and schemas; encoding, locale/collation provider and versions; effective deployment search paths and relevant settings |
| SQL Server | Product version/build/update information; Edition and EngineEdition/product family; server and database collation; database compatibility level and relevant persisted/session settings |

The collected profile is limited to facts required by the analysis. It is not a
dump of all server settings, secrets or data. Unreadable, absent and unsupported
facts remain distinct. Deployment settings, rather than an arbitrary login's
defaults, govern compilation. Version equality alone proves neither extension
availability nor semantic compatibility; SQL Server compatibility levels and
edition limits remain independent checks. A Developer scratch run cannot waive
target edition checks, and Azure products cannot be mapped to boxed SQL Server
by comparing version numbers alone.

Executables are not compared. The resolver observes no process, so two
builds that report the same facts are taken to bind alike, and the build
behind them is what the operator vouches for (#1657, DEC-1528.1). The
compatibility rule's name is sealed in the evidence manifest. No target agent,
binary copying, host scan or attestation service is introduced.

Compatibility includes the effective deployment authorization context, not
merely the introspection or scratch administrator's login. Capture and reproduce
the relevant roles/principals, memberships, ownership, schema/object privileges
and effective path/default-schema visibility at each covered deployment
statement, including relevant typed authorization changes. Use private run-local
principals without production authentication material; setup privileges cannot
stand in for deployment privileges. Seal and recheck the relevant authorization
inputs before publication and against the actual apply session before DDL.
Unsupported or unreadable context refuses evidence. ADR-0016 requires separate
engine-specific qualification; this does not add target privilege management.

Candidate suggestions use known official images or team-configured trusted
images/registries. Selecting one does not promise that every production build,
extension, platform or hosted product has a matching image. No general-purpose
image search or automatic custom-image assembly is required. When there is no
verified candidate, list the missing conditions and accept a suitable dedicated
scratch server instead; never silently downgrade required compatibility.

Merely connecting to production does not download or start anything. After
explicit resolver opt-in, acquisition follows a configured pull policy, supports
preloaded images/internal registries and records the image reference as
configured (DEC-1674.1). The container runs on the pbps host/CI runner, not on
production. Scratch is told apart from the target by the engines' own
identity, as §9.3.2 describes, never by names, credentials or connection URLs;
a scratch on the target's cluster needs a confined account (#1667,
DEC-1672.1, DEC-1685.1). Never use target-side writes to prove identity.
Scratch credentials are separate from production credentials, and cleanup is
restricted to resources created for that run. Air-gapped operation needs no
registry access when a suitable image or server is already available.

Qualification is pinned to the actual backend/session, not its connection URL.
Reconnects, failovers and pooled-session/runtime replacements invalidate all
previous qualification and partial binding results. Recheck full environment
compatibility and effective session settings before further DDL/source
transfer or evidence publication. Even a
compatible replacement restarts complete compilation in fresh run-owned scratch
resources; never combine old-session results with new-session evidence.

Scratch stability is part of what the operator vouches for: pbps qualifies no
exclusivity on the scratch, and another session changing it during a run is
the operator's to prevent (DEC-1528.1). No long production transaction or DDL
lock is introduced.

`doctor` will extend its initial inventory with this full profile for read-only requirements and candidate
diagnostics; it does not pull images, create scratch databases or call a mere
suggestion verified. Connected planning performs the provision-and-verify step
only when resolution is required. Missing optional resolver configuration does
not make ordinary deployment readiness fail.

Delivery is split: **shared environment support for both engines, PostgreSQL
binding resolution first, SQL Server binding resolution later** after its own
design and live tests. Sharing lifecycle, evidence and reporting infrastructure
does not share SQL binding semantics or enable an unimplemented adapter.

### 9.4 Docs, status, and drift alerting

Three commands, one stance — **primitives over platform** (see 1.1): pbps
provides deterministic outputs and exec points; scheduling and delivery belong
to the infrastructure the team already runs.

**`pbps docs`** renders documentation from the declarations, offline. The
declarations are already documentation-grade source, holding four things a
live-database introspection can never produce:

| Source | Becomes |
|---|---|
| `description` fields (4.3) | Table and column documentation |
| `deprecated` + reason | A "do not use" section |
| The ids file's tombstones | A graveyard: who dropped what, when, and why |
| FK declarations | The edges of the ERD |

The Markdown and HTML documents also group declared types by schema. Enums
list labels in declared order; domains show their base type, NOT NULL, default,
collation and named checks.

Output targets: Markdown, a single self-contained HTML file (no CDN
dependencies — the air-gap rule applies to artifacts too), and a Mermaid
`erDiagram`, which GitLab and GitHub render natively. Output is
deterministic: the same declarations produce byte-identical files.

This command is also what makes 4.3's "comments live in `description` only"
trade-off pay off — the discipline is rewarded, not merely demanded. Together
with `pull` it forms the first-contact story: point pbps at an existing
database and get browsable documentation and an ERD in one step. A later
extension: the preview stage (10) can attach a change-coloured ERD to the MR,
since the typed ChangeSet already knows which tables changed.

**`pbps verify --format json`** emits the drift diff in typed form, and found
drift invokes the `on_drift` hook (13.5) with that JSON on stdin. pbps never
speaks Slack or Teams: it execs a command and the command does the talking —
no credentials to hold, no chat APIs to chase. Under `--format json` the
hook's own stdout goes to stderr, so the envelope stays the only document on
stdout; beside a human report it shares stdout as before.

**`pbps status`** reads each configured environment's `__pbps_state` and
prints one screen: environment, last apply, git sha, drift/policy/failed state,
last verified. The dashboard's database already exists — every environment
self-reports (8.1) — so there is nothing to host; `--format json` serves
anyone who wants to render their own web view.

Deliberately not built: a hosted service (it would contradict the product's
premise), a resident daemon (pbps is a CLI; a daemon changes the security and
operations profile entirely), and built-in chat integrations (an exec hook
outlives any API).

### 9.5 Readiness (`doctor`)

**`pbps doctor [--db … | --env <name>]`** answers "can I deploy from here", in
one run. It is the only connected command whose target is optional: with none it
surveys every configured environment, which is what makes it worth running
before a deployment rather than during one.
Before it existed, connection, engine edition, paths and ledger readiness each
failed later, at a different command — a user adopting their first database
learned about them in the order the commands happened to need them, often across
five runs and two days.

It checks the project (which `pbps.yml` is in force, where the declarations and
the identity file are, whether this is a git checkout and whether it has any
commits) and then each environment: reachability, server version, edition and
therefore whether `strategy: online` can be honoured here, the account the
connection runs as, the declared schemas the database does not have, and whether
the environment is uninitialized, locked or mid-deployment on a staged
checkpoint.
Without connecting, it also reads each environment's fingerprint key
(§9.3.2):
- a key that loads is reported by its identifier;
- one that is configured but missing, short, malformed, or in a file others can
  read is an error;
- none configured is a note. A PostgreSQL plan needs one only when it pins
  routines (DEC-319.1), and engine-assisted planning will too.

Two rules hold it in place:

- **It reimplements nothing.** The declaration checks are `validate`'s own, run
  through the same function. A readiness command that disagreed with `validate`
  about whether the declarations are valid would be worse than one that never
  looked.
- **It writes nothing.** This is the command someone runs when they are not yet
  sure what they are pointed at, which is quite possibly production — so the
  server is only asked, and the ledger is read rather than created. It cannot
  leave a project or a database changed.

**It does not predict what the account may do** (DEC-3443.1). It shows the
account and reports no permission finding. To know which rights the next plan
needs is to run the differ and then reproduce, outside the engine, how that
engine resolves ownership, grants, row policies and the reads of pbps's own
checks, and the engine already decides all of it when the statement runs.
`apply` reports the refusal: which statement of how many, the engine's own
sentence and its code. A transactional plan rolls back whole, and a staged one
keeps its checkpoint. A lock that cannot be read is `state.lock-unknown`, with
the engine's error and, as its remedy, what reading the lock takes. A schema
question the server refuses is `environment.unreadable`.

**A RANGE-partitioned table's series running out, and rows waiting in its
DEFAULT partition, are warnings** (DEC-1789.2), asked of each PostgreSQL parent
the declarations hold that has one key column of a type `pbps partitions extend`
steps. They are `doctor`'s and not a plan's because a plan reads no data (7.2):
- `doctor.partition-runway`: the partitions end less than the horizon past the
  newest partition that holds a row. The measure is that occupancy, not a clock,
  so it works for an integer key and gives the same answer on every day it is
  asked. The horizon is `partition_runway:` (4.1). The remedy is `pbps partitions
  extend`, or `pbps plan` when the declarations already reach the horizon (a
  declared partition with no upper end reaches any horizon, even one past the key's
  calendar or type) and what is missing is a plan applied here. A table with no row
  in a range partition, and a series that reaches the horizon, report nothing.
- `doctor.partition-default-rows`: the DEFAULT holds a row inside the range of a
  declared partition the database does not have yet, which creating it will move
  (DEC-1547.1), only as far as `pbps move-rows` allowed (DEC-1788.1). A row outside
  every declared range is not a finding.
- `doctor.partition-runway-unknown` and `doctor.partition-default-rows-unknown`: the
  question could not be answered, with the reason (a denied `SELECT`, a lock or
  statement timeout, row-level security filtering the account's reads of the
  parent: DEC-1925.1). That is never read as a series that is long enough.

All four are warnings, and leave the environment `ready`. The reads are `EXISTS`
through the parent, in a `READ ONLY` transaction, under a lock timeout, so a
rebuild holding the table is not waited for; the account needs `SELECT` on the
parent alone, and no policy may filter what it reads: row-level security that applies to
the account makes both questions `…-unknown` (DEC-1925.1). Nothing is read of a row but
whether one is there.

**A declared schema the database does not have is a readiness error**, not a
silence. Nothing in pbps emits `CREATE SCHEMA`, so a project declaring
`app.customer` against a database with no `app` fails on its first statement;
`doctor` names the schema and gives the `CREATE SCHEMA` as the remedy. The
schemas asked about are those of declared tables, their history tables and
modules, and those a declared role grant names.

**The deployment account.** What to give the account `apply` runs as. The
simplest one owns what pbps manages:

- On PostgreSQL, the owner of the managed schemas and of the objects in them,
  or a role that inherits the owner's privileges. Membership granted
  `WITH INHERIT FALSE` is not enough: the session does not act as the owner.
- On SQL Server, the owner of the managed schemas, which controls everything in
  them, with `CREATE TABLE`, `CREATE VIEW`, `CREATE PROCEDURE`,
  `CREATE FUNCTION` and `VIEW DEFINITION` on the database. pbps's own reads
  need the last: without it the catalog read meets definitions it may not see,
  and a delete of declared rows cannot check row-level security. Some plans
  also read `sys.sql_expression_dependencies` and need `SELECT` on it, which
  only `db_owner` holds by default (DEC-1644.1): one that alters or drops a
  function, drops a module along with another module or a table, drops a
  computed column, or changes a column of a table that has computed columns;
  on SQL Server 2008 to 2012 (before version 12, not Azure), a rename too.

An owner holds by default the data rights declared rows use: `INSERT` and
`UPDATE` under `ensure`, and `DELETE` too under `exact` (ADR-0004). On
PostgreSQL an owner can revoke these, and `SELECT`, from itself and stay the
owner; a revoked one must be granted back before a plan that uses it. Beyond
what it owns, the account needs:

- for a foreign-key target it does not own, in any schema, `REFERENCES` and
  `SELECT` on it, or on the referenced columns;
- for a function it does not own, `EXECUTE`, and on SQL Server `REFERENCES`;
- on PostgreSQL, `USAGE` on the schema of either, where it does not own it;
- for role changes on SQL Server (ADR-0005), `CREATE ROLE`, and
  `ALTER ANY ROLE` to rename or drop one. On PostgreSQL pbps creates no role
  (ADR-0010);
- for a grant on an object it does not own, that privilege `WITH GRANT OPTION`;
- for the ledger and the lock (8.1), in `public` on PostgreSQL and `dbo` on
  SQL Server, `SELECT`, `INSERT` and `DELETE` on `__pbps_state` and
  `__pbps_lock`, and `USAGE` on `public`. Creating them the first time takes
  `CREATE` on `public`, or `CREATE TABLE` on the database and `ALTER` on `dbo`.
  Migrating a ledger made by an earlier release takes ownership of
  `__pbps_state` on PostgreSQL, `ALTER` on it on SQL Server. #3449 (open) is to
  move the PostgreSQL ones to a schema the account owns.

The list is not exhaustive and nothing checks it: where the account lacks a
right, the engine refuses the statement at `apply` and names what it refused.
One case the engine does not refuse: a PostgreSQL `GRANT` by an account that
holds some privilege on the object, but not the grant option for everything the
statement grants, only warns and grants what it may, which can be nothing.
`apply` then reads the grants back, finds the difference and refuses the plan. A
transactional apply rolls back in both (DEC-3443.1).

On SQLite there are no accounts: the process needs to write the database file
and its directory.

### 9.6 Explaining a plan

**`pbps explain --plan plan.json`** is the deployment gate's own view of a saved
plan, and it is not for the author of the change — the author has the
declarations, the diff and the merge request. It is for whoever holds `plan.json`
and has to decide whether to type `--allow destructive`: a DBA, a release
manager, an auditor, who may have no checkout, no credentials and no intention of
reading T-SQL. Until this command existed, the first human-facing artifact they
met was effectively `plan.sql`.

It answers, from the file alone:

| Question | From |
|---|---|
| Is this applyable at all? | `origin` — a preview says so in its own terms (7.3) |
| What does it change? | the typed ChangeSet, grouped by table |
| Why does it need approval? | each risk class present, **with what can go wrong**, and the changes that carry it |
| How will it run? | `mode`: one transaction all-or-nothing, or staged (ADR-0003) |
| What is checked first? | the derived pre-flight probes (7.5), by description |
| What exactly do I type? | the `apply` command, with the target, `--checksum`, `--allow` and `--staged` filled in — or, for a preview, the `plan --db` that would produce an applyable artifact, since `apply` refuses a preview whatever it is given |
| What am I approving? | the plan checksum `apply` will recompute and require to match the explicit `--checksum` supplied by the deployment gate |

A resolver plan's fingerprints are keyed (§9.3.2), so its checksum is shown as
any plan's, and its approval command is the ordinary one: `apply` checks its
evidence itself (§7.6, #616). Resolver evidence describes one transaction,
so a staged plan carrying it is refused by its reader, `explain` and `apply`
alike, with the remedy to plan without `--staged` (#620).

A target is **optional**: `--db` / `--env` adds the one question no file can
answer — whether that environment is mid-deployment on a staged checkpoint. It
stays optional because a command needing credentials is a command the reviewer
cannot run, which puts them back to being briefed by the person asking for the
approval. Without `--env` it needs no *project* either: the dialect comes from
the plan file, so a reviewer handed nothing but `plan.json`, in a directory with
no `pbps.yml`, still gets the whole answer. Reading the dialect from the plan is
also the more honest choice where a project does exist — a plan computed for one
engine must be explained as that engine, not as whatever the local config
selects.

`explain` always exits 0. A plan full of destructive changes is what it exists to
describe well; the gate is `apply --allow`, and having two commands fail on the
same condition would make the reviewer's own tool look like the failure.

Every `plan` also opens with the same summary — how many changes across how many
tables, then each risk class with its explanation — so the first screenful says
what shape the plan is rather than what its first line happens to be.

### 9.7 Editor, shell and manual integration

Three commands, all of which answer **without a project**: requiring one would
mean a user could not install completions until after succeeding at the thing
completions exist to help them do.

- **`pbps schema [--kind declaration|config]`** prints a JSON Schema, generated
  from `pbps-load`'s DTOs and `pbps-config`'s `Config` — the very types the
  loader reads. There is no second description of the format to keep in step,
  which is the failure mode every hand-written editor schema eventually has. In
  particular `deny_unknown_fields` reaches the editor as
  `additionalProperties: false`, so the schema refuses exactly what the loader
  refuses; a schema that accepted more would be worse than shipping none.
  Written to a file, it is the whole of the air-gapped path: no network, no
  service. Each schema carries `x-pbps-schema-version` and the tool version, so
  a copy found on disk can say whether it is the one this binary produces.
- **`pbps completions <shell>`** and **`pbps man --out <dir>`** are generated
  from the `clap` command tree the binary already holds. Man pages are one per
  command, named `pbps-<command>`: a single page documenting twenty subcommands
  is the page nobody reads, and `man pbps-apply` is what an operator types.

Copies of both schemas live in `schemas/`, for editors that resolve a `$schema`
URL and for anyone browsing the repository. A test regenerates them and fails if
they differ, so the checked-in copy cannot drift from the binary either — a stale
copy blesses files the loader refuses, and does it quietly.

### 9.8 Machine-readable output and exit codes

Every read-only command — `plan` (offline, including `--check`, or connected
with `--db`/`--env`), `validate`, `fmt`, `explain`, `doctor`, `verify`, `status`,
`state list` — takes `--format human|json` and, in JSON, emits one envelope.

The recording command `state record-data-work` also uses this envelope. Its
successful payload identifies the recorded entry and external-work report and
marks it `self_reported: true`; recording a reported failed outcome is success.
Usage errors exit 2, missing apply/state evidence is a finding (exit 2), and
unreadable ledger/connection/file failures are unanswerable (exit 1).

The confined scratch command `test` (§9.9) uses that same envelope with a
`command: "test"` branch, even though it writes to its own disposable database.
Its result preserves input identity, replay and executed candidate checksums,
fixture/assertion outcomes and confirmed cleanup separately. A failed or
unconfirmed cleanup makes the overall result `unanswerable` (exit `1`), even
when every assertion passed; assertion violations are `findings` (exit `2`).
Driver timeouts, unreadable results and transport loss never count as empty
successful assertions. [ADR-0019 §9](ADR-0019-plan-tests.md#9-results-and-ci-semantics)
defines phase classification. The PostgreSQL command publishes its typed results
in the envelope schema (DECISIONS 465).

A connected plan reports change counts, named capability checks, cost estimates
and typed findings (DECISIONS 429). This summary is distinct from the
checksum-pinned deployment artifact written by `--out`, which `apply` accepts;
`explain --plan` reads that artifact's full change list.

Connected JSON retains error-policy and unresolved-identity findings with their
stable IDs and available remedies/locations, reports `findings` and exits `2`,
and writes neither a plan nor SQL artifact for those refusals. Warning-only
policy/edition findings remain in the single JSON report with exit `0`, without
duplicate human prose on stderr. Operational failures remain `unanswerable`
and exit `1`. Human output keeps its existing diagnostics.
Changes the differ cannot express retain one `change.unexpressible` finding per
reason in both offline and connected JSON, remaining `unanswerable` with exit `1`.

`diff` (§9.2) uses the envelope with a `command: "diff"` branch. A change
(`diff.differs`), a text difference (`diff.text-differences`), a difference no
change expresses (`change.unexpressible`) and an unmanaged object under
`unmanaged: error` (`diff.unmanaged-refused`) are `findings` (exit `2`).
`diff.not-compared`, `diff.names-only` and `diff.unmanaged` inform and never
change the result. Declarations that do not load, an unreadable identity file,
an unreachable database (`environment.unreachable`) and a catalog that cannot
be read (`environment.unreadable`) are `unanswerable` (exit `1`): exit `2`
here means "differs", so a comparison that was not made cannot use it.

For a selected resolver (§9.3.2), a required question it leaves unresolved,
an observed incompatibility or a known unsupported resolution case
(`resolver.unresolved`; each gate names itself: SQL Server resolution,
`--staged`, and a retained external object the externals file does not stage,
named with the declaration that could bind it, #1517), a missing fingerprint key (`resolver.key`) and a
target the publication recheck found changed after the run
(`resolver.recheck`) are finding refusals (exit `2`).
Connection, metadata-read, image-acquisition and startup failures, and an
analysis scope that cannot be established, are `unanswerable` (exit `1`); a
SQL Server scratch that crashes while starting is started once more first
(DEC-2762.1), and a second crash is the startup failure. A
required question with no resolver selected is not refused: the existing
protection keeps deciding (DEC-1515.1). Both
preserve existing output files and publish no partial deployment artifacts.
Offline uncertainty remains advisory, and the same structured evidence and
remedies appear in human and JSON reports.

The envelope's own schema is published, generated from the types the commands
serialize: `pbps schema --kind envelope`, and `schemas/envelope.schema.json` in
the repository. One document, with a branch per command selected by the
`command` field, so a consumer reads that field and then knows what `data` is
(DECISIONS 214).

```json
{
  "schema_version": 1,
  "tool_version": "0.1.0",
  "command": "validate",
  "result": "findings",
  "findings": [
    {
      "id": "load.semantic",
      "severity": "error",
      "message": "invalid index column: `sideways` is not asc or desc",
      "location": { "file": "schema/dbo.t.yml", "line": 6 },
      "remedy": "pbps fmt"
    }
  ],
  "data": { "dialect": "mssql", "tables": 12, "columns": 94, "modules": 3 }
}
```

**One shape, not one per command.** A consumer — a CI annotator, the optional UI
of [ADR-0006](ADR-0006-optional-ui.md), a team's own dashboard — renders what
every command found without growing a parser per command. What a command
uniquely produces rides in `data` (`verify`'s drift report, `status`'s
environment rows) rather than replacing the envelope.

`id` is stable and is the identifier a later `policies:` block raises or lowers
the severity of (14.1), so it must survive a reworded message. `schema_version`
is the version of the envelope alone; it moves when a consumer would have to
change, which the tool version does not. The published schema pins it with a
`const`, so an envelope from a version that document does not describe fails
validation rather than being read as one it does (DECISIONS 224).

A consumer "would have to change" exactly when an envelope the new build emits
could fail validation against the envelope schema published before it
(DEC-997.1). That test decides, not the kind of change:

- These keep the wire version: a field added to an open object, an optional
  field removed from one, and a type narrowed so that every value it now
  allows was allowed before (`number` to `integer`, a string to an enum). The
  schema-set fingerprint records them (DECISIONS 465, DEC-2412.3).
- These move it: a required field removed or renamed, a type widened or
  changed so that a value the old schema refused can be emitted, a new enum
  value, or a field added to one of the few objects that constrain the
  properties they do not name. Those objects are the ones that restrict
  `additionalProperties`, `unevaluatedProperties` or `propertyNames`, or set
  `patternProperties` or `maxProperties`.

Until the first tagged release, none of these moves it either. The wire
version stays 1, and the schema-set fingerprint records the change
(DEC-1734.1). From that release on, every emitted envelope is checked against
each released set's envelope schema under the same wire version (DEC-3406.2).

A consumer that parses `data` strictly accepts that it must update with the
tool.

`result` is `ok`, `findings` or **`unanswerable`** — the same three-way split as
the exit codes below, and for the same reason. A pipe loses the producer's
status, so `scripts/findings-to-github.py` maps this field straight to its own
exit code; re-deriving "could not answer" from the findings would put the routing
rule in two places, and no pattern in them distinguishes an unreachable database
from an invalid declaration. Both are errors. Only the command knows which it
was, so the command says so.

Three exit codes, and the split is the point:

| Code | Meaning | Who it wakes |
|---|---|---|
| 0 | The command answered and found nothing | nobody |
| 2 | The command answered and found something to act on — invalid declarations, an unformatted file, a stale ids file, unresolved identity, drift, a plan that does not converge | whoever owns the change or the schema |
| 1 | The command could not answer — an unreachable database, an unreadable file, contradictory flags | whoever runs CI |

For `verify`, an exit-1 finding identifies the failing step with the IDs in
§8.2. A successful connection followed by a state or object-read failure must
not be labelled `environment.unreachable`. This classification does not parse
engine error text or distinguish malformed from future-version snapshots;
their detailed causes remain in the message (DEC-1804.1).

`doctor`, `status` and `explain` make the same split in an environment's
`state`: `unreachable` is only a connection that failed, and a ledger that
cannot be read after the server answered is `unreadable`, reported as
`state.unreadable`. `doctor` exits 1 for it as for `unreachable`; `status` and
`explain` still exit 0 (DEC-1817.1).

`status` reads the catalog after the ledger. A catalog or declared-row read
that fails after the ledger was read is the state `catalog-unreadable`, reported
as `environment.unreadable` as `verify` reports it, with the read error as its
detail and the ledger's own facts kept on the row; it is never `unreachable`
(DEC-3216.1).

`fmt` reads and parses every declaration before writing any. If an input
cannot be read or parsed, it reports all input errors alongside gathered
warnings, leaves every source file unchanged, and returns `unanswerable`
(exit `1`). It never got to decide whether those files were canonical.
`fmt --check` remains read-only. Formatting is not a multi-file filesystem
transaction: if a later write fails, the failure report names that file and
retains notes for every completed rewrite and annotation removal.

Each file is read again right before its own write, with the check `rename`
uses, and a file that no longer holds what `fmt` read (saved by an editor or
another command meanwhile), and does not hold the text `fmt` rendered for it
either, is **skipped and listed**, not overwritten: a
`fmt.changed-after-read` error naming the file, with `pbps fmt` as its remedy
(the named file's own `fmt <path>` when paths were given). The other files are
written, and the run exits `2`, because a file is left that `fmt` was asked to
format. A file that already holds the rendered text needs no write and is not an
edit: it is the other path of a link to a file the run wrote (the listing has
both), or a file formatted meanwhile, and counts as rewritten. A file `fmt`
would not rewrite is not checked, and `fmt --check` reads nothing again. The check narrows the window to the write of one file and cannot
close it (#3362, DEC-3362.1).

`fmt <path>...` and `fmt --check <path>...` restrict what is written and what is
judged, never what is read: every declaration and the identity files are loaded
as without paths, because a file's canonical text can depend on them, so a
formatted file is byte for byte what a full run writes. A read or parse error in
any declaration file fails the command, named or not. Findings, counts, the
summary and exit `2` speak of the named files only, and a `fmt.not-canonical`
remedy names the file, so that following it rewrites nothing else.

A path is relative to the current directory. It names a declaration when it is
the same file on disk as one of the `*.yml` and `*.yaml` files under the
declarations directory, so two spellings are one file. Every other path is
refused by name, all of them in one run, as `unanswerable` (exit `1`) with
nothing written: `fmt.path-missing`, `fmt.path-outside` (not inside the
declarations directory), `fmt.path-not-declaration`, `fmt.path-directory` (a
directory is not a way to name the files in it) and `fmt.path-unreadable`.

A pipeline that cannot tell 1 from 2 sends half of every alert to the wrong
person. `status` is the deliberate exception and always exits 0: it is a report
rather than a gate (9.4), so its JSON carries findings at warning severity and
the per-environment truth stays in `state`.

`doctor` splits its own findings across 1 and 2, and the split is the same one:
an unreachable environment, an unconfigured one, or one whose lock or schemas
could not even be read is a question it *could not answer*, so that is 1 — an
empty list of absent schemas must never be mistaken for "none absent" when the
query behind it failed. Everything it found by looking — invalid declarations, a
schema the database lacks, an environment mid-deployment — is 2. A pipeline running
`doctor --env prod` must route a firewall or a missing credential to whoever
runs CI, not to the author of the schema change.

**The vendor formats are converted outside the binary.** GitHub's
`::error file=,line=::` and GitLab's code-quality JSON change on someone else's
schedule, and each one compiled in has to be kept working by this project
forever, including for users who run neither. `scripts/findings-to-github.py`
reads the envelope from stdin and preserves the exit code; a team whose CI is
the third system copies and edits it (14.3).

### 9.9 Disposable plan tests

`pbps test [--manifest tests/pbps-tests.yml] [--format human|json]` tests a
candidate declaration change using SQL fixtures and assertions in a scratch
**it created**. The accepted contract is
[ADR-0019](ADR-0019-plan-tests.md); implementation is #1165 (PostgreSQL first,
then SQL Server, both required). The run, `test --cleanup` and `test fixtures repin`
are implemented for both engines. It accepts no `--db`, `--env`, supplied server
or production plan, and writes **no applyable plan file**. The result reports
the exact executed test-plan checksum, not a promise that a future production
plan will have identical bytes. §9.3's preview/rehearsal remains separate.

A version-1 manifest pins base and fixture `at:` revisions to immutable commits
and the engine image to a digest, lists fixture SQL and assertion files, and
bounds startup, steps, SQL, run and cleanup timeouts. `candidate` defaults to the
working tree, as `plan` does, so uncommitted edits and new candidate files can
be tested. Hash every consumed candidate file and report an **uncommitted
candidate** with captured HEAD plus the complete content hashes. An explicit
candidate revision selects committed contents and is labelled separately;
CI evidence may require that committed kind. Validate declarations/intent and
freeze input bytes/membership before provisioning. Report input hashes,
tool/engine identity and per-phase results; missing, ambiguous, unreadable or
mid-run changed inputs cannot qualify. The ADR specifies the format/defaults.

Fixture pins must form one ancestry chain ending at base, verified with
`git merge-base --is-ancestor`; first-parent ancestry is not required. Bootstrap
at the oldest pin through the ordinary schema/ledger path, load that group's
fixtures, then plan/apply endpoint jumps to the next pins and base with each
revision's declarations and ids. Load groups in chain order, files at a pin in
manifest order. With no fixtures, bootstrap at base. Recorded renames, drops
and conversions are used; missing human intent refuses with a remedy. Seal the
candidate against the prepared scratch and execute it unchanged through normal
checksum, lock, baseline, risk, probe, pin and postcondition gates. Report replay
hops, revision distances and elapsed cost separately from candidate execution.

`pbps test fixtures repin <name> --at <revision>` validates **user-edited** SQL
and atomically advances the manifest pin; it never generates or rewrites SQL.
Replay the committed old fixture input to the new revision and compare it with
loading the edited input at that revision, including shared fixture context.
Require complete managed-row multiset equality **and** equal next values for
every managed-table sequence (owned or default) and identity allocator. Refuse
and name any difference or allocator whose next value cannot be established,
including unreadable/non-standard allocation. Equal rows alone can hide a
sequence already advanced by an inserted-then-deleted row. On SQL Server the
rows are read as typed text and counted byte for byte (the default collation
folds case and trailing spaces), and the next value of an identity column is
the one the engine hands out when a probe insert, rolled back, takes it, never
`IDENT_CURRENT + 1`, which cannot tell a column reseeded before it generated a
value from one that had. A table with a column no two databases agree on (a
`rowversion`, a system-versioned period or a ledger column) or of a type that
cannot be compared makes the re-pin unanswerable and names the column; so does a
table with an enabled row-level security FILTER predicate, because SQL Server has
no owner bypass and rows the predicate hides from the apply login would compare
as equal, and a policy catalog that cannot be seen completely. Confirm comparison,
cleanup and unchanged input hashes before replacing the manifest; the ADR
specifies old-input provenance and comparisons across other fixture groups.

Version 1 uses Docker/Podman through the shared resolver scratch. A private
creation record, unpredictable run id, process label and immutable resource
identity prove ownership; a name prefix is insufficient. Normal runs and
`pbps test --cleanup` reconcile proven dead owners' leftovers after SIGKILL,
leave live/foreign runs alone, and refuse ambiguous ownership or unreadable
inspection. Container and private-volume absence must be confirmed before
success. This reuses the current operator-vouched resolver isolation premise;
labels and SQL grants are not a hostile-code or network sandbox.

Provision/apply/fixture/assertion identities are distinct. Fixture privileges
are SELECT/INSERT/UPDATE/DELETE on managed tables, SELECT only on `data:`
tables, and no permanent CREATE/ALTER. Temporary helpers are allowed (PG database
TEMP; SQL Server `#temp` tables/procedures without permanent CREATE grants).
SQL Server fixtures use generated identities with OUTPUT/INSERT SELECT or a
business-key lookup; they cannot enable IDENTITY_INSERT by acquiring ALTER.
No user SQL runs with provisioning credentials or production connections.

Each assertion file holds one query returning one tabular result set with at
least one output column. A zero-column result is an invalid
assertion whether it contains zero rows or any rows, distinct from pass and
violation; the refusal points to `SELECT 1 ...` (DEC-1165.1). PostgreSQL also
refuses a described column whose type has no binary output, recursively
checking domain bases and array elements through `pg_type.typsend` in the same
READ ONLY transaction before executing the user statement. This is
InvalidResult, naming the column/type with "cast it to text, e.g. `col::text`"
as its remedy, even for NULL or zero rows. Nothing executes; it is never pass,
SQL error or violation. An unreadable/missing lookup is Unanswerable. The
measured failure is 42883 on both supported builds (DEC-1165.3); no driver fork
or simple-query fallback is used. Other types without a client renderer
produce marked unrenderable cells. For a valid result
shape, zero rows is pass and any row (including NULL) is a violation. Evidence
is bounded. Errors,
missing/unreadable results and driver timeouts are never pass. PostgreSQL uses
a fresh runner-owned READ ONLY transaction, a runner first read establishing
transaction identity, one extended-protocol statement, and a postcheck that the
same transaction remains open, unchanged and read-only. A boundary violation
fails the run and discards the connection. In SQL Server scratch, close runner
connections first and set the database READ_ONLY with a bounded wait, **without
ROLLBACK IMMEDIATE**, before asserting with a separate least-privilege login.

#2401 reuses that query format with repeatable `plan --assert <file>` (with
`--db` or `--env`) at **plan time**, and a separate `PBPS_ASSERTION_CONN`
credential. When the variable is absent or blank the command refuses naming it;
it never falls back to the planning login. PostgreSQL retains its transaction
boundary; a SQL Server target uses **least privilege only**, since the target is
not switched read-only. The assertions run in the order given, before the
resolver and rehearsal, and stop at the first one that is not a pass. A
violation, an SQL error, an invalid result, an admission refusal or a timeout
writes **no plan** (findings `plan.assertion.rows`, `.sql`, `.boundary`,
`.refused`, exit 2; an unreadable answer or a deadline is
`plan.assertion.unanswerable`, exit 1). Each pass records the file's
project-relative path, SHA-256 and outcome in the saved plan's
`target_assertions`, covered by the plan checksum; `explain` shows them and the
ledger entry written by `apply` keeps them (snapshot version 37). A plan without
`--assert` keeps its bytes and the plan version. The file hash identifies the
bytes that ran at plan time; a plan made with an older file differs from a
replan. This accepts the plan-to-apply window; constraints and recorded drop
preconditions cover their own stronger guarantees (§14.1). Production `apply`
executes no fixture or arbitrary assertion SQL; §7.5 is unchanged.

---

## 10. The CI/CD flow

```yaml
stages: [check, preview, verify, plan, apply, record]

check:
  script:
    - pbps plan --check          # fails only on missing intent; the rest is automatic
    - pbps validate
    - pbps fmt --check

preview:                         # the MR layer: offline, for review only
  script:
    - pbps plan --out preview.json --sql preview.sql
  artifacts:
    paths: [preview.sql]         # attached to the MR: "do we want this change?"

verify:
  script:
    - pbps verify --db "$PROD_CONN"
  only: [/^prod-v.*$/]

plan:                            # the deployment layer: baselined on the target
  script:                        # environment as queried
    - pbps plan --db "$PROD_CONN" --out plan.json --sql plan.sql
  artifacts:
    paths: [plan.json, plan.sql] # what the gate's approver actually reads
  only: [/^prod-v.*$/]

apply:
  script:
    - pbps apply --db "$PROD_CONN" --plan plan.json --checksum "$APPROVED_PLAN_SHA256" --allow rename,narrowing
  when: manual
  only: [/^prod-v.*$/]

record:
  script:
    - pbps snapshot --db "$PROD_CONN"
  only: [/^prod-v.*$/]
```

This is the *shape* of the flow. The complete GitHub Actions and GitLab CI
pipelines, checked against the binary, are in [CI.md](CI.md) — including the
credential handling it prefers over the `--db "$PROD_CONN"` form shown here
(`--env prod`, with the secret named by `url_env` in `pbps.yml`).

**The deployment stage requires no human judgement at all.** Rename and drop
intent was resolved and committed to git when the developer wrote the MR; at tag
time CI merely follows instructions. `when: manual` is an approval gate, not a
decision point — what the approver confirms is the deployment-layer plan.sql,
the concrete plan for that specific environment (the two layers of 7.3).

The planned resolver belongs in the **plan** job, before that approval. Teams
may configure a trusted resolver there so uncertainty is resolved automatically;
an unresolved requirement stops the job with a remedy. Neither the offline
check/preview jobs nor the apply job gain a Docker requirement. A target change
that invalidates saved resolution evidence sends the workflow back through plan
and approval, never through an apply-time choice of a different migration.

**Monitoring is a scheduled pipeline, not a service.** The same primitives
compose into drift alerting with nothing hosted:

```yaml
# a scheduled pipeline, one per environment
drift-watch:
  script:
    - pbps verify --db "$PROD_CONN" --format json
  # on drift: verify exits non-zero, and the on_drift hook (13.5) has already
  # delivered — a webhook, a chat message, a ticket; its command decides
```

Atlas answers this need with an agent reporting to its cloud; here the
scheduler is the team's CI, the delivery is the team's webhook, and the state
never leaves the team's database.

---

## 11. Architecture

### 11.1 Crate layout

```
pbps/
  crates/
    pbps-model/     Domain model: Schema, Table, Column, ColumnType, Uid,
                    ChangeSet, RiskClass; serialization of the ids file and state
    pbps-config/    The pbps.yml project configuration
    pbps-load/      YAML loading plus span-carrying diagnostics; fmt rendering
    pbps-diff/      YAML <-> ids comparison -> ChangeSet (pure data, no SQL)
    pbps-dialect/   The Dialect trait plus shared helpers
    pbps-mssql/     MSSQL: type normalization, SQL generation, introspection,
                    dependency queries
    pbps-pg/        PostgreSQL: type normalization, SQL generation, introspection,
                    dependency queries, probes and cost estimates
    pbps-sqlite/    SQLite: type normalization, SQL generation, introspection,
                    state ledger, in-process rehearsal and preflight
    pbps-db/        Connection abstraction, __pbps_state access, locking
    pbps-docs/      Documentation and ERD rendering (9.4); pure, no dialect
    pbps-cli/       clap, interactive prompts, diagnostic output
```

**The key to the layering**: what `diff` produces is a typed `ChangeSet`, not SQL
strings. Risk classification, gate decisions and impact analysis all happen on
structured data; SQL appears exactly once, in the dialect crate's emitter.

### 11.2 The `Dialect` trait

```rust
pub trait Dialect {
    fn name(&self) -> &'static str;

    /// Type string normalization: INT / int / integer -> one ColumnType
    fn parse_type(&self, s: &str) -> Result<ColumnType>;
    fn render_type(&self, t: &ColumnType) -> String;

    /// How safe a type change is (widening / narrowing / incompatible)
    fn type_change_risk(&self, from: &ColumnType, to: &ColumnType) -> Risk;

    fn quote_ident(&self, s: &str) -> String;

    /// ChangeSet -> executable statements
    fn emit(&self, change: &Change) -> Result<Vec<Statement>>;
}
```

This is a sketch of the pure dialect surface. Connection-bound introspection,
rename-impact queries and the planned resolver operations are free async
functions in the engine crates, routed by `pbps-cli::engine`, not methods on
`Dialect`. The operations every engine must provide (the ledger and the lock,
the catalog read, staged execution) are the `Engine` trait in `pbps-db`
(DEC-2798.1). [ARCHITECTURE.md](ARCHITECTURE.md) records the current boundaries.

`pbps-model`, `pbps-diff` and `pbps-load` are entirely dialect-agnostic. Adding a
database is work with clearly drawn boundaries.

### 11.3 Principal dependencies

| Purpose | Crate | Notes |
|---|---|---|
| SQL Server | `tiberius` 0.13.0 | Rust-native with rustls and aws-lc-rs; **no database driver to install** — one static binary for air-gapped environments. See open question 10 |
| PostgreSQL | `tokio-postgres` plus `tokio-postgres-rustls` | Pure Rust driver with rustls TLS; no PostgreSQL client library to install (ADR-0014) |
| SQLite | `rusqlite` (`bundled`, default features off) | Statically linked SQLite C source pinned in the workspace; no system SQLite library required (DEC-2950.1) |
| Async | `tokio` plus `tokio-util` (tiberius compat) | |
| CLI | `clap` (derive) | |
| Diagnostics | `miette` | Errors with source spans; the heart of the Phase 1 product experience |
| Errors | `thiserror` (libraries) / `anyhow` (binaries) | |
| Serialization | `serde` plus `serde_json` | ids and state need canonical output: `BTreeMap`, fixed ordering |
| YAML | `serde-saphyr` | Settled; see [ADR-0001](ADR-0001-yaml-crate.md). Errors carry an `offset + len` span and a source excerpt, and duplicate-key detection is built in. This sets the MSRV at 1.89 |
| Interactive prompt | `dialoguer` or `inquire` | |
| Testing | `insta` | Snapshot tests for the AST, diagnostic output and generated SQL |

**Explicitly not used**: `sqlx` (compile-time checking is meaningless for dynamic
DDL, and its MSSQL backend was removed in 0.7 and has not returned), `diesel`,
and any SQL parser (unnecessary once the format is YAML). A universal connection
layer — ODBC, ADBC — is a separate question with its own answer; see
[ADR-0007](ADR-0007-connection-strategy.md) and open question 11.

### 11.4 Distribution

A single static binary. Windows runners use `x86_64-pc-windows-msvc`; Linux
runners use `x86_64-unknown-linux-musl` for a fully static file. The same binary
includes SQL Server (`tiberius`), PostgreSQL (`tokio-postgres`) with rustls TLS,
and bundled SQLite (`rusqlite`). No engine requires an installed ODBC driver or
database client library on the target host; the distribution goal remains
"copy one file and run it" on an air-gapped host.

### 11.5 Testing strategy

A tool like this can easily end up with all tests passing while it loses data, so
four invariants must be machine-verified:

1. **Format round-trip**: `load(fmt(schema)) == schema`
2. **Bootstrap consistency**: declarations -> `bootstrap` into an empty database ->
   `introspect` -> equals the declared state. This guarantees "the declarations are
   the database".
3. **Migration convergence**: a database in state A -> apply `plan(A→B)` ->
   `introspect` -> equals state B. **The most important one**, run against a real
   SQL Server in Docker.
4. **Diagnostic snapshots**: the ordinary CLI integration target
   `diagnostic_snapshots` pins complete stdout, stderr and exit status with
   `insta`. Its initial corpus covers semantic type errors with Unicode before
   the label (including on the same line), malformed foreign-key help, multiline
   YAML syntax, duplicate and unknown fields, unreadable UTF-8 declarations,
   copyable formatting remedies, and multiple ordered diagnostics. JSON field
   and exit-code assertions remain independent of the human snapshots. New
   diagnostic families and rendering regressions extend this corpus with a
   failing fixture and a repaired or valid control; this finite corpus does not
   claim snapshots for every database, policy or saved-plan failure.

   The tests execute the shipped CLI with piped output and null stdin, giving
   miette its 80-column non-terminal fallback, Unicode drawing, no colour and
   no hyperlinks. Only transport CRLF and exact fixture path separators are
   normalized; carets, whitespace, remedies and repeated excerpts are retained.
   Linux and Windows ordinary CI run with `INSTA_UPDATE=no` and
   `INSTA_FORCE_PASS=0`: changed or missing references fail. To propose an
   intentional change, run `INSTA_UPDATE=new cargo test -p pbps-cli --test
   diagnostic_snapshots`, inspect each `.snap.new` diff individually against
   the source fixture and semantic assertions, and replace only reviewed
   references. Never accept an entire snapshot directory without inspection.

Phase 3 adds four more that only a live engine can settle, since each is a
promise about the engine's behaviour rather than about the tool's own logic:

5. **Ledger round-trip**: a recorded `StateSnapshot` comes back identical.
   Drift, the plan checksum and `status` all read that row.
6. **Lock exclusivity**: the second holder is refused and told who holds it.
7. **All or nothing**: a plan whose second statement fails leaves the first
   one's effect behind nowhere. Without `XACT_ABORT ON` it would.
8. **Probe accuracy**: the counts a probe reports are the rows the engine would
   actually refuse. The whole value of a probe is its number.

Phase 3.5 adds one more, for the same reason:

9. **Module round-trip**: a module emitted, executed, and read back out of
   `sys.sql_modules` equals the declaration that produced it. If it did not,
   every apply would be followed by a drift report that never goes quiet.

Separately from correctness, CI enforces **supply chain** with `cargo-deny`:
advisories, licences, sources and duplicate versions. It is a scheduled job as
well as a push job, because the interesting failure is a change this repository
did not make — an advisory published against a dependency that was fine
yesterday.

It earned its place on its first run. The exposure of open question 10 had been
checked by hand an hour earlier and pronounced clean; the hand check had looked
at the driver and its direct TLS dependencies and never thought to look at
`rustls-webpki`, where all three vulnerabilities actually were. That is the
argument for the job in one sentence: a person checks the crates they think of.

The live suite carries the other half of that division of labour. `cargo-deny`
can say a dependency is unsafe; only a real engine can say a *replacement* is
safe, which is why the driver question in open question 10 is settled here and
not by a version number.

There are two live suites now, one per engine — `scripts/live-tests.sh` and
`scripts/live-tests-pg.sh`, each against its own image **pinned by digest**, and
each a CI job of its own. Separate, because they answer questions about two
different engines and a developer changing one dialect should not have to start
the other. The PostgreSQL suite earned its place before there was a PostgreSQL
dialect to test: on its first connection to a real server it found that the seam
**panicked** rather than connecting — two rustls crypto providers compiled in and
no process default to choose between them — which building, linting and
`cargo deny` all reported as green (DECISIONS 228).

Local fixture names are overridable with `PBPS_TEST_MSSQL_NAME`,
`PBPS_TEST_MSSQL_EXPRESS_NAME`, `PBPS_TEST_MSSQL_SCRATCH_NAME`,
`PBPS_TEST_PG_NAME`, `PBPS_TEST_PG_OLD_NAME` and `PBPS_TEST_PG_SCRATCH_NAME`.
Unset or empty overrides retain the defaults; the SQL Server scratch name
defaults to the resolved primary name plus `-scratch`. Supply distinct names
and the existing port overrides for separate fixture sets on a shared host.

`PBPS_LIVE_SHARD=i/N` selects zero-based shard `i` of a local live suite.
Unset shard mode retains the ordinary runner commands. In shard mode the
same scripts enumerate each cargo invocation with its original filters,
partition the names deterministically, and execute assigned exact names with
one test thread. Empty invocation assignments are skipped; a shard empty for
the entire suite fails. Every assigned test must report `ok` or `FAILED`, and
the named reports must agree with libtest's summary and process exit.
Direct stderr diagnostics remain in the shard logs, separate from the
libtest stdout parser.

`python3 scripts/live-shards.py --suite all` runs both suites concurrently in
one pool. It chooses counts jointly from available memory at startup: reserve
approximately 1 GiB per PostgreSQL set (up to four by default), then allocate
9 GiB for SQL Server shard 0, which includes Express, and 4 GiB for each
additional SQL Server shard without Express (at least one, capped at four).
Four SQL Server and four PostgreSQL shards require 25 GiB under this budget;
explicit counts use the same admission formula without over-commit.
`--mssql-shards` and `--pg-shards` override counts within the joint memory budget.
The chosen counts and available memory are printed before launching runners.
`--suite mssql|pg` selects one engine. `--output` names a fresh directory for
per-shard logs, invocation receipts and `summary.json`, with total and per-suite
wall times. Both suites are audited and reported even if one fails; either
failure fails the driver. The driver independently
requires each invocation's union to equal its `--list` set exactly, including
duplicate detection, and refuses a missing invocation or unreported test.
The summary includes each shard's wall time and the lowest available memory
sampled at startup and every 15 seconds; an unreadable sample fails the run.

Shard fixture names default to `<prefix>s<i>-<kind>` (`--prefix`, default
`pbps-live`); explicit name overrides instead gain `-s<i>`. SQL Server scratch
still derives from the resolved primary name unless explicitly overridden.
Shard ports add `10*i` to the existing port overrides, with shard-mode defaults
26330–26332 and 27320–27322. Every assigned port must be outside the host's
ephemeral range, read from `/proc/sys/net/ipv4/ip_local_port_range`; unreadable
or invalid range evidence refuses. Overlap refusals name the fixture and port.
Name and port collisions refuse before provisioning. The whole-run driver
refuses existing containers with its assigned exact names; it removes its own
fixtures and anonymous volumes on success, failure, SIGINT or SIGTERM, including
containers left behind by a failed bind. It stops runner process groups before
cleanup, leaves similarly named containers alone, and reports cleanup failures
as run failures. Ports are independent of the prefix; run only one sharded driver
at a time on a host (DEC-2366.1).
`--weights file.json` uses positive per-test seconds for deterministic
longest-first balancing when the file exists; missing entries use its median
(one second for an empty file). Keys combine the binary selector's hash and
qualified test name. Without a weights file, assignment hashes that identity.
Keep host-specific measurements outside the repository. Unreadable or malformed
weights refuse. `--measure
file.json` records sequential result intervals (including process startup for
the first test) for a subsequent weighted run. Each run snapshots input weights
before starting shards.

Only SQL Server shard 0 provisions Express. `EXPRESS_INVENTORY` in the driver
classifies every Express reader by exact libtest name; a preflight enumerates
their binaries and rejects missing names or a nonzero-shard assignment before
any runner starts. Both the cargo proxy and the final audit enforce that pin.
Weighted balancing seeds shard 0 with the pinned tests' load before assigning
the remainder. Nonzero shards leave `PBPS_TEST_EXPRESS_DB` unset.

The isolation audit retains the existing process-label filter on resolver
container counts (`scratch::live_tests::scratch_containers`, #2095), run-owned
container IDs in SQL Server cleanup tests, and the exported PostgreSQL container
variables used by psql and pg_dump tests. No default container or port is assumed
by these paths. The separate TLS transport script runs once on shard 0; its
individual cargo obligations remain enumerated and checked, including repeated
trust variants. Canonical CI scheduling is unchanged (DEC-2357.1).

The accepted resolver extension has additional, **not yet implemented**
acceptance tests in [ADR-0016](ADR-0016-engine-assisted-planning.md#acceptance-tests).
They must demonstrate correct binding decisions, refusal on missing evidence,
artifact pinning and transactional result checks before existing rebind
protections are retired. Environment tests cover both engines; PostgreSQL tests
do not qualify the future SQL Server binding adapter.

The CLI flow suites qualify abrupt apply loss on both engines (#1131). An
owned session blocked at the ledger INSERT proves the precommit or
precheckpoint boundary; independent connections inspect the durable rows and
ledger after process/session termination. A second gate on the existing
application-lock row proves committed work before caller success. On Linux,
stdout backpressure armed at the first checkpoint INSERT holds the existing
checkpoint message before the next staged statement, with an owned-process
Linux wait-channel receipt proving the blocked pipe write, without production hooks
or a database protocol proxy. Release controls must complete through the same
gates. Resume rejects a wrong checksum or changed intermediate state; an
unrecorded committed step cannot be invented as staged progress. Process death
is reaped before releasing a gate, and session termination matches both its
numeric identifier and creation identity. These tests cover the current
single-change staged contract, not multi-change staging or lost COMMIT replies.

---

## 12. Phases

Phases 0-5 are complete as scoped; Phase 6 remains the next phase. Supported
features and remaining limitations are tracked in [STATUS.md](STATUS.md) and
the individual ADRs.

**Accepted extension, not part of the completed Phase 5 claim:** §9.3.2–9.3.3
and [ADR-0016](ADR-0016-engine-assisted-planning.md) add shared resolver
environment support for both engines, followed by PostgreSQL binding resolution
and then a separately validated SQL Server adapter. These are delivery stages,
not a renumbering of the phases or a claim that the new commands already exist.

| Phase | Contents | Value delivered |
|---|---|---|
| **Phase 0** | Workspace skeleton, the `pbps-model` data model, finalizing the YAML and ids formats, the `Dialect` trait, verifying the YAML crate's span capabilities | The foundation for everything, and the most expensive to change |
| **Phase 1** | `load` / `fmt` / `diff` / the ids file / the three intent channels / `plan` / `plan --check` / `validate` | Files only, zero risk. Already produces a plan.sql for a human to run |
| **Phase 2** | The MSSQL emitter, introspection and **`pbps pull`**; `pbps docs` (9.4); the `strategy:` block enters the format ([ADR-0003](ADR-0003-execution-strategy.md)) and `pull` inventories unmanaged modules ([ADR-0002](ADR-0002-module-model.md)) | Reverse generation removes the adoption barrier — and with `docs`, first contact yields browsable documentation and an ERD in one step |
| **Phase 3** | `__pbps_state` / locking / `verify` (with `--format json`) / `apply` / the `--allow` gate / the rename impact report and automatic preflight probes (7.5) / `snapshot` / `baseline` / `bootstrap` / the `on_apply`, `on_apply_attempt`, and `on_drift` hooks / `status` (9.4); the emitter honours `strategy: online` and `plan --db` classifies by the server's real edition; the optional dev database (9.3) | The complete product |
| **Phase 3.1** | The usability foundation of 14: `init`, `doctor`, plan summaries and `explain`, one typed JSON output across the read-only commands, editor schemas and shell completions, and **the interactive prompt of 6.3** — the third intent channel, and the last place where a competitor's rename detection looks more finished than ours | Makes the safe path the shortest path without changing the deployment model |
| **Phase 3.5** | The module model for views / SPs / functions / triggers ([ADR-0002](ADR-0002-module-model.md)); staged apply for non-transactional operations ([ADR-0003](ADR-0003-execution-strategy.md)) | The other half of a real estate becomes manageable |
| **Phase 4** | Depth on the engine already supported: declarative reference data ([ADR-0004](ADR-0004-reference-data.md)), roles & grants ([ADR-0005](ADR-0005-roles-and-grants.md)), the `policies:` block and the first built-in analyzer catalogue ([ADR-0008](ADR-0008-policies.md), Decision 6) | Two of Atlas's Pro-gated features land in the free core, and the estate one deployment covers stops being only tables and modules |
| **Phase 5** | The PostgreSQL dialect, built and connected to the CLI after design against a real server ([ADR-0009](ADR-0009-postgres-modules.md) modules, [ADR-0010](ADR-0010-postgres-privileges.md) privileges, [ADR-0011](ADR-0011-dialect-seam-under-a-second-engine.md) the dialect seam, [ADR-0012](ADR-0012-postgres-type-catalogue.md) the type catalogue, [ADR-0013](ADR-0013-postgres-reference-data.md) reference data, [ADR-0014](ADR-0014-driver-seam-tested.md) the driver seam). Further dialects remain future work, one at a time | The touchstone for whether the abstraction is right. PG was used as the hypothetical case while designing Phase 0 |
| **Phase 6** | The optional local UI ([ADR-0006](ADR-0006-optional-ui.md)): a single-user viewer over the typed JSON of 3.1 that can compose intent and commit it, holding no state of its own; [ADR-0015](ADR-0015-local-ui-implementation.md) says how it is built. Multi-tenant and hosted deployment are out of the open-source scope by decision, and get their own ADR | The people who review database change are not all terminal users; this reaches them without becoming a second system of record |

The Phase 0 design required considering PostgreSQL alongside SQL Server
before implementing the second engine. Phase 5 tested that boundary: the
abstraction held with the model amendments recorded in ADR-0011 and the
connected seam in ADR-0014.

**Why depth precedes the second dialect.** The obvious ordering is the opposite:
breadth of engines is the number every comparison table counts, and Flyway and
Liquibase win it outright. Two costs argue against taking it first, and it is
worth stating them at their real size rather than their rhetorical one.

The first is **the engine-specific surface**, which is smaller than "everything
doubles" but lands unevenly. Measured on this repository, `pbps-mssql` is about
7,000 lines against roughly 10,700 in the dialect-agnostic crates and 7,300 in
the CLI: a second dialect re-implements what *becomes SQL* and what *reads the
catalog* — the type catalogue, the emitter, introspection, validation, the
probes and the live suite — while the model, the differ, the loader, `docs` and
the policy engine are written once. Phase 4 is placed first because that split
falls badly for it: reference data and grants are dominated by exactly the
per-engine half, so building them after a second dialect builds them twice,
while `policies:` and the analyzer catalogue would not have been.

The second cost is larger and is not measured in lines: **every model decision
must then be resolved for two engines before it can ship**, and it is paid in
design, which is the expensive phase. This is not hypothetical — ADR-0005
carries a recorded PostgreSQL collision, and ADR-0004's, which this sentence
once claimed was recorded there and was not, is now
[ADR-0013](ADR-0013-postgres-reference-data.md); designing them against one
decided engine is a different problem from designing them against two open
ones.

Against both stands the fact that a team evaluating pbps for SQL Server today is
not blocked by the absence of PostgreSQL; it is blocked by the parts of *its
own* estate pbps still cannot manage. Dialects are added afterwards, one at a
time, once what a dialect has to implement has stopped moving — **unless a
specific user is blocked on PostgreSQL**, which is the one input that reverses
the whole ordering, since every argument above assumes an existing user on the
engine already supported.

---

## 13. Known open questions

1. **The supply-chain risk of `serde-saphyr`** — chosen
   ([ADR-0001](ADR-0001-yaml-crate.md)), but it is a young single-maintainer
   crate. The mitigation is the isolation the architecture already has: only
   `pbps-load` depends on it directly. Its maintenance needs watching.

2. **The execution strategy for ALTER on large tables** — settled; see
   [ADR-0003](ADR-0003-execution-strategy.md). A persistent table-level
   `strategy:` annotation lives beside the model (never in it, so Schema
   equality is untouched), the emitter consumes it, and non-transactional
   operations get a dedicated staged apply rather than a weakening of "one
   plan, one transaction". External OSC wrappers (Skeema's `alter-wrapper`
   path) and hand-editing plan.sql stay ruled out — both destroy the checksum
   guarantee and "SQL appears exactly once" (see 7.3); genuinely manual cases
   go through a DBA running the SQL plus `pbps baseline`.

3. **Coordinating application and database deployment timing** — zero-downtime
   usually needs schema changes and application versions staggered. The tool does
   not manage that, but `--allow` and the saved plan make "which version is applied
   when" controllable. Multi-stage flows (expand → dual-write → backfill →
   contract) get **no engine, by decision**: in a declarative model each stage
   is simply a commit, and every stage is already individually supported —
   add: automatic; backfill: the DBA + `baseline` escape hatch; NOT NULL:
   automatic, caught by the preflight probes of 7.5; drop: intent plus a
   reason. What ships instead is a documented staging guide plus an advisory
   lint: `validate` warns when one revision both adds and drops or narrows in
   the same table, which usually wants splitting.

4. **Access control for `baseline`** — the direction is settled: only the
   dedicated deployment account may write `__pbps_state` / `__pbps_lock` (see the
   trust model in 8.1), so `baseline` must run under the pipeline identity. The
   concrete hookup to GitLab approvals is Phase 3 design work.

5. **Data transformation (backfill) and hooks** — backfill stays out of scope
   (see 1.3). The two adjacent needs are settled separately. Pre-apply
   assertions are **derived automatically** from the typed ChangeSet — the
   preflight probes of 7.5 — rather than hand-written by users. User hooks
   stay deliberately minimal: an exec-only family in `pbps.yml` — `on_apply`
   retains its original success-only contract and receives the complete plan
   JSON; `on_apply_attempt` is the explicit opt-in migration path for a
   versioned event carrying the plan path, checksum and success/failure outcome
   (and implements 8.1's append-only ledger fan-out for tamper-evidence);
   `on_drift` receives `verify`'s typed drift JSON (see 9.4). The CI pipeline
   remains the real hook system (see 10).

6. **How views and SPs should be handled** — settled; see
   [ADR-0002](ADR-0002-module-model.md). Modules (views, procedures,
   functions, triggers) carry no data, so they get a second, identity-free
   model: the declared definition is the desired state, renames are lossless
   drop+add, and git history is the audit trail. Built in Phase 3.5;
   `pull`'s inventory of what it cannot manage landed with Phase 2.

7. **Whether permissions (GRANT) belong here** — settled; see
   [ADR-0005](ADR-0005-roles-and-grants.md). The portable unit is the database
   role: grants to roles are declarable, while logins, users and role
   membership stay environment-local. The differing risk model becomes two new
   classes (`grant-widen`, `revoke`), and roles join the ids file because
   dropping one destroys per-environment membership — the generalized identity
   criterion. Implementation targets Phase 4; the ids-file format extension is
   pinned now.

8. **Whether a UI belongs here** — settled; see
   [ADR-0006](ADR-0006-optional-ui.md). The refusal in 14.3 is of a *hosted
   control plane that holds the approval*, not of a screen. An optional local
   companion is admissible under one constraint: every action it takes ends as
   a git commit or an ordinary CLI invocation, and it stores no authoritative
   state of its own. It is placed in Phase 6 because a UI built before the
   typed JSON of 3.1 would have to parse human output or reimplement
   validation, which 14.2 forbids.

9. **How many dialects, and when** — settled by ordering rather than by
   design: depth on the engine already supported comes first (Phase 4), the
   second dialect after it (Phase 5). Breadth is the number every comparison
   table counts and the one competitors built on JDBC-style abstractions win
   outright; matching it is not the goal, because here each dialect is a real
   implementation — a type catalogue, an emitter, introspection, normalization
   and a live suite. The reasoning is with the phase table in 12. What is
   *not* deferred is the abstraction: PostgreSQL's shape continues to be the
   test applied to every model decision, and two known collisions are already
   recorded (function overloading in ADR-0002, default and schema privileges
   in ADR-0005). The Phase 5 design — ADR-0009 through ADR-0014, grounded in
   measurements on a real PostgreSQL, with what was not measured named in each
   ADR's limits — resolves both and records the ones nobody had written down,
   and it answers the test in 12: the abstraction holds, at the cost of a map
   key, an enum and three fields in the state snapshot (ADR-0011's summary of
   ADR-0009 and ADR-0010).

10. **The driver supply chain** — a recorded risk that has already come due.
    `tiberius` was chosen for the property in 11.3 (no database client library
    to install). At the time of this assessment, its latest release was from
    2024-07-19 and pinned `tokio-rustls 0.24`, which resolved `rustls 0.21`
    and with it `rustls-webpki 0.101.7`.

    On 2026-09-01 the first `cargo-deny` run against that tree reported **three
    vulnerabilities, none of them reachable by `cargo update`**:
    RUSTSEC-2026-0098 and RUSTSEC-2026-0099 (name constraints accepted where
    they should be rejected — certificate validation, which is the decision
    every connection to a production database rests on) and RUSTSEC-2026-0104
    (a reachable panic parsing a CRL, not believed reachable here since no CRL
    checking is configured). Every fix requires `rustls-webpki >= 0.103`, which
    requires `rustls 0.22` or newer, which the pinned driver forbids. The
    exposure is therefore not theoretical and not deferrable by patching: **the
    driver is the fix.**

    Two things make that tractable rather than alarming. The architecture
    already isolates the driver — after the seam was tightened it is named in
    exactly one file, and rows and parameters cross the boundary as this
    project's own types, so a replacement touches `pbps-db` and nothing else.
    A drop-in continuation existed: `tiberius-ng` kept the library name, so
    only the dependency line changed, and a trial swap on 2026-09-01 resolved
    all four findings (`rustls 0.23`, `rustls-webpki 0.103`) and passed the
    whole offline suite.

**The live suite of 11.5 is the acceptance test for this change** — a driver is
    exactly the layer whose defects a unit test cannot see — and on 2026-09-01
    it was run: against SQL Server 2025 in Docker, the continuation passed all
    fourteen live tests, the same set and the same result as the driver in use.
    The convergence, ledger, lock, all-or-nothing, probe-accuracy and module
    round-trip invariants therefore hold on it, not merely the offline suite.

    The migration was adopted in September 2026. `tiberius-ng 0.13` retains the
    `tiberius` library API, moves the TLS stack to `rustls 0.23`, and removes all
    four advisory exceptions from `deny.toml`; the live suite remains the
    acceptance test for future driver upgrades.

    **The original crate is community-owned again and the workspace has
    returned to it.** `tiberius` 0.13.0 on crates.io meets the release condition:
    its `rustls` feature resolves `tokio-rustls 0.26` and `rustls 0.23`, with
    `cargo deny check` passing while the advisory ignore list remains empty.
    The driver chooses a process-installed crypto provider when there is one,
    otherwise aws-lc-rs; this workspace installs no process default and does
    not resolve `ring`. PostgreSQL constructs its rustls client with aws-lc-rs
    explicitly (DECISIONS 228). The live suites of 11.5 qualify the return;
    changing the pinned driver release requires those checks again.

11. **Whether a universal connection layer belongs here** — settled; see
    [ADR-0007](ADR-0007-connection-strategy.md). ODBC and ADBC arrive sounding
    like an answer to question 10 and to dialect breadth at once, and they are
    only ever an answer to the first. A connection layer replaces `pbps-db` —
    about 300 lines — and none of the type catalogue, emitter, introspection,
    validation or probes that make up the real per-engine cost; three engines
    answer "what objects exist" from three different catalogs, and no
    connectivity standard makes those one query. So a universal layer is never
    adopted to reduce dialect work.

    That left driver maintenance as the one motivation worth testing, and a
    spike on 2026-09-01 settled it against ADBC for this engine. The SQL Server
    ADBC driver's **source is not published**: the repository carries only a
    README and a licence, and that licence is the Permissive Binary License —
    binary redistribution from a single vendor's CDN, with reverse engineering
    forbidden. A tool whose claim is that the reviewed plan is exactly what runs
    (7.3) cannot have an unauditable binary execute the statements, and the
    vendor CDN is the "cloud registry in the loop" that 1.1 and 14.3 refuse.
    The maintenance argument also inverts: a stale open-source crate can be
    forked, which is what the escape hatch in question 10 is, while a
    proprietary binary cannot. The behavioural question — whether ADBC honours
    7.5 — was never reached and no claim is made about it.

    The Foundry's MySQL and PostgreSQL drivers *are* Apache-2.0, so this is a
    finding about one driver rather than about ADBC; but for those engines the
    healthy pure-Rust drivers remove the motivation. Dialect plugins are
    declined separately and for unrelated reasons (no stable Rust ABI, and a
    plugin API would freeze `ChangeSet` while the model is still moving).

---

## 14. Usability gap review

This review compares the **workflow**, not merely the object checklist. Atlas has
a strong lint / policy / CI story and a guided migration workflow; Skeema makes
the common inspect-and-push loop deliberately small and supplies practical lints
and workspace validation; Bytebase reaches reviewers who never open a terminal;
Flyway is trivial to start. pbps is already stronger where its product thesis is
strongest — explicit identity, reviewable saved plans, per-environment state and
air-gapped operation — but several ordinary tasks still require the user to
understand the architecture before they can succeed at all.

Reviewed against Flyway, Liquibase, Atlas, Bytebase and Skeema as of
2026-09-01. Three findings drove changes elsewhere in this document rather than
rows below: the ordering of Phases 4 and 5 (12, open question 9), the terms on
which a UI is admissible ([ADR-0006](ADR-0006-optional-ui.md), open question
8), and two refusals that had not been written down where a user would see
them — ORM-model loaders and the distinction between a screen and a control
plane (14.3).

Competitor capabilities change, so this is a **point-in-time product review, not
a compatibility contract**. A capability belongs here only when it makes pbps
easier to adopt or safer to operate *without* introducing a hosted control
plane, making a database mandatory for offline work, or creating a second path
around the typed plan and its checksum.

### 14.1 The gaps

| User job | Current friction | Proposed capability | Priority |
|---|---|---|---|
| Start a project from an existing database | The user must create `pbps.yml`, choose paths, discover the `pull` workflow and work out when to snapshot | `pbps init` detects an empty or new project, asks at most for dialect and environment, previews every file, then writes config + declarations + ids atomically; `--from <env>` chains `pull` and prints the exact next commands | **P0** |
| Find out why setup fails | Connection, engine version, permissions, paths and ledger readiness each fail later, at a different command | `pbps doctor [--env <name>]` checks what only a connection can answer: reachability, dialect and edition, the declared schemas, ledger and lock access, whether the environment is mid-deployment, and optionally Docker for 9.3. It runs `validate` rather than reimplementing it. Every failure carries a copy-pastable remedy and connection strings stay redacted | **P0** |
| Understand a plan without reading SQL | The typed plan exists, but the first human-facing artifact is effectively plan.sql | Every `plan` prints a stable summary grouped by table and risk; `pbps explain --plan plan.json` answers **what**, **why**, the risk classes, the probes that will run and the checks that cannot run before the plan, the execution mode (transactional or staged, see ADR-0003) and whether the target is mid-deployment — all without a connection, because the reviewer at the deployment gate may not have one | **P0** |
| Diagnose CI in the code-review UI | Span diagnostics are good locally, while CI users must open raw logs; and only `verify` currently separates a finding (exit 2) from a tool failure (exit 1), so `plan --check`, `fmt --check` and `validate` report both the same way | Every read-only command supports the same `--format human\|json` and emits the *same typed findings*, with file and line spans. Exit codes are standardized as success / finding / tool failure. **Vendor-native annotations are produced by a converter in `scripts/`, never by the binary** — see 14.3 | **P0** |
| Discover the declaration format while typing | Users move between YAML and this document, and a misspelled key is found only by running `validate` | Ship versioned JSON Schemas for `pbps.yml` and the declarations, **generated from the loader's own types** so the two cannot drift, plus a `pbps schema` exporter for air-gapped editors, shell completions and generated man pages | **P0** |
| Apply organization-specific safety rules | Built-in validation cannot express local naming, size or change-window rules | A declarative `policies:` block selects built-in rules and severities. Suppression requires a rule id, a reason and an optional expiry; no embedded code in v1 (14.3). `validate --since` evaluates only changed objects, so a large estate can adopt it gradually. The block is a new format surface and gets an ADR before it is built, as reference data and roles did | **P1** |
| Know whether a change is operationally expensive | Risk says whether a change *can* fail, never how long it may block or how much it may rewrite | Connected `plan` adds an **estimate**, kept apart from correctness: row and page counts, likely scan or rebuild, lock class, and a confidence. A threshold may *tighten* the gate only when the threshold itself is declared in a reviewed file in the repository; an estimate never loosens one and never reclassifies a dangerous operation as safe. ADR-0003 rules out inferring *behaviour* from table size, and this does not reopen it: the estimate informs a human | **P1** |
| Recover from a change that applied successfully and turned out to be wrong | A historical schema must become reviewed declarations with current identity intent preserved | Built: `pbps state list`, `state show <id>`, `state diff <id> [<id>]` and `state export <id>`. Recovery is `export` → review and commit → `plan --db` or `--env` → ordinary approved `apply`. Export preserves the identity files, writes recorded reference data but restores no business rows, and requires the current snapshot version. Historical `public_execute` is not recorded: `state diff` omits its policy-derived changes, and exported PostgreSQL routines omit it and keep the closed default; both commands note the limit. There is no one-step rollback or bypass around the gate (14.3) | **P1** |
| Bootstrap CI without transcribing documentation | The example pipeline in 10 must be translated by every team | A complete, copy-pastable pipeline per platform lives in the documentation, with the required secrets listed — delivered in [CI.md](CI.md). A generator is deliberately *not* shipped: a generated pipeline that has since been edited can never be upgraded, so the generator ends up maintained for nobody | **P1** |
| Be warned about a hazard the risk class does not name | Risk answers whether a change *can* fail; a competitor's lint catalogue also names *why* — a narrowing that depends on the data already stored, an add that will be rejected by existing rows, a change that breaks a reader still deployed | Widen the built-in analyzer catalogue over the typed ChangeSet. Every change is classified through the selected dialect's `Dialect::change_risks`, which starts from `Change::intrinsic_risks_with` under that engine's identifier boundary, and its findings are attached to `PlannedChange::risks`. Saved-plan validation re-derives them the same way (DEC-399.1). Every finding stays structured data with a stable id, so `policies:` can raise or lower its severity and `explain` can print it. This is catalogue depth, not a new mechanism — it must not become string inspection of emitted SQL | **P1** |
| Take part in a review without a terminal | Every artifact is reachable only through the CLI, so a DBA, an auditor or a release manager either learns it or is briefed second-hand by someone who has | An optional local UI ([ADR-0006](ADR-0006-optional-ui.md)) renders the typed JSON of the read-only commands, composes intent as a commit, and triggers the same checksum-pinned plan. It holds no state and never holds the approval — the audit trail stays git plus the ledger | **P2** |
| Wire pbps into a pipeline that stays upgradeable | The documented pipelines of 10 are copy-pasted, and a copy cannot be upgraded — the same objection that rules out a generator | A first-party, versioned CI component (a GitHub Action, a GitLab CI template) wrapping the existing commands and their exit codes. It differs from a generator in the one way that matters: it is *referenced* by version, so a fix reaches every user, and it adds no capability the CLI lacks | **P2** |
| Assert domain invariants beyond structural convergence | Derived probes cover hazards implied by the change; teams also have domain rules no diff can imply ("every order has a customer") | The `tests:` capability is defined by [ADR-0019](ADR-0019-plan-tests.md) and §9.9: pinned SQL fixtures and one-query/zero-rows-pass assertions in an owned disposable `pbps test` run. Target assertions (#2401, `plan --assert`) reuse the format **at plan time**, with hashes/outcomes covered by the plan checksum; they are an observation, never target pre-flight user SQL and never run at apply. Constraints and recorded drop preconditions supply the other contract-verification layers below. Derived probes of §7.5 remain mandatory and are never replaced by hand-written assertions | **P2** |

Contract verification has three layers, with different timing and guarantees
([#1156 decisions](https://github.com/pongbiphang/pbps/issues/1156#issuecomment-6401634798)):

| Layer | Contract | When enforced |
|---|---|---|
| 1 | NOT NULL, CHECK, FK and UNIQUE constraints | Existing derived probes before statements, then engine enforcement |
| 2 | A row precondition on recorded drop intent (`--require`, #2400), vetted like a recorded conversion | A pbps-generated check under the apply lock immediately before that drop; no plan-to-drop window |
| 3 | Reviewed read-only target assertions (#2401), using ADR-0019's format | Plan time; path/hash/outcome enter the plan checksum, `explain` and ledger; failure/error publishes no plan |

SQL Server's standalone row-predicate core (#2400 PR 2a) accepts a closed
subset of expressions over the target table's bare columns and allowlisted
built-ins; it regenerates only after scope and engine/compatibility vetting
(DEC-2400.20–47). PR 2b will connect it to recorded intent and the check under
the apply lock. Session dependence, including DATEFIRST/DATEFORMAT and similar
settings, remains; the parser does not analyse it. PR 2b may pin session settings
for the check statement. Unsupported forms name both remedies: a plan-time
assertion (`plan --assert`, #2401), or a CHECK constraint for the transition.

What each layer guarantees, in plain words:

| Layer | What it gives you | Protected at the drop? |
|---|---|---|
| 1. Constraints | Enforced by the engine **at all times**, including a write that races the apply | Yes |
| 2. The single-table drop precondition (#2400) | Checked **under the apply lock**, immediately before the drop | Yes, for the one table's rows it names |
| 3. Target assertions (#2401) | A **plan-time observation only**: the query returned no rows when `plan` ran | **No** |

Never call a cross-table invariant "protected". An assertion such as "every
order has its moved child rows" observed true when the plan was made; a row
written to the target afterwards, and never moved, is **not caught at apply**,
because nothing user-supplied runs there. Close that window by stopping the old
writes, taking a final catch-up and re-planning (the cutover procedure of the
#1166 guide), not by trusting the recorded assertion.

Layer 3 accepts the window between plan and apply. It is not re-executed by
`apply` and cannot replace a constraint or layer-2 predicate that must hold at
the drop itself. SQL Server's target boundary is the separate least-privilege
login, weaker than the scratch runner's READ_ONLY database; the runner refuses a
login with any write or DDL permission, direct or inherited. Fixtures and
arbitrary assertions never become production apply hooks (§7.5, §14.3).

### 14.2 The recommended first slice

Phase 3.1 should be delivered as one end-to-end journey rather than ten isolated
flags:

```text
pbps init --from prod
  -> declarations + ids + config (atomically)
  -> "run pbps doctor --env prod"

pbps doctor --env prod
  -> readiness report (9.5)
  -> "run pbps plan --db ..."

pbps plan --db ... --out plan.json --sql plan.sql
  -> a five-line summary and the exact approval command

pbps explain --plan plan.json
  -> the reviewer's explanation, no credentials required (9.6)
```

Implementation status: **every P0 row of 14.1 is built.** `init` (with `--from`,
staged round-trip validation, an every-file preview and installing `pbps.yml`
last); `doctor` (9.5); the plan summary and `explain` (9.6); `schema`,
`completions` and `man` (9.7); the typed findings envelope and the three exit
codes (9.8), covering `validate`, `fmt`, `plan`, `explain`, `doctor`, `verify`
and `status`; and the interactive prompt of 6.3, which was the last part of
"intent is recorded by a human, in git" still missing.

Phase 4 delivered the `policies:` block and the first analyzer catalogue
([ADR-0008](ADR-0008-policies.md)), and the documented pipelines are in
[CI.md](CI.md). Historical `state show / diff / export` is built beside the
`state list` timeline. What remains in 14.1 is P1 and P2: operational estimates,
the optional UI (Phase 6) and a versioned CI
component, and the wider analyzer catalogue. The catalogue is not a phase of
its own: it is depth over the typed `ChangeSet`, added rule by rule, and the
rules that need the target's row counts belong beside the operational estimate
in the connected pre-flight (ADR-0008, Decision 6), so they arrive with it.

Acceptance criteria for that slice:

1. A user with a supported existing database can reach a reviewable plan without
   opening this specification.
2. No successful onboarding command partially rewrites the working tree: output
   is staged and validated first. Forced pull and state export rename old
   declarations aside and restore them on publication failure (DEC-2351.1).
   Failed restoration names the remaining backups; failed backup cleanup after
   successful publication is a warning. A leftover backup requires inspection
   before retrying.
3. Every diagnostic names the failing environment or file, says what to do next,
   and redacts connection strings.
4. The human, JSON and CI-annotation views describe the same typed findings; a
   frontend never reimplements validation logic.
5. Interactive convenience is optional. Every prompt has a flag, no flag ever
   supplies rename or drop intent (14.3), and a run with no TTY stays
   deterministic.
6. Generated artifacts carry the pbps version and the schema version, so editor
   assistance and templates cannot silently drift from the installed binary.
   The published JSON Schema set has one version for all kinds,
   `x-pbps-schema-version`, and it names a release, not each change. A
   fingerprint of the set's content, including editor annotations and excluding
   whitespace, object-key order and the top-level `x-pbps-tool-version` stamp,
   tells builds apart. Before the first release a change moves the fingerprint
   and nothing else, and the checked-in copies under `schemas/` must be
   regenerated. After a release the number stays the released one while the
   fingerprint is unchanged, and becomes the released number plus one once
   the fingerprint changes; a test fails a change that forgets it. A release
   archives the complete set under `published-schemas/released/<n>/` and
   never rewrites an archive; no per-change archive is kept (DEC-3406.2). This is
   separate from the envelope's wire version (§9.8) and saved-plan or state
   formats. Version 10 established the earlier per-change rule for the
   accumulated changes after 9; previously published version-9 documents remain
   ambiguous (465, amended by DEC-2412.3).

### 14.3 Product guardrails

The easiest product is not the one with the fewest confirmations; it is the one
whose safe path explains itself. Each boundary below refuses a path that would
be **shorter but would bypass the typed plan, the checksum, a human's recorded
intent, or the git audit trail**. They are recorded here because a refusal is
harder to reconstruct later than a feature: without them, every one of these
arrives again as a reasonable-sounding request.

- **No `push` shortcut.** `plan` then `apply --plan` stays visible. Collapsing
  the two would leave nothing for a human to have read, which is the whole
  difference between this and a schema-sync tool — and if a shorter path
  existed, it would become the path everyone actually uses, and the reviewed one
  would quietly die.
  The explicit confined exception is `pbps test` (§9.9,
  [ADR-0019](ADR-0019-plan-tests.md)): it can plan and apply in one invocation
  **only in disposable resources that invocation created and proves it owns**.
  It has no target/env selector, imports no deployment plan and writes no
  applyable artifact. Thus it cannot become a shorter deployment path: the
  production change still requires a separately generated, checksum-reviewed
  plan and ordinary `apply --plan`. Its report is sample-data test evidence.
- **Rename suggestions, never rename decisions.** Similarity may *order the
  candidates* in the interactive prompt of 6.3, one pair at a time. Identity
  intent is recorded only by a human, and **no non-interactive flag may supply
  it**: a confirmation that can be written once into a CI file or a shell alias
  has stopped being a confirmation. Whichever way it is given, the artifact is
  the same — one entry in the ids file, in git, reviewed in the merge request,
  which is what still exists when prod deploys that rename five versions later.
- **`revert`, not rollback.** The ledger holds every past state, so a historical
  state can be exported and applied — as a **new forward plan** through the
  ordinary gate, the way `git revert` writes a new commit rather than rewriting
  history. It restores *structure*: a column that was dropped comes back empty,
  and the tool says so at the point of use rather than in a footnote nobody
  reads at three in the morning. It is never one step, because the plan run in a
  panic must not be the least reviewed one.
- **No policy SaaS dependency.** Policies, suppressions, schemas, annotations and
  reports are files or stdout, and they work air-gapped. Beyond the adoption
  argument of 1.1 there is a structural one: the gate's granularity is *this
  reviewed plan*, and a policy living outside git would be a second gate that
  nobody reviewed and that can change an outcome without anyone noticing.
  **What this refuses is a control plane that holds the approval, not a
  screen**: an optional local UI is admissible on the terms of
  [ADR-0006](ADR-0006-optional-ui.md) — it renders the typed JSON, composes
  intent as a commit, and stores nothing authoritative. The test is the same
  one: after it is switched off, is every decision still in git?
- **One source of truth for the declarations.** The declaration files are it.
  Reading the desired schema out of an ORM's models instead — the loader
  ecosystem that is a competitor's main adoption engine — is refused, because
  the second source wins every disagreement silently: identity, drop reasons
  and `strategy:` have nowhere to live in a model class, and the reviewable
  artifact stops being the thing that is deployed. Generating declarations
  *once*, from a database (`pull`) or by hand, and then owning them, is the
  supported path.
- **No second plugin execution engine.** Organization-specific orchestration
  stays in CI and in the exec hooks; built-in policy stays declarative and
  bounded. The test is one question: **does the extension need to run between
  "this plan was approved" and "these statements executed"?** If it does, it is
  refused — it makes the checksum describe something other than what runs (this
  is why ADR-0003 rules out Skeema's `alter-wrapper` path), and anything it
  changes in the database outside the declarations becomes permanent drift that
  the next plan will try to remove. Everything before a plan or after an apply
  is already supported.
- **Progressive disclosure.** The default output is a short result plus the next
  command; JSON and `explain` reveal the identities, probes,
  normalization and checksums underneath when they are wanted.

This ordering is deliberate. Broadening the object model improves coverage, and
Phase 3.5 did exactly that — but `init` / `doctor` / `explain` improve the first
hour and every failure after it. The same argument, applied twice more, produces
the order in 12: usability (3.1), then the depth of what one engine can express
(4), then the second dialect (5), then the screen that makes all of it legible
to someone without a terminal (6). Each step is refused a place earlier than
that for the same reason — it would be built against a surface that is still
moving, by users who cannot yet succeed at the step before it.

---

## Appendix A: name research

Findings for `pbps` as of 2026-08:

- crates.io: **no crate of that name** (`pbm` is also free, but `pbs` is taken by
  an OpenPBS FFI binding)
- No CLI binary of that name anywhere, so no PATH conflict
- The only namesake is PBPS (Performance Based Prevention System, a US substance
  abuse prevention reporting system) — a different field, not a CLI, and no
  practical problem

Candidates that were ruled out:

- `pbm` — collides with Percona Backup for MongoDB (**also a database tool, the
  worst kind of collision**), the Netpbm image format, and Petabridge.Cmd
- `pbs` — already taken on crates.io; collides with Portable Batch System (the HPC
  scheduler) and the PYBOSSA CLI

**Publishing a `0.0.0` placeholder on crates.io to reserve the name is worth doing
soon.**
