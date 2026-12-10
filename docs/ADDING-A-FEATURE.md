# Adding a feature

A feature here is one optional capability that an engine may or may not have: a
module under `crates/pbps-cli/src/engine/features/`, answered once by every
engine. Each step names what to change and **who tells you if you forget**: the
Rust compiler, a named test, a named script, or nobody.

Read [ARCHITECTURE.md](ARCHITECTURE.md) for crate boundaries first. A new kind
of change or of declaration also needs [SPEC.md](SPEC.md) and
[ORDERING.md](ORDERING.md). For a new engine, see
[ADDING-AN-ENGINE.md](ADDING-AN-ENGINE.md).

## 1. Write the module

`engine/features/<feature>.rs` holds what neutral code knows about the feature
(DEC-2798.19):

- `trait Feature<E>`: the questions planning and apply ask, and
  `const PRESENT: bool`.
- A free dispatch function for each question, bounded by `E: Features`. Callers
  use these and do not import the trait.
- One unit struct and `impl` for each engine with an answer of its own
  (`Postgres`, `Mssql`, `Sqlite`).
- `Absent`, only when one shared answer fits every engine that will name it,
  written once as `impl<E> Feature<E> for Absent`.
- State kept between positions, if any, as an associated type of the trait, such
  as `data_triggers`' `Guard`. For apply it is a field of
  `apply_session::Transaction`.

Do not add `Absent` when no shared answer would be valid:

- no two engines give the same whole answer, and no refusal is the right
  default for an engine without the feature (DEC-2798.29);
- an empty answer would read as "nothing there" (DEC-2798.42, DEC-2798.47);
- there is no neutral answer (DEC-2798.44).

That the shipped engines all answer differently does not by itself rule it out.
`generated_columns` has three implementations and keeps an `Absent` no shipped
engine selects, because the refusal it gives is the right default for an engine
without the feature (DEC-2798.21, DEC-2798.40).

`PRESENT` is true for an implementation that does the check, not for one that
only says why there is nothing to check or refuses the input (DEC-2798.21). A
module that means something else by it says so in its doc comment.

A neutral item (`Absent`, a helper two engines share, a `use`) names no engine
crate. A pure predicate over a plan belongs in a neutral crate (DEC-2798.48).

**Who tells you if you forget:**
- The **compiler** fails on an `impl` that omits an item of the trait (E0046),
  and on a `Transaction` field missing from its `Default` impl (E0063).
- `resolver::server::structure_tests::the_neutral_parts_of_every_feature_module_name_no_engine_crate`
  fails if a neutral item names an engine crate.
- **Nobody** checks that an `Absent` follows the rule above.

## 2. Declare it in `features.rs`

Add `pub(crate) mod <feature>;`, written that way: the test below reads those
lines.

Every `.rs` file directly in `engine/features/` must therefore be a feature
module. A test file goes in a subdirectory, as
`generated_columns/release_tests.rs` does. Keep production helpers in the
module's own file: the scans of step 1 read only the files directly in the
directory, so code in a subdirectory is outside them.

**Who tells you if you forget:**
- `resolver::server::structure_tests::the_feature_scan_reads_every_feature_module`
  fails if the files in the directory and the declared modules differ.
- The **compiler** fails on a declared module with no file (E0583).
- **Nobody** checks production code in a subdirectory of `engine/features/`
  for engine crate names.

## 3. Add the associated type

Add `type <Feature>: <feature>::Feature<Self>;` to `Features`, and a line in
each engine's `impl Features` naming its implementation or `<feature>::Absent`.
Read an existing `Absent` as each engine's answer before selecting it: it must
not refuse a plan that is valid there (DEC-2798.39).

**Who tells you if you forget:**
- The **compiler** fails at every `impl Features` without the line (E0046), and
  on a dispatch function that names a type `Features` lacks (E0220). Associated
  types have no default, so no engine is skipped.

## 4. Call it from the position that asked

Call the dispatch function where the pipeline asked the question, usually from
a method of `PlanSession` or `ApplySession`. The order of refusals and reads is
part of the behaviour (DEC-2798.2).

A refusal in `Absent` or in shared code names the engine that is asking, with
`E::NAME` (`PlanningDialect::NAME`), never a literal engine name. Some older
`Absent` answers use `Dialect::name()` to keep the wording they replaced
(DEC-2798.43).

**Who tells you if you forget:**
- A dispatch function with no caller is dead code, which fails CI's clippy run
  (`RUSTFLAGS: -D warnings`).
- `engine::resolver_name_tests::a_refusal_names_the_engine_as_the_engine_names_itself`
  keeps `NAME` equal to the engine's own name. It does not check that a refusal
  uses it.
