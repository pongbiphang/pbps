# PongBiphang Schema (`pbps`)

Declarative database schema version control for SQL Server and PostgreSQL. You
maintain one description of what the schema should look like; the tool works
out the rest.

- Design specification: [docs/SPEC.md](docs/SPEC.md)
- Decision records: [docs/ADR-0001-yaml-crate.md](docs/ADR-0001-yaml-crate.md)
  through [docs/ADR-0018-catalog-identity-evidence.md](docs/ADR-0018-catalog-identity-evidence.md);
  ADR-0009 to ADR-0014 record the PostgreSQL design, measured before the
  dialect was built and revisited against its implementation; ADR-0015 records
  how the local UI of ADR-0006 is built
- Copy-pastable CI pipelines and the exit-code contract they rest on:
  [docs/CI.md](docs/CI.md)
- Why each non-obvious choice was made: [docs/DECISIONS.md](docs/DECISIONS.md)
- Bugs shipped or nearly shipped, and their shapes: [docs/PITFALLS.md](docs/PITFALLS.md)
- Tested engine versions, editions and qualification scope:
  [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)
- Current phase, command surface, open items: [docs/STATUS.md](docs/STATUS.md)
- Using pbps beside an ORM on SQLite, and keeping the ORM away from pbps's
  ledger: [docs/ORM.md](docs/ORM.md)

Before the first release, the plan, state and schema-set formats carry no
compatibility promise.

**Phases 0 through 5 are complete as scoped**, with SQL Server and PostgreSQL
supported through the CLI: tables, columns, keys, constraints and indexes;
views, procedures, functions and triggers; reference data, roles and grants,
and the `policies:` block. Capabilities remain engine-specific: PostgreSQL
uses existing cluster roles, refuses identity-keyed reference data and cannot
declare `PUBLIC` grants; its module rebuilds refuse carried state they cannot
preserve. The ADRs and [current status](docs/STATUS.md) retain the other
limitations and deferred findings. Two groups of commands:

| No database needed | Purpose |
|---|---|
| `init` (`--env` / `--from` / `--url-env`) | Create a complete project, optionally adopting an existing database |
| `plan` (`--check` / `--since` / `--base` / `--out` / `--sql`) | Compare against a baseline and produce a change plan |
| `plan --dev` | Rehearse the plan in a throwaway engine: does it compile, does it converge (optional) |
| `validate` (`--since <rev>`), `fmt` (`<path>...`, `--check`) | Static checks, the project's `policies:`, and canonical formatting |
| `partitions extend` (`--every` / `--until` / `--from`) | Declare a partitioned table's next range partitions in its file, to an end you state |
| `rename`, `rename-table`, `rename-role`, `drop`, `drop-table`, `drop-role`, `intent`, `move-rows` | Record the intent only a human can supply; `intent` records several rename/drop decisions together |
| `docs` (`--format markdown\|html\|erd`) | Documentation and an ERD from the declarations |
| `explain --plan` | What a saved plan does, why it needs approval, and the exact command that approves it |
| `doctor` (`--env` / `--db`, `--format json`) | Deployment readiness, a warning when a range-partitioned table's partitions are about to run out (`partition_runway:`), and advisory resolver environment discovery; no provisioning |
| `schema` (`--kind declaration\|config`) | JSON Schema for editors, generated from the loader's own types |
| `completions <shell>`, `man` | Shell completions and man pages |

| Needs a database | Purpose |
|---|---|
| `pull` (`--data <table>`) | Reverse-generate declarations from an existing database; `--data` also declares a table's rows as reference data |
| `plan --db` / `--env` (`--staged`) | The applyable plan for one environment |
| `apply --plan --checksum --allow` | Run the checksum-pinned approved plan, in one transaction |
| `apply --staged --checksum` (`--resume`) | Run one logical change outside a transaction, checkpointing each statement |
| `verify` (`--format json`) | The drift check; exits 2 on drift |
| `test`, `test --cleanup` | PostgreSQL fixtures and assertions in owned disposable scratch; reports evidence, writes no applyable plan |
| `snapshot`, `baseline`, `bootstrap`, `state prune`, `unlock` | The state ledger |
| `state list`, `state show <id>`, `state diff <id> [<id>]` (`--format json`) | Inspect and compare recorded history |
| `state export <id>` (`--force` / `--format json`) | Write historical declarations for review, commit and a new forward plan; preserve current identity intent |
| `status` (`--format json`) | One screen across every configured environment |
| `resolver externals` (`--schema` / `--out` / `--force`) | Draft a resolver's externals file from the target, for review |

