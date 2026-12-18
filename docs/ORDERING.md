# How a plan's order is decided

An audit of every pair of `Change` kinds that can meet in one plan, by how the
order between them is decided (#1351). It exists because a fixed position per
kind of change cannot express a direction that depends on content. Found one
review round at a time, those combinations do not run out: #1285 took about
twenty rounds. The set of change kinds is finite, so the question can be
answered once for all of them.

Read this before adding a `Change` variant, an ordering rule or engine.
A new variant needs a row in [the table below](#what-each-change-requires);
`every_change_kind_has_a_row_in_the_ordering_audit` refuses one that has none.

## Planning ownership

Successful differ, expansion and settlement results are immutable
`order::PlanningPlan` values. Order keeps the payload, original logical sources
and the latest stage's proof together; callers supply facts, typed rewrites or
constraints. `propose` starts fresh non-executable logical input, and cannot
recertify an external payload copy for emission. Raw settlement stays inside
order. Structural transformations invalidate the previous positional proof;
each existing settlement records its own edges, without a constraint union.
`OrderedPlan` has a private constructor and no public downgrade or generic
empty-schedule finalizer (DEC-1959.5).

Scratch settles an engine-owned, SQL-free blueprint before lowering: every
new table is split into the parts the engine creates one at a time, and one
schedule orders them by the generated constraints and the scratch rules, with
no phase and no retained hold (DEC-2389.1). The real engine's
opaque associated input prevents a caller-defined engine from manufacturing
its scratch result. LoweredPlan keeps immutable operation groups, source IDs
and statements and is branded by the emitter, so a mock emitter cannot supply
a real engine's executable collection. Planning probes return metadata only.
PostgreSQL and SQL Server scratch additionally receive order's branded trial program (DEC-2465.1, DEC-2143.9):
all non-Guess predecessors constrain every whole-group attempt, while guesses
may be overtaken after creation refusals. Actual committed successes and fill
events drive binding assessment; partial execution grants no completion proof.
The managed blueprint, immutable lowered groups and per-Fill cuts remain fixed.
Scratch-only Fill entries wait for their exact complete-shape prerequisites
and contribute ordinary step names, never deployment operations (DEC-2134.1).
The completed shared declaration/catalog route lives in `order::deployment`.
A successful differ result retains its preceding sort/rename provenance;
raw proposals remain non-executable even after all shared stages. Existing
connected continuations take only immutable typed results and order applies
their proposals. The resolver's complete route and final ordinal remap retain
its original expansion IDs and exact proof. The final check reads the captured
bindings carried by the plan. Resolver proof remapping still follows the
connected checks.

New artifacts require `order::seal(OrderedPlan, metadata)`; loaded wire DTOs
require checked `order::admit` and retain their reviewed order as-is.
`ArtifactView` gates writing and executable checksums. The DTO exposes only
an unchecked `wire_fingerprint` for admission and attempt identity. SQL bytes,
saved fields, checksum bytes, version and refusal priority are unchanged.
Admission owns apply's version/checksum/origin/dialect and payload checks;
request-mode, resume and risk gates follow it. Lowering reads the input's
bound mode, and sealing rejects metadata with a different mode. Explain
reviews wire data and obtains only count metadata, so previews remain
explainable without becoming executable.
CLI lowering retains concrete PostgreSQL/SQL Server variants and immutable
operation groups through scripts, bootstrap, dev rehearsal, transactional,
staged and resume execution. No public raw emit/render entry, mutable plan or
statement-vector conversion grants execution authority. Compiler-negative
doctests cover these boundaries and run explicitly in CI. The fresh plan's
final check runs in every build.

The canonical deployment route also consumes RLS policy-dependent facts before
certification. The final policy/flag setup and catalog-owner release settlement
remain after the existing rewrite schedule and before creation-risk refresh.
`order::row_security` selects the same opening-UID releases and retains the
existing combined effect, generated, slot and module-catalog graph only for
those releases. PostgreSQL reads the facts; the CLI cannot write back a raw
permutation or mint authority by running this intermediate stage alone.

## The mechanism

The planner compiles logical changes into an executable, engine-branded plan.
The stages below describe the ownership boundaries, not permission to combine
the existing settlements or change their order (DEC-1959.5, DEC-1959.6).

1. **Operations.** A logical change has a stable source identity. Its operations
   carry their own payload, `ObjectKey`, `Base | Final` incarnation and origin:
   whole, split part, teardown or restoration. Facts from the baseline and
   desired schema resolve ownership and the other end of a change; they do not
   replace the step's payload. A raw proposal is non-executable.
2. **Expansion.** A named obligation may require additional operations. Typed
   rewrites add only parts of the existing logical change or its named
   obligations; they cannot replace a rename with a drop and create. The driver
   checks intent, scope, execution mode, each part's risk and targeted progress,
   with a plan-size budget as a backstop. New-table parts, partition-default
   restorations and the comments of remade table parts and domain checks
   (DEC-2729.2, DEC-2729.3, DEC-2729.4) use this same mechanism. Added origins remain explainable and
   are not added to the saved-plan wire format (DEC-1958.2, DEC-1959.2,
   DEC-1959.4).
3. **Effects and constraints.** Portable effects describe resources created,
   removed, read, written and rewritten, and requirements on them. The dialect
   adds engine effects. A resource index builds candidate edges; there is no
   unconditional all-operation-pairs scan. Name claims/releases compete in
   engine-defined slots, using observed holders and name equality. Declared,
   lexical, catalog, binding and bounded-search evidence supplies the other
   constraints. Two writes to a resource retain their base relative order.
4. **Settlement.** `Schedule::settle` orders operations by their constraints
   and names cycle or unmet-obligation refusals. The expansion driver also
   checks its own obligations. The existing `Sink` ready-set choice uses the
   base position; a held operation sinks
   after what it waits for.
   This is not a new rank or preference rule. Expansions and connected
   continuations retain their existing individual settlements and refusal
   points, without a constraint union. Only order applies their proposals.
   No constraint exists to reproduce an earlier build's order (DEC-3406.6).
   Sink is not a substitute for an edge. Of the steps that are ready it emits
   the one earliest in the base order: two steps that wait for nothing keep
   their base order, and a step that waits can end after a later step that
   nothing orders it against. A pass that needs two steps in an order states
   the edge.
5. **Lowering.** Each route ends at `order::finish` before it can produce
   `OrderedPlan<D>` for its original engine. Lowering consumes certified input and returns an
   immutable `LoweredPlan` branded by the concrete emitter. Each operation's
   statements form an indivisible group in emitter order, with source IDs and
   execution/name metadata. Scratch first settles its opaque SQL-free
   blueprint. Neither rendering nor apply can accept a reordered raw
   `ChangeSet`. Deployment preserves that sequence after lowering; PG scratch
   and SQL Server scratch alone may select whole immutable groups through its
   order-issued trial cursor inside fixed ranges (DEC-2465.1, DEC-2143.9).
6. **Verification and sealing.** Operation replay checks requirements against
   the baseline after settlement; statement-level name checks use the emitter's
   intermediate-name metadata. The final check reads stated effect and
   annotation legs, membership obligations and name handovers. It replays the
   requirements and names against the baseline, and replays exact lifetimes
   and standing bindings separately (DEC-2993.13). A backward stated leg can
   trigger one settlement behind the route's fences. The final stage checks
   the repaired sequence again, or returns the incoming sequence intact when
   all its legs already run forward and replay succeeds. Where that settlement
   stops at a circle in a plan that states a lifetime leg, the stage may
   retry with by-id writer pairs or lowest-id removers of named objects
   changed. Each such order passes the same check, within a bounded search
   (DEC-3250.1). Standalone plans omit the computed-column releases that
   need connected ordering. Finishing a PostgreSQL rebuild runs the exact
   verifier on that sequence and its prepared catalog context. Early debug
   observations and live commutation checks still exercise the earlier passes
   and expose missing effects.
   Admission preserves the reviewed order of a saved artifact. Sealing and
   admission leave proof and origins out of checksum bytes (DEC-1959.5).

The canonical declaration/catalog entry point is
`order::deployment::schedule::schedule`.
CLI adapters supply observed facts and preserve re-diff/probe timing. A fact
not read is distinct from a fact read and empty: unavailable stages report
their skip. Resolver answers remain intermediate. Standalone plans finish
after the shared schedule and connected plans finish after catalog ordering. Some historical helper names and scoped compatibility
predicates remain; a name is not a separate list-reordering authority.
Bounded namespace search still proposes `Search` edges, and the PostgreSQL
engine-generated-name trial remains scratch reconstruction rather than a
generic slot allocator. These are retained limits, not extra scheduling passes.

Explicit intermediate input reads carry `Holds` requirements from the shared
slot description (DEC-2298.9). Each read follows the claim giving its UID that
address and precedes the release taking it away. Slot replay checks its holder
before the operation; ordinary inputs retain their existing origin rule.
An incarnation's removal ends its tree and column values: Base or bound-current
readers precede that removal, while a later incarnation's reader waits for it.
Independent value replay checks the same lifetime at every read.

Woven input addresses consume the shared table/column name-version chain
(DEC-2296.9). Logical origin and object incarnation stay unchanged: a teardown
may read a retained table at its final or intermediate address. Input lookup
is separate from fixed baseline/final snapshot lookup, including when a name
is reused. Rename dependencies follow those event versions. Holding PUBLIC
companions preserves their reserved operation IDs; subsequent parts use the
same monotonic planning allocator. These are existing effect/name inputs, not
a new ordering pass or membership replay.

### Explicit object annotations

`order::annotations` projects the registry's bound references onto installation
and removal boundaries (DEC-2469.3). Baseline and final identities remain
separate. The module compatibility adapters and scratch preparation use the
same projector; an annotation edit alone adds no DDL. Each existing settlement
reprojects the transient contract onto its current operation identities, and
the generic verifier checks the resulting hard edges.

On an engine that rebuilds modules, a proven PostgreSQL `Replace` (DEC-3438.2)
is not woven: it removes nothing, so no dependent is taken down before it, and
it is a root of no deployment weave. It keeps its place among the module
alters, so a CHECK the same plan adds runs the new body.

A provider's reverse removal edge is suppressed only when its `AlterModule`'s
own `edit` is `Replace`, which proves availability survives. A module rebuilt
by DROP/CREATE retains that edge. Installation and removal boundaries at the
same operation describe replacement of a declaration, not continuity of the
engine object. Each change carries the answer, so it holds before operation
identities are allocated and two module edits in one plan may differ; defaults
and other facets acquire no continuity claim merely by having both
boundaries.

A plan with an extended annotation also settles by its creation facts
(DEC-2469.10). The differ holds most of them, such as a table's types, a
partition's parent and a trigger's table, in its sort class and rank, where no
line can make a cycle. `Contract::settling` takes the `Because::Creates` edges
of the effect graph of the plan's own steps, over the logical timeline, and
returns them as `Source::Effect` constraints beside the annotation edges. A
line that reverses a fact is then a cycle like any other, and its refusal
appends the line the user wrote. The effect table stays the only home of the
facts. A plan with no annotation computes nothing. Facts read from a text (a
view over a view) stay displaceable by a line.

Annotation edges cannot enter the legacy declared-edge cycle fallback. An
extended annotation can displace only explicitly tagged textual or conservative
inference through the existing Guess SCC policy. Typed, effect, catalog and
binding facts remain hard. Plans without extended annotations retain the
existing inference policy and serialized bytes.

A demanded surface first asks for the dialect's existing legal creation recipe.
SQL Server selects its computed suffix from column, generation and NOT NULL
demands before narrowing the ordinary suffix; computed NOT NULL stays in that
column's installation definition (DEC-2469.4).
Otherwise its indivisible group's boundary applies. An owner requiring its own
contained surface before creation is a named internal cycle. The index describes
actual operation payloads, so extracted facets are exposed only by their own
operations. Missing recursive engine metadata is a named refusal pending the
engine-facet work. No new pass or preference follows from the projection. Its
input is public YAML since DEC-2469.8: `depends_on:` on a table, a module, a
role, an enum and a domain, as a list for the declaration or a map from one of
its parts. Every typed prefix reaches this projector, and an annotation that
asks a policy or row-level security to precede a module is the verifier's
refusal, naming both legs, because their installs follow every module. A
serial column's sequence and a view's index have no step of their own: the
annotation holds the indivisible group they are created in.

### Membership-scoped effect contract

`operation::symbolic` declares recursive property writes, membership
incarnations, transfers and explicit own-value restorations (DEC-2296.1).
The parent UID and property identify a version chain; operation identities,
not matching definition text or the current list positions, identify its
transitions. Binding incarnations, own/inherited/local ownership and physical
birth are distinct facts. Engines supply normalized definitions and the
observed overwrite/preserve/adopt policy; the model parses no SQL.

`order::membership` indexes the declarations and compiles each move's allowed
cuts in those chains. An interval requires its lower predecessor before the
move and its upper successor after it. A move compatible with both sides
gets no preference edge. A fork, missing fact, non-convex interval or
unrepresented disjunction is a named obligation with the separate-plans
remedy. Other property/dependency constraints may form an ordinary cycle;
cycles containing these boundary constraints retain that remedy too; an
unrelated cycle does not. Clause order inside an indivisible operation stays
fixed, so an unsatisfied intra-operation boundary is an obligation.
A restoration must qualify its changed ownership through the matching
parent/child/property transfer; unrelated moves cannot supply that fact.
Qualification checks the combined declared membership links for new nesting
or cycles and checks transfer targets after removing the complete source set;
source swaps are atomic, while occupied untouched targets are obligations.
Recursive targets need known aliases, values and physical lifetimes, including
members with no move. Each changing membership must declare coverage of the
recursive properties it carries. Overlapping recursive chains, transfers or
restorations that overwrite a versioned input without a shared version chain
remain named obligations; matching endpoint text cannot supply that chain.
Test-only generated contracts enumerate every permitted topological order
against independent replay, including supported and unqualified declarations.
Restorations are grouped by physical `(child, property)` cell, including
clauses with different parent keys. The existing declared write/write order
(operation identity, then clause) chains that cell's restorations; matching
keys never imply that distinct cells share a dependency. The last restoration
names its final value and event version. A reaching recursive suffix must
precede that terminal event, even when it preserves the value. Parent-only
writes and writes after detach cannot reach the cell and impose no such edge.
Intermediate restorations may precede later value writes, while retaining
the existing physical-incarnation boundary across creation/retirement.
Non-convex restoration cuts remain named obligations. Move cuts must agree on
the complete physical endpoint, including event version and origin; several
value-compatible endpoints do not authorize choosing a preferred event and
remain a named obligation with the separate-plans remedy.
Test-only determinism checks compare complete final states for every permitted
order and independently check recursive, transfer and terminal restoration
goals. They retain event versions, origins, bindings, ownership and membership.
The corpus varies logical keys independently of physical aliases for recursive
writes, transfers and restorations. Necessity checks require replay failure
witnesses or a checked named certificate: another dependency path, same-cell
write/write order, an intermediate restoration's physical incarnation, or the
terminal restoration's value/event goal. The last certificate independently
checks that reversing the edge loses that declared goal; concrete projection
alone does not check a stationary restoration's terminal event.
`Schedule::of_graph` imports only the symbolic contract's explicit unmet
obligations. Ordinary `Graph::unmet` requirements remain observational
`unprovided` facts under DEC-1954.6 and DEC-1956.3, even in a mixed graph.
A symbolic contract obligation cannot be discharged by merely observing it.

A concrete projection replays membership at each position and expands a
recursive write only over the members then present. Transfers retain
physical origin while changing managed scope; a drop retires the child.
Independent Final replay checks the actual writes, transfers and goals,
without importing a concrete child union from graph compilation. The
non-executable `Pending` lookup distinguishes pending facts from missing
sources; it grants no executable authority, as compiler-negative tests pin.
Its borrowed operations/effects cannot be mutated underneath a live view.

A transfer can carry an engine-supplied `Merge` table over complete parent
and candidate values (DEC-2296.2). It reads the parent property at its boundary;
the cut compiler compares each result with the declared child goal. A unique
side imposes its edge, both compatible sides impose no preference, and neither
is a named obligation. Concrete replay uses the same merge at the actual
position. Unknown or overlapping rows never mean preserve-the-candidate.
PG mappings live in engine effects; the model contains no engine-specific
merge or catalog query. The soundness, necessity and complete-state determinism
corpus also enumerates merges and both parent-version cuts.

PostgreSQL column edits and parent-address moves meeting membership changes
now pass the high-level differ guards (DEC-2296.12). PART changes and uncovered
engine/endpoint capabilities retain their named refusals. Endpoint shape
differences register typed obligations without an early column diff or
a preliminary order. Pending weave projections, engine clauses and stored-row
probes use the shared lineage and address evidence. At the final schedule and
resolver boundaries, `PhysicalSources` supplies complete positional membership
and physical column lists, followed by symbolic replay and a receipt bound to
payload, events, logical origins, immutable input bindings and current annotation
boundaries (DEC-2296.10, DEC-2469.3).
NULL and type predicates share the selected stored contributions and one RLS
wrapper. Existing stages, Sink, brands, wire fields and release-verifier policy
stay intact.
Test-only small-order enumeration checks soundness and admitted-interval
completeness; it is not a shipping search/ordering stage.

Every measured silent-difference case in an implementation PR's scope needs
live readback on PG16/18, not a sample. In a combined transactional plan the
first parent ALTER holds the tree's ACCESS EXCLUSIVE lock until commit;
attach validation runs within that longer lock window. The eventual plan
text must say so, and the operator can still choose separate plans.

### Base ordering policy

The differ sorts every planned change by, in order:

1. **Class**, `order_key` in `crates/pbps-diff/src/schema_diff/sort/keys.rs`:

   | Class | Changes |
   |---|---|
   | 0 | `DropPolicy` before every module-drop rank; `DropModule`, `DropRole`; P: `SetReplicaIdentity` to a target that stands, at (0, 1) |
   | 1 | `RenameTable`, `RenameRole`, `RenameType`, `RenameSearch` |
   | 2 | `DropIndex`, `DropUnique`, `DropForeignKey`, `DropCheck`, `SetPrimaryKey { to: None }`, `SetExclusion { to: None }`; a domain's `Loosen` (`AlterDomain`); `DropComputedColumn` at the class's end (2, 4) |
   | 3 | `RenameColumn` |
   | 4 | `Revoke` |
   | 5 | `DropColumn`, then `RebuildTable` |
   | 6 | `DropTable`; an `AlterColumnNumbering` giving up, renaming, or (on a column neither tightened nor retyped) turning into an identity an owned sequence, at (6, 1 + its depth in the chain of names they free) |
   | 7 | `CreateExtension`, `UpdateExtension`, `SetExtensionSchema`, `CreateType`, `AddEnumValue`, `RenameEnumValue` before `CreateTable`; one package after the packages it requires, by an edge; a domain's `Loosen` that sets a default, after every label change (7, last) |
   | 8 | `EditStoredTypes` first, at (8, 0), then `AddColumn` |
   | 9 (`COLUMN_ALTERATIONS`) | `AlterColumnType`, `AlterColumnNullability`, `AlterColumnDefault`, `AlterColumnExpression`, `AlterColumnNumbering`, `SetPartitionDefault`, `SetPartitionNotNull`; `AddComputedColumn` at the class's end (9, 3); P: `SetTablePersistence` after it, by the foreign-key graph |
   | 10 | `SetColumnDeprecated`, a table's or column's `SetComment`; P: `SetStorageParameters`, `SetIndexStorageParameters` |
   | 11 | `InsertRow`, `UpdateRow` |
   | 12 | `DeleteRow` |
   | 13 | A partitioned parent's `AddIndex` and `SetExclusion` add first (13, 0); `SetPrimaryKey { to: Some }`, `AddUnique`, `SetExclusion { to: Some }`, `AddForeignKey`, `AddCheck`, `AddIndex`; a domain's `Tighten` (`AlterDomain`); P: an index's or constraint's `SetComment` and the other `SetReplicaIdentity`, last (13, 2) |
   | 14 | `CreateModule`, `AlterModule`; `PublicExecution` immediately after its routine's create (#687); P: `CreatePolicy` at (14, 2), then `SetRowSecurity` at (14, 3) |
   | 15 | `CreateRole` |
   | 16 | `Grant` |
   | 17 | `SetDataMode`, `SetEnsureKeys` |
   | 18 | `DropType`, `DropSearch`, `DropExtension`: after every module the plan drops and every package they require is gone (DEC-2447.8); a domain before its base and a package before the packages it requires, by the reverse depth rank |

2. **A rank inside the class**, `sort_class` in
   `crates/pbps-diff/src/schema_diff/sort/facts.rs` and `dependency_rank` in
   `crates/pbps-diff/src/schema_diff/sort/keys.rs`:
   - a drop that frees a name a rename claims goes before the rename (DECISIONS
     474), and a generated column's drop goes first among them (DEC-1168.1);
   - a generated column is dropped before the ordinary columns of class 5, and
     added after every in-place alteration of class 9 (DEC-1168.1);
   - on an engine that refuses a table's last ordinary column (S, SQLite), a
     table that keeps none of its baseline columns drops one column right
     after an add of its replacement, by a pass after this sort, and the add
     that takes that column's name follows it, as does an IDENTITY add beside
     an IDENTITY drop, which is never the pair's add (DEC-2963.1);
   - every `EditStoredTypes` comes before every `AddColumn`, at (8, 0): it is
     made against the stored text the plan read (DEC-3544.1);
   - inside class 9, an old default is dropped before a retype, and a new one
     set after it. Nullability is relaxed before an expression change and
     tightened after it (DEC-1168.1). A numbering source given up, or an
     identity turned into a sequence, goes first, at −3, and any other
     numbering change last, at +2 (DEC-1889.1);
   - modules are ranked by `creation_order_with` (DECISIONS 311, 315);
     `DropPolicy` has rank `-drop_rank.len() - 1`, before every negative
     module-drop rank (DEC-1173.2);
   - reference rows by the foreign keys between their tables;
   - role drops by membership, holder before member (`member_depth`,
     DECISIONS 127);
   - a foreign key comes after the key it references;
   - a partition is created after every other creation of class 7, its
     parent's included, at (7, 2) (DEC-1170.1);
   - a DEFAULT partition's own NOT NULL, tightened in a plan that moves rows
     out of it, comes at (9, 6), after every create that moves them, (9, 5)
     included (DEC-1547.1);
   - a clustered index comes before the other indexes of its table
     (DEC-1178.1);
   - a replica identity whose target the plan adds, or whose columns become
     NOT NULL in it, comes after every addition of class 13; any other comes
     first, at (0, 1) (DEC-1444.1).
3. **`subject()`, then the change's rendering**, which only breaks ties.

## Adding an engine

A third engine supplies the following ordering inputs; it does not write a
reorder pass or manufacture an executable plan (DEC-1959.6).

| Input | Engine responsibility | Shared consumer |
| --- | --- | --- |
| `Dialect::engine_effects` | Pure effects specific to the engine, reading each operation's own payload and supplied snapshots; include lexer/binding semantics that portable effects cannot state | Resource-indexed edges and operation replay |
| Shared [`pbps_dialect::slots::slots`](../crates/pbps-dialect/src/slots.rs#L366) mapper | Supply namespace sharing and overload policy through the `Dialect::shares_namespace_with_tables`, `Dialect::indexes_share_namespace_with_tables`, `Dialect::constraints_share_namespace_with_tables` and `Dialect::overloads` hooks; the mapper uses an address's supplied signature for overloaded routines | Slot claims, releases and intermediate-name checks |
| Slot equality | A catalog fact under the target's comparison/collation rules; exact comparison only where the engine contract establishes it | `CatalogFacts` / `Same`; unknown equality is skipped and reported, never assumed unequal |
| Catalog facts | Actual occupants, releases, module/column/role bindings and dependencies, plus capabilities needed by an expansion; distinguish unread from read-empty | Pure order proposals and connected canonical continuations; I/O stays in the engine/CLI seam |
| Statement lowering metadata | Transaction and batch requirements, intermediate `renames`/`role_renames`, `creates` and `releases`, plus execution guards such as row writes or index builds | Immutable lowering groups, rendering, checkpointing and statement-level verification |
| Engine-specific expansions | Named obligations and typed teardown/restoration/split parts, with per-part risk, equivalence, progress and budget checks | The existing expansion driver and `settle` |

An operation's group retains its source ID and origin even when it emits no
statements. Admitted artifacts use their wire step IDs; skipped unsealed
logical provenance is not reconstructed. Batch separation (`own_batch`) does
not imply a commit; `transactional` is a separate requirement. Intermediate names are supplied by
the emitter, never reconstructed by parsing SQL. Engines preserve their
concrete type through certified lowering, rendering, sealing and apply.

An ordinary plan remains one transaction and refuses non-transactional
statements ([`reject_non_transactional`](../crates/pbps-cli/src/deploy.rs#L9907)).
A staged plan contains exactly one logical change: planning refuses both
multiple logical changes and an empty plan, and skips that transactional
statement check ([planning limit](../crates/pbps-cli/src/deploy.rs#L7600)).
Its lowered statements run in order, each committed, with the existing
checkpoints and resume checks
([staged executor](../crates/pbps-cli/src/deploy.rs#L8908), ADR-0003).
A new engine whose single change lowers to several non-transactional
statements must use this staged route and make each statement resumable or
idempotent under the existing protocol. Several logical changes needing
non-transactional execution remain refused until a multi-transaction design
exists. Statement metadata and batch boundaries do not authorize additional
commits in an ordinary plan.

## Method

Two changes can only constrain each other's order through what one of them
requires and the other provides or takes away. So the audit is built in two
steps:

1. List, for each change kind, what has to hold before it runs, and what it
   creates, removes or rewrites ([the table below](#what-each-change-requires)).
2. A pair of kinds interacts when one side's effect meets the other side's
   requirement. Every other pair is **independent**. Each entry of the
   *Requires before it* column is matched against the *Creates, removes or
   rewrites* column of every kind, so each requirement has at least one row
   below, or none of the 33 kinds can affect it. Every arm of
   `dependency_rank` and every exception in `sort_class` that is not zero has
   a row too, since each one is a pair whose order its class alone does not
   decide. Each interacting pair falls
   into one of four classes:
   - **Fixed direction.** Whenever they interact, one must precede the other,
     whatever the content. Position can express it, and the audit checks that
     the current order does.
   - **Content-dependent direction.** The direction depends on what an
     expression or a body reads or calls. Position cannot express it. It
     belongs to dependency-graph ordering (#615), and its corners are recorded
     on #1350.
   - **Value flow.** A pre-flight probe of the later change reads values the
     earlier change rewrites. The general rule: project the change where the
     probe can (a retype through a cast); otherwise report the probe unchecked,
     never judged on the old values.
   - **Engine-sourced.** The edge comes from the catalog (`pg_depend`,
     `sys.sql_expression_dependencies`) at plan time, so it is exact, not
     positional.

## How the code states what a change requires

The table below is executable. `pbps_model::operation::effects` reports, for
each operation, what it creates, removes and rewrites (objects, by key and
instance, and the values under a key) and what it requires: that an object
exists, that one instance of it stands, that it is gone, or, for a check or a
key, that the values under it are final. `Dialect::engine_effects` adds what
only the engine's lexer or catalog knows (DEC-1954.3). From those,
`pbps_diff::order` draws the edges (a creation before what requires it, a
requirement before the removal, a removal before what needs it gone, a
rewrite before its readers, and two writes of one resource in their base
order), replays the operations from the baseline and refuses an order they
contradict (DEC-1954.6). Early observations run beside ordering in tests and
debug builds. `order::schedule::Schedule::settle` applies the constraints supplied
by the existing canonical stages. It uses Kahn's algorithm, the lowest
position first among the changes that are
ready, so a change an edge holds back sinks to right after what it waits for
and nothing else moves (DEC-1956.2). Each edge carries one `OrderReason`
(DEC-1956.1). The early verifier compares the observed order with
settlement (DEC-1956.3). The final check scans stated edges for reversals
and replays the given order without settling it. The resolver's whole plan is settled over the
effects, the name slots' handovers, the annotations and what only its
evidence states: a surface's bindings and the grants its binding steps need
(DEC-1968.1, DEC-1968.2). The last column of the table
is what the code reports for the kind, and `ordering_audit` refuses a
difference, so a new kind or a new effect updates both (DEC-1954.1).

Every name an effect reads is asked through one door, which sorts the owners'
reply into three answers and lets nothing else through (DEC-2993.1). A name is
**held** at the asked moment, **undeclared** (the project does not declare it:
a package's, the cluster's or a view's) or **vacant** (declared, and nobody
holds it then). A name that cannot be read at all (two holders, a position
outside the plan, a rebuild that is not available) is never an answer: it is
the step's refusal at every site, and an unreadable name never reads as
"nothing there". A site takes the answers by the name's role. The table a step
changes (its subject) must be held, and any other answer is the original
refusal. A name the step only points at (a referenced table, a column it
reads, a role) states its fact when held, states nothing when undeclared and
keeps the step's other facts, and refuses when vacant unless the site writes a
reason that it means something. The one such reason is a SQL Server computed
column, which has no column uid and is looked for among the table's computed
parts before its ordinary-column answer is read. A name that comes from the
desired state, such as the parent of a partition that gets an index, is asked
at the desired state and not at the step's moment.
The lookups that only point at a name (the baseline's and the desired
state's tables and columns, a type, the columns a copy moves, a trigger's table)
take the same answers (DEC-2993.2), and the functions that list the baseline's
names return the error instead of a shorter list. `baseline_keys` and
`baseline_bindings` use the same reference reading. `Baseline::of` carries the
original refusal into the caller's existing error path (DEC-2993.3).

Names are stated the same way, apart from the effects, because a name is an
address and not an identity. `pbps_model::operation::names` reports, for each
operation, the names it claims and releases. `pbps_dialect::slots::names`
adds a constraint trigger's companion names and its clones' names from the
dialect's existing answers (DEC-2100.1). The shared
`pbps_dialect::slots::slots` mapper uses the dialect's namespace hooks to
identify every slot each name holds. Whether two spellings are one name is the
engine's rule, or the catalog's answer under a collation (DEC-1964.1).
`pbps_diff::order::slots` then does three things beside every order
(DEC-1964.2):
- orders a name's first holder before every other claim, and every other
  release before its last holder;
- replays the order and refuses a claim on a name still held;
- refuses a move whose intermediate name is held at that statement.

PostgreSQL also has `Types(schema)`, separate from `Relations(schema)`.
Declared enums/domains hold only Types; tables and views hold both; indexes
and sequences hold only Relations. Catalog composites hold Types. Cross-schema
table moves claim both intermediate names; type moves claim intermediate Types
names, observed from the emitter. Generated array names retain #1503's rule.

The historical default-rebuild matrix in
`resolver/default_rebuild_matrix.rs` pins the seven #1880 interactions as
named schedule/proof paths and independent replay: owner replacement,
parent/partition pairs, detach, parent and table rename chains, partition
replacement, attach/fallback release, and a standing own override. Its
inherited-default negative adds no own-default pair. These cases remain the
oracle for #2296. Combined rename/attach live acceptance is active on PG16/PG18
with the unchanged #1896 default bindings and rows. The existing exhaustive
operation audit additionally pins every Change kind’s default/module lifecycle
under module replacement; it uses the same fixture corpus and classifier
(`ordering_audit::effects_of_each_kind`, DEC-2296.12).

## What each change requires

`P` is PostgreSQL and `S` is SQL Server; no marker means both. Every change
also requires the names it uses to be the ones in force at its position. That
requirement is common to all of them, so it is listed once,
[below](#names-in-force), rather than in every row.

| Change | Class | Requires before it | Creates, removes or rewrites | Effects (checked) |
|---|---|---|---|---|
| `DropModule` | 0 | Its dependents gone. Planned policy drops first. P: views, routines, triggers, defaults, checks, indexes and generated columns, found in the catalog. S: schema-bound views, and the catalog-bound ordinary DEFAULT and CHECK holders of a function the plan changes or drops (DEC-2563.14) | Removes the module, frees its name | removes |
| `CreateExtension` | 7, with `CreateType`, before every other change of the class (DEC-2447.12); after each package of the plan its control file requires | The name free. P: each of those packages' final incarnation | A package, brought in by one `CREATE EXTENSION`; the objects it owns are read back and pinned, not ordered (DEC-2447.6, DEC-2447.7) | Is, creates |
| `UpdateExtension` | 7, with `CreateExtension`, before every other change of the class (a column or domain of a type the package provides uses it, DEC-2447.12); after each package of the plan the target version's control file requires, and after each module the plan drops that uses a member | P: those packages' final incarnation; each such module's absence | Updates the package in place under its identity, by one `ALTER EXTENSION ... UPDATE TO`; the members it adds or retires were rehearsed and sealed (before and after), not ordered, and what depended on it from outside is proven still there (DEC-2447.10) | Exists, rewrites, Is, Absent |
| `SetExtensionSchema` | 7, with `UpdateExtension`, before every other change of the class, after it for the same package (the plan's own order: both rewrite the package); after each module the plan drops that holds a name a member would take in the destination schema | P: each such module's absence | Moves the package and every member to the destination by one `ALTER EXTENSION ... SET SCHEMA`; the members keep their identity and were rehearsed and sealed (before and after), a name an unmanaged object holds in the destination is refused at the seal (DEC-2447.11) | Exists, rewrites, Absent |
| `DropExtension` | 18, with `DropType`; after each package of the plan that requires it, by an edge | P: each of those packages' final absence; each module the plan drops that the drop would delete (`DEPENDS ON EXTENSION`) or be blocked by; each configuration the plan drops that maps a dictionary of it (a kept one altered away from it is class 7, earlier, and is not waited for, DEC-2728.3); each index or exclusion constraint it releases gone, or the one built again under the name in place; each table the plan drops (DEC-2448.9) | Removes the package and every object it owns, and releases its name; the objects it reaches were read and sealed, not ordered (DEC-2447.8) | Exists, Absent, removes |
| `CreateType` | 7, before tables; domain-base depth first | P: its declared base's final incarnation; its Types name free | Creates the type | Is, creates |
| `DropType` | 18 | P: its columns/tables and dependent domains gone or retyped; its modules gone | Removes the type, releases its Types name | Exists, Absent, removes |
| `CreateSearch` | 7, before tables; a dictionary before the configuration that maps it, by its depth | P: each dictionary it maps (or names as a thesaurus's sub-dictionary) that the plan holds, in its final incarnation; its name free in its own text-search namespace (a configuration and a dictionary of one name, and a type, do not collide). A text that names it by a string literal (`'app.docs'::regconfig`) follows it: in the scratch rules, by `may_call` | Creates the object; a configuration is its `CREATE` and one `ADD MAPPING` per group of token types | Is, creates |
| `AlterSearchMapping`, `AlterSearchDictionary` | 7, with `CreateSearch`, at the same depth rank, so before everything that is created or indexed over them; a dictionary it stops mapping is dropped later, in class 18 | P: the object standing; each dictionary it now maps (or names as a thesaurus's sub-dictionary) that the plan holds, in its final incarnation. The plan is made only against the database, and only when the catalog proves nothing stands on the object that would keep the old behaviour (DEC-2728.3); what stands behind a function body or a dictionary the catalog cannot see into is listed on the change and carries `stale-results` (DEC-2728.4) | Alters the object in place under its identity: `ADD`, `ALTER` and `DROP MAPPING` per token type, or one `ALTER TEXT SEARCH DICTIONARY` of the options that changed | Exists, Is |
| `DropSearch` | 18; a configuration before the dictionaries it mapped, by reverse depth | P: each configuration or dictionary of the baseline that uses it gone, or kept and altered to stop using it (class 7, so earlier); the indexes, defaults, checks and modules that name it are dropped in earlier classes. `RESTRICT` makes the engine refuse the rest | Removes the object, releases its name | Exists, Absent, removes |
| `RenameType` | 1 | P: the target and intermediate Types names free | Rewrites the same uid at its final name | Exists, rewrites |
| `RenameSearch` | 1; among renames behind the rename out of the name it takes (a chain recorded in the ids), by `search_rename_depths` | P: the target name free in its own text-search namespace, that is, no object of the same kind holds it (a configuration, a dictionary and a type of one name do not collide); a configuration that maps a renamed dictionary waits for it (its final incarnation). `RENAME TO` keeps the schema, so a move between schemas is refused by name | Rewrites the same uid at its final name; releases the old name and claims the new one in the search namespace | Exists, rewrites |
| `AddEnumValue`, `RenameEnumValue` | 7, before tables; approved step ordinal | P: its type standing under its final name; its neighbour or old label present; rename target absent | Rewrites the same type uid at each intermediate definition; rename also changes deparsed constants and returned labels | Exists, rewrites |
| `AlterDomain` Loosen | 2, with `DropCheck`; after the type's rename (class 1). When it sets a default, 7 after every `AddEnumValue`/`RenameEnumValue`, still before the plan's columns and rows | P: the domain standing under its final name. It drops the checks the declaration removed or changed, NOT NULL, and sets or drops the default, so a row the old check refused can be inserted after it | Alters the same type uid in place; frees no name | Exists |
| `AlterDomain` Tighten | 13, with `AddCheck`; after the plan's rows | P: the domain standing under its final name; the rows of every table using it written, since the checks it adds are validated over them and NOT NULL reads their NULLs. It adds each check `NOT VALID`, is vetted, then validates | Alters the same type uid in place; a check changed is a drop in `Loosen` and an add here | Exists |
| `EnumRebuild` (an enum, or a declared domain, DEC-1635.9) | `Create` 7 after the label renames, a domain's after its base's by the domain-base depth and, over a type the plan does not rebuild, after every label rename and addition of the enum under it, directly or through its chain (the operation count is its ordinal); `Retype` and `Swap` (9, 1) at the retype rank, every retype of the plan before any swap, and a deeper domain's swap before its base's | P: `Create`: the type standing, its label renames first, the temporary Types name free; a domain's: the type it is built on in its final incarnation (`Is`), unless that is rebuilt too and it is created over its replacement. `Retype`: the replacement created, what blocks the retype gone (the defaults, checks, foreign keys and filtered or expression indexes that name the column, and its views and bodies, by the dialect's rebuild policy and the module rebuild). `Swap`: every column of the type retyped and signature-bound routines dropped in class 0; those routines return in class 14 through the existing module dependency weave (DEC-2392.1), which requires a transaction | `Create` claims a temporary Types name; `Retype` rewrites the column's table under ACCESS EXCLUSIVE; `Swap` removes the old type, releases the temporary name and gives the uid its own back | Exists, Is, Absent, rewrites |
| `DropRole` | 0 | P: performed by hand (ADR-0010 §3). S: no members, no owned objects | Removes the role | removes |
| `RenameTable` | 1 | The target name free. P: no retained managed policy whose deparsed predicate changes | The table's new name | Exists, rewrites |
| `RenameRole` | 1 | P: performed by hand. S: the target name free | The role's new name | Exists, rewrites |
| `DropIndex`, `DropUnique`, `DropForeignKey`, `DropCheck`, `SetPrimaryKey { to: None }`, `SetExclusion { to: None }` (also a replacement's first half, DEC-2448.4) | 2 | A foreign key on a key is dropped before the key | Frees names; releases columns for a rename, drop or retype; is gone before a row of its table is written (DEC-1968.2) | Exists, Is, creates, removes |
| `DropComputedColumn` | 2 (2, 4) | S: the indexes, uniques and checks over it gone (4922); a check by its text, lexed | Removes a computed column, frees its name and releases the columns and functions it reads (DEC-1174.1). Its part effect is the column's `Column` and `Generated` parts removed (DEC-2143.2) | Exists, removes |
| `RenameColumn` | 3 | The target name free. P: no retained managed policy bound to the column. S: no check and no filtered index naming the column (DECISIONS 474) | The column's new name. P: other dependents' text follows the rename | Exists, rewrites |
| `Revoke` | 4 | The target exists (a revoke on an object the plan drops is not emitted) | Removes a permission | Exists, rewrites |
| `DropColumn` | 5; the last ordinary column of a table that keeps none of its baseline columns, S and SQLite, right after the add that replaces it (DEC-2963.1) | Its indexes, constraints, inbound foreign keys and modules gone; planned policy drops first. P: generated columns reading it gone. S, SQLite: for that last column, the replacing add exists (the engine refuses the table's last ordinary column: SQLite `no other columns exist`, SQL Server Msg 4923); that add is never an IDENTITY one when the column is (Msg 2744) | Removes the column, frees its name | Absent, Exists, removes |
| `RebuildTable` | 5, after the column drops (SQLite, DEC-2950.24); oldest table first, each followed by its parts, gathered there after the sort (DEC-2950.33); a step taking an index name runs after the one freeing it, a block moving whole, and a circle of names is refused (DEC-2950.37) | The table, under the name the plan's renames leave it; its columns as the baseline holds them, so that a part changing one stands behind it. The column, constraint and index changes it performs follow it with nothing between (its parts), in the order the sort gave them; the differ and the emitter refuse a plan that separates them. The first rebuild asks about the order of the tables as the whole plan leaves it, so rebuilds of tables connected through one parent run oldest first or are refused (DEC-3291.3, .5), when the plan is made as well as when it runs (DEC-2950.43); a block moves ahead of or behind another by the order engine's dependency edges between them, a key one makes before the other names it or one drops after the other has let go of it, ties oldest first, and a circle of them is refused naming both tables (DEC-2950.43). The differ plans no drop and add of a child's key for a parent's key that goes, on an engine that finds a key by name when it is used. | Writes the table again under its own name: creates another, copies the rows, drops, renames | Exists, Is, rewrites |
| `EditStoredTypes` | (8, 0), ahead of every `AddColumn` (SQLite, DEC-3485.1, DEC-3544.1) | No rename of a table or column in the plan, no rebuild, and on its own table nothing but added columns, indexes, rows, comments and deprecation marks beside it; the stored text the plan read, held when the statement runs, so an add to the table runs after it and waits where it is held back (DEC-3544.1) | Changes the declared type words in the table's stored text; no row, index or trigger is written. It answers each ordering reader what the `AlterColumnType` of each column it names would, so what is ordered against a retype, a `depends_on` line included, is ordered against it (DEC-3485.1) | Absent, ReleaseGap, Exists, rewrites |
| `DropTable` | 6 | No inbound foreign key bound to this UID; dependent modules gone | Removes the table, frees its name | NotBoundTo, Exists, removes |
| `DetachPartition` | 6 | P: no row referencing the partition through a foreign key to its parent (pre-flight) | The partition leaves its parent with its rows, as an ordinary table under the declared names; frees its range (DEC-1544.1) | Exists, removes |
| `RebuildPartitionedTable` | order expansion only | Recorded source and replacement lineage (DEC-2298.12); complete connected expansion (DEC-2298.13) | Named unexpanded-root refusal, no fictitious schema resource | refuses |
| `CopyTableRows` | order effects only | Base source tree/columns and Final replacement tree/columns; reads source values, writes destination values | No name claims; copy completion is an expansion obligation | Holds, Is, Reads, rewrites |
| `BuildPartitionedIndex` | order effects only | Final parent/leaves and copied rows; explicit parent-owned clone/index/constraint recipe (DEC-2298.8) | Claims every explicit name; parent-owned release shared by slot edges/replay; transactional lowering only | Exists, Holds, Is, Reads, creates |
| `AnalyzeTableTree` | order effects only | Final replacement parent and leaves, after their row writes | No schema identity or name transition; swap follows by expansion obligation | Holds, Is, Reads |
| `CreateTable` | 7; a partition (7, 2), or (9, 5) under a parent whose columns the plan changes | The name free, its types. Functions its defaults, checks and generated columns call: *content*. Beside a standing DEFAULT partition, P: no row referencing a row it moves, and no delete trigger or rule on the DEFAULT that the move fires (pre-flight) | The table, columns, key, uniques, checks, indexes; beside a standing DEFAULT partition, the DEFAULT's rows of its range move into it (DEC-1547.1) | Exists, creates, rewrites |
| `AttachPartition` | 7; (11, 1) when its parent's foreign key references a table the plan writes rows into or attaches a table to | The parent standing; the table already its parent's columns, order and parent's checks (refused otherwise). P: no row of the table outside its range, no trigger on it named as a parent's row trigger and not dropped first (DEC-1632.3), no column grant on it, none in the parent's DEFAULT partition inside it; as the DEFAULT, none of its rows another partition takes and no other DEFAULT kept (pre-flight, DEC-1639.1). Where it records a rehearsal, both relations' indexes as that read them, less the drops ahead of it (apply, DEC-1671.2) | The table becomes a partition with its rows; its columns become its parent's, its matching keys and indexes clones, and the rest its own; takes its range (DEC-1545.1). In a staged plan a range or list attach's four statements carry their own temporary CHECK, claimed and released inside the one operation (DEC-1638.1); a HASH or DEFAULT attach stays one statement (DEC-1639.1) | Exists, creates, removes, rewrites |
| `AddColumn` | 8 | The table, the name free. A generated column's inputs; functions its default or expression calls: *content*. S, SQLite: the one that replaces a table's last ordinary column comes before that column's drop; the add that takes the dropped column's name, and the IDENTITY add beside an IDENTITY drop, follow the drop; the drop's column is gone (DEC-2963.1) | The column, backfilled; appends to the table's column order (DEC-2080.1) | Exists, creates, rewrites |
| `AlterColumnType` | 9 | What blocks a retype gone; planned policy drops first. A foreign key the plan drops over the column or into it, first. S: keys, indexes, checks, foreign keys, as the dialect's retype policy names them (DEC-1998.1); P: foreign keys, where the retype leaves the types a key can join (DEC-2359.1). P: views and rules (`weave`), generated readers (refused). An old default dropped first. When separate operations release and restore a held default (including a partition's own under a parent retype), runs in that gap; otherwise adds no default order (DEC-1896.1) | Converted values | Absent, ReleaseGap, Exists, creates, rewrites |
| `AlterColumnNullability` | 9 | Tightening: the values non-null. S: tightening, the indexes and uniques over it and filtered indexes naming it gone; relaxing, filtered indexes naming it gone (#1363, DEC-1998.1) | Accepts or refuses NULL | Exists, creates, removes |
| `AlterColumnDefault` | 9 | Functions the default calls: *content* | The default | Exists, Is, creates, removes |
| `SetPartitionDefault` | 9; (9, 4) after its parent's default or NOT NULL change on the column | Functions the default calls: *content*. Its parent's column, by the name the step spells: a release before the parent's rename of it, anything else after it (DEC-1968.2). P: after its parent's default set by the plan (`after_their_parents_defaults`); one split from a create beside a DEFAULT, right after the last function its text may call (`split_moving_defaults`, DEC-1547.1) | One partition's default: its own, or its parent's again (DEC-1581.1) | Exists, Is, creates |
| `SetPartitionNotNull` | 9; (9, 4) after its parent's default or NOT NULL change on the column; a DEFAULT's tightening (9, 6) in a plan that moves rows out of it | Tightening: the partition's values non-null | One partition's column accepts or refuses NULL (DEC-1581.1) | Exists, Reads |
| `AlterColumnExpression` | 9 | P: its inputs, a relaxation of its own column. Functions it calls: *content* | Recomputed stored values | Absent, Exists, creates, removes, rewrites |
| `AlterColumnNumbering` | 9; −3 giving up a source or an identity, +2 otherwise; (9, 0) retuning a kept identity on a column this plan narrows; (6, 1 + chain depth) giving up, renaming, or turning into an identity an owned sequence on a column it neither tightens nor retypes; (12, 3) putting a source on a table whose rows it updates or deletes and does not only insert | Putting an identity on: the column `NOT NULL`. Putting a source on: the column in its final type, and a plain default the baseline gives it removed first, by the change the differ splits out for it. Giving up an identity: the column still `NOT NULL`. P: no value too near the bound it counts toward to continue past; a kept source's bounds moved: its counter inside them (pre-flight) | The column's identity or owned sequence put on, taken off, retuned or converted; one put on continues past the column's values (DEC-1889.1); its bounds, cycle and cache set (DEC-1921.1) | Exists, Absent |
| `AddComputedColumn` | 9 (9, 3) | S: the columns it reads, in their final type. Functions it calls exist (one this plan creates is refused by name) | A computed column at the end of its table (DEC-1174.1); appends to the table's column order (DEC-2080.1). Its part effect is the column's `Column` and `Generated` parts created, and a created table contains its computed columns' parts (DEC-2143.2) | Exists, creates, rewrites |
| `SetColumnDeprecated` | 10 | Nothing | Metadata only | Exists |
| `SetComment` | 10; an index's, constraint's or domain check's 13, after the class's additions | The object it comments, in its last incarnation: after its create, its rebuild (a drop and a create lose the comment) and its final rename, under that name (DEC-2729.1 to DEC-2729.4). | Metadata only | Is |
| `SetTablePersistence` | 9 (9, 10 + depth) | P: the foreign keys that stand: to logged, the tables it references logged first; to unlogged, the tables referencing it unlogged first (refused the other way round, measured) | Rewrites the table and its indexes under `AccessExclusiveLock` (DEC-1443.1) | Exists |
| `SetStorageParameters` | 10 | P: the table, under its final name. Nothing reads a storage parameter | The table's heap storage parameters; no rewrite (DEC-1441.1) | Exists |
| `SetIndexStorageParameters` | 10 | P: the index, which stands: one the plan adds or rebuilds takes its parameters in its `CREATE` instead | An index's storage parameters, in place; no rebuild (DEC-1442.1) | Exists |
| `InsertRow`, `UpdateRow` | 11 | The columns written, defaults the row takes (an update's `SET c = DEFAULT` too), the rows of the tables it references, table against table, never by value; an update's also leave before the rows they release (DEC-1968.2); an update's guards read the columns it leaves alone and its key, and an insert's postcondition every column in its `types`, those it leaves at NULL among them (#2079); an insert's also the NOT NULL gone of each baseline column that is NOT NULL with nothing to fill it and that the row leaves out (#2086); the checks, uniques, foreign keys and unique or filtered indexes the plan drops or replaces under their name gone (DEC-1998.1, DEC-1968.2) | Rows | Absent, Exists, Is, creates, rewrites |
| `DeleteRow` | 12 | Child rows moved away or cascaded: a child's rows leave before the rows of the tables it references, table against table (DEC-1968.2). The foreign keys the plan drops into its table, a rebuild's too, gone | Removes a row | Exists, Is, removes, rewrites |
| `SetPrimaryKey { to: Some }`, `AddUnique`, `SetExclusion { to: Some }`, `AddIndex` | 13 | Columns, NOT NULL, unique data; a clustered index first. S: a computed column it names. A partition's `AddIndex`: the indexes its parent ends with (DEC-1688.1). An exclusion also needs the table's rows written first: class 11 is before 13 (DEC-2448.3) | A key, index or exclusion constraint | Exists, Reads, creates, removes |
| `AddForeignKey` | 13 | Its columns, the referenced key, valid data: its own rows and the referenced table's, after the plan writes them | A foreign key | Exists, Is, Reads, creates |
| `SetReplicaIdentity` | 0 (0, 1) or 13, last | P: the key, unique constraint or unique index it names, over NOT NULL columns. At (0, 1) when that stands before the plan, before any drop of the old identity's index; after the additions otherwise | The table's replica identity (DEC-1444.1) | Exists, Is |
| `AddCheck` | 13 | Its columns, valid data. Functions it calls: *content* | A check | Exists, Reads, creates |
| `CreateModule`, `AlterModule` | 14 | What its definition names: other modules, by lexed name (DECISIONS 315); tables, columns and types | A module. P `AlterModule`: a drop and a create | Exists, creates, rewrites |
| `DropPolicy` | 0, before every module-drop rank | Its standing owner under the base name; before module drops, column drops and retypes; emitted transactionally | Removes one table-local policy and frees its name for replacement | Exists, removes |
| `CreatePolicy` | 14 (14, 2) | P: its standing or matching created table under the final name; all module creates/alters, structural changes, bootstrap inserts and policy drops first. Predicate bindings remain #595's named limitation | One table-local policy, with its own name namespace; a changed definition is drop plus create | Exists, creates |
| `SetRowSecurity` | 14 (14, 3) | P: its standing or matching created table and all planned policy drops/creates; modules and row writes, deletes included, first | Rewrites both independent RLS flags, carrying the complete before and after values | Exists, rewrites |
| `CreateRole` | 15 | The name free | A role | creates |
| `PublicExecution` | 14, at its routine's create rank | The routine exists | `PUBLIC`'s execute on a routine, settled in the statement after its `CREATE` (#687) | Is, rewrites |
| `Grant` | 16 | The role and the target exist | A permission | Exists, Is, rewrites |
| `SetDataMode` | 17 | The table's rows written | The table's data mode | Exists, Reads |
| `SetEnsureKeys` | 17 | The table's rows written | The table's managed ensure keys | Exists, Reads |

The three RLS kinds share phase rules in
`pbps_diff::order::row_security::edges`: policy drops precede module drops,
column drops and retypes, including in drop-only plans. Structural/table
changes, module creates/alters and their `PublicExecution` decisions precede
policy creation and flag changes; every policy create precedes every flag
change. Policy drops are setup suppliers too, so replacement creates and
flags follow them. Row writes, including deletes, finish before flags change.
The central CLI schedule and resolver graph use the same edges and
`Schedule::settle`, preserving classes 0 and 14 without another positional
reorder pass. These edges express phases, not predicate binding evidence.
Policy installs with different names on one table commute, as do flags on
separate tables.
A policy and check may share a name because their namespaces differ.

The PostgreSQL emitter lowers the physical rebuild parts after the connected
expansion, using explicit parent-only index construction, a statement-atomic
bounded copy with its recorded conversion stages, and listed-tree ANALYZE.
The final observer retains the expansion's typed catalog and address facts;
it verifies the final sequence without adding another settlement or combining
constraints. Logical roots require connected expansion; staged parts remain
refused. Saved admission checks the complete lineage-pinned copy and endpoint
parts. Apply locks the source tree and recertifies its shape, dependents, rows
and bounds before executing the reviewed transaction (DEC-2298.13).

## Pairs that interact

Interacting pairs fall into the categories below. Each category has one rule
that the classes satisfy by construction, stated at its head. A pair of
kinds in a category follows that rule unless its table says otherwise. The
tables list:
- every pair whose order something other than its classes decides (a rank,
  a pass, a refusal);
- every pair the classes get wrong;
- the pairs a reviewer is likely to ask about.

Policy creation interacts with module creation/alteration, table and column
construction, constraints and bootstrap inserts through the setup phase above.
Flags follow every policy drop/create and every row write. Standing policy
and flag transitions execute transactionally. Connected column
drop/retype/rename and routine rebuild under a policy the plan does not
explicitly remove or replace refuse by its catalog-proven name. A table
rename refuses only where it changes a retained policy's deparsed predicate:
ordinary local scalar predicates and schema-only moves keeping a whole-row
alias apply cleanly. Table/column renames under unmanaged policy owners also
apply cleanly and do not enter these rename refusals. Whole owner-table
drops release their policies before referenced table/column/routine teardown,
including sequence references reached through column ownership in `pg_depend`.
Renames and retypes preserve those sequences and need no such release edge;
cycles require explicit policy drops settled by the connected dependency checks.
Policies are never silently rebuilt or removed: only declared differences
produce explicit drops and creates.

A pair in no category is independent: neither side's effect meets the
other's requirement in the table above. Columns:
- **Kind:** *fixed*, *content*, *value* or *engine*, as defined under
  [Method](#method).
- **Order now:** what the mechanism does today.
- **Verdict:** ✓ where the order is right, with its evidence; ✗ where it is
  wrong, with its follow-up issue; ⧗ where it is left to the engine, with its
  record on #1350.

### Names changing hands

**Rule:** a change that frees a name runs in a lower class than any change that
takes it. Drops and renames away (classes 0 to 6) run before creates and adds
(7, 8, 13, 14, 15). The rule is by class, not by kind, so it holds across the
namespaces kinds share: on SQL Server tables and modules share one object
namespace, and on PostgreSQL views, tables and indexes share the relation
namespace. A rename *into* a name (classes 1 and 3) is held to the same rule
by class: `RenameRole` (1) takes a name `DropRole` (0) freed with no pass.
The exception is a rename whose freeing drop sits in a higher class than its
own: `DropColumn` (5) before `RenameColumn` (3), and before `RenameTable` (1)
a `DropTable` (6) or the drop of an index (P) or named constraint (S) holding
the name (2). `frees_a_renamed_column` and `rename_order` order those; the
rows below list each.

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| `DropTable` → `CreateTable` of its name | fixed | class 6 before 7 | ✓ |
| `RenameTable` away → `CreateTable` of the vacated name | fixed | class 1 before 7 | ✓ |
| `DropModule` (a view) → `CreateTable` of its name | fixed | class 0 before 7 | ✓ |
| `DropTable` → `CreateModule` of its name | fixed | class 6 before 14 | ✓ |
| `DropTable` or a rename away → `RenameTable` into its name | fixed | `rename_order` | ✓ DEC-536.1 |
| `DropColumn` → `RenameColumn` into its name | fixed | the drop moves to (2, 3), ahead of class 3 | ✓ DECISIONS 474 |
| `DropColumn` or `RenameColumn` away → `AddColumn` of its name | fixed | class 5 or 3 before 8 | ✓ |
| A column rename chain | fixed | `chain_depth` inside class 3; on a connected SQL Server plan, reordered by the collation's answer | ✓ DEC-1366.3 |
| A column rename cycle (a swap) | — | refused at diff time, `ColumnRenameCycle` | ✓ refused by design, DEC-541.1 |
| A table rename chain | fixed | `rename_order` | ✓ DEC-536.1 |
| A table rename cycle (a swap, a rotation, or a cycle through a cross-schema move's intermediate name) | — | left out of `rename_order`'s graph; refused at diff time, `TableRenameCycle` | ✓ refused by design, DEC-1966.1 |
| P: a detach vacating a clone's catalog name → another detach claiming it | engine-sourced | exact catalog releases are handover edges, settled with the effects; retained names and an unnamed key are not released | ✓ DEC-1558.1 |
| An owned sequence rename chain | fixed | (6, 1 + chain depth), `sequence_release_depths` | ✓ DEC-1889.1 |
| P: an identity given up or converted → a new relation claiming its sequence's catalog name | engine-sourced | the connected name handover is settled with the effects; a kept or retuned identity keeps its name | ✓ DEC-1986.1 |
| An owned sequence rename cycle (a swap or a rotation) | — | refused at diff time, `SequenceRenameCycle` | ✓ refused by design, DEC-1889.1 |
| A catalog-only holder (adopted or fallback default, unrecorded object, collation pair) → `RenameTable` into its name | engine-sourced | `object_order` on a connected SQL Server plan | ✓ DEC-1366.1 |
| A table rename moving a holder away (P) → a cross-schema rename carrying an index or owned sequence onto the held name | engine-sourced | on a connected PostgreSQL plan, `order_carried_moves` settles the plan over the name handovers, the catalog's occupants included, where only table renames pass one another; refused at `plan --db` with the remedy otherwise | ✓ DEC-1767.1, DEC-1957.2 |
| `RenameColumn` or another later class freeing a default name → `RenameTable` into it | — | refused at `plan --db` with the remedy | ✓ refused by design, DEC-1366.2 |
| Index (P) or named constraint (S) drop → `RenameTable` into its name | fixed | `rename_order` | ✓ DECISIONS 496, DEC-496.1 |
| Constraint or index drop → add of the same name | fixed | class 2 before 13; P: a constraint trigger's companion name, on its table and its partitions, is released by its module change before the constraint addition or partition creation/attachment taking it, by slot edges in `after_the_rebuilds`' settle | ✓ DECISIONS 168 (namespaces), DEC-2100.1, DEC-2100.2 |
| `DropModule` → `CreateModule` of its id | fixed | class 0 before 14 | ✓ |
| `DropRole` or `RenameRole` away → `CreateRole` of its name | fixed | class 0 or 1 before 15 | ✓ |
| `DropRole` → `RenameRole` into its name (S) | fixed | class 0 before 1 | ✓ |
| `DropRole` of a holder → `DropRole` of its member | fixed | once memberships are read, `order::role_drops` settles catalog edges within the original role slots, preserving the existing depth and peer order | ✓ DECISIONS 127, 139; DEC-1959.1 |
| Trigger and grants keyed by a table name that passes to another table | fixed | rebuilt as the occupant's | ✓ DEC-1118.1 |

### Names in force

Every change names its objects as they are named at its own position, so a
rename provides the name every later change uses.

**Rule:** a rename (class 1 or 3) runs after the module drops (class 0) that
name the old name. It runs before every change that names the new one.

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| `RenameTable` → `RenameColumn` and every later change naming the table | fixed | class 1 before 3 and the rest; `RenameColumn` carries the new table name | ✓ |
| `RenameTable` → class-2 drops naming the table | fixed | class 1 before 2; the drops use the new name | ✓ |
| Module drops (class 0) → renames | fixed | class 0 first; the drops use the old names | ✓ |
| S: a module drop the computed edges ordered (among the drops, or ahead of them with a pair) ↔ table renames | engine-sourced | on a connected plan whose renames `object_order` searches, the drop moves between what the edges order it after and before when the catalog holds an object under its name and a rename can claim it, and a table rename may move around it; any other keeps its place among the drops. A module's drop names the module, never a renamed table, and the walk frees its name where it runs | ✓ DEC-1461.1, DEC-1680.1 |
| `RenameColumn` → later changes naming the column (classes 4 to 17) | fixed | class 3 before them | ✓ |
| Constraint and index drops naming a column → its rename | fixed | class 2 before 3; the drops use the old name | ✓ DECISIONS 474 |
| `RenameRole` → `Revoke` and `Grant` naming the role | fixed | class 1 before 4 and 16. P: performed by hand, and grants follow the role's oid | ✓ ADR-0010 §3 |

Policy teardown names the base table: class-0 `DropPolicy` runs before its
class-1 rename. Its replacement `CreatePolicy` and `SetRowSecurity` use the
final table name; pairing uses the retained table UID, so a new table reusing
the old spelling is independent (DEC-1173.1, DEC-1173.2).

### Something created before what needs it

**Rule:** a change that creates an object runs in a lower class than every
change that needs it. Tables (7) and columns (8) come before alterations (9),
rows (11), constraints (13), modules (14) and grants (16). Roles (15) come
before grants (16). The exceptions, listed here, are the pairs inside one class
and the expression-bearing changes that need a function.

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| `CreateTable` → rows, keys, foreign keys, modules and grants on it | fixed | class 7 before 11, 13, 14, 16 | ✓ |
| `CreateTable` of a partitioned parent → `CreateTable` of its partition | fixed | (7, 2) after the rest of class 7 | ✓ DEC-1170.1 |
| `AlterColumnDefault`, `AlterColumnNullability`, or an `AlterColumnType` changing nullability, of a parent → its partitions' `SetPartitionDefault` and `SetPartitionNotNull` on that column | fixed | (9, 4) after the parent's class 9, and an effect edge in the resolver's schedule (#1610); the parent's change recurses over the partition's own (DEC-1687.1) | ✓ DEC-1687.1 |
| A parent's column change (`AddColumn`, `DropColumn`, `RenameColumn`, `AlterColumn*`) → `CreateTable` of a partition under it | fixed | (9, 5) after them: the partition is created with its own entries on the parent's columns as they end (DEC-1687.1) | ✓ DEC-1687.1 |
| `AttachPartition` → the partition's own `SetPartitionDefault`, `SetPartitionNotNull`, `SetTablePersistence`, `SetStorageParameters`, `AddIndex` and `AddCheck` | fixed | class 7 before 9, 10 and 13; each acts on the partition alone once attached. After an attach at (11, 1), its own alterations of classes 9 and 10 move to (11, 2) | ✓ DEC-1545.1 |
| A partitioned parent's `AddIndex` → a partition's own `AddIndex` | fixed | (13, 0) before the rest of class 13, an effect edge in the resolver's schedule (DEC-1968.2), first among the indexes the dependents' weave restores around a rebuilt function, and `before_its_partitions_indexes`, the last reordering of `plan --db`, which settles an edge from the parent's index to each partition index it might adopt (`may_adopt`), so a partition index the passes left before it sinks to right after it, with what rests on it, or refuses a cycle by name, carrying a change that creates a table, a column or a module among them: the parent's index built after a partition's own it might take could take it as its clone. A standing own it might take is rebuilt around it: dropped in class 2 and added again (DEC-1688.1, DEC-1671.1). Where the parent's add records a rehearsal, apply's comparison just before it counts each partition's own drops, adds and earlier adoptions ahead of it as done (DEC-1671.3) | ✓ DEC-1688.1, DEC-1967.2, DEC-1671.1, DEC-1671.3 |
| A partitioned parent's `SetExclusion` add ↔ a partition's own `SetExclusion` | fixed | (13, 0) before the rest of class 13, and `before_its_partitions_indexes`: the parent's add before each partition add it might take (`may_adopt_exclusion`), and after each removal of an own it might take, since the engine refuses the drop of a constraint the parent's add made an inherited clone. A standing own it might take is rebuilt around it (DEC-2448.7, DEC-1671.1), but for one a recorded rehearsal leaves beside it or adopts (DEC-1671.3) | ✓ DEC-2448.7, DEC-1671.1, DEC-1671.3 |
| `AddColumn` → rows, constraints, modules naming it | fixed | class 8 before 11, 13, 14 | ✓ |
| `AddColumn` (input) → generated `AddColumn` reading it | fixed | (9, 2) after class 8 | ✓ DEC-1168.1 |
| `AddColumn` or `AddComputedColumn` → another of the same table | fixed | their declared order inside the class, the computed ones after (9, 3); kept by the table's column order, written by each | ✓ DEC-2080.1 |
| `AlterColumnType` of an existing input → generated `AddColumn` reading it | fixed | (9, 2) after the in-place alterations: a standing generated reader blocks the retype | ✓ DEC-1168.1 |
| S: clustered `SetPrimaryKey`, `AddUnique` or `AddIndex` → the table's other added indexes | fixed (cost) | rank inside class 13. Built after them, the clustered layout would rebuild each one; correctness needs nothing here | ✓ DEC-1178.1 |
| `AddColumn` or `RenameColumn` (input) → `AlterColumnExpression` reading it | fixed | class 8 or 3 before 9 | ✓ DEC-1168.1 |
| S: `AddColumn`, `AlterColumnType` or `AlterColumnNullability` (input) → `AddComputedColumn` reading it | fixed | (9, 3) after class 8 and the class's alterations | ✓ DEC-1174.1 |
| S: `AddComputedColumn` → the index, unique or check over it | fixed | class 9 before 13 | ✓ DEC-1174.1 |
| S: function created → `AddComputedColumn` calling it | content, over-approximated | refused by name (`may_name`): the function is class 14 | ✓ DEC-1174.1 |
| Retype of a generated column → its `AlterColumnExpression` | fixed | rank −1 before 0: the new expression is computed in the final type | ✓ DEC-1168.1 (`a_generated_columns_nullability_relaxes_before_and_tightens_after_its_expression`) |
| Referenced key → `AddForeignKey` | fixed | rank inside class 13; P: a key delayed by a constraint-trigger name handover keeps its effects edge to the FK in the same settle | ✓ DEC-2100.3 |
| P: `SetPrimaryKey`, `AddUnique` or `AddIndex` of the identity's index, new or rebuilt → `SetReplicaIdentity` | fixed | rank 2, last in class 13. A rebuilt index is not the identity until it is set again, so the differ plans the identity wherever the plan re-adds its index. A key delayed by a constraint-trigger name handover keeps its effects edge to the identity in the same settle | ✓ DEC-1444.1, DEC-2100.3 |
| P: the add of an index or constraint, or a table rebuild's build of it → `SetComment` on it | fixed, effects | rank 2 in class 13. A new part has no comment, so the differ writes the declared one for each index and constraint it adds; `order::part_comments`, the last pass that adds, writes it for a part a later pass makes again and orders it after the add; a domain check's comment is likewise ordered after the step that adds the check | ✓ DEC-2729.2, DEC-2729.3, DEC-2729.4 |
| P: `SetReplicaIdentity` to a target that stands → `DropIndex`, `DropUnique` or `SetPrimaryKey { to: None }` of the old identity's index | fixed | (0, 1) before class 2. Dropped first, the old index leaves the table identifying no row until the identity is set | ✓ DEC-1444.1 |
| `CreateRole` → `Grant` to it | fixed | class 15 before 16 | ✓ |
| `CreateModule` or `AlterModule` → `Grant` on the routine | fixed | class 14 before 16. P: a rebuild's lost grants are restated after it | ✓ ADR-0010 §5 |
| `CreateModule` or `AlterModule` → `PublicExecution` on the routine | fixed | same class, same create rank and subject: the next statement, so an autocommit `--sql` script never leaves the routine executable by `PUBLIC` past its own `CREATE` | ✓ #687 |
| Structural/table changes, module creates/alters and `PublicExecution` → `CreatePolicy` or `SetRowSecurity` | fixed | shared `row_security::edges` setup phase, settled by the CLI schedule and resolver graph; bootstrap inserts finish before either kind | ✓ DEC-1172.2 |
| `DropTable` owning a policy → referenced `DropTable`, `DropColumn`, `AlterColumnType`, policy-changing table/column rename or routine removal | engine | exact `pg_policy`/`pg_depend` bindings, including relation-only references for table drops; catalog edges settle with structural, name-slot and routine constraints. Apply validates the saved order; an unchanged policy on a retained owner refuses unless the plan explicitly removes or replaces it | ✓ DEC-1172.1 |
| `CreateModule`, `AlterModule` or `PublicExecution` → `CreatePolicy` | fixed | shared setup edges; modules finish before policies at (14, 2) | ✓ DEC-1173.2 |
| `AddColumn` → `CreatePolicy` | fixed | class 8 before (14, 2), retained by shared setup edges | ✓ DEC-1173.2 |
| `DropPolicy` → `CreatePolicy` replacing the same owner UID and name | fixed | class 0 before (14, 2), retained by shared setup edges; full old/new payloads, no predicate analysis | ✓ DEC-1173.2 |
| `DropPolicy` or `CreatePolicy` → `SetRowSecurity` | fixed | shared setup phase: drops in class 0, creates at (14, 2), flags at (14, 3); both Created and Standing origins | ✓ DEC-1173.2 |
| Tightening → primary key or unique key over the column | fixed | class 9 before 13 | ✓ |
| Row writes → `SetDataMode` / `SetEnsureKeys` of their table | fixed | class 11 and 12 before 17 | ✓ |
| Bound module (SQL Server `WITH SCHEMABINDING`) → a column retype, nullability change, drop or rename it reads, the drop or rename of its table, an alter or drop of a module it reads | content, over-approximated | the differ writes a `DropModule` and a `CreateModule` (class 0 and the module creates), and the effects require the module `Absent` while the change runs; a bound module bound to one of those goes with it | ✓ DEC-2329.2 |
| Module → module that names it | content, over-approximated | `creation_order_with`, lexed names (DECISIONS 315); on SQL Server a schema-bound function caller also requires the callee's `Final` definition, so its in-place rewrite orders the pair in the effects. Releasing a baseline schema binding instead precedes the old callee's rewrite through `BeforeRewrite`, settled by the shared schedule. Connected function calls use catalog-collation comparisons; offline matching stays lexical | ✓ DEC-2192.1, DEC-2228.1, DEC-2221.1 |
| Function created or rebuilt → check, filtered index or set default calling it | content, over-approximated | `after_the_rebuilds`: a `Lexical` edge from the last function create, when its text names the function, settled | ✓ DEC-942.1, DEC-1364.1, DEC-1967.1 |
| Function created or rebuilt → `AlterColumnExpression` calling it | content, over-approximated | `after_the_rebuilds`, when its text names the function | ✓ DEC-1168.1, DEC-1364.1 |
| Function created or rebuilt → `AddColumn` whose default or generation expression calls it | content, over-approximated | `after_their_functions`: after the create its text names, and what may read the column, or a partition holding it, after it; a cycle is refused by name | ✓ DEC-1364.1 |
| `AddColumn` → a module created that reads it | content, over-approximated | class 8 before 14; reordered after a column that moves, when it names the column or its table | ✓ DEC-1364.1 |
| Function rebuilt → default a row of the plan takes | content | stays ahead of the rows | ⧗ #1030 |
| Function created → a new table's expression-bearing parts | content, over-approximated | `split_new_tables`, then `after_the_rebuilds`, when their text names the function | ✓ #1027, DEC-1364.1 |
| Function created → a new table's generated column calling it | content, over-approximated | shared creation parts keep the prefix before the function, then add the suffix in declaration order; a suffix partition key or a generation reading a later column instead uses SET EXPRESSION on connected PostgreSQL 17+, retaining the whole-table hold otherwise | ✓ DEC-1503.1 |
| Index created → a change whose text names it by an OID-alias literal | content, over-approximated | scratch only, where indexes share the namespace of tables: the table's own step, a unique constraint, a primary key or a part holds no expression, and the reader follows it (`42P01` otherwise) | ✓ DEC-2389.1 |
| Parent's default set → a partition's own default on that column | value | scratch only: the parts of the two defaults, and of every ancestor's | ✓ DEC-2389.1 |
| Module or generated expression → an index that holds an expression or a predicate | position | scratch only: the index follows every one, so each counts it among the names made resolvable after it | ✓ DEC-2389.1 |
| Type created → every change whose text names it, a domain over it included | content, over-approximated | scratch only: a column, routine or domain over an absent type is `42704`; the module is read through `module_creation_text` | ✓ DEC-2389.1, DEC-2407.1 |
| Module → module, table or index its text names | content, over-approximated | scratch only: read through the text the engine resolves at creation (`module_creation_text`): a PL/pgSQL body is a reference only where it declares a type, a `LANGUAGE sql` body, view, trigger and every header are | ✓ DEC-2389.2 |
| A string in a text → the object it names | content, over-approximated | PostgreSQL scratch retains literal names as reference guesses, including implicit OID-alias arguments such as `pg_relation_size('app.t')`; data matches cannot make a valid declaration unorderable, since cyclic guesses give way | ✓ DEC-2389.3 |
| Kinds of scratch edge | stated or guess | scratch only: an edge the engine needs by construction (the column chain, own parts, keys, replica identity, partition defaults, `depends_on:`, explicit module prerequisites by full identity) is stated; one that rests only on a name matched in a text (a table, module, type or index a text names, an expression index after modules) is a guess. Where steps wait on one another `settle` first drops the guesses inside the cycle that run against the plan's order and settles again, then the rest of them if it must, so the plan's order decides there; a guess reads expressions and user-defined type spellings, never a built-in one; a cycle of stated edges is the named refusal. PG scratch trials correct missed guesses while enforcing hard readiness; code-call spellings are also guesses. Stalls retain actual refusals; adding a hard cycle is no remedy. SQL Server scratch reads the same flag and trials only a first-statement 208, 4121 or 4513 | ✓ DEC-2389.4, DEC-2465.1, DEC-2143.9 |

### Something removed before what it blocks

**Rule:** a change that removes a dependent runs in a lower class than the
drop, rename, alteration or row delete it would block. Module drops (0) and
constraint, index and key drops (2) come before renames (1, 3), column and
table drops (5, 6), alterations (9) and row deletes (12), and so does a table
drop before the deletes of rows it referenced. The exceptions, listed here, are the pairs inside
one class and the dependents a class cannot see.

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| `DropPolicy` → `DropModule`, `DropColumn` or `AlterColumnType` | fixed | class 0 before every module-drop rank and before classes 5/9; shared teardown edges survive settlement, including drop-only plans | ✓ DEC-1173.2 |
| Dependent module → its table, column or retyped column | fixed | class 0 first. P: rebuilt around a retype from the catalog | ✓ DECISIONS 311; `to_rebuild` |
| Catalog dependents of a dropped or rebuilt module (S: ordinary DEFAULT and CHECK holders of a function the plan changes or drops, DEC-2563.14) | engine | `weave`, an expansion: added steps and `Catalog` edges, settled after each rewrite | ✓ DECISIONS 311, DEC-942.1, DEC-1958.2, DEC-2455.1 |
| `DropModule` → `DropModule` of a module it names | fixed | `drop_rank`, deepest first inside class 0, from the base's lexed names | ✓ DECISIONS 311, 315 |
| Generated column's release (expression change, column or table drop) → drop of the function it calls | engine | a `Catalog` edge from each release, and from the drops of dependent modules, to the drop | ✓ DEC-1168.1, DEC-1958.2 |
| An identity given up → its column's nullability relaxed | fixed | rank −3 before −1. Measured on 16 and 18, `DROP NOT NULL` on an identity column is refused ("is an identity column") | ✓ DEC-1889.1 |
| Function drop moved after its release ← a column its own body reads, dropped or retyped earlier | content | the drop stays after the release | ⧗ #1350 |
| Foreign key → the key it references | fixed | rank inside class 2 | ✓ |
| Constraint, index or key drop → `DropColumn`, `RenameColumn` (S) | fixed | class 2 before 3 and 5 | ✓ DECISIONS 474 |
| Inbound foreign key → `DropTable` | fixed | class 2 before 6 | ✓ |
| `DropForeignKey` or `DropTable` of a child → `DeleteRow` of its parent | refused | the two are not planned together | ✓ DEC-3439.1 |
| `DropTable` of a partition → `CreateTable` of a partition over its range | fixed | class 6 before 7; the new range's pre-flight count leaves the dropped partition's rows out | ✓ DEC-1171.1 |
| `DropTable` → `DetachPartition` claiming a name the dropped table's index or key holds | fixed | (6, 1) before (6, 2) | ✓ DEC-1544.1 |
| `DetachPartition` → `CreateTable` of a partition over its range | fixed | class 6 before 7; the new range's pre-flight count leaves the detached partition's rows out | ✓ DEC-1544.1 |
| `DropTable` or `DetachPartition` of the DEFAULT partition → `CreateTable` of a range partition beside it | fixed | class 6 before 7; the DEFAULT is gone, and the partition is a plain create | ✓ DEC-1547.1 |
| `RenameTable` of a parent → `CreateTable` of a partition beside its DEFAULT | fixed | class 1 before 7; the move names the parent as renamed, its pre-flight as stored | ✓ DEC-1547.1 |
| `CreateTable` of a partition beside a DEFAULT → the DEFAULT's own tightening: `SetPartitionNotNull` to NOT NULL, `AddCheck`, `AddUnique`, a unique `AddIndex` | fixed | the moved rows may be what the tightening refuses. `SetPartitionNotNull` at (9, 6), after the create at (7, 2) or (9, 5); the others are of class 13. A create beside a DEFAULT is never held behind a function: its own default is split into a `SetPartitionDefault` after it (`split_moving_defaults` in `dependents.rs`). Each one's pre-flight probe is unchecked: it would count rows the move takes | ✓ DEC-1547.1 |
| `DropTable` or `DetachPartition` of a partition → `AttachPartition` over its range | fixed | class 6 before 7; the new range's pre-flight count leaves the leaving partition's rows out | ✓ DEC-1545.1 |
| `DropTable` or `DetachPartition` of a partition, the DEFAULT among them → `AttachPartition` as the DEFAULT | fixed | class 6 before 7; the pre-flight counts neither a leaving partition's range nor a leaving DEFAULT | ✓ DEC-1639.1 |
| A table's own `DropIndex` or `DropCheck` → its `AttachPartition` | fixed | class 2 before 7; the engine takes either order, an own index or check staying the table's across the attach. Where the attach records a rehearsal, apply's comparison just before it counts the index, key and exclusion drops ahead of it, of either relation, as done | ✓ DEC-1545.1, DEC-1671.2 |
| `SetPrimaryKey { to: None }` → relaxing a key column's nullability | fixed | class 2 before 9 | ✓ DECISIONS 269 |
| Generated column → its input's drop | fixed | (5, 0); (2, 2) beside a rename | ✓ DEC-1168.1 |
| S: index, unique or check over a computed column → its drop, and its re-add around an expression change | fixed | dropped in class 2 before (2, 4), re-added in 13 (`recreate_retyped_dependents`) | ✓ DEC-1174.1 |
| S: computed column dropped, alone or with its table → drop of a function it calls | catalog (`sys.sql_expression_dependencies`), connected | the function's drop moves after the column's or the table's drop, and what it is schema-bound to after it (3729 otherwise) | ✓ DEC-1431.1 |
| S: that function drop → the drop of a table it is schema-bound to, when the rename search reorders the plan | catalog, connected | `object_order` keeps the pairs `computed_order::drop_precedence` gives: the table drop waits for the drop of the function schema-bound to it | ✓ DEC-1461.1, DEC-1680.1 |
| S: drop of a module schema-bound to a computed column → that column's drop → the drop of a column it reads | catalog, connected | the computed column's drop moves after the module's, and the drop of a column it reads after it; the rename search keeps both as pairs | ✓ DEC-1680.1 |
| S: standing or re-added computed column → rename, drop, retype or nullability change of a column it reads; alter or drop of a function it calls | fixed, over-approximated | refused by name (`may_name`), with a two-plan remedy; a computed column the plan drops or changes is out of the way at (2, 4) | ✓ DEC-1174.1 |
| S: key, index, check or foreign key over a column → its retype or recollation. P: a foreign key over a column or into it, when the retype leaves the types a key can join | fixed | dropped in class 2, re-added in 13 (`retype_dependents`) | ✓ #1175, DECISIONS 515, DEC-2359.1 |
| S: index key, `INCLUDE` column, filtered predicate or unique constraint over a column → tightening its nullability; filtered predicate → relaxing it | fixed | dropped in class 2, re-added in 13 (`nullability_dependents`), alone or inside a retype | ✓ DEC-1363.1 |
| P: generated column → retype or drop of its input | fixed | refused by name, with a two-plan remedy, unless the plan drops the generated column or changes its expression to one that does not name the input | ✓ DEC-1168.1 |
| P: expression change releasing an input → that input's retype or drop | engine, over-approximated | `release_generated_inputs` moves the retype or drop right after the release. The old reads are `pg_depend`'s; a new text naming the input keeps it refused (`may_read`) | ✓ DEC-1316.1 |
| P: a released input's drop ↔ a crossed `InsertRow` | effect and catalog | an omitted required input or disappearing default delays the insert and its transitive row/key consumers until after the release and drop. An insert consuming the old default stays before its drop; nullable inputs without a default and trigger timing retain their existing order | ✓ DEC-2174.1, DEC-2291.1, #2086 |
| P: retype → another generated column's expression change that starts reading it | engine, over-approximated | an edge in `release_generated_inputs`; with a drop instead, refused by name | ✓ DEC-1391.1 |
| Old default removed → retype → new default set | fixed | dependency ranks −2, −1, 0 inside class 9. S: the old default blocks the retype (5074). Both: a default written for the new type is invalid under the old one. A retype with a recorded conversion splits an unchanged default the same way, since the engine cannot cast it to the expression's result (DEC-2331.1) | ✓ (`a_default_written_for_the_new_type_is_set_after_the_type_is`) |
| Held default released → `AlterColumnType` → restoration | effect | `ReleaseGap` on the same `Default` key activates only for separate release/restoration operations. A parent's retype also meets its partitions' own defaults. No pair means no requirement or added order; a single in-place edit has no gap | ✓ DEC-1896.1 (`a_rebuilt_held_default_is_released_before_its_column_is_retyped`, `a_parent_retype_runs_in_each_rebuilt_partitions_default_gap`, `a_release_gap_has_effect_edges_and_independent_absence_replay`; negative: `a_retype_without_a_default_rebuild_keeps_the_ordinary_plan`) |
| `Revoke` on an object the plan drops | fixed | not emitted | ✓ |

### Values one change writes and a later one reads

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| Retype → probes of later keys, checks and deletes | value | the probe projects through the new type, or the probe is unchecked | ✓ DECISIONS 340, 410 |
| `AddColumn` backfill → probes | value | a literal is projected; an expression, identity or generated column is unchecked | ✓ DECISIONS 336, 339 |
| `DeleteRow` → `SetRowSecurity` | value | class 12 before (14, 3), retained by shared setup edges; row guards see the pre-change flags | ✓ DEC-1173.2 |
| Row writes → probes of keys, foreign keys and checks | value | the probe reads the rows after the plan's writes | ✓ DECISIONS 335 |
| Row writes setting a column, or deleting the rows that hold its NULLs → tightening it to NOT NULL | fixed, value | (12, 2), after the rows of its table; split from a retype; the probe reads the rows after the plan's writes | ✓ DEC-1367.1 |
| `AlterColumnExpression` → tightening, keys, checks, filtered indexes, deletes | value | the probe is unchecked; the order is tighten and keys after the recomputation | ✓ DEC-1168.1 |
| Default set → a row that takes it | value | the default goes first; it stays ahead of a rebuild | ✓ #1030 |
| Parent's default set → a partition's own default on that column | value | `order::parent_defaults`: expansion supplies a missing restoration; each follows the parent's final SET, and restorations of two partitions keep their base order | ✓ DEC-1581.1, DEC-1959.4 |
| Nullability relaxed → expression recomputing a NULL | value | rank −1 before 0 | ✓ DEC-1168.1 |
| Nullability tightened → an identity put on the column | fixed | rank +1 before +2. Measured on 16 and 18, the engine refuses an identity on a nullable column ("must be declared NOT NULL"). Where the plan inserts rows into the table, both stay in class 9 ahead of the inserts, the tightening folded into a retype; where it only updates or deletes them, both follow the deletes, at (12, 2) and (12, 3); where it deletes and inserts both, the table's inserts follow the identity at (12, 4), and another table's rows referencing it are refused (#1367) | ✓ DEC-1889.1 |
| Retype → a numbering source put on, or an owned sequence kept, on the column | fixed | rank −1 before +2: a sequence is created or moved `AS` the final type, and the column's values are read in it | ✓ DEC-1889.1 |
| A kept identity retuned → a retype that narrows its column | fixed | (9, 0) before (9, 1). Measured on 16 and 18, the engine moves an identity's sequence with its column and refuses the retype while a bound set for the wider type stands ("MAXVALUE (100000) is out of range for sequence data type smallint"); bounds declared for the narrower type fit the wider. A widening keeps the retype first | ✓ DEC-1921.1 |
| A plain default dropped → a numbering source put on the column | fixed | rank −2 before +2. Measured on 16 and 18, the engine refuses an identity on a column with a default ("already has a default value"), and a `serial`'s default would replace it unseen | ✓ DEC-1889.1 |
| A numbering source given up → a plain default set in its place | fixed | rank −3 before 0: the block that gives up an owned sequence drops its default, which would take the new one with it, and the new default may need the retype at −1 | ✓ DEC-1889.1 |
| An owned sequence given up or renamed → a created table or added column whose sequence takes its name | fixed | class 6 before 7 and 8: the name is free before `CREATE SEQUENCE` claims it. Neither the drop nor the rename needs a class-9 change first | ✓ DEC-1889.1 |
| A numbering source put on → rows the plan writes into its table | fixed | class 9 before 11: a row that leaves the column out takes the new source. A key it numbers takes no declared rows (ADR-0013 §2) | ✓ DEC-1889.1 |
| Expression recomputed → nullability tightened | value | rank 0 before +1; split from a retype | ✓ DEC-1168.1 |

### Rows among themselves

**Rule:** rows follow the foreign keys between their tables. A referenced
table's rows go in first and come out last. Deletes run after every insert
and update (SPEC §4.6).

| Pair | Kind | Order now | Verdict |
|---|---|---|---|
| Parent row → child row (insert, update) | fixed | data rank inside class 11 | ✓ |
| Child `DeleteRow` → parent `DeleteRow` | fixed | the data rank, negated inside class 12 | ✓ |
| Row update moving a reference away → `DeleteRow` of the old parent | fixed | class 11 before 12 | ✓ |
| `UpdateRow` or `DeleteRow` of a table with a foreign key to a partitioned parent → `DropTable` or `DetachPartition` of a partition of it | fixed | an edge from each, settled by `after_the_rows_that_leave`, where the drop passes only rows, other tables' column changes and drops; otherwise class 6 before 11, refused by the pre-flight. P: the pre-flight counts each referencing row as it will be when the detach runs | ✓ DEC-1553.1 |
| `InsertRow` or `UpdateRow` into a table a partitioned parent's foreign key references, or `AttachPartition` under that table → `AttachPartition` under the parent, which validates the key over the rows it brings | fixed | (11, 1), at the parent's data rank: with attaches in the plan, the data order covers their parents too (`supply_order`) | ✓ DEC-1545.1 |
| `AttachPartition` → `InsertRow` or `UpdateRow` into a table referencing its parent, and `AddForeignKey` into the parent | fixed | class 7 before 11 and 13; at (11, 1), the referencing table ranks after every table the parent references. P: the parent's rows counted with the attached table's | ✓ DEC-1545.1 |
| `InsertRow` or `UpdateRow` taking a value another row holds under a UNIQUE elsewhere → `DeleteRow` of that row | content | the write first (class 11 before 12): it is refused inside the transaction, loudly. Deleting first could cascade a moving child away silently | ✓ by design, SPEC §4.6 |

## Content-dependent pairs

Every content-dependent pair is the same question: does this expression or
body name that function or column? The planner never answers it from the
text's meaning (DECISIONS 174). It answers with **a lexical
over-approximation**: the text is read through the dialect's lexer, and every
name it could refer to is taken as an edge. An edge too many costs nothing but
a later position; one too few puts a change before what it needs. The answer
is conservative, so it can never be wrong in the dangerous direction.

- `creation_order_with` reads each module's definition this way (DECISIONS
  315).
- `after_the_rebuilds` reads a check's, an index's, a default's and a
  generation expression's text for the functions the plan creates or rebuilds
  (DEC-1364.1). Only an addition whose text names one moves after the last
  create (DEC-1967.1); the rest keep the differ's place. A new column whose
  expression names one follows that create, and what may read the column
  follows the column: a module naming it, or naming its table. Where the
  function itself may read the column, or a row the plan writes needs it,
  no order performs both, and the plan is refused by name with a two-plan
  remedy. Over-approximated in both directions, a refusal can name a cycle the
  engine would not have, almost always in a plan the earlier positional rule
  also left to fail (DEC-1364.1 names the exception).

- `names_a_later_relation` reads the same texts' literals for a relation the
  plan creates after them, which PostgreSQL resolves as the expression is
  created: `'app.ix'::regclass`. It does not move anything; the plan is refused
  with a two-plan remedy (DEC-1576.1).

What is left to the engine is recorded on #1350, each with a two-plan remedy:
- an expression change still calling a function the plan rebuilds;
- a function dropped after its release whose own body reads a column dropped
  or retyped earlier;
- a default a plan row takes calling a rebuilt function (#1030).

New tables use creation parts that preserve column order. A suffix partition
key, a generation reading a later column, or a transitively called module
naming the table or its types instead keeps the whole-table hold without a known
PostgreSQL 17+ capability. Consumers use the complete shape unless a reference
is proven to resolve only the relation name; the reverse regclass pair still
uses prefix edges. Creation risks require each receiving part before every row
write into that table identity (DEC-1503.4). Selection walks the same lexical
and declared module dependency edges as settlement (DEC-1503.5).
The exhaustive structural classification also puts partition creates and
attachments after their parent's complete columns. Attachments introduce
standing rows for risk derivation, as do writes through current partition
ancestors and DEFAULT moves (DEC-1503.6).

## Value flow

Each value-flow pair has its own guard today:
- a retype is projected through a cast (DECISIONS 340, 410);
- a literal backfill is projected (DECISIONS 339);
- planned row writes are read as the rows after the plan (DECISIONS 335);
- a recomputed generated column is reported unchecked (DEC-1168.1).

They all follow one rule: **a probe that reads a value an earlier change of the
plan rewrites either projects that change, or is reported unchecked.** No
probe judges the old value. What the per-guard form lacks is a single place that
names, for each change kind, which values it rewrites. A new kind that rewrites
values, such as a SQL Server computed column (#1174), has to remember every
probe that might read them. Folding the guards into one "values this plan
rewrites before position *i*" table in `pbps-pg::preflight` and its SQL Server
counterpart would make that table the one row a new kind adds.

## Findings

| Finding | Kind | Disposition |
|---|---|---|
| S: tightening a column an index or a unique constraint covers is refused at apply | fixed, wrong | fixed, DEC-1363.1 |
| Tightening runs before the reference rows that fill its NULLs, and its probe ignores them | fixed, wrong | fixed, DEC-1367.1 |
| Content-dependent corners of expression-bearing changes around function creates, rebuilds and drops | content | #1350; the lexical over-approximation above closes the new-column corner (DEC-1364.1) |
| Value-flow guards are per-probe, not one rule | value | recorded above; a refactor when a new value-rewriting kind arrives (#1174) |

Every other interacting pair is ordered correctly. Its evidence is the
decision or the issue named in its row.

## Keeping this current

- A new kind of `Change` goes into the enum of its family (`TableChange`,
  `ColumnChange`, ... DEC-2790.2) and adds a row to
  [the table](#what-each-change-requires), with its effects in
  `pbps_model::operation::effects` (an exhaustive match, so it does not compile
  without them) and in the table's last column. Its op also goes into the table
  of `change/wire.rs`, which `the_ops_are_the_kinds_of_the_family_enums` and the
  unknown-op pin of `tests/change_wire.rs` hold to the enums.
  `every_change_kind_has_a_row_in_the_ordering_audit` lists the kinds from the
  family enums and refuses one this file does not name, and
  `the_requires_table_states_the_effects_of_each_kind_it_names` refuses a last
  column the code disagrees with.
- A new database-global named object (today roles, types, search objects and
  extensions, `CatalogObject`) is classified by `Change::catalog_object` in
  `pbps_model::change`, which explicitly decides every outer family. Consumers
  that treat a catalog family alike use `Change::Role(_)`, `Change::Type(_)`,
  `Change::Search(_)` or `Change::Extension(_)`. Read every arm of the affected
  family when adding a kind, and name the members wherever the new kind differs
  (DEC-2447.5, DEC-2790.2). This includes patterns in `matches!` and `if let`:
  an outer family pattern there also accepts a future member.
- Every kind of change belongs to one family (`ChangeFamily`, DEC-2790.1), and
  its enum is the family's (DEC-2790.2); `Change::family` does not compile until
  a new family is listed. An arm such as `Change::Table(_)` decides for every
  member of that family, including a future one. When adding a kind, read every
  `Change::<Outer>(_)` arm of its family and name the members wherever one
  differs. Inner matches name the members and stay exhaustive.
- A kind that waits for another kind of its own class (a package for the
  packages it requires, DEC-2447.6) needs two things: the effect edge, and a
  rank in the differ's draft so that the draft does not contradict the effects.
  Without the rank the order shadow in debug builds refuses the plan, naming the
  edge.
- The wildcard-allowed functions are where a new kind defaults silently, and
  the compiler does not find them. Search for every function
  marked `#[allow(clippy::wildcard_enum_match_arm)]` whose body names a role or
  type variant, and decide each (the list for extensions is in DEC-2447.6).
- A new ordering rule states an effect on existing resources, or supplies a
  factual constraint to an existing order-owned route. Only a new obligation
  needs a typed expansion. Check scoped compatibility/search predicates and
  the existing base policy as well: effects are not a promise that these
  semantic review sites have vanished. Do not add a caller-owned reorder
  stage. Preserve completed-route authority and compiler-negative coverage
  when changing its boundary (DEC-1959.5, DEC-1959.6).
- A new interacting pair found in review goes into the matching table with its
  verdict. It is not fixed in isolation: decide whether it is fixed or
  content-dependent first.

The completed canonical result retains its planner's invariant type brand.
The sealed route-state/dialect pair permits re-scheduling only with that same
engine, including semantic fixture observation. Zero-SQL scope additions carry
the brand in a non-executable Continuing state until shared scheduling finishes;
scratch preparation also requires the input's original engine. These compile-time
restrictions add no pass, constraints, rank or runtime refusal.
`OrderedPlan<D>`, `AdmittedPlan<D>` and `SealedPlan<D>` implement only
`PlanView<D>`; `PlanDialect` fixes each real engine's input to its own view.
CLI dispatch preserves the concrete engine before certification, and
`LoweredPlan` retains that emitter's invariant brand. Semantic `dyn Dialect`
queries and test-only observations cannot erase or substitute this authority.
Singleton support is absent from ordinary and release builds (DEC-1959.5).

Bootstrap's prerequisite script guard is prepared from the engine's declared
schema/trust context with a certified lowered plan. Its immutable script keeps
that engine and the existing guard-before-DDL bytes; it adds no ordering stage
or executable operation. Bootstrap's per-statement prerequisite checks select
positions from the certified collection (DEC-1959.5, DEC-2181.1).

## Declared type pairs (DEC-1635.3)

| Pair | Decision | Mechanism |
|---|---|---|
| CreateType → CreateTable/AddColumn/AlterColumnType using it | final type must exist | class 7 (type subrank before tables) before 8/9; declared `Is(Type, Final)` effect |
| CreateType → CreateType domain over it | base first | domain-base depth rank within class 7, plus `Is(Type, Final)` |
| RenameType → typed column creation/retype and dependent type rename | final spelling first | class 1, domain-base depth rank and final type effect |
| Type creation/rename → defaults, checks, modules and grants naming it | final name first | classes 1/7 before defaults/checks/modules/grants (9/13/14/16) |
| DropTable/DropColumn/retype away → DropType | last column released first | classes 6/5/9 before 18; `Absent` table/column or final-column `Is` effects |
| DropModule/drop default/drop check → DropType | dependent gone first | classes 0/9/2 before 18 |
| DropModule → UpdateExtension | a module that uses a member the update may retire, gone first (a superset of what it retires, which is known only after the rehearsal) | class 0 before 7; `Absent(Module)` effect from the payload's `releases` |
| DropModule → SetExtensionSchema | a module that holds the name a member would take in the destination, gone first | class 0 before 7; `Absent(Module)` effect from the payload's `releases` |
| UpdateExtension → SetExtensionSchema | one package updated and moved in one plan: the update first | class 7 with one depth rank for both, ordered by the plan's own order (two writes of the package) |
| CreateExtension → UpdateExtension | the prerequisite the target version requires, created first | class 7, the `requires` depth rank, plus `Is(Extension, Final)` from the payload's `requires` |
| DropModule → DropExtension | a module that depends on the package, or hangs off it by `DEPENDS ON EXTENSION`, gone first | class 0 before 18; `Absent(Module)` effect from the payload's `releases` |
| DropExtension of a package that another dropped package requires → DropExtension of it | the requirer gone first | reverse prerequisite depth rank within class 18, plus `Absent(Extension)` from the payload's `requirers` |
| DropType of a domain → DropType of its base | dependent domain gone first | reverse baseline domain-base depth rank within class 18, plus `Absent(Type)` effect |
| Drop/rename a type, table or view → claim its Types name | old holder releases first | existing slot handover edges, including cross-kind class inversions |
| RenameType chains | free destination first | existing slot edges; cycles/swaps refuse by name in the differ |
| RenameSearch of a dictionary → a configuration that maps it (create or mapping alteration) | final spelling first | class 1 before 7; the rename rewrites `Is(Search, Final)`, which the configuration's `AddMapping` requires |
| RenameSearch → CreateSearch of the name it vacated | rename first, the engine refuses a taken name | class 1 before 7 and the slot handover (release of the old name, claim by the create) |
| RenameSearch chains in the recorded ids | free destination first | search rank within class 1 (`search_rename_depths`) and the slot edge; a cycle refuses by name in the differ |
| DropSearch of the target name → RenameSearch into it | the drop first (measured: the other order fails 42710) | slot edge across classes 18 and 1; no plan reaches it, since the resolver refuses the target as declared (`RenameTargetExists`) and the differ refuses the name as retired and declared again |
| RenameSearch and a search object of the other kind or a type with one name | none | separate namespaces; no edge |
| RenameType → AddEnumValue/RenameEnumValue | final type spelling first | class 1 before class 7; same uid resource |
| AddEnumValue/RenameEnumValue → typed tables, columns, defaults, checks, modules and dependent domains | labels/spellings first | class 7 type subrank before tables; existing final-type effects and two-write base order; later classes 8/9/13/14 |
| DropCheck → RenameEnumValue → updated defaults/AddCheck | ordinary fallback, never lexical forwarding; a proved retained CHECK instead carries its record update on the rename (DEC-2354.1) | classes 2 → 7 → 9/13; retention adds no sort class or reorder pass; target-bound closing verification precedes recording; defaults still alter, and fallback AddCheck still scans under ACCESS EXCLUSIVE |
| Label changes on one uid | approved intermediate order | rank by operation ordinal inside the existing type subrank; the existing resource-write edge preserves it |
| AddEnumValue → any same-plan evaluation of its new label | transactional use refused by name | plan-time refusal (DEC-1635.6), including enum arrays and domains; apply the label first, then the rest |
| Label changes → enum-rooted partition bounds | a bound naming a label the plan adds is refused; a rename carries the observed bound | plan-time refusal "apply the label first" (DEC-2346.1); no detach or attach, the engine renames the label inside the bound |
| Label changes → reference-data rows | a row naming a label the plan adds is refused; a rename carries the observed rows | plan-time refusal "apply the label first" (DEC-2346.2); the observed key and cells are carried through the plan's renames, so no `UpdateRow`, delete or insert restates a renamed label; row changes sort after the type changes (class 7) as before |
| RenameEnumValue → `EnumRebuild` `Create` | labels map by final name | class 7 type subrank, rebuild after the renames by operation ordinal |
| Check, foreign key, index drops → `Retype` → their restores | what names the column comes down and goes back | classes 2 → 9 → 13 by the dialect's rebuild policy (`enum_rebuild_dependents`) and the differ's `recreate_retyped_dependents`; partitions' own checks and indexes included |
| Default drop → `Retype` → `Swap` → default set | old default off, new type on, default written for the final type | class 9 ranks −2, −1, −1 (the swap after the retypes of its type by tiebreak), 0 |
| Module drops → `Retype` → `Swap` → module creates | views, bodies and triggers over a moved column rebuilt | classes 0 → 9 → 14, the catalog census plans them again with `diff_rebuilding`; `weave` orders their own dependents |
| `Swap` → anything naming the type | the type's own name again before text that names it | class 9 swap before classes 13 and 14 |
| `EnumRebuild` → a same-plan table, column or routine that uses the type | refused by name | plan-time refusal (DEC-1635.7); a domain created over a type the plan rebuilds is refused alike (DEC-1635.9); rebuild first, then add |
| Enum `Create` → a derived domain's `Create` → its `Retype`s | the replacement base first, then the domain over it, then the columns | domain-base depth within class 7; the domain's replacement stands over the base's replacement until the swaps (`Create.over`, `Swap.over`) |
| Every `Retype` → every `Swap`; a domain's `Swap` → its base's `Swap` | all columns moved before any old type is dropped; the dependent domain drops first | rebuild subject sort: retypes (class 9) then swaps by descending `Swap.depth`; `DROP DOMAIN` of the old base needs the old domain gone |
| Domain base or collation change → `Retype` with no `USING` | the engine's assignment cast converts; a root the shared value-change verdict refuses is reported by name (#2331) | `ValueChange::Cast`; over a rebuilt enum `Relabel` (`::text::<tmp>`, arrays `::text[]::<tmp>[]`) |
| RenameType → `AlterDomain` | final type spelling first | class 1 before 2 and 13; the alteration names the type by its final spelling (DEC-1635.8) |
| `AlterDomain` Loosen → inserts and column adds that need the check or NOT NULL gone or the default in force | loosen first | class 2 before 8, 9, 11; no effect edge, since a loosening writes no instance of the type |
| Row writes, column adds and retypes of columns the domain types → `AlterDomain` Tighten | the rows the new check or NOT NULL validates are written first | classes 8, 9, 11, 12 before 13; the validation scans the tables under a lock held to commit |
| `RenameEnumValue` → `AlterDomain` Loosen that sets a default naming the final label | the label's final spelling first | class 7 by rank after every label change; a default naming a label the plan adds is refused by the same-plan new-label check (slice 3a), as are the checks Tighten adds (DEC-1635.8) |
| `AlterDomain` Tighten → the apply's vet → its validation | bound code read before it runs | one statement; the executor runs the validation after the vet in the same transaction (DEC-1635.8) |
| `AlterDomain` Tighten with an array or composite of the domain a column | refused by name | plan-time census, again inside the apply before the first statement (DEC-1635.8) |
| Independent type operations and all remaining pairs | no dependency | stable class/rank key; no extra pass |

The shadow verifier uses the same type resources, final-incarnation requirements,
slot claims and releases; pending Types handovers join the existing
`after_the_rebuilds` slot settlement, which also carries their dependents.
The final check also replays the readable Types claims and releases in every build.

## Demanded portable creation facets

Typed library annotations can select portable table creation boundaries through
`Dialect::creation_parts` (DEC-2469.4). The shared identity wrapper remains above
that hook. Existing recipes and typed Changes preserve column order and legal
engine groups; the current settlement projects the resulting hard edges. A
placeholder column supplies existence only until its final generation installer.
Empty demand retains the prior expansion bytes. The production differ builds
the annotation contract only when some reference is not module to module
(DEC-2469.6) and defers a computed-call class-order refusal until `schedule`
has settled the order, so it can only yield to a completed hard order.
Connected SQL Server calls still require catalog-collation capability checks.

A demanded ordinary-column suffix is resolved by the engine creation recipe,
using the same deferred input closure as its complete-shape and forward-read
checks (DEC-2469.4). Portable exposure consumes that resolved selection and the engine's required-inline CREATE group. Its local prerequisite closure and the extraction/ordering input query are shared: retaining a versioned primary key also retains its named inputs, while an independent key is not moved merely because a column suffix moves. Identity NOT NULL follows its whole column installation. A group that cannot precede its own provider yields the existing refusal with the engine requirement as context. On
PostgreSQL a generated expression that loses an input receives the existing
placeholder/SET EXPRESSION recipe; an unavailable capability is a named refusal.
Whole-row and partition shape requirements keep their indivisible group. SQL
Server resolves ordinary and computed suffixes together in its model order.

Extracted prefix facets require their named columns and the inputs found by the
engine recipe's existing may-read scan, rather than every physical suffix part.
A placeholder supplies column existence independently of its final generation.
Whole-row reads retain the complete frontier; foreign keys
require their local and referenced columns, and replica identity requires its
key or index. Physical appends still preserve declaration order. This refinement
uses the transient extended annotation contract; an empty demand retains the
legacy constraints and proof bytes (DEC-2469.4).

The shared UID/first-write analysis also describes whether column DDL has any
row values to write. Before an empty root table's first write, ADD COLUMN and
SET EXPRESSION retain their object/input effects without advertising a value
rewrite. Standing tables, partition moves and post-write DDL keep those effects.