- **Nobody** tells you about a position you missed.
- **Nobody** checks the names across `Absent` refusals. The module's own tests
  pin its words, so write one. The table-driven test is owed with the fourth
  engine
  ([#2798](https://github.com/pongbiphang/pbps/issues/2798#issuecomment-7361678081)).

## 5. Assert parity

By convention a module has `const fn is_present<E: Features>() -> bool`, which
returns `PRESENT`, and a test that states which engines have the feature. Loop
over `DialectName::ALL` with an exhaustive `match`, as `filegroups` does: a new
engine then cannot compile the tests without answering.

If a command refuses an engine for lacking the feature, check that
`Profile::unsupported_command` agrees with the declaration.

**Who tells you if you forget:**
- `is_present` is allowed to be dead code only outside tests, so a helper with
  no test that calls it fails CI's clippy run on the test targets.
- A `PRESENT` that nothing reads is dead code too, so a module with neither the
  helper nor any other reader of the constant fails the same run.
- **Nobody** notices a missing parity test when something else already reads
  `PRESENT`, or a test that calls the helper and asserts nothing about each
  engine.
- `engine::command_agreement_tests` (`cargo test -p pbps-cli --bin pbps
  command_agreement`, in `quick`) fails naming the engine and the variant when
  `Profile::unsupported_command` and `is_present` disagree for a `CommandFeature`
  that has a module. **Map the variant in `declared` in
  `crates/pbps-cli/src/engine/command_agreement_tests.rs`:** `Declared::Held(..)`
  with your module's `is_present` where the command needs the capability, or
  `Declared::Unmapped("reason")` where no module is it. A new variant does not
  compile until it is mapped there, and the test fails by name if it is missing
  from `ALL` beside it (it reads the enum's definition). Where the engine and
  the profile disagree **by decision**, add an `EXCUSED` entry saying what the
  user gets after the profile lets the command through; the test fails when an
  excused pair agrees.
- **Nobody** notices a command that is refused by a path that is not a
  `CommandFeature` variant.

## 6. If the support table records it

If the feature switches a declaration kind (a leading key of a schema file):

- add the key to the "a declaration file starts with ..." message of
  `load_file_str` in `crates/pbps-load/src/lib.rs`, below the branch that
  accepts it;
- add the variant to `pbps_load::dto::DeclarationFile`, which the editor
  schema is generated from (the loader does not read it), and regenerate
  `schemas/declaration.schema.json` with
  `pbps schema --kind declaration --out schemas/declaration.schema.json`;
- add the key to `support::DECLARATIONS` and a record for each engine that
  holds it to `support::RECORDS` (`crates/pbps-dialect/src/support.rs`);
- regenerate `docs/STATUS.md` with
  `PBPS_REGENERATE_STATUS=1 cargo test -p pbps-pg --test support_table`;
- add the key and the module to
  `crates/pbps-cli/src/engine/support_agreement_tests.rs`;
- write a test that runs the product: a valid declaration of the new kind
  loads and plans on an engine that holds it, and each engine the table calls
  "refused" refuses it. Check the same valid example against the published
  schema, as
  `dependency_schema_and_loader_agree_on_shapes_and_named_refusals` in
  `crates/pbps-cli/src/integration.rs` does.

**Who tells you if you forget:**
- `crates/pbps-pg/tests/support_table.rs` fails if the keys named in that
  loader message differ from `DECLARATIONS`, if a key has no record, or if
  `docs/STATUS.md` differs from the records. It reads the message, not the
  branches: a key the loader accepts but the message omits passes unseen.
- **Nobody** checks that the message lists every key the loader accepts.
- `engine::support_agreement_tests::the_support_table_and_the_declaration_agree_for_the_four_groups_they_share`
  covers four groups only: declared types (`enum`, `domain`), extensions
  (`extension`), cross-database dependencies (`dependency`) and roles (`role`).
- `the_checked_in_schemas_are_what_this_binary_produces`
  (`crates/pbps-cli/src/integration.rs`) fails if the checked-in schema differs
  from the one the binary generates. It does not compare either with the
  loader.
- **Nobody** notices a key the loader accepts and `DeclarationFile` lacks: the
  editor schema then rejects files that load.
- **Nobody** makes you add a fifth group.
- **Nobody** checks that a "refused" engine refuses the declaration. The
  agreement test compares `support::declared_tier` with `PRESENT`, two lists;
  it validates nothing.

## 7. If it must be a required session method instead

A question that every engine must answer, with no neutral answer, may be a
required method of `ApplySession` or `PlanSession` rather than a feature. Add it
to `CORE_APPLY` or `CORE_PLAN` in
`crates/pbps-cli/src/engine/session_contract_tests.rs`, with its name and the
reason every engine must answer it.

**Who tells you if you forget:**
- The **compiler** fails on every engine that lacks the method (E0046).
- `engine::session_contract_tests::apply_session_requires_exactly_the_core_methods`
  and `plan_session_requires_exactly_the_core_methods` fail on a required method
  that is not listed, and on a listed one that is no longer required.

## 8. Record the decision

Add `DEC-<issue>.<k>` at the end of its topic file under `docs/decisions/`, with
its anchor. Say what each engine answers, and why there is or is not an
`Absent`.

**Who tells you if you forget:**
- `scripts/check-decisions.py` (the `lint` job) fails on a duplicate identifier,
  a missing anchor and a citation of an entry that does not exist.
- **Nobody** notices a decision you did not write down.

## 9. List the module in `docs/ARCHITECTURE.md`

Add its name to the hand-written list of optional connected capabilities.

**Who tells you if you forget:**
- `scripts/check-engine-lists.py` (run in the `lint` job of
  `.github/workflows/ci.yml`) reads the **files** of `engine/features/` (every
  `*.rs` there by its stem, and a subdirectory with a `mod.rs`), not
  `features.rs`, and fails naming the module when a file is missing from that
  list, and naming the entry when the list names one with no file, or is not
  closed, or has an entry that is not exactly one backticked name. A file that no
  `mod` line declares still has to be listed: wire it or delete it.