Every read-only command takes `--format human|json` and emits the same typed
findings. Three exit codes, and the split matters: **0** clean, **2** the command
answered and found something to act on, **1** the command could not answer. A
pipeline that cannot tell 1 from 2 wakes the wrong person half the time.
`scripts/findings-to-github.py` turns the JSON into CI annotations — outside the
binary on purpose, so a vendor format that moves breaks a script rather than a
release. [docs/CI.md](docs/CI.md) has the complete GitHub Actions and GitLab CI
pipelines, checked against the binary.

Phase 3.1, the usability foundation, is complete: `init`, `doctor`, plan
summaries and `explain`, one typed JSON output across the read-only commands,
editor schemas, shell completions, man pages, and the interactive rename prompt
— the third intent channel, and the last part of "intent is recorded by a human,
in git" that was missing (see [SPEC §14](docs/SPEC.md)). Phase 4 deepened
what one engine can express — reference data
([ADR-0004](docs/ADR-0004-reference-data.md)), roles and grants
([ADR-0005](docs/ADR-0005-roles-and-grants.md)), declarative policies
([ADR-0008](docs/ADR-0008-policies.md)). Depth preceded the second dialect on
purpose: the first engine's users needed more of their own estate to be
expressible before a second engine was added. Phase 5 then built the PostgreSQL
dialect and connected it to the CLI, following the measured design in
[ADR-0009](docs/ADR-0009-postgres-modules.md) through
[ADR-0014](docs/ADR-0014-driver-seam-tested.md).

