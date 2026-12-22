# Status

Where the product stands, what it can do today, and what is deliberately left
open. The reasons behind the choices are in [DECISIONS.md](DECISIONS.md); the
bugs behind the scar tissue are in [PITFALLS.md](PITFALLS.md).

## Phase

`rename`, `rename-table`, `rename-role` and `intent --rename*` also rewrite the
declared names that used the old one, and change the declaration's own key
themselves when the user did not (#3325 part a, DEC-3325.1 to DEC-3325.7; SPEC
6.1), as does a rename answered at the interactive prompt (SPEC 6.3). They list
what they left as written and the errors `validate` still reports, and refuse a
state they cannot take before writing anything. SQL text is never rewritten. On
PostgreSQL, `plan --db` refuses a rename that the engine carries into a managed
view, routine or trigger the plan does not restate, by name and with the rename
that did it, and `apply` asks the same before its first statement (#3325 part
a2, DEC-3325.11). Not yet: the same refusal for a table's own CHECK, index or
generated column.

PostgreSQL extension adoption is available (#2447 PR A, DEC-2447.1), and
`plan --db` plans a pinned `CREATE EXTENSION` (#2447 PR B, DEC-2447.6): rehearsed
on the resolver scratch, gated as `extension-code`, sealed with the package's
member manifest and vetted in the transaction that installs it. A recorded
package is dropped by `pbps drop-extension` and a gated, sealed `DROP EXTENSION
RESTRICT` (#2447 PR C, DEC-2447.8, DEC-2447.9; plan format 61), and updated by a
rehearsed, sealed `ALTER EXTENSION ... UPDATE TO` (#2447 PR D-update, DEC-2447.10; plan format 63) and moved by a rehearsed, sealed `ALTER EXTENSION ... SET SCHEMA`, alone or after the update (#2447 PR D-relocation, DEC-2447.11; plan format 64). A column of a type a managed package provides is pinned against that provider and carried through a move (#2447 PR E, DEC-2447.12; plan format 67). Exact quoted versions, explicit schemas, `e_` identities, pull,
baseline, verify and no-op plans. Pull selects new packages only through
repeatable `--extension NAME`; existing declarations/identities stay selected.
Unselected installed packages remain inventory with an opt-in hint (DEC-2447.3).
Connected bootstrap adopts exact preinstalled
package prerequisites without lifecycle DDL (DEC-2447.2); SQL replay checks
exact package metadata before DDL. Installed extension members remain excluded; unheld packages remain census
advisories. An index or exclusion key may name a managed package's operator
class, and an exclusion its operator (#2447 PR F and #2448; DEC-2447.14,
DEC-2448.10). One under a package the project does not manage stays out of the
pull and of every later read of the database (DEC-3286.1). A package's functions
in a default or CHECK are admitted by the one admission predicate (DEC-2563.2). A package is updated beside a use that already
stands, not beside one the same plan adds (DEC-2447.15).


Preview `plan --dev` shares the resolver's SQL Server server/Docker acquisition
(#587, DEC-587.1). `dev: { resolver: scratch }` and `resolve_with: scratch` select
one configured entry; inline and legacy dev spellings remain available.
Reports name operator-vouched separation and, when configured, externals staged
before the baseline without comparison to any target. This remains a preview.
A connected plan with a scratch entry selected is rehearsed on that
entry by default and sealed with the outcome (#2379, DEC-2379.2, DEC-2379.3);
`rehearse: false` and `plan --no-rehearse` turn it off. Its role, grant and
row-security policy changes run under the target's real role names on the
target's own cluster and in a container, and on roles made for the run on a
cluster others use, where an account that cannot create roles skips them and
the record says so. On SQL Server roles are database-scoped, so the scratch
database holds the target's own role names and no principal is made on the
instance; the base is built through the engine's creation trials, as the
resolver builds the declarations.

SQL Server projects may declare cross-database table/view shapes with
`dependency:` files (#2322, SPEC §4.9). Connected planning compares readable
catalogs and labels unreadable dependencies `declared, not compared`; plan
and explain retain that outcome and the columns. The declarations and outcomes
are checksum-pinned assumptions, with no UID or managed changes. Apply binds
managed SQL normally in its transaction. Resolver companion rehearsal is #2323.

#1172/#1173 support PostgreSQL ordinary-table row-security declarations,
coherent catalog adoption and transactional policy/flag changes on created
and standing tables. Replacements are explicit drops and creates, widening
requires `--allow row-security`, and standing targets require effective
ownership. Live suites on 16 and 18 cover transition enforcement for application
roles, owners, INHERIT and NOINHERIT members, with FORCE and tenant controls;
stale/unreadable metadata, closing guards and rollback; and unchecked filtered
probes. Unchanged adopted policies permit no-op and unrelated migrations.
Explicit policy removals release dependencies; policies are never silently
rebuilt. Policy predicate binding proof remains #595's named limitation.
RLS partition trees and reference data beside RLS remain refused.

Referenced PostgreSQL types use potential-path eligibility and opt-in reviewed routine source pins (DEC-2181.1–3).

**Phases 0-5 complete** (0, 1, 2, 3, 3.1, 3.5, 4 and 5), with SQL Server,
PostgreSQL and SQLite supported through the CLI. SQL Server uses `tiberius` 0.13.0
with rustls and aws-lc-rs; PostgreSQL's rustls configuration selects the same
provider; SQLite is statically linked through bundled `rusqlite` (DEC-2950.1).
The test and clippy bar is in AGENTS.md's "Local checks"; counts
change too often to record here. PostgreSQL is supported from 16, the lowest
release CI qualifies; an older server is refused by name when the connection
opens (#2151, DEC-2151.1), and 15 is #2152. SQLite (`dialect: sqlite`) manages
tables in `main` and views, opens existing files only unless `bootstrap --create`
is passed, resolves relative paths against the current working directory through
`--db` or `url_env:`, rehearses connected plans in process by default (DEC-2950.16,
DEC-2950.20), judges every plan at apply by the end-of-plan check, rehearsed or
not (DEC-3587.1), writes what `ALTER TABLE` cannot as a table rebuild (DEC-2950.33),
and refuses server-only commands, a rebuild of a table with foreign keys and
unbuilt object kinds by name; its compatibility floor is fixed at `3.35.0` (DEC-2950.4).
The copy-pastable pipelines SPEC 14.1 lists as P1 are in [CI.md](CI.md).

First-run: `init` (`--env` / `--from` / `--url-env`), with staged validation
and pbps.yml installed last so a failed onboarding run leaves no partial project.

Declarations may carry reference data (`data:`, ADR-0004), planned offline and
against a target alike; `max_data_rows` in `pbps.yml` sets when `validate` says
a block has stopped looking like reference data.

Declarations may carry database roles and their grants (`role:`, ADR-0005);
membership stays each environment's own.

PostgreSQL projects may declare standalone sequences (`sequence:`, SPEC §4.11,
DEC-2721.1): read, declared and pulled. Where the counter stands is never schema,
so advancing a sequence plans nothing and is no drift. A difference between a
declared sequence and the target's is refused by name until creating, altering,
renaming and dropping one arrive (#2721); SQL Server refuses the file by name.

A SQL Server table declares its clustered index with `clustered:` (`heap`, or
the UNIQUE constraint or index that holds the rows; absent is a clustered
primary key), and `pull` reads it (#1178, DEC-1178.1). PostgreSQL refuses the
field. Columnstore, XML, spatial and hash indexes stay limitations.

A SQL Server table, key and index declare the filegroup they sit on with
`filegroup:`, and `pull` writes it only for an object off the default (#2813,
DEC-2813.1). The filegroup must exist beforehand and is never created or
dropped; a changed one is refused by name. A system-versioned table's history
table and an indexed view's indexes are still only noticed. PostgreSQL refuses
the field.

A PostgreSQL table declares its replica identity with `replica_identity:`
(`full`, `nothing`, `primary_key`, or the UNIQUE constraint or unique index
whose index it is; absent is the default), `pull` reads it, and a plan sets it
again wherever it rebuilds the index it names (#1444, DEC-1444.1). A `USING
INDEX` identity whose index was dropped stays a limitation. SQL Server refuses
the field.

A PostgreSQL table declares its heap storage parameters with
`storage_parameters:` (a closed list: `fillfactor`, the heap `autovacuum_*`
settings, `parallel_workers`, `toast_tuple_target`, `vacuum_index_cleanup`,
`vacuum_truncate` and others), compared by value, and a change is one
`ALTER TABLE … SET/RESET` (#1441, DEC-1441.1). `toast.*` parameters stay
limitations. SQL Server refuses the field.

A PostgreSQL index, primary key and unique constraint declare their index's
storage parameters (`fillfactor` and `deduplicate_items` for a B-tree,
`fastupdate` and `gin_pending_list_limit` for GIN), each changed in place by
`ALTER INDEX … SET/RESET` and carried by a rebuild (#1442, DEC-1442.1).

A PostgreSQL table declares `unlogged: true`; a switch is one `ALTER TABLE …
SET LOGGED/UNLOGGED`, ordered by the foreign keys between the tables it
switches, and `destructive` to unlogged (#1443, DEC-1443.1). A switch to
unlogged on a table a publication lists is refused by name, by `plan --db`
and again by the apply (#1489, DEC-1489.1). Temporary tables stay
limitations.

A PostgreSQL column of a built-in element type may be an array, `T[]`. It is
pulled, rebuilt, and widened element-wise by a rewrite. Element narrowing,
scalar-to-array changes and `data:` beside an array are refused by name.
Existing enums, domains and standalone composites are referenced as
`schema.type`, scalar or array; declared enums and domains also have
`.type.yml` files and `types` identities
(#1635 slice one). Declared enums and domains can be created, dropped and
renamed (#1635 slice two, DEC-1635.3); enum labels are added and renamed in
place (slice 3a, DEC-1635.6). Resolver-selected label renames may retain
validated local CHECKs and column DEFAULTs through paired binding and a
fresh target recheck (DEC-2354.1, DEC-2354.4); unproved or offline defaults
keep their ordinary alteration. Labels are removed or reordered by
rebuilding the enum
under its uid (slice 3b, DEC-1635.7); a domain's checks, default and NOT NULL
change in place (slice 4a, DEC-1635.8); its base type and collation, and the
domains over a rebuilt enum, by rebuilding it under its uid (slice 4b,
DEC-1635.9). Declared routine signatures and argument defaults over a rebuilt
enum or domain use the existing transactional module rebuild (DEC-2392.1);
unmanaged routines and carried state the rebuild cannot restore still refuse.
References retain the current eligibility gate. References are
pinned at replay; retypes are refused, and so are row data and partition keys
over them except a scalar declared enum, which carries rows and keys a LIST
or RANGE table (#1523, DEC-1523.1, DEC-2346.1, DEC-2346.2).

A SQL Server table declares `system_time:`, its period and its system
versioning into a history table that is part of it. `pull` reads a pair whose
history has the layout the engine builds, and writes out a history name the
engine chose. Any other layout leaves the pair out by name. Such a table is
created whole, and gains a nullable column in place, its history with it;
every other change to one is refused by name (#1176, #1177, DEC-1176.1,
DEC-1177.1).

A PostgreSQL table declares `partition_by:` and its RANGE, LIST or HASH
partitions under `partitions:`, in its own file (LIST and HASH since #1632,
DEC-1632.1). `pull` reads a tree whose partitions are their
parent's and their own checks, indexes (#1577, DEC-1577.1), column defaults
and NOT NULLs (#1578, DEC-1578.1), grants on the parent and on each
partition, each its own (#1579, DEC-1579.1), persistence and storage
parameters (#1580, DEC-1580.1), foreign keys (#1632, DEC-1632.2), and
triggers, as modules on the parent and on each partition, never the clones of
the parent's row triggers (#1632, DEC-1632.3), and leaves any other tree out
whole, by name. A
tree is created whole, and a partition nobody declared is refused with the
commands that adopt it (#1170, DEC-1170.1). A partition is then added under its
standing parent, or dropped with drop intent; the apply's pre-flight refuses
the drop of a referenced partition (#1171, DEC-1171.1). A range or a list added
beside a standing DEFAULT partition takes the DEFAULT's rows of it, made as a
plain table, filled and attached (#1547, DEC-1547.1). A partition declared in a file of its own with its
parent's shape is detached and kept, under its declared names (#1544,
DEC-1544.1). A standing partition's own indexes, checks, defaults, NOT NULLs,
storage parameters and persistence change on it alone (#1581, DEC-1581.1), and
its own foreign keys (#1632, DEC-1632.2). An
unlogged partition under a key from a table outside the declarations is
refused from the catalog (#1595, DEC-1595.1). An ordinary table declared
in its parent's `partitions:` with its parent's columns is attached with its
rows, after a pre-flight count of the rows its range does not take (#1545,
DEC-1545.1); a staged plan attaches a range or list partition without the
scan, through a CHECK it validates first (#1638, DEC-1638.1). A standing parent's columns change, recursed into every partition
(#1687, DEC-1687.1), and its indexes (#1688, DEC-1688.1), keys, checks and
foreign keys (#1689, DEC-1689.1) are added and dropped, and it is renamed
(#1690, DEC-1690.1). A table is attached as the DEFAULT partition too, and
its rows another partition takes are refused before any statement (#1639,
DEC-1639.1). `partitions: external` hands a parent's partitions to another tool:
pbps manages the parent alone, refuses a partition holding anything of its
own, and `pull` declares it on pg_partman's parents and on each
`--partitions-external` (#1533, DEC-1533.1).
`pbps partitions extend` declares a range series's next partitions in the
parent's file, from the last declared range to an exclusive end the user states,
in the engine's own bound spelling; it reads no clock and creates nothing (#1789,
DEC-1789.1). `doctor` warns when a range series ends within a horizon of the
newest partition that holds a row (`partition_runway:` in `pbps.yml`, twice the
newest partition's width by default), and when the DEFAULT holds rows of a
declared partition the database lacks; a question it could not answer is its own
`-unknown` finding (#1789, DEC-1789.2). Open: `timestamptz` bounds in the
database's own zone (#1915).

A SQL Server column may name its collation (`collation:`); `pull` declares one
that differs from the database's default, and a collation change is a planned
`ALTER COLUMN` that rebuilds the keys around it (#1175, DEC-1175.1).

Offline: `plan` (`--check` / `--since` / `--base` / `--out` / `--sql` / `--dev`),
`validate` (`--since`), `fmt` (`<path>...` / `--check`), `rename`, `rename-table`, `rename-role`, `drop`,
`drop-table`, `drop-role`, `intent` (repeatable rename/drop pairs),
`move-rows` (`--max-rows` / `--reason`),
`ids fmt` (`--check`), `ids resolve`,
`partitions extend` (`--every` / `--until` / `--from`),
`docs` (`--format` / `--out` / `--title`), `explain` (`--plan`), `doctor`
(`--env`), `schema` (`--kind declaration|config|envelope`), `completions`,
`man`, `key generate` (`--out`). Every read-only command
takes `--format human|json`; `--no-input` is global. The envelope those
commands emit has a published schema of its own (`schema --kind envelope`,
`schemas/envelope.schema.json`), and a test validates each command's real
output against it.

Identities are kept as one file per declaration under `ids_dir` (default
`.pbps/ids`), mirroring the YAML tree (SPEC 5). It is the only identity record,
history included: the earlier single file `schema.ids.json` is not read (SPEC
5.4, DEC-3406.4). The layout, its `ids.*` validator codes and the sync `plan`
performs are DEC-2600.1 and DEC-2600.6 to DEC-2600.10.

Connected (each takes `--db <connection string or SQLite path>` or `--env <name>`): `pull`
(`--force` / `--data` / `--partitions-external`), `plan --db` (`--staged` / `--resolve-with` / `--assert` / `--no-rehearse`), `apply` (`--plan` /
`--checksum` / `--allow` / `--staged` /
`--resume`), `verify` (`--format json`), `diff` (`--format json`; no ledger,
DEC-3028.1), `snapshot` (`--force`), `baseline`
(`--reason`), `bootstrap` (`--sql` / `--create`), `state list` (`--limit` / `--format json`),
`state show <id>`, `state diff <id> [<id>]`, `state export <id>` (`--force`),
`state prune` (`--keep`), `unlock`, `status` (`--format json`). The historical
read/export commands also take `--format json`. Export validates declarations
before publishing them and preserves the current identity file; recovery continues
through a reviewed commit, connected plan and ordinary apply. It exports only the
current snapshot version and cannot recover historical `public_execute`.

All three intent channels now exist: the CLI commands, the YAML annotations, and
the TTY prompt of SPEC 6.3.
`depends_on:` takes every typed reference on a table, a module, a role, an enum
and a domain, as a list or an owner map, and `pbps fmt`, `plan --since` and
`state export` keep it (#2469 PR D, schema set 117). A line that reverses a
creation fact is refused naming the line (part F, DEC-2469.10). Part E, typed
remedies for ordering refusals, is open.

Phase 6 step 3: `pbps ui` serves local read views for environments, drift,
saved plans, the ledger timeline and schema documentation/ERD. Open the complete
printed URL, including its fragment. The viewer requires a per-launch token,
exact bound Host and matching Origin, and calls the same binary for every read.
Its page works offline. Phase 6 step 4 (#494) adds **Compose change**. It
records a rename, a drop reason or annotations as a reviewed commit on a new
output branch, following [ADR-0017](ADR-0017-isolated-compose.md) as qualified
by #745–#748. Its fixed `POST /api/compose/<action>` requests are the viewer's
only writes besides step 5's. Compose is Linux-only until #471 qualifies other
platforms; Windows users run it inside WSL, with the project in the WSL
filesystem (#1070). Phase 6 step 5 (#1025) adds **Plan & apply**, which runs `plan --env
--out` and `apply --plan --checksum` with a checksum a person types. Phase 6
step 6 (#1050) tests ADR-0006's refusals across every route the router's tables
hold (DEC-1050.1). See [UI.md](UI.md).

A PostgreSQL `SECURITY DEFINER` routine that a plan or `bootstrap` writes must
pin `search_path` with `pg_temp` last. The stored `proconfig` is checked
inside the writing transaction (DEC-322.1, #322). Schemas on that path that
other roles can create in are #1004.

`pbps test` replays pinned fixture revisions and tests a working-tree or
committed candidate through the ordinary deployment services in owned scratch,
on PostgreSQL and on SQL Server. It reports typed evidence without an applyable
plan file; `test --cleanup` reconciles owned dead runs. `test fixtures repin`
moves one fixture pin only after the edited SQL provably leaves the same rows
and next allocator values (DEC-1165.12, DEC-1165.13, DEC-1165.16), on both engines. A SQL Server run seals its
database READ_ONLY before any assertion (DEC-1165.15; ADR-0019).

## Live tests

**Live tests**: the SPEC §11.5 invariants plus the Phase 3, 3.5 and 3.1 ones (the
ledger round-trip, the lock admitting one holder, a failed statement rolling the
whole plan back, the rename-impact queries, the probes counting real rows, a
staged checkpoint surviving `state_json`, a cross-schema rename stopping at the
name its statement declared, the module round-trip through
`sys.sql_modules`, `doctor` reading a real edition and account, `apply` refused
for a **real least-privilege login** created and granted inside the test
container — and the reference-data path: the DML, the row read-back, drift on rows,
the pre-delete probe's dynamic SQL, and the binary end to end through
`bootstrap`, `verify`, `plan --db`, `apply` and `pull --data`; and a plan
that *creates* a table with a foreign key, applied through the real gate —
the shape the apply guard got wrong twice because nothing here applied one —
and one that adds a column, a key, a unique, an index and a foreign key to a
table already there, and one that returns a declared cell to its default) run
against a real SQL Server in Docker:
`scripts/live-tests.sh` (set `PBPS_TEST_PORT` if 14330 is taken; the engine is
pinned by digest there and in CI), or set
`PBPS_TEST_DB` and `cargo test -p pbps-mssql --test live -- --ignored`. The
script also runs `pbps-cli`'s ignored tests, which include the `plan --dev`
rehearsal. They are `#[ignore]`d so the ordinary suite stays offline; CI has a
dedicated job. PostgreSQL has its own suite and its own job:
`scripts/live-tests-pg.sh` (set `PBPS_TEST_PG_PORT` if 54320 is taken), or set
`PBPS_TEST_PG_DB` and `cargo test -p pbps-pg --test live -- --ignored`. The
script also runs `pbps-cli`'s PostgreSQL flow suite (`flow_pg`, serially: each
test creates and drops a database of its own on the same server). Its
ledger tests each work in a database of their own, created and dropped by the
test: the ledger is one pair of tables in `public`, so two tests sharing a
database would take each other's lock. They cover the same §11.5 invariants —
the round trip, the lock admitting one holder and naming it to the second, a
staged checkpoint surviving `state_json`, and a ledger that was never
initialized, one that is empty and a server that cannot be reached staying three
answers — plus what only this engine can be asked: a lock contended inside a
caller's transaction that leaves the transaction alive, a recorded time that
does not move with the reading session's `DateStyle`, and `doctor` against a
**real least-privilege role** whose every table privilege still does not let it
`ALTER` the table it does not own. When touching the emitter, the catalog queries or the ledger, run
them — they have caught four bugs the unit suite structurally could not: FK
ordering between two new tables; `EXEC()` rejecting function calls in its
argument; `sql_expression_dependencies` returning one row per referenced
*column*; and check constraints arriving as dependencies of their own table.
The module round-trip is in the same category: only a real `sys.sql_modules` can
say whether what the emitter sent is what comes back. SQLite has no container to
start, so its end-to-end CLI flow suite (`crates/pbps-cli/tests/flow_sqlite.rs`)
runs unignored as part of ordinary `cargo test`.

## Open items

### Engine-assisted planning and resolver environments

**PostgreSQL resolver planning (#615) and transactional apply of a resolved plan (#616) delivered, and SQL Server planning, sealing and the same apply checks (#2141–#2144, DEC-2144.1); staged resolved apply and the cross-engine acceptance matrix (#621) remain.**
[SPEC §9.3.2–9.3.3](SPEC.md#932-engine-assisted-planning-postgresql-planning-and-apply-delivered)
and [ADR-0016](ADR-0016-engine-assisted-planning.md) retain offline previews and
the existing SQL Server `--dev` rehearsal. Target planning accepts
`--resolve-with <profile>` (#606), with CLI > environment > project precedence.
Profiles carry a trusted Docker image and pull policy (default `never`), or a
separate scratch credential-variable reference. Selection looks up no credentials
and acquires no resources; connected summaries report `not_acquired` outside
the saved artifact, until a plan is rehearsed on the entry (#2379). A plan that needs the selected resolver runs it (#1515)
and publishes its plan after the ordinary connected checks and a fresh
recheck of the target, sealed in its final order (#1516). Existing planning
checks remain in force.
Connected `doctor` reports an advisory target
environment inventory and known official image-family suggestions for both
engines, without acquisition. It names unknown qualification requirements;
session observations do not establish the deployment context. A resolved
plan carries its sealed binding evidence (#1516), which `explain` shows from
the file (#1517), and `apply --plan` applies in one transaction, rechecking
that evidence from the target connection alone before its first statement
and after its last (#616, DEC-616.1). See
[the staged delivery plan](RESOLVER-DELIVERY.md) for #595, completed discovery
#597, and ordered implementation steps #606–#621.

The peer-verified TLS connection type (#607) was removed with the measured
profiles (#1636); the resolver uses whatever TLS each connection string asks
for. The disposable TLS fixtures, with an intercepting relay, now pin the
ordinary connection's verification on both engines.

The measured Docker (#608) and dedicated-server (#609) runtime profiles, with
their containment, process and socket observation and executable identity,
were removed by #1636 (DEC-1636.1). Analysis-scope compatibility and
deployment-context qualification remains for PostgreSQL (#610) and SQL Server
(#611): a run reproduces the target's database settings and deployer
authorization on scratch and compares the facts both engines report under the
engine's versioned rule before it can be used. SQL Server's binding adapter is
unimplemented (#619, #620).

**Windows LocalDB as SQL Server's other instance (#2271, DEC-2271.2).** The
driver admits a local named pipe with the current Windows user's integrated
authentication (DEC-2271.1), and a scratch variable may name
`Server=(localdb)\<name>;Integrated Security=SSPI`, which the engine resolves
once per run by asking the installed `SqlLocalDB.exe` for the instance's pipe.
The operator provides and starts the instance. The measured boundary is what
the `resolver-localdb` job has run, as a dedicated ordinary Windows user
against private instances of one pinned SQL Server 2025 (17.x) LocalDB
installer: **nothing is recorded as measured yet**. Everything above is
compiled for Windows and exercised on Linux for parsing, refusal, bounded
helper execution and the selector rewrite only; the pipe, SSPI, TLS over it,
the utility's real output, privileges and layout, restart timing, and which
shared SQL Server suite cases pass on LocalDB are unmeasured until that job
has run. A Linux target with a Windows scratch stays a named platform
mismatch.

The PostgreSQL target-input library (#612) captures actual historical bindings,
recorded baseline, complete requested candidate sets and prerequisite properties
on one owned snapshot. Fresh recapture compares private versioned fingerprints,
keyed under a per-process key (DEC-952.1). Unknown required coverage refuses. Connected
planning uses it through the CLI (#1515–#1517), and apply inside its own
transaction (#616). Desired-namespace
reconstruction and the managed-only binding comparison (#613) compile the
declarations on the resolver's scratch database and return, per surface,
unaffected, rebuild or unresolved; sealing (#614) and planning integration
(#615) are delivered. See [the capture contract and fixtures](RESOLVER-CAPTURE.md)
and [delivery tracking](RESOLVER-DELIVERY.md).

**Re-planned by #1528 and #1636 (DEC-1528.1, DEC-1636.1).** Selecting a
resolver gives the one resolver. Its build portability is separate from
the per-engine, per-scratch and per-platform execution evidence in the
[acceptance matrix](RESOLVER-ACCEPTANCE.md); planning, offline explanation
and resolved apply have separate rows. A server
entry runs it on a scratch server the operator supplies (#1672, DEC-1672.1); a
Docker entry on a container pbps starts from the entry's image and removes
after the run (#1674, DEC-1674.1). Either kind's `externals` stages external
objects, compared with the target (#1673, DEC-1673.1), and may be allowed to
write outside the scratch database; `pbps resolver externals` drafts that file
from the target for review (#1778, DEC-1778.1), and every run fills what the
file lacks from the target (DEC-1778.2). Before any scratch write the resolver
proves its scratch is not the target and, on the target's cluster, that its
account is confined; then, on PostgreSQL, it removes what a run killed earlier
left behind once that run's session is provably gone (#2410, DEC-2410.1; SQL
Server and Docker follow), and runs the shared compatibility qualification. Its
plan is published after the ordinary connected checks and a fresh recheck of
the target, with the target's cluster identity and the accepted limitations
sealed in its evidence (#1516, DEC-1516.1). `explain` shows that evidence
from the plan alone, in human and JSON output: the entry that ran, its
scratch kind and layout, the qualification, each surface's verdict, the
order and the prerequisites. SQL Server resolution, `--staged` and a
retained external object neither the externals file nor fill stages refuse by name
(#1517, DEC-1517.1). PostgreSQL planning and transactional apply are delivered
(#616). [Delivery tracking](RESOLVER-DELIVERY.md) has the remaining order:
SQL Server's #620 and #621, implementing
[the measured SQL Server design](RESOLVER-MSSQL.md) of #619.

Delivery is split into three stages:

1. Environment discovery, trusted candidate suggestions and compatibility
   checks for **both PostgreSQL and SQL Server**, with explicit, policy-bound
   acquisition and support for local images or dedicated scratch servers.
   Resolver qualification proves that scratch is not the target and compares
   the facts both engines report; an unreadable prerequisite refuses the
   affected resolver operation.
2. PostgreSQL creation-time binding resolution, checksum-pinned evidence and
   transactional apply/result guards; uncertainty prevents deployable output
   unless resolved, while proven cases retain the lightweight path.
3. SQL Server binding resolution after its own design and live-engine tests,
   reusing the shared infrastructure rather than PostgreSQL binding semantics.

Resolver-plan fingerprints are keyed under each environment's fingerprint key
([DEC-952.1](decisions/ledger.md#dec-952-1), #952). Without the key they test no
guess of the literals they cover, so a resolver plan and its checksum are
handled and recorded as any plan's, with no protected ledger table or reader
qualification (the design of #594, now superseded). `pbps key generate` makes a
key, and `pbps doctor` checks each environment's. A plan seals the key
identifier (#614), and `apply` under another key, or none, refuses before
connecting (#616).

Every PostgreSQL plan pins the routines outside its managed set that a role
short of a superuser can replace (DEC-319.1, #319). The pins are one HMAC per
routine under the environment's key in plan format 51 (DEC-2333.1), sealed
into the plan with the key identifier, and a refusal names each routine that
changed. `apply` refuses a changed pin before the probes, before the first
statement and before recording, and a staged run checks before and after each
step. Open follow-ups: #984 (SQL Server), #989 (narrower pin sets for keyless
environments), #994 (managed routines' owner and ACL) and #995 (NULL versus
empty ACLs).

Neither a suggested Docker image nor a successful preview is deployment proof.
Runtime/dynamic-SQL analysis, automatic custom-image synthesis, snapshot-derived
deployable plans and resolver-backed staged apply remain outside this scope.
Existing rebind protections remain until their replacements pass ADR-0016's
acceptance tests; this decision does not resolve PR #542 by documentation.

### Artifact format versions reset at the first release

Before the first release, the plan, state and schema-set formats carry no
compatibility promise.

The plan file, the state snapshot and the published editor schemas are each
several versions in, but this tool has never been released: the workspace is
`0.0.0` and there is no tag. Those numbers therefore record a history nobody
has. The snapshot reader reads the current number only and refuses an older
one by name, with the remedy: no upgrade path is kept for an artifact only an
earlier development build wrote (DEC-3406.1). **At the first tagged release,
reset `plan::CURRENT_VERSION`, `state::CURRENT_VERSION` and
`integration::SCHEMA_VERSION` to 1** (DECISIONS 145). Until then no change
moves a number: each format records a fingerprint of its own
shape beside it, a reader refuses another development build's artifact, and a
change adds no number, no archive and no history comment (DEC-2412.2,
DEC-2412.3). The reset and the first freeze follow
[docs/RELEASE-FORMATS.md](RELEASE-FORMATS.md).

### No universal connection layer

(ADR-0007, open question 11.) ODBC and ADBC
sound like an answer both to that item and to dialect breadth; they answer only
the first. A connection layer replaces `pbps-db`'s ~300 lines and none of the
type catalogue, emitter, introspection, validation or probes. ADBC is refused
for SQL Server specifically: its driver's source is not published and its
licence forbids reverse engineering, which a tool claiming "the reviewed plan is
exactly what runs" cannot accept — and a proprietary binary cannot be forked,
so it is *less* recourse than the stale crate, not more. Dialect plugins are
declined separately: no stable Rust ABI, and a plugin API would freeze
`ChangeSet` while the model still moves.

## Object kinds, by engine

The tables in this section and the two after it that sit between `generated`
comments are rendered from `pbps_dialect::support` (#2717, DEC-2717.1). Edit the
records there, then run
`PBPS_REGENERATE_STATUS=1 cargo test -p pbps-pg --test support_table`. Tests
fail when a table here differs from the records, when the PostgreSQL census
names a kind with no record, and when the loader accepts a declaration with no
record.

What a project can declare, by the leading key of the declaration file.
`refused` means the engine's validation rejects the declaration.

<!-- generated:declared -->
| Declaration | PostgreSQL | SQL Server | SQLite |
|---|---|---|---|
| `table:` | managed | managed | managed |
| `view:` | managed | managed | managed |
| `procedure:` | managed | managed | refused |
| `function:` | managed | managed | refused |
| `trigger:` | managed | managed | managed |
| `extension:` | partly held | refused | refused |
| `role:` | partly held | managed | refused |
| `enum:` | managed | refused | refused |
| `domain:` | managed | refused | refused |
| `text_search_config:` | partly held | refused | refused |
| `text_search_dictionary:` | partly held | refused | refused |
| `sequence:` | partly held | refused | refused |
| `dependency:` | refused | managed | refused |
<!-- /generated:declared -->

On PostgreSQL a `role:` is `partly held` because a plan grants to the role and
never creates it. An `extension:` and the two text search declarations are
`partly held` as the tables below say. On SQLite a `trigger:` is `managed`:
`pull` writes it, a plan compares it, a plan creates, changes and drops it
(#3093), and the rehearsal compiles one statement of each kind of write of
every table, view, virtual and shadow table (an insert, a delete, an update of
each writable column and of each name of the rowid) and reports each that does
not compile. It names a trigger only where that trigger fails alone with the
others silenced, on a connection that may write; otherwise it tells the write
and names none. Where a kind of write already failed before the plan, a column
the plan adds is a note and not a refusal, and `TEMP` triggers are not read
(#3347, DEC-3347.1).

## PostgreSQL objects and properties pbps does not hold

This list was measured on PostgreSQL 16.15 and 18.6 (#2441). Each kind was created beside one ordinary table, and then pulled, planned against a database holding it, and declared. The two versions behave the same except where a row says otherwise. The list is the explicit form of what #168 will prove mechanically.

How each kind is handled today:

- **Named.** Pull warns by name and leaves the object out. `plan --db` refuses it on a managed table. The loader rejects a declaration of it.
- **Silent.** Pull and plan say nothing. These are bugs, tracked by the issue shown.
- **Named with what needs it.** A managed type `validate` refuses (a domain over `bit(3)`, say) is left out of the pull and named, and so is every table with a column of it and every domain over it, each with the type it needed (DEC-3498.1). The written project passes `validate`. A table or type left out that has a recorded identity refuses `pull` before anything is published, saying it exists and why it was left out, never as a drop (DEC-3498.2).

### Support planned, in order of how often users meet them

<!-- generated:postgres-planned -->
| Kind | Today | Tracking |
|---|---|---|
| Extensions, as declared and versioned objects (declared, pulled, created, updated, moved and dropped, #2447; a package's types, operator classes and operators held where a declaration uses them, DEC-2447.12, DEC-2447.14; updated beside a use that already stands, DEC-2447.15) | partly held | #2447; census [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| `gist` indexes (held, DEC-2448.2) and `EXCLUDE` constraints (read, declare, add, drop, replace and retire held, DEC-2448.3, DEC-2448.4; teardown and restoration across rebuilds held, DEC-2448.5; a partitioned parent's on PostgreSQL 18 held, DEC-2448.6; a partition's own, and the detach and rebuild of a tree that holds a parent's, held, DEC-2448.7; a package's operator class and operator held, a default class of its written by name under `gist` and `gin`, DEC-2447.14, DEC-2448.10). Not held: a column of a native range or geometric type; an engine class other than the default or `inet_ops`; a collation on an expression key. `validate` names the class to write only for the packages in its default-class table | partly held | #2448 |
| Standalone sequences (read, declared and pulled, DEC-2721.1; their current value is never schema; create, drop, alter and rename next) | partly held | #2721 |
| Text search configurations and dictionaries (a user's, over the built-in parser and templates, are held and pulled, DEC-2728.1; create and drop planned, DEC-2728.2; mappings and options altered in place when nothing stale stands on them, DEC-2728.3; renamed in place within its schema, DEC-2728.5) | partly held | #2728 |
<!-- /generated:postgres-planned -->

### Silent today (bugs)

<!-- generated:postgres-silent -->
| Kind | Tracking |
|---|---|
<!-- /generated:postgres-silent -->

### Named by the catalog census

Pull names these objects and connected plan reports them as nonfatal
`plan.unheld-object` findings by default (DEC-2444.1). They remain outside
schema state. System objects, extension members, column-owned sequences, the
standalone sequences the model holds (DEC-2721.1) and column-used types are
excluded. An unreadable catalog is an error.

<!-- generated:postgres-census -->
| Kind | Tracking |
|---|---|
| Extensions | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Comments on extensions | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Publications | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Subscriptions | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Standalone sequences that are unlogged, a package's, or named with a dot | [#2721](https://github.com/pongbiphang/pbps/issues/2721) |
| User-defined operators | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Operator classes | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Extended statistics | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Event triggers | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Casts | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Collation objects | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Unused range types | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Unused multirange types | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Unused base types | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Transforms | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Large objects | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Tablespaces beyond the two defaults | [#2444](https://github.com/pongbiphang/pbps/issues/2444) |
| Text search configurations and dictionaries over a custom parser or template, or provided by a package | [#2728](https://github.com/pongbiphang/pbps/issues/2728) |
| Text search parsers and templates | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| Conversions | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| Foreign data wrappers, foreign servers and user mappings | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| User-created procedural languages | [#168](https://github.com/pongbiphang/pbps/issues/168) |
<!-- /generated:postgres-census -->

### Named properties of objects the pull holds

Pull names these in the same report-only notices (DEC-168.1). The object is
pulled all the same, and the property is not part of the declarations: no plan
sets or resets it, and a plan never refuses a table for it.

| Property | Tracking |
|---|---|
| A column's or an index column's statistics target | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| The index `CLUSTER` follows | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| Column options such as `n_distinct` | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| A column-owned sequence set `UNLOGGED` (reset after a crash) | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| `DEPENDS ON EXTENSION` | [#168](https://github.com/pongbiphang/pbps/issues/168) |
| Comments on objects other than tables, columns, a table's indexes and constraints, enums, domains and domain checks (held, DEC-2729.1 to DEC-2729.4); a partition's clones, a table's or domain's `NOT NULL` constraint and the index behind a key or exclusion constraint are among the others | [#2729](https://github.com/pongbiphang/pbps/issues/2729) |
| Security labels, by object type | [#168](https://github.com/pongbiphang/pbps/issues/168) |

A live test per supported major lists every column of every `pg_catalog` table
and fails on one that `pbps_pg::pull_coverage` has no disposition for (held,
named or irrelevant), so a property a new major adds is decided before that
major is supported.

### Named, no support planned yet

- **Indexes**
  - `hash` and `spgist` indexes;
  - `gin` over a column other than `jsonb` or `tsvector`, or over an expression,
    unless the key names a managed package's class (DEC-1984.1, DEC-2447.14);
  - an engine operator class other than the default, except `jsonb_path_ops`
    (`gin`), `inet_ops` (`gist`) and the minmax-multi and Bloom classes (`brin`);
  - a class of a schema that no managed package provides, and a package's class
    under `brin`;
  - a collation on an expression key or on a `gin` or `brin` key, or one outside
    `pg_catalog`;
  - a null ordering that is not its direction's default;
  - `NULLS NOT DISTINCT`.
- **Columns**
  - virtual generated columns (PostgreSQL 18);
  - `GENERATED BY DEFAULT` identity, and an identity sequence of another type;
  - a column with a non-default collation;
  - non-default column `STORAGE` and explicit `COMPRESSION` (#2445);
  - a default taken from a sequence owned by another column;
  - `bit` and `money` columns;
  - columns of a referenced range, multirange or user-defined base type.
- **Constraints**
  - `NOT VALID` foreign keys;
  - `NO INHERIT` checks;
  - `NOT ENFORCED` checks (PostgreSQL 18);
  - `DEFERRABLE` keys;
  - `INCLUDE` columns on a key;
  - `MATCH FULL`;
  - `SET NULL` / `SET DEFAULT` with a column list;
  - foreign keys whose internal triggers are disabled;
  - `WITHOUT OVERLAPS` keys (PostgreSQL 18).
- **Tables**
  - foreign tables;
  - table inheritance;
  - typed tables (`OF` a composite);
  - TOAST reloptions;
  - a table, or an index on it, in a non-default tablespace (#2445, #3530);
  - a partition key over an expression;
  - sub-partitioned trees;
  - row security on a partitioned table.
- **Modules**
  - materialized views;
  - views with non-default options;
  - view column defaults, including ones added after the view was baselined (#2445);
  - rewrite rules;
  - user-defined aggregates and window functions;
  - triggers that are disabled or set to `ENABLE REPLICA` / `ENABLE ALWAYS`.
- **Privileges**
  - column-level grants and `WITH GRANT OPTION`: pull names them; connected
    plan refuses them for managed grantees on managed targets, and reports
    `plan.unmanaged-grant` warnings for unmanaged grantees on those targets
    (DEC-2446.1). The advisory is outside recorded state. Schema grants keep
    their declarable-schema scope; targetless findings get no advisory;
  - default privileges (`ALTER DEFAULT PRIVILEGES`).
- **Domains**
  - a domain's base type and collation changes (#1635 slice 4b);
  - a standing `NOT VALID` domain check (#1635 slice 4a warns), and a
    standing `NOT VALID` table check, which warns the same way (DEC-2563.12).

### Not measurable in the pinned images

- PostGIS, which is not installed. It is an extension, so it falls under #2447.
- Security labels, which need a label provider.

### Held, as controls

These are held and detected as drift:
- `UNLOGGED` tables;
- `fillfactor` and the autovacuum reloptions;
- btree index reloptions;
- the default null ordering for each direction.

## SQL Server objects pbps does not hold

Read from the pull's queries on `2032bf160`, not yet measured kind by kind on
an engine as the PostgreSQL list was (#2794 does that). SQL Server has no
catalog census.

- **Named.** Pull warns by name and leaves the object, or the column, out.
- **Not read.** The pull's queries do not read the catalog view that lists the
  kind, so pull and plan say nothing about it. A declaration pulled from such a
  database can name an object the declarations do not carry: a default over a
  sequence, a module over a synonym.

<!-- generated:sqlserver -->
| Kind | Today | Tracking |
|---|---|---|
| CLR procedures, functions and triggers | named |  |
| Modules whose definition cannot be read back (`WITH ENCRYPTION`, or no `VIEW DEFINITION`) | named |  |
| Columns of a user-defined alias type | named |  |
| Sequences | not read | #2721; [#2794](https://github.com/pongbiphang/pbps/issues/2794) |
| Synonyms | not read | [#2794](https://github.com/pongbiphang/pbps/issues/2794) |
| User-defined table types | not read | [#2794](https://github.com/pongbiphang/pbps/issues/2794) |
| Security policies | not read | [#2794](https://github.com/pongbiphang/pbps/issues/2794) |
| Database-level DDL triggers | not read | [#2794](https://github.com/pongbiphang/pbps/issues/2794) |
<!-- /generated:sqlserver -->

**Commands refused by name on SQL Server.** A project on SQL Server has no
extensions, declared enum or domain types, or text search configurations and
dictionaries, so `drop-extension`, `drop-search`, `pull --extension`, and the
`intent` flags `--drop-extension`, `--rename-type`, `--drop-type`,
`--rename-search` and `--drop-search` are refused before identity is read, in a
sentence that names the engine (#3465, DEC-3465.1). Nothing is recorded. A
misspelt name of an object SQL Server does have (a role, a table, a column) is
still answered as a likely typo. Partitions are refused later, by the engine,
in its own words.

## SQLite objects and properties pbps does not hold

Measured against the bundled SQLite (`rusqlite`, DEC-2950.1). SQLite manages
tables (in `main`), views and triggers (#3093), with indexes, primary keys,
unique constraints, checks and foreign keys. A trigger on a table or view that
is not read is left out with it.

- **Named.** Pull warns by name and leaves the object out. `validate` refuses
  declarations of kinds SQLite does not have (procedures, functions, roles,
  extensions, declared types, text search, sequences, cross-database
  dependencies).

<!-- generated:sqlite -->
| Kind | Today | Tracking |
|---|---|---|
| Virtual tables (including FTS and R-Tree) | named |  |
| Views with a column list | named |  |
| Objects in `temp` or attached databases | named |  |
<!-- /generated:sqlite -->

### Refused or not built yet on SQLite

- **Not built yet (`validate` refuses by name):** declared rows (`data:`),
  generated/computed columns, column or index collations, expression indexes.
- **Trigger declarations `validate` refuses:** `INSTEAD OF` on a table,
  `BEFORE` or `AFTER` on a view, and an `UPDATE OF` column its table does not
  have (DEC-3093.7).
- **Trigger plans refused by name:** one that leaves a kept trigger naming a
  column, table or view it removes or renames, as the bundled SQLite resolves
  the trigger against the result, with or without a database (DEC-3093.6,
  DEC-3171.1); `--staged` with a trigger made again; and a column drop, or a view
  change, that an undeclared trigger stands in the way of.
- **Written by a table rebuild**, planned against a database only (SPEC 9,
  DEC-2950.33): changes SQLite's `ALTER TABLE` cannot express (a column's type or
  default, a primary key or unique constraint, the drop of an unnamed
  constraint). A column `ADD COLUMN` takes may be added, and a column `DROP COLUMN` takes
  dropped, or dropped and added again under one name, by the same plan
  (DEC-3544.1, DEC-3544.2, DEC-3544.3), and the table renamed first
  (DEC-3544.4). A `NOT NULL` column with no default is written by the rebuild, and
  the copy refuses a table that has rows (DEC-3544.5); so is a column with a
  default `ADD COLUMN` refuses, holding NULL in the rows that exist where it may
  and the default where it may not (DEC-3544.6). A column renamed beside a rebuild is made
  by the engine's own rename first (DEC-3544.9). A column named `rowid`, `_rowid_` or `oid` is refused when added or dropped,
  by the engine's fact and what a rebuild would do to its readers (DEC-3544.10). A table with a foreign key
  in or out is rebuilt like any other (DEC-2950.43); a plan that would change
  which of two children of one parent is newer, or move a key that names no
  column, is refused while it is made. A retype that moves no value is not one
  of these: it is written into the table's stored text, gated as `schema-text`
  (DEC-3485.1).
- **Named by pull as properties of held tables:** `STRICT`, `WITHOUT ROWID`,
  `AUTOINCREMENT`, column collations, generated columns; constraints or indexes
  with conflict clauses, key collations, key directions on constraints,
  `DEFERRABLE`, `INITIALLY`, `MATCH`, or expression keys are left out by name.
- **Server-only commands and flags (refused by name):** `--resolve-with` /
  `resolve_with:`, `resolver externals`, `plan --dev` / `dev:`, `plan --assert`,
  `pbps test` / `test fixtures repin`, `convert`, `rebuild-table`,
  `partitions extend`, `pull --data` / `--partitions-external` / `--extension`,
  and role/extension/search/exclusion/type/partition intent commands.

## Roadmap

**Phase 3.1 is complete** — the usability foundation of SPEC 14, and every P0 row
of 14.1. It was placed ahead of the next dialect deliberately: broadening the
object model improves coverage, but these improve the first hour and every
failure after it.

**Phase 4, depth on SQL Server before breadth across engines**, is complete as
scoped: declarative reference data (ADR-0004), roles and grants (ADR-0005),
the `policies:` block and the first built-in analyzer catalogue (ADR-0008).

Reference data is **built**, both halves: the `data:` block, its `exact` and
`ensure` modes, the round trip through `fmt`, the rules `validate` reports, the
typed row changes with the `data-update` and `data-delete` risk classes, the
DML and its ordering; and against a target, the row read-back into `state_json`
under the recorded or declared scope, the row half of the drift comparison, a
saved plan that carries which rows the recorded state must cover, the
pre-delete probe counting the rows that still reference the row, and
`pull --data`. ADR-0004 lists the decisions taken on the way under
"Implementation status".

Roles and grants (ADR-0005) are **built**: the `role:` file, `r_` uids in the
ids file, `rename-role` / `drop-role` and the other two intent channels, the
differ with `revoke` (gated) and `grant-widen` (labelled, never gated), the
T-SQL, the catalog read-back, drift under the managed set, `validate`'s
target rule and `pull`. ADR-0005 lists the decisions taken on the way.

The `policies:` block and the first analyzer catalogue (ADR-0008) are
**built**: rules and suppressions in `pbps.yml`, `validate` (with `--since`)
at the declaration point, `plan` and `plan --db` at the plan point with the
findings carried in the saved plan, and refusal of the plan at `error` before
anything is written. ADR-0008 lists the decisions taken on the way.

Depth before breadth was chosen against the obvious ordering — engine count is
what every comparison table measures — because a second dialect doubles the
surface every later feature is built twice for, and does it while the first
engine still cannot express an organization's own rules. The reasoning is in
SPEC 12 and open question 9.

**Phase 5, the PostgreSQL dialect, is complete as scoped.** The CLI drives
both engines. PostgreSQL now has connected ledger operations, transactional
and staged apply, reference data, grants, probes, rename impact and cost
estimates. The PostgreSQL CLI
live suite checks the §11.5 invariants, and the follow-ups split from step 10
are complete. Deferred review findings and unsupported constructs remain
tracked separately; phase completion does not remove those limits.

The design was grounded in measurements on a real PostgreSQL before dialect
implementation. The ADRs now distinguish what the completed live suites
measure from the remaining limits:
[ADR-0009](ADR-0009-postgres-modules.md) (modules — overloading makes the
identity name plus argument types, which ADR-0002 anticipated),
[ADR-0010](ADR-0010-postgres-privileges.md) (privileges — the role is not the
portable unit, the collision ADR-0005 recorded),
[ADR-0011](ADR-0011-dialect-seam-under-a-second-engine.md) (the dialect seam:
what Phase 0 got right, and three amendments),
[ADR-0012](ADR-0012-postgres-type-catalogue.md) (the type catalogue, and why
"safe" and "cheap" are different axes),
[ADR-0013](ADR-0013-postgres-reference-data.md) (reference data — the
collision ADR-0004 never recorded) and
[ADR-0014](ADR-0014-driver-seam-tested.md) (what a second driver costs
`pbps-db`, measured with a spike). Each ADR's "Placement" section says what
lands with the first PostgreSQL commits and what must land before them; the
model changes come first, because format is the most expensive thing here to
change late. The seam preparation the ADRs place *before* the crate has landed
(DECISIONS 193–195): the server error code is text, the transaction framing is
the dialect's, the shared definition scanner nests block comments, and the
dialect crate's header states reasons that hold. ADR-0009 §1's model change has
landed with them (DECISIONS 200–203): a module is keyed by a typed `ModuleId`,
namespace sharing and overloading are dialect questions, and the state snapshot
and the saved plan bumped to 6 and 5 — every older snapshot refused, because
the meaning of the module map changed and a partial reading of it would be a
silent wrong answer. So has the declared record of ADR-0009 §2.2 and ADR-0013
§3–§4 (DECISIONS 207–209): the state keeps what each object was declared as
beside what it read back, the differ compares declared against declared and
falls back to the read-back where nothing was recorded, and the snapshot is 7
with 6 still readable. That fixed a shipped loop on SQL Server — a check or a
filtered index restated on every connected plan — and left the bindings'
recording, which needs a search path, to the PostgreSQL crate. And the
permission widening of ADR-0010 §6 (DECISIONS 210–211): `Permission` is the
union of the engines' words, SQL Server refuses the five it lacks from one
table in `validate`, `emit` and the read-back, role existence is a dialect
capability SQL Server answers `true` to, and the editor schema lists the words
(schema version 7). With that, the three model-format steps of Phase 5 are in.

The following step record describes how Phase 5 landed, including limitations
that later steps or follow-ups addressed. Step 1 of ten (issue #75) made the
**connected** boundary polymorphic — `pbps_db::Conn` is an enum over `tiberius` and
`tokio_postgres`, one module per driver, and the 22 `pbps-mssql` functions that
take `&mut Conn` are untouched (DECISIONS 225). `pbps-pg` was introduced without a
driver dependency, initially refusing every part not yet built. Two long-standing
seam defects landed with it: `normalize_definition` now takes each engine's own
lexis instead of inheriting SQL Server's scanner (DECISIONS 226), and
`normalize_type` has a stated contract under which `serial` is refused rather
than normalized (DECISIONS 227; the loader now holds a bare `type: serial` as
an integer with an owned sequence, DEC-1631.1). A PostgreSQL live suite runs against a
digest-pinned server, and found on its first connection that the seam panicked
where two rustls providers were compiled in (DECISIONS 228).

Step 2 of ten (issue #77) is the **type catalogue**: what the engine spells
back, and how safe it is to change one type into another. Every row was
measured on the pinned server and the live suite re-measures it — each declared
spelling created and read back through `format_type`, and a twenty-by-twenty
matrix of `ALTER COLUMN ... TYPE` on an empty table, which is what defines
`Incompatible` (DECISIONS 240, 243). The catalogue is closed and its bounds are
the engine's rather than SQL Server's, including two the engine does not
enforce for you. Two declarations are refused for a reason that is not about
PostgreSQL at all: an array, and a precision on `time` or `timestamp`, which
this engine spells inside the name (`timestamp(3) with time zone`) and a
`ColumnType` has nowhere to put — the model change that lifts both is issue
#130 (DECISIONS 242). ADR-0012 §3's boundary is written down with the catalogue
rather than with the estimate that will use it: `integer -> bigint` rewrites a
million-row table under a lock that blocks readers and is still `Safe`, because
risk is about loss and never about duration (DECISIONS 241).

Step 3 of ten (issue #78) is **introspection**, and it keeps the SQL Server
crate's split for the reason that split exists: only `catalog` runs SQL, and
the assembler it hands rows to is a function of its input that every rule can
be tested through. Reads pin the canonical empty `search_path` and put back
whatever the session had — measured, the same database renders `REFERENCES
p(id)` under one path and `REFERENCES public.p(id)` under another, and two
operators comparing those took a snapshot each of drift nobody caused
(ADR-0013 §3). The three verbatim expressions arrive as the engine respelled
them and are carried through untouched, because the state's `declared` record
is what makes that comparison honest and a normalizer here would hide it.

The whole read is one `REPEATABLE READ READ ONLY` transaction (DECISIONS 250):
five autocommit statements are five snapshots, and a table dropped between two
of them comes back as a live table with no columns at all — which assembles
cleanly and plans as a table whose every column was deleted.

What the model cannot hold is **named rather than missing**, which is most of
this step. Whether the object is also carried depends on what the difference is
about — a property of the object is left out, a fact about the rows already
there is carried (DECISIONS 251): an unsupported partitioned or foreign table, or a type the catalogue
cannot spell, a virtual generated column (a stored one is held, DEC-1168.1),
`GENERATED BY DEFAULT`, an index method other
than `btree`, `gin`, `gist` and `brin`, a BRIN index over a column of a type the model has no class for, or under
a class that is not the engine's for the key's type (DEC-2449.2), a GIN index
over a column other than `jsonb` and `tsvector`, or over an expression, without a
managed package's class (GIN over `jsonb` is held under `jsonb_ops` and
`jsonb_path_ops`, DEC-1169.1, and over `tsvector` under its default, DEC-1984.1),
an engine class other than the default, `jsonb_path_ops`, `inet_ops` and BRIN's
minmax-multi and Bloom classes (an expression key under an engine default is held
whatever the class stores, DEC-2448.8), a key collation
that is not a `pg_catalog` collation of a column key (DEC-2448.2), a class a
schema owns that no managed package provides (a package's class is held and
pinned, DEC-2447.14, and under GiST and GIN its default is written by name,
DEC-2448.10), a
null ordering that is not its direction's default, and an exclusion constraint of a method other than `btree` and `gist`, over
a key class the method does not hold, or of an operator no managed package
provides. An exclusion constraint of a partitioned parent, which PostgreSQL 18
alone has, and a partition's own are held (DEC-2448.6, DEC-2448.7). A foreign key whose action is `RESTRICT` is held as `restrict`, never as
`NO ACTION` (DEC-1633.1). Such a key used to be left out of the pull and named.
A project that declared it as `no_action` now gets a plan that drops the key and
adds it back as declared, so applying it turns the database's `RESTRICT` into `NO
ACTION`. To keep `RESTRICT`, declare `restrict` before applying. A constraint of a kind this reader has never seen is reported
with its own definition rather than folded into the nearest kind it knows; the
`NOT NULL` rows PostgreSQL 18 added to `pg_constraint` are what that rule is
for (DECISIONS 247).

Step 4 of ten (issue #79) is the **emitter**: `CREATE`, `ALTER` and `DROP` for
tables, columns, keys, constraints and indexes. Every statement it writes sets
the write `search_path` — the object's own schema, then the project's
configured extras — and gives it back in the same batch, because the three
verbatim expressions the model holds bind an unqualified name at creation and
all three are *refused* under a path that is only the object's own schema
(ADR-0013 §3, DECISIONS 259). The two settings that decide how a definition
parses cannot ride there at all: a simple query is lexed as a whole before any
of it runs, so `standard_conforming_strings = on` and `check_function_bodies =
on` are pinned by the transaction framing, the earlier batch a transactional
apply runs (DECISIONS 260), and so are the seven that decide what a declared
expression *means* or what a conversion writes back — `DateStyle`, `TimeZone`,
`IntervalStyle`, `timezone_abbreviations`, `transform_null_equals`,
`bytea_output` and `extra_float_digits`, with `xmloption = content` beside
them since DEC-1634.1. They are fixed rather than
per-object — `TimeZone` is the target database's own zone, which the plan
records and `apply` requires again (DEC-1916.1) — and measured, the same check constraint stores a different day,
a different instant, an interval with the opposite sign, a time fifteen and a
half hours out, and a predicate that is no longer the one that was written —
without a word (DECISIONS 267). A staged apply opens no
transaction and needs the same pin on its connection; it lands with the ledger
in step 8, which is the step that builds that connection.

Four refusals are the step's substance rather than its edges. A bare-literal
default on a setting-sensitive column is refused offline with the resolved
spelling named — measured, the same declaration stores 2026-01-02 under
`DateStyle` MDY and 2026-02-01 under DMY, silently either way (DECISIONS 261). A
type change this engine will not make on its own is refused where the plan is
built, with `USING` named and the two-step remedy, and never performed under a
cast nobody declared (ADR-0012 §5, DECISIONS 263) unless a person recorded the
expression with `pbps convert` (DEC-2331.1), and so is one it *will*
make but only by consulting the session: a change that gains or loses the time
zone stores a different instant depending on the zone the applying session
happens to hold, so it is refused by name with the zone written out in the
remedy (DECISIONS 268). And `online` becomes
`CONCURRENTLY` only for an index with no filter, because a concurrent build
cannot share a batch with the path a filter would be bound under — the
statement says `non_transactional` and `own_batch` about itself, so a plan
carrying one is refused at plan time rather than halfway through an apply
(DECISIONS 262).

Two rules came out of the emitter's own fixpoint rather than from the issue.
A table the pull would never read is refused offline — a schema of
`pg_catalog`, `information_schema` or any name beginning with `pg_`, or a table
called `public.__pbps_state` or `public.__pbps_lock`, the two ledger tables
(DECISIONS 274 and 284) — and a schema named `$user`, which every `search_path` reads
as the deploying role's own schema however it is quoted, so the table would be
created and its unqualified names would bind somewhere else (DECISIONS 275).
The pull never reads the first group — and
`pg_temp` is worse than invisible: measured, it is the parser's alias for the
session's temporary schema, so the declaration yields a `pg_temp_58.t` that
disappears with the connection (DECISIONS 273). And a nullable primary key
column. SQL Server refuses the table; measured, this engine
accepts it and sets `NOT NULL` itself, so the declaration and the database
disagree from the moment the table exists and the `DROP NOT NULL` that would put
it back is refused for ever (DECISIONS 266).

The structural validator subsequently landed in
[PR #474](https://github.com/pongbiphang/pbps/pull/474) for #156, superseding
[#175](https://github.com/pongbiphang/pbps/issues/175#issuecomment-5651660572).
`Postgres::validate_table` now checks nonempty keys and existing local columns,
repeated primary/unique columns, matching nonempty foreign-key lists, included
column existence, and empty CHECK/filter expressions
([DECISIONS 452](decisions/data/declared.md#decision-452)). Its unit and emitted-DDL live matrix preserve
PostgreSQL's legal repeated index/INCLUDE and local foreign-key columns.
Index width and key-type eligibility remain target questions: server build
limits and installed operator classes can make a declaration valid, so the
offline validator does not infer them from stock PostgreSQL. Separate deferred
FK checks remain: the column-count boundary in
[#475](https://github.com/pongbiphang/pbps/issues/475) and repeated referenced
columns in [#476](https://github.com/pongbiphang/pbps/issues/476).

`CREATE TABLE` names `USING heap` rather than leaving the access method to
`default_table_access_method`: the reader accepts only heap, so a table created
under another method is created successfully and then unreadable as a managed
one. It is a clause and not a session pin because a clause survives the rendered
`--sql` script, which carries no framing (DECISIONS 272).

The live suite runs the three shapes issue #79 named — a created table with a
foreign key, a table already there gaining a column, a key, a unique, an index
and a foreign key, and a bootstrap whose next plan must be empty — each as
emit, read back, compare, against a plan the differ produced.

Step 5 of ten (issue #80) is **modules**, and its finding is that
`CREATE OR ALTER` was buying grant preservation on the other engine and this one
will not sell it. So every module change is a drop and a create, always — the
conditional was removed because *which* edits `CREATE OR REPLACE` can express is
decided by text §8.2 forbids parsing, and measured, the replace path drops
`reloptions` anyway (ADR-0009 §3). A trigger is the one kind whose emitted
prefix is not the SQL Server shape: this grammar puts the table after the event
list, so the table is in the identity **and** in the body, and a declaration
where the two disagree is refused offline — measured, the engine accepts it
without a word and the mismatch only surfaces a plan later (DECISIONS 302).
Since #3438 one change is not a drop and a create: an edited function or
procedure is replaced where it stands when a scratch holding the recorded state
accepted `CREATE OR REPLACE` and nothing stored depends on it (DEC-3438.2).
A routine argument became its own text type, which closes issue #59: measured,
of one function's twelve identity arguments the column catalogue knows three by
name, and the rest are arrays, a quoted name whose case the engine keeps, and a
schema-qualified domain (DECISIONS 301, 303).

The pull reads views, routines and triggers back, cutting the declaration out of
the statement the engine deparses by stepping over the name rather than
searching for a bracket; a statement it cannot cut is named and left out, never
recorded with an empty body (DECISIONS 304). Extension-owned objects are left
out silently, because they are somebody else's objects and not a limitation of
the model (DECISIONS 305).

What a connected plan has to know before it rebuilds one is read from the
catalog and not from a list: an ACL, a revocation from `PUBLIC` that is the
*absence* of a row, an owner a rebuild would transfer, `reloptions`, a view
column default in `pg_attrdef`, a trigger's `tgenabled`, and the grants a *new*
object would arrive with from `pg_default_acl`. Almost every one of them still refuses:
step 6 made a grant to a declared role expressible, and what re-emits it after
the `CREATE` is #248. The one exception is a routine's missing default
`EXECUTE` to `PUBLIC`, which issue #318 made a change a plan can carry — so it
is accepted where the plan carries it, and refuses where it does not
(DECISIONS 517). The read is taken under the object's own
lock where the account can take one — a view's own, a trigger's parent table's,
a routine's `pg_proc` row lock — and says so where nothing serialized it, which
is the honest answer for the accounts this tool is built for. The dependency
enumeration is over every reverse `pg_depend` edge and not only modules: an
undeclared or unrepresentable dependent refuses and is named, a declared one is
what the plan has to drop and restore around the rebuild, `DROP … CASCADE` is
never written, and a caller only a name scan can see is **reported** — a name is
not an identity where routines overload. And a same-named object this plan
introduces on a module's write path rebuilds that module in the same plan rather
than one plan late, on a name and a path rather than a position (DECISIONS 307).
These paths initially ran only through the dialect live suite; step 10 and
its connected-check follow-ups now exercise them through the CLI too.

**Step 8 is in**: the ledger, the lock and `doctor` (DECISIONS 284–292). The
two tables live in `public` — the schema every database is created with, and
the one grant narrower than the `CREATE` on the database a `pbps` schema of its
own would need — and the qualified spelling now belongs to each dialect, with
`pbps-db` keeping only the two names that are the same on both. The lock stays
a table, because an advisory lock dies with the session that took it and this
one exists to survive a pipeline that did; it is taken with `ON CONFLICT DO
NOTHING`, because a failed statement here aborts the caller's whole transaction
and the other dialect's "insert, then name the holder" would leave nothing to
answer with. Times are defaulted from `clock_timestamp()` and rendered by
`to_char`, so two entries of one transaction are not simultaneous and a session
that renders dates its own way does not move the history. And DDL here is
authorized by **ownership**: measured, a role holding every privilege PostgreSQL
has to give on a table cannot alter it (SPEC 9.5, the deployment account). The
staged apply's session pins land with it
(`Dialect::session_pins`), which is what `transaction_framing` said step 8 owed
it.

Five things review found, each measured (DECISIONS 293–297):
`CREATE TABLE IF NOT EXISTS` is refused for want of `CREATE` on the schema **even when the table is already there**, so the ledger's
DDL is not sent when the catalog says there is nothing to create; and
`has_table_privilege` answers `true` for a table in a schema the role may not
enter, so `USAGE` is required wherever objects are used and not only where they
are created — on the ledger's schema, and on the schema of a referenced foreign
key target, which also wants the `SELECT` its probe performs. And that target
may be a **partitioned** table, which this model cannot hold and somebody else's
schema may perfectly well contain: filtered to ordinary tables it read as
absent, and an absent securable is asked for nothing. The last two are the ledger
again, and one shape: tolerating an error is only tolerable in autocommit,
because inside a transaction that error aborts it — so every arm that turns a
failure into a value runs under a savepoint, `is_initialized`'s `42P01`
included; and a tolerated `42P07` is verified against the catalog rather than
believed, because it names *a* relation the DDL would create and not the
ledger.

Step 7 of ten (issue #82) is **reference data**, the connected half of ADR-0004
on this engine. Two of ADR-0013's findings are places where following the SQL
Server rule produces a tool that is confidently wrong. The pre-delete probe
counts **every** foreign key and never reads `convalidated`: it looks exactly
like the `is_disabled` flag the other probe skips a key by, and measured, it
means the opposite — a `NOT VALID` key still refuses both a violating insert and
the parent's delete (DECISIONS 320). And an identity-keyed `data:` block is
**refused** rather than pinned: measured, `OVERRIDING SYSTEM VALUE` leaves the
sequence behind, so the deployment verifies clean and the application's next
insert fails on the primary key (DECISIONS 321).

What pbps renders is setting-independent by construction rather than by scope —
`E'…'` with backslashes doubled, `decode('…','hex')` for a `bytea` — because a
write takes no settings scope and canonical hex under
`standard_conforming_strings = off` is *accepted* while storing different bytes
(DECISIONS 319). The read-back renders every column with one expression and
lets the canonical scope fix the spelling, which is where this engine differs
from the other's per-type `CONVERT` styles (DECISIONS 322), and it recognises a
literal default through the cast this engine welds on, or a declaration that
omits a column and one that spells it would stop comparing equal
(DECISIONS 323). Each row statement is a `DO` block, so the write and the
checks that hold it to what the plan reviewed are one statement even under a
staged apply (DECISIONS 328), and the delete's guard locks the parent row —
this engine's own foreign-key machinery takes a `FOR KEY SHARE` there, so a
child arriving after the probe waits for the delete instead of racing it
(DECISIONS 326). The probe's dynamic SQL runs through `query_to_xml`, which is
this engine's only way to run generated SQL from inside the one `SELECT` a
probe is (DECISIONS 325).

Every comparison this step makes is a comparison of *text* — both sides through
the column's type, byte for byte under `COLLATE "C"` — on the read path and the
write path alike, so a column whose collation calls two spellings equal cannot
hide a hand edit, and a `json` cell is compared like any other despite the type
having no `=` at all (DECISIONS 329, 330, 331). The delete's guard leaves out
the one row it is about to remove, so a self-referencing row can be deleted
(330), and refuses rather than trusting a count row-level security has filtered,
because this engine's referential actions are not filtered by it (329). A write
left to a default the probe cannot evaluate, on a column a live foreign key into
the deleted row's table spans, is refused before the first statement, as
DECISIONS 124 asks (331). The probe reads every key the delete will meet: a
relation only where its key reaches it, `ONLY` for an inheritance parent and
in full for a partitioned one (334); a table the session cannot count through,
filtered by a policy or unreadable outright, as a refusal rather than a zero
(333, 335); and a session is refused for what its grants leave it unable to
count — the schema first, then the table or its columns — not for lacking a
grant on the whole table (340, 342). The count is over stored keys and
columns: a plan that deletes rows of a table and also changes what references
it is refused at plan time rather than simulated (DEC-3439.1). Every probe answers in `int4`, the width
the runner reads, clamped rather than overflowing (342, 343); a key
column an insert leaves to an identity is refused (343); a key whose delete
action this session will not run — triggers disabled, or the replica role —
is not one the delete meets (344); and the guard's own policy check asks
about the referencing relations, not the catalog's per-partition copies of
their keys (346); a NULL an update leaves alone
is a NULL of the tuple it writes (349), and a default spelled `CAST(NULL AS
type)` is that NULL (350) — and, this engine keeping no NULL default at all, a
column declaring one is refused at the declaration (351). A stored key is
compared under the referenced column's collation and through the operator the
constraint records (352), and the parent's own readability is asked before
its children are counted (354); a default is a literal in every spelling this
engine reads one (355), `UESCAPE` included (356), and the cast scanners read a
string as the engine does (357), a comment in a default being whitespace (358), inside a cast too (359), and a
number a number in every base (360); a typed NULL default is refused only where
the engine erases it, a NULL of the column's own unmodified type (361), read past
any comment inside the type (362), a line comment ending at either newline and a
comment standing as the gap around `AS` (363), a string, a `)` or a quoted identifier closing its own token before `AS` and a `pg_catalog.` qualification or quotes on the cast type read as the grammar reads them (364), and a sign read through the trivia, groupings and casts before its operand (365), and an inserted parent row meeting an arriving child under the referenced column's collation (366), and a typed literal read as the constant it is (367), with only an interval qualifier admitted after its string (368), and a Unicode-escaped type name read as the name it spells (369).

The key-collision check is the engine's, asked under the key column's own
collation — measured, `collisdeterministic` says nothing about case, so a rule
reading it would refuse a valid declaration — and offline `validate` therefore
**says it did not check** rather than reporting clean, through a new
`Dialect::declaration_notes` (DECISIONS 327).

Not in this step: at the time the CLI still refused the `postgres` dialect
outright (`main.rs`'s `dialect()`), so the end-to-end path through
`bootstrap`, `verify`, `plan --db`, `apply` and `pull --data` could not be
exercised through the binary until step 10 wired it. Everything above is
covered by the dialect's own live suite. Composite keys remain deferred, as in
ADR-0004.

**Step 6 is in**: roles and privileges (issue #81, DECISIONS 370–375). The
principal is the *cluster's*, so `manages_roles` answers `false` and the differ
builds no `CreateRole`, `DropRole` or `RenameRole` at all on such a dialect — a
declared role is granted rather than created, because refusing it would refuse
the only way a role ever comes under management here; a dropped role has its
grants revoked and is left standing; a rename emits nothing, because an ACL
entry holds the role's oid and every grant already followed it — behind a
connected check whose evidence is the **old** name's absence, since with both
names in the cluster they are two principals and an empty plan would record the
wrong one as holding the grants (DECISIONS 377). The emitter
keeps all five arms and the three it refuses name the statement a human runs.

`validate_role` lands ADR-0010 §1, §2 and §6 offline: a grant in a schema the
role has no `usage` on is a **refusal**, because the plan applies cleanly and
the role still cannot read the table; a table permission on a `schema::` target
is refused naming the object grants to write, because
`GRANT … ON ALL TABLES IN SCHEMA` is one-shot and `ALTER DEFAULT PRIVILEGES`
covers only what one role creates; and the two words this engine lacks are
refused by name, as is a bare object name for an overloaded routine.

The read-back's finding is that the engine's **default** is the zero point and
not drift (DECISIONS 371). A NULL ACL is expanded with the engine's own
`acldefault` — never a table written here, which would have been wrong on one
of the two servers the suite now runs — and an entry out of that default, or
one whose grantee is the object's owner, is reported rather than compared:
counted as grants, the plan after a successful apply would revoke what the
apply had just produced. `PUBLIC` is context both ways, including the half that
is the *absence* of a row.

Sweeping that read found two holes of one shape (DECISIONS 376). The relation
arm filtered to the kinds the model declares, and measured, a `GRANT SELECT` on
a materialized view or a partitioned table lands in `relacl` all the same — so
a role read as holding nothing there. Widening it exposed the second:
`pg_class.relkind` and `pg_proc.prokind` overlap, `f` being a foreign table in
one alphabet and a function in the other, so a grant on a foreign table would
have come back as a grant on a *function* of that name. The catalogs are now
enumerated from the engine — PostgreSQL 18 has fourteen `aclitem[]` columns —
and the eight whose targets no declaration can name are reported rather than
dropped, with a live test that fails when a release adds a fifteenth. A third
of the same family came from review: a routine's arguments now travel as rows
rather than as a rendered signature, because a type named `amount,type` puts
the argument separator inside an argument (DECISIONS 378).

Two costs the rules imposed rather than the code: the live suite and the
`live-pg` CI job now start a pinned PostgreSQL **16** beside the pinned 18,
because `maintain` arrived in 17 and no single server can show both halves; and
every test in that section acts through a `LOGIN` role, because a superuser
does not consult an ACL at all. Step 10 subsequently connected these paths
to the CLI.

Step 9 of ten (issue #84) is **pre-flight, rename impact and the estimate**,
and each of the three found the same thing in a different place: the construct
that looks like the answer here answers a different question.

The probes are derived from the plan and count rows (SPEC §7.5) — a `NOT NULL`
tightening, a narrowing conversion, a unique constraint, a primary key, a check
and a foreign key. Two of them cannot be written the way the SQL Server crate
writes them. A conversion probe shaped as a cast reports a table **clean** that
the statement then refuses: measured, `'abcde'::varchar(4)` is `'abcd'` and the
`ALTER` over the same value is `value too long`, because a cast is an explicit
conversion and the `ALTER` is an assignment (DECISIONS 387). And a duplicate
count has to exclude a key holding any NULL, because `UNIQUE` here is `NULLS
DISTINCT` and `GROUP BY` is not — ported across unchanged it refused a plan the
engine accepts (391). The rest is the boundary arithmetic each target really
performs: the rounded value, the asymmetric float boundary, `NaN` and infinity
sorting greatest, and a float overflow threshold written as the engine's own
`2^128 - 2^103` (388–390). Every probe counts the rows the statement will
**meet** rather than the rows standing now, so the ordinary flow — declare the
parent rows, declare the key that references them — is not refused for a
violation the plan itself removes; and the orphan count compares under the
referenced column's collation, spliced in from the catalog, because two columns
collated differently cannot be compared at all (393). What a probe may
**measure** was bounded too, and the bound is gone: probes used to run before
the deployment's framing pinned the session, so a length taken over a rendering
any pinned setting moves was not the length the statement took — measured, a
`bytea` prints longer under the operator's session and an `interval` prints
shorter, so the same probe refused a valid plan in one case and cleared a
doomed statement in the other. 406 answered that with an allow-list; #257
answered it with the ordering, and `run_probes` now pins the session before it
asks anything. The allow-list widened to every type the catalogue holds, each
measured to agree with the engine on the same character, and the one thing left
out is a rendering no pin reaches — `money`, through `lc_monetary` (415). And a check on a table this plan retypes a
column of is not probed at all: the conversion runs at rank 9 and the check is
added at rank 13, so measured, a `numeric(10,2)` holding `1.50` converted to
`numeric(10,0)` and then given `CHECK (v = round(v))` is accepted by the engine
and counted as a violation by a probe over the stored value. A retype is the one
plan change that leaves a probe able to run and quietly wrong, where a rename or
an added column makes it fail loudly and the runner says so (410). A binary
float is measured in its own domain and never through `numeric`: measured,
`(-9223372036854775808::float8)::numeric` is `-9223372036854780000`, so the
conversion probe called `-2^63` out of range for a `bigint` that stores it
exactly, and the same rounding put the largest `double precision` that becomes
a `real` past the overflow threshold. Both boundaries now compare as `float8`,
while an exact source keeps the exact domain — which is the domain its own
`ALTER` converts in (411). The same rule reached the calendar test last: a
range probe excludes the sentinels its target accepts, and the temporal arm was
the one that did not — measured, a `date` holding `infinity` becomes a
`timestamp` holding `infinity`, so the count refused a plan this engine takes,
while `'294277-01-01'` is still counted and still `22008` (412). A key between
two tables the *plan* creates was compared as text for the same reason one
level down: `InsertRow` types every non-key column and the row key is what a
foreign key points at, so a parent spelling its key `1.0` and a child spelling
its `1.00` counted an orphan the engine did not have. The types are in
`Change::CreateTable` already, and the other dialect had been reading them
there all along (413). And the missing-value count stopped believing a lexical
marker: measured, `DEFAULT NULLIF(1, 2)` fills every row and `NULLIF(1, 1)` is
`23502`, so the count is kept only for the two values this crate can read
without running anything — no default, and a literal `NULL` (414).

Rename impact (§7.4) is the inverse of the other engine's, measured:
`pg_depend` holds an edge for a `BEGIN ATOMIC` function and **none** for a
`plpgsql` one, so the catalog lists exactly the objects a rename does *not*
break. Views, parsed bodies, checks, generated columns, policies and index
definitions are all carried into the new name — a view even keeps its old output
column name as an alias — while a body the engine stored as text still spells
the old name and fails the next time anybody calls it. So the advisory list is a
name scan over the bodies `prosqlbody IS NULL` identifies, the carried objects
are reported as their own list rather than buried or dropped, and nothing blocks
a rename on this engine (394–398). What points at a module about to be dropped
stays `modules`' question, answered there in full. Both halves of a renamed
column's name are taken back to the catalog's spelling, because a `RenameColumn`
carries the declared, post-rename *table* and asking about it would refuse a
valid plan (407); and the body scan steps by a character rather than a byte,
because identifiers here are not ASCII and slicing a string off a character
boundary panics (408). SQL Server had both defects in its own copy of this
module: the whole-plan table map now keeps a column target on its pre-rename
table, where the catalog and a SCHEMABINDING blocker still exist (416), and the
remaining identifier-boundary defect is #262.

The estimate is ADR-0012 §3's boundary, built: **cost is not risk**, and nothing
in the module reads or produces a risk class — a test asserts it over the
module's own source, because the pressure to connect the two axes is highest
exactly when somebody is looking at a large table (399). Its dataset is the
whole catalogue rather than §3's eleven hand-measured rows: every ordered pair,
263 accepted by the engine, judged by `relfilenode`, and the live suite
re-measures it and holds the dialect to all of them (400, ADR-0012 Amendment 2).
Whether the table is rebuilt and whether every row is read are kept as two
facts, because `SET NOT NULL` rewrites nothing and reads all hundred thousand
rows while `varchar(10) -> varchar(20)` rewrites nothing and reads none (401).
A widening that also tightens nullability retains the scan. A surviving
validated CHECK covering that column makes only the read estimate unknown:
the engine may prove NOT NULL from it, but pbps does not parse the expression
(SPEC §8.2, DECISIONS 479). The named regression
`a_check_the_engine_may_prove_the_column_from_takes_the_scan_back_to_unknown`
measures 100,000 / 0 / 100,000 rows for ordinary / validated proof / NOT VALID.
Earlier CHECK removals or replacements cannot lend their old catalog proof to
the later statement; surviving checks retain uncertainty. Rewrite, lock,
correctness risk and saved-plan checksum behavior remain separate. A
foreign key is the one statement that locks a table nobody named — measured,
`ShareRowExclusiveLock` on the referenced table too, and no exclusive lock
anywhere (402). And where the answer is not a function of the declaration the
estimate says so rather than guessing cheap: an unparsed default expression, a
partitioned table, an inheritance parent, an indexed column being retyped, and
`reltuples = -1`, which is "nobody has looked" and not "no rows" (403–405). An
estimate names its table twice — as the plan has it, which the operator reads,
and as the catalog has it, which is the only name the measurement may use — and
the second is private with no public constructor beside it, so a caller cannot
build the estimate that cannot be measured (409).

**The original step measured PostgreSQL only.** Issue #255 subsequently
measured SQL Server's whole type catalogue: uncompressed `int -> bigint`
updates every row in place, while row compression permits a metadata-only
change. Connected SQL Server plans now estimate column type/nullability changes
on the measured ordinary rowstore shapes, reporting unknowns for ONLINE,
unmeasured versions/storage and index/constraint context. Other changes remain
unmeasured. ADR-0012 Amendment 3 records the evidence and the shared
`pbps-dialect::estimate::{Rewrite, Reads}` boundary; locks and catalog context
stay engine-specific. Neither engine's estimate changes the saved plan or gate.

Not in this step: at the time the CLI still refused the `postgres` dialect, so
none of the three was reached by a command. Step 10 wired the probes through
`Dialect::preflight` under `plan --db` and `apply`, and rename impact through
`pbps-cli::engine`. The cost follow-up now includes PostgreSQL estimates in
connected plan output, with explicit unknowns where the measured catalogue
cannot give an answer. Cost stays outside the saved deployment artifact and
the approval gate (DECISIONS 430).

**Step 10 is in**: the connected seam (issue #85, DECISIONS 417–418). The
CLI no longer refuses the `postgres` dialect: `bootstrap`, `verify`,
`plan --db`, `apply`, `pull`, `status`, `state list` and `doctor` run against a
PostgreSQL target through `pbps-cli::engine`, a `match` on the connection's
driver with no trait between the CLI and the two engine crates. The connected
result shapes both engines return live in `pbps-db` as one struct each with the
union of fields, and an engine-only question is answered by name on the other
engine — a fact (one edition, online index builds on every release) or a
refusal (the role questions, citing 211) — never with an empty answer. The
first end-to-end run refused itself: the apply's read-back must run inside the
apply transaction (147) and the pull refuses to run inside one (253), so the
command now names the kind of read it wants and PostgreSQL's read-back runs
under a savepoint (418). A serial CLI flow suite, `flow_pg`, runs the loop
end to end against the real engine and is part of `scripts/live-tests-pg.sh`.

The step 10 follow-ups are complete: CLI invariant coverage (#299), the ADR
Limits revisit (#300), the two-engine documentation (#301), and historical
spike retention (#302, DECISIONS 437). PostgreSQL pull now reports unmanaged
modules (#303), connected module
checks and cost reporting are wired (#305), and connected commands enforce
version-specific permissions (#321). `doctor` no longer predicts what the
deployment account may do (#3443, DEC-3443.1). The drop report is also available on
PostgreSQL (#254). The ADR Limits sections and
open `deferred-review` issues retain the remaining constraints and findings.
The SQL Server rename-target mapping landed in DECISIONS 416. Review fixes now
connect PostgreSQL role-rename evidence and module rebuild checks (419–420), including
the empty-SQL identity recording and the transactional before/after checks.
The typed diff also includes PostgreSQL caller rebuilds for newly arriving
names on their write path, before ordering and approval (422).

**Phase 6** is the optional local UI (ADR-0006). The guardrail against a policy
SaaS refuses *a control plane that holds the approval*, not a screen: the UI
renders the typed JSON of Phase 3.1, composes intent as a git commit, triggers
the same checksum-pinned plan, and stores nothing authoritative. It is late
because a UI built before that JSON exists would have to parse human output or
reimplement validation. **Scope is single-user and local, and that is the
open-source boundary** — multi-tenant or hosted is reserved as a possible
commercial offering and gets its own ADR. It does not inherit permission from
ADR-0006: commercial pressure pushes hardest towards the UI holding the
approval, which is the one thing ADR-0006 refuses. How it is built is decided
in [ADR-0015](ADR-0015-local-ui-implementation.md): the UI runs the `pbps`
binary as a subprocess and links none of the crates, serves a page embedded in
the binary with no build step, refuses any request without its per-launch
token, reads no credential itself, and commits through the user's own `git`.

The steps are in issue #64. Step 1 is that ADR. Step 2 froze what the page
reads: the envelope's schema is published and checked against real output, and
`state list` gives the ledger timeline `status`'s newest-entry row cannot
(DECISIONS 214-216).

Declared consumer contracts (#2398) guard named read/write interfaces at
plan time, with validation and ordinary severity/suppression settings. `explain`
shows relied-on retirements from saved findings: entry, reason and retiring
commit, with uncommitted removals and unavailable history named explicitly.