The next phase is **Phase 6**, the optional local UI
([ADR-0006](docs/ADR-0006-optional-ui.md),
[ADR-0015](docs/ADR-0015-local-ui-implementation.md)). `pbps ui` serves the local
read views and, on Linux, composes intent as a reviewed commit on a new branch
([ADR-0017](docs/ADR-0017-isolated-compose.md)). Planning and applying from the
page, and the remaining steps, are future work tracked in
[#64](https://github.com/pongbiphang/pbps/issues/64).

### Starting a project

For a new declaration-first project:

```bash
pbps init --env prod --url-env PROD_CONN
```

To adopt the database named by `$PROD_CONN` in the same step:

```bash
pbps init --from prod --url-env PROD_CONN
```

After adopting an existing database, commit the generated files and initialize
its ledger before making the first connected plan:

```bash
pbps baseline --env prod --reason initial-adoption
```

When `--url-env` is omitted, the variable name is derived deterministically
(`prod` becomes `PROD_CONN`). `init` previews every path, stages and validates
the complete output, and installs `pbps.yml` last; it refuses existing project
files rather than overwriting them.

### Declaring a view

A module is one file, like a table; the leading key is both the kind and the
name. Modules carry no data, so they carry no identity: they never appear in
the identity files under `.pbps/ids`, and a rename is a lossless drop plus add
whose audit trail is the commit that did it.

```yaml
# schema/dbo.active_customer.view.yml
view: dbo.active_customer
description: Customers that are not legacy records
definition: |-
  SELECT customer_id, full_name
  FROM dbo.customer
  WHERE legacy_code IS NULL
```

The emitter composes `CREATE OR ALTER VIEW [dbo].[active_customer] AS ...` — one
statement that is idempotent and, unlike drop plus create, keeps the permissions
granted on the object.

### Configuring environments

A connection string carries a password and `pbps.yml` is committed, so the
config names the **variable** that holds the string, never the string:

```yaml
dialect: mssql
environments:
  prod:
    url_env: PROD_CONN
hooks:
  on_apply: ./scripts/deployed.sh # success only; receives the unchanged plan JSON
  on_apply_attempt: ./scripts/audit-apply.sh # success/failure; receives a versioned event JSON
  on_drift: ./scripts/alert.sh    # receives the drift report as JSON on stdin
dev:                              # optional: the throwaway engine for `plan --dev`
  docker: mcr.microsoft.com/mssql/server:2022-latest
```

The dev database is always optional. Without one, previews fall back to
lightweight normalization and say so — the tool has to remain usable where there
is no Docker and no network.

`on_apply` keeps its original success-only plan-JSON contract. Integrations that
also need failed attempts opt into `on_apply_attempt`; its payload starts with
`version: 1` and includes the plan path, checksum, outcome, environment, and the
ledger entry or error. The separate key is the migration boundary, so enabling
failed-attempt auditing cannot change what an existing deployment hook receives.

### Merging parallel schema branches

Merge the YAML and the identity files under `.pbps/ids`, resolve conflicts, then
commit the result. If git leaves identity files unmerged, resolve the YAML
first and run `pbps ids resolve`, which merges them by UID and never picks a
side. One connected plan compares all merged declarations against the target.
Git conflicts on different edits to the same UID's record; `validate` rejects
two UIDs naming one object. When coalescing identical additions, retain the
identity already deployed. When Git provenance is available, the
[deployed-commit ancestry guard](docs/decisions/plan.md#dec-2397-1) requires HEAD
to contain the target's deployed commit before management removals. A statement
failure in transactional apply rolls back the whole plan.

After merging, run `validate`, then a connected plan with a resolver selected
and rehearsal on. This PostgreSQL server setup was measured on 16 and 18:

```yaml
dialect: postgres
resolve_with: scratch
resolvers:
  scratch:
    kind: server
    url_env: SCRATCH_URL
environments:
  prod:
    url_env: PROD_URL
    fingerprint_key_env: PROD_FINGERPRINT_KEY
    rehearse: true
```

Set `PROD_URL` to the target connection and `SCRATCH_URL` to a separate scratch
cluster. The measured setup used a superuser on that scratch cluster for
run-owned cleanup. See [resolver setup](docs/SPEC.md#932-engine-assisted-planning-postgresql-planning-and-apply-delivered)
for account layouts and fingerprint keys; connected rehearsal itself needs no
fingerprint key.

```bash
pbps validate
pbps plan --env prod --resolve-with scratch --out plan.json --sql plan.sql
```

Measured on PostgreSQL 16 and 18, connected rehearsal rejected a new view
reading a column renamed by another branch, and a new SQL-standard `RETURN`
function reading a dropped column, before writing plan or SQL files. For example:

```text
error: the rehearsal scratch rejected statement 2 of the plan:
...
column "name" does not exist
```

Rehearsal defaults on for a selected PostgreSQL resolver. `rehearse: false` or
`--no-rehearse` turns it off. It is separate from the `--dev` preview path; see
[connected rehearsal](docs/SPEC.md#the-connected-rehearsal-postgresql).

A plain offline `pbps plan` defaults to HEAD: after committing the merge it can
report `No changes.` Use `pbps plan --since <deployed-commit>` for an offline
comparison, or the connected plan above for the actual target.

Late-bound references in PL/pgSQL bodies can still pass rehearsal, apply and
`verify`, then fail on the first call. Exercise application entry points in your
own tests, including SQL Server's [procedure references deferred until execution](docs/RESOLVER-MSSQL.md#1-what-binds-at-creation-and-where-it-is-recorded).

Each declaration has an identity file of its own, so a merge conflicts in the
identity files only where it conflicts in the YAML. There is no merge driver.
[SPEC 5.5](docs/SPEC.md#55-identity-files-and-merging) says what was measured
and what was not. The identity files are the only identity record: an older
single `schema.ids.json` is not read
([SPEC 5.4](docs/SPEC.md#54-the-identity-tree-is-the-only-identity-record)).

## What pbps deliberately does not do

Every item here is a request that arrives sounding reasonable. They are refused
for one shared reason: each would be **shorter, but would route around the typed
plan, its checksum, a human's recorded intent, or the git audit trail** — which
between them are the product. The full reasoning is in
[SPEC §14.3](docs/SPEC.md).

| Not shipped | Why, in one line |
|---|---|
| A one-step `push` / `sync` | If a shorter path existed it would become the path everyone uses, and the reviewed one would quietly die. `plan`, then `apply --plan`, stays two steps |
| Automatic rename detection | Similarity may *order the candidates* for a human; it may never decide. A wrong guess drops a column, and no flag may supply the answer non-interactively — a confirmation that can be written once into a CI file has stopped being a confirmation |
| One-step rollback | A historical state is exported and applied as a **new forward plan** through the ordinary gate, the way `git revert` writes a commit rather than rewriting history. It restores structure, not data, and says so where you use it |
| A hosted policy or approval service | Policies, reports and schemas are files; they work air-gapped. A policy outside git is a second gate nobody reviewed. A *local* UI is a different thing and is planned ([ADR-0006](docs/ADR-0006-optional-ui.md)) |
| A plugin execution engine | The test is whether the extension must run *between* "plan approved" and "statements executed". If it must, it makes the checksum describe something other than what runs. Before a plan and after an apply are already served by hooks and CI |
| Reading the schema from your ORM's models | The second source wins every disagreement silently, and identity, drop reasons and execution strategy have nowhere to live in a model class. Generate declarations once with `pull`, then own them |
| Editing `plan.sql` by hand | It is an artifact, not a source file; the checksum exists so that what was reviewed is what runs |

## Local viewer

Run `pbps ui` and open the complete URL it prints to browse environments, drift,
saved plans, the ledger timeline and schema documentation. It uses the CLI
environment variables and serves on loopback. See [docs/UI.md](docs/UI.md) for
usage and the read-only boundary.

## Development

The browser behavior tests require Node.js 24 on `PATH`, or a Node executable
selected with `PBPS_TEST_NODE`. Node is a test dependency only; the shipped
binary serves embedded assets and does not invoke it.

Linux is the primary development and release target; Windows coverage comes from
the CI matrix.
Ignored tests have a [checked execution inventory](docs/TEST-EXECUTION.md); every
case names the CI runner or nested fixture responsible for executing it.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all
```

The PostgreSQL capture suite and resolver fixtures use the `live-test` Cargo
profile: basic optimization with debug assertions and overflow checks retained.
The local live runners select it just as CI does; ordinary `cargo test` remains
unoptimized. See [CI performance](docs/CI-PERFORMANCE.md) for the measurements,
reproduction commands and native test-binary selection.

### On Windows, develop inside WSL2

Do not use `x86_64-pc-windows-gnu`. Rustup's self-contained mingw ships no GNU
assembler, so crates that use raw-dylib — `windows-sys` among them — fail to
build, and both `clap` and `miette` pull `windows-sys` in, which means no CLI
with coloured output escapes it. `gnullvm` needs an external llvm-mingw just the
same.

There are two workable paths on Windows:

1. **WSL2** (what this project uses): `sudo apt install build-essential
   pkg-config`, then install stable via rustup. Keep the project inside the WSL
   filesystem (`~/pbps`) rather than under `/mnt/c` — that is a 9p filesystem,
   and cargo's many small reads and writes get noticeably slower on it.
2. **MSVC**: install the VC++ workload of the Visual Studio Build Tools.

### Line endings

Everything in version control is LF (see `.gitattributes`). This tool writes
files itself (`pbps fmt`), and letting the platform decide line endings would
break the guarantee that the tool owns the file format on Windows, as well as
manufacturing phantom git diffs.

## Licence

Apache-2.0 — see [LICENSE](LICENSE).

### Resolver configuration (partial delivery)

Target planning accepts `--resolve-with <profile>` to select a named resolver
from `pbps.yml`, overriding environment/project defaults. Reach for a
`kind: docker` entry first: pbps starts a scratch PostgreSQL from its image
for the run and removes it afterwards. A `kind: server` entry, a scratch
server you supply, is for targets no community image matches and for CI
without a container runtime. Binding resolution runs only when a plan needs it;
its plan is published after a fresh recheck of the target, and existing planning
checks apply to it as to any other. `pbps explain --plan` shows its evidence
from the file alone: which entry ran, on what scratch, and what it sealed.
`pbps apply --plan` applies it with the ordinary approval command, rechecking
that evidence on the target before its first statement and after its last;
it needs no resolver, scratch or Docker (#616). See
[SPEC §9.3.2](docs/SPEC.md#932-engine-assisted-planning-postgresql-planning-and-apply-delivered)
for configuration and [the delivery steps](docs/RESOLVER-DELIVERY.md).

For the post-merge workflow and connected rehearsal, see
[Merging parallel schema branches](#merging-parallel-schema-branches).

For PostgreSQL authorization, prefer these layouts in order:

1. Docker, or a superuser scratch server on another cluster (run-owned): the
   resolver reproduces the deployer and compiles as that identity.
2. Supplied scratch with a verified deployer role: planned in
   [#2570](https://github.com/pongbiphang/pbps/issues/2570). The `deployer_role`
   field and admission will ship with the `SET ROLE` compilation that uses it;
   this build does not accept that field.
3. Supplied scratch without that role: the login stands in for the deployer.
   It can have privileges the deployer lacks, so authorization was not
   reproduced. Plans seal `authorization: login_standin`; `plan` and offline
   `explain` show the same notice. Existing target-side apply checks still run.

Production account-layout guidance belongs to the
[release runbook #1163](https://github.com/pongbiphang/pbps/issues/1163), which
tracks the full scratch preference and provisioning guidance.

[Resolver acceptance](docs/RESOLVER-ACCEPTANCE.md) records planning, offline
explanation and resolved apply separately for each engine/build, scratch kind
and platform. A compiled resolver, another engine's pass or a compact core
compatibility cell does not qualify a live resolver path. Final SQL Server
planning/apply qualification remains #2143/#2144 and #621.
