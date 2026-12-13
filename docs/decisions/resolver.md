# The resolver

Engine-assisted planning: resolver profiles, container admission, process and
socket observation. Part of the [decision record](../DECISIONS.md), which says
how to add an entry here.

<a id="decision-490"></a>

490. **Engine-assisted planning is optional infrastructure, but required
     evidence cannot be waived (accepted design; not implemented).**
     [SPEC §9.3.2–9.3.3](../SPEC.md#932-engine-assisted-planning-postgresql-planning-and-apply-delivered)
     and [ADR-0016](../ADR-0016-engine-assisted-planning.md) keep offline previews
     and the existing `--dev` rehearsal distinct from a future target-aware
     `--resolve-with` path. Typed/catalog facts retain a lightweight path;
     uncertain covered binding questions require an isolated engine before an
     applyable artifact can be produced. Conservative extra resolver requests
     are accepted instead of growing a SQL-semantic parser or treating every
     candidate as a proven reason to rebuild.

     Current bindings come from the target; desired bindings come from compiling
     the desired namespace with its relevant external prerequisites. Old-YAML
     bootstrap is not the current baseline, CREATE success is not complete
     dependency proof, and empty catalogs are not proof of no dependencies.
     Binding-derived edges order typed changes across object kinds: teardown
     precedes removal of old inputs and desired inputs precede dependent rebuilds,
     including routine-driven default/CHECK/index changes. Combine existing
     structural/data/authorization constraints, refuse unsupported cycles before
     publication, and seal the final order without hidden SQL. Apply and emitters
     preserve that order; no runtime dependency choice or ordinary-plan reorder
     is introduced.
     Runtime/dynamic SQL retains its existing limits. All scratch DDL stays
     outside the target instance/cluster, including when another database or
     connection alias is supplied. Prove separation before scratch DDL or source
     transfer with qualified read-only identity/provisioning evidence; unknown
     identity refuses and reconnects/failovers requalify. No production rows or
     target authentication material are copied.

     DDL can execute expressions or extension code, so every resolver workload
     also needs qualified execution containment before declaration transfer or
     compilation. Deny outbound/external side effects and host-resource access
     outside the run, with controls enforced outside SQL privileges and bounded
     resources/lifetime. Trusted image acquisition is separate. Unknown controls
     refuse; violations abort without evidence, stubs or broader-access retries.
     This qualifies the planned resolver lifecycle, not a new sandbox service.

     Environment discovery, trusted candidate suggestions and actual
     compatibility checks cover both PostgreSQL and SQL Server first. A Docker
     tag is a candidate, not verified compatibility; acquisition is explicit,
     lazy, policy-bound and usable with local images/internal registries.
     Reported versions are not executable identity: qualify actual engine and
     relevant loaded/required native-library provenance and content on both
     sides. Only matching content or a measured, versioned mapping of identified
     builds establishes compatibility; unknown provenance or same-version local
     patches cannot pass by catalog equality. Seal these prerequisites and
     validate them through capture, reconnect, scratch stability and apply;
     qualified read-only deployment evidence introduces no target agent, host
     scan, binary copying or new attestation service.
     Qualification belongs to the actual backend/session: reconnects, failovers
     and replacements recheck full compatibility, effective settings and safety
     controls before proceeding, not only instance separation. Discard partial
     evidence and restart complete compilation in fresh scratch resources even
     when the replacement qualifies; do not mix results across sessions.
     Same-connection qualification also needs stable analysis inputs throughout
     compilation: enforce exclusivity or detect all relevant intervening
     mutations, including change-and-restore, and discard an invalidated run.
     Initial/final equality alone is not evidence of stability; these protections
     apply to scratch, not a new production lock or coordination service.
     Compile under a reproduced, qualified deployment authorization context,
     not the setup administrator's or introspection login's privileges. Pin and
     recheck relevant roles, ownership and effective grants/path visibility,
     including the actual apply context, without copying authentication material
     or introducing target privilege management.
     PostgreSQL binding resolution lands first; SQL Server follows its own
     design and live tests, sharing infrastructure but not binding semantics.

     Saved evidence joins the checksum and includes relevant target candidate
     sets, environment prerequisites and expected bindings. The versioned input
     manifest fingerprints every required external resolution property, including
     casts, types, operators and extensions, with complete membership/absence
     predicates. Identity-only or routine/view-source-only checks are insufficient;
     an unchanged old binding cannot waive a changed premise for not rebuilding.
     Retained external definitions stay private and ephemeral for reconstruction;
     only logical identities and versioned canonical fingerprints enter saved
     evidence.
     These fingerprints can verify guesses of confidential literals; no plaintext
     is not a secret-free promise. Plans carrying external-input fingerprints
     require a validated confidential classification and protected publication
     to authorized recipients, with no verifiers in ordinary diagnostics or
     public derivative checksums. Unknown/public handling refuses; this does
     not introduce an approval service or key-management system.
     The same classification covers the existing SHA-256 approval/audit value:
     qualify literal display, command/CI/process-argument paths and ledger,
     snapshot and history readers before enabling these resolver artifacts.
     Ordinary output omits the verifier; protected invocation still supplies
     the human-approved `--checksum`. Unknown or overly broad access refuses,
     without silently changing grants or replacing the approval mechanism.
     Pre-feature timeline readers can expose the checksum despite an unsupported
     state version. #594 separately owns the ledger/legacy-access design and
     compatibility tests; its acceptance, implementation and passing tests are
     mandatory before confidential resolver publication/apply/recording is
     enabled. Version metadata or new-client redaction cannot waive that gate.
     *Since DEC-952.1 (#952) the fingerprints are keyed per environment, so no
     verifier is recorded and this gate, with #594's ledger design, is gone.*
     This decision selects no physical ledger migration or credential transition
     and preserves ordinary-plan behavior and explicit SHA-256 approval.
     Before source transfer, qualify and enforce engine/platform controls over
     server logging, intermediaries, container capture/forwarding and disposable
     source-bearing storage. Every resolver control/evidence exchange, including
     managed-only analysis and target rechecks, requires authenticated integrity
     and peer validation; private inputs additionally need confidentiality.
     Initial remote profiles use authenticated encryption throughout; localhost
     or unverified TLS is not proof. Private-source logging remains conditional.
     Unknown controls refuse reconstruction; client
     redaction and database deletion are not proof of no retained copies. Do not
     disable pre-existing audit policies. ADR-0016 defines the trusted-runtime
     boundary and required negative tests for both isolation and source handling.
     Publication/apply re-read and fingerprint every required input's properties
     and recheck membership/absence without exporting private source or properties
     through artifacts or diagnostics. Recheck before
     artifact publication and under the deployment lock before apply; changed
     premises require replanning and approval. Each capture must itself be
     coherent; repeated mixed-time reads are not evidence. PostgreSQL inherits
     the owned/caller-owned read boundaries of 250 and 423, with non-snapshot
     inputs handled explicitly. Initial result verification is transactional:
     the closing coherent capture checks both bindings and the complete input
     manifest against sealed post-apply expectations, including approved typed
     changes, before commit/success. A retained old binding cannot waive changed
     prerequisites visible at that boundary; failed checks roll back, without
     promising to prevent later external writes. Apply never starts a
     resolver or changes the approved migration. Preview-only rehearsal, human
     intent, risk gates and the single-deployer limits remain intact; arbitrary
     image synthesis, snapshot-derived deployable plans and resolver-backed
     staged apply are deferred. Existing rebind protections remain until tested
     replacements land. No runtime format changes are made by this decision.

*Superseded in part by [DEC-952.1](ledger.md#dec-952-1),
[DEC-1515.1](#dec-1515-1), [DEC-1528.1](#dec-1528-1) and
[DEC-1636.1](#dec-1636-1): fingerprints are keyed, planning without a resolver
remains the default, and measured containment, executable identity and verified
channels have been removed. PostgreSQL resolver planning and apply have shipped.*

<a id="decision-492"></a>

492. **Ship advisory resolver discovery before qualification, without a
     verified state.** The first bounded child of #595 (#597) adds catalog-only
     environment observations and official image-family suggestions to `doctor`
     on both engines. A separate `pbps-db::resolver::Discovery` report holds
     these connected answers; engine crates own its SQL and candidate rules,
     and CLI dispatch/reporting follows the existing seam. Serialization and
     JSON Schema dependencies describe that shared report without duplicating
     DTOs in CLI or moving transport/engine SQL into the domain model.
     `DiscoveryCompatibility` can only express `Unverified`; these observations
     cannot authorize resolver compilation or enter saved-plan evidence.
     Discovery labels session settings as the introspection connection's, not
     the future deployment context, and names the missing analysis-specific
     build, authorization, compatibility, transport, isolation, containment and
     stability qualification. The initial inventory is not a coherent evidence
     capture or full prerequisite manifest (ADR-0016 decisions 4–5).

     SQL NULL is `NotReported`, distinct from both an observed empty string and
     an unknown qualification with its reason: metadata visibility and product
     support can also produce NULL, so it cannot prove absence or compatibility.
     An actual failed query stays unanswerable; missing optional qualification
     stays advisory to ordinary readiness (SPEC §9.8 and §9.3.3). PostgreSQL
     locale fields span the PostgreSQL 16/18 catalog spellings. SQL Server
     suggestions require an explicitly known boxed product family and release;
     hosted or unknown products do not borrow boxed version numbers. No image
     tag certifies build, platform or target edition equivalence. Nothing is
     provisioned or probed with DDL, and no source, fingerprints or credentials
     are collected. The envelope gains optional fields; published schema set
     11 archives that addition while envelope wire version 1 stays compatible.

<a id="decision-494"></a>

494. **Select a named resolver policy without acquiring or certifying it.**
     #606 advances ADR-0016's shared environment stage after #597. Configuration
     names trusted Docker/server profiles; an internally tagged enum prevents
     ambiguous mixed backends. CLI > environment > project precedence returns
     pure configuration data. Server credentials remain environment-variable
     references, and Docker pull policy defaults to `never`; `if_missing` is
     explicit acquisition authorization for that configured source. Neither a
     source selection nor a discovered candidate proves qualification.

     The CLI accepts profile names instead of inline credentials or arbitrary
     image arguments. Connected summaries expose the selected profile/policy
     as `not_acquired`; selection is not persisted as saved-plan evidence and
     does not waive existing planning protections. The sole status variant
     cannot report success from infrastructure that has not been implemented.
     Acquiring, admitting and qualifying a real runtime belongs to #607–#611;
     binding-backed planning follows later in #595's ordered child issues.
     Offline/check/explain and doctor do not resolve defaults or read scratch
     credentials. An unknown selected profile is an actionable finding before
     target access/output; contradictory explicit workflow flags keep the
     existing flag-error convention. Schema set 12 archives the new config and
     optional summary data without changing the envelope wire version or any
     saved-plan format.

<a id="decision-497"></a>

497. **Docker resolver admission holds native runtime capabilities across a
    source-free bootstrap gate.** Image acquisition is policy-bound and records
    actual immutable content and platform, but grants no compatibility or source
    permission. A protected local Unix socket and its live root-installed Docker
    peer authenticate provisioning. The initial `linux-amd64-v1` profile requires
    the target observer and daemon on the same native Linux kernel; an arbitrary
    root-owned proxy, remote endpoint or unreadable kernel premise is refused.

    Reserve only a root deadline and an unprivileged fixed waiter. Before engine
    initialization, independently bind the target's verified TLS connection to
    its actual engine service/socket owners, reject shared runtime namespaces,
    and measure effective cgroup and visible mount controls. Retain those handles
    through the bootstrap transition. Engine-owned readiness precedes the sole
    private protocol connection; a failed handshake discards the entire run.
    A fixed forwarder in separate PID/mount namespaces owns that connection.
    The workload has no outbound network, executable writable storage, runtime
    socket or access to the forwarder's descriptors. Denying `connect` alone is
    insufficient: measured TCP Fast Open requires flag restrictions on the send
    syscalls too. Unset image environment keys before execution and disable
    inherited healthchecks rather than trusting image metadata as isolation.

    Recheck live process, namespace, mount, cgroup, backend and socket handles
    around continuity reads. Cancellation removes the whole session capability
    before awaiting I/O, so a later matching fingerprint cannot revive it.
    Cleanup is supervised independently of the requester and may reconnect only
    to remove the exact owned resource; it cannot resume analysis. A root timer
    bounds descendants even after client loss. Native target revalidation needs
    no Docker binary, database write probe or installed production agent.

    The CLI owns provisioning and runtime lifecycle; `pbps-db` supplies a bounded
    byte-stream protocol connection without claiming transport qualification.
    Instance SQL remains in the engine crates. No serializable admission flag,
    plan-format change, binding operation or `--dev` certification is added.
    Build/context compatibility and source-handling gates remain later #595
    steps. See [the runtime boundary and measured fixtures](../RESOLVER-RUNTIME.md)
    for supported premises and the distinction between component fixtures and
    complete admission on a disposable native Linux runner.

*Superseded by [DEC-1636.1](#dec-1636-1): measured Docker admission,
native runtime capabilities and private channels have been removed.*

<a id="decision-498"></a>

498. **Authenticate socket-activated Docker through its accepted Unix peer,
    not the listener creator's credentials.** Linux `SO_PEERCRED` preserves
    the creator of a listener inherited by `dockerd -H fd://`, so requiring
    that PID to be dockerd rejects the standard systemd installation. A
    protected `/run/docker.pid` supplies the candidate only when the listener
    creator is native PID 1 running root-installed systemd. Root process and
    executable checks still apply. One exact `NETLINK_SOCK_DIAG` query binds
    the client inode and kernel cookie to the accepted peer inode; dockerd
    must hold that peer descriptor. Hold and recheck the process/socket binding
    across API requests and attach traffic. Never accept arbitrary root
    proxies, trust Docker response metadata as peer proof, dump every host
    socket or reconnect to recover admission. The existing Rustix dependency
    supplies safe Linux socket calls without project-local unsafe code.
    An inherited-listener fixture measures the creator/acceptor distinction
    and rejects unrelated owners, cookie substitution and lost continuity.

*Superseded by [DEC-1636.1](#dec-1636-1): Docker peer and socket observation
have been removed with the measured profiles.*

<a id="decision-514"></a>

514. **A supplied scratch server is a known container layout reached through
    the Docker profile's forwarder, not an arbitrary runtime proved contained
    from outside.** An earlier shape of #609 admitted whatever container an
    operator had assembled and set out to prove, from `/proc`, that nothing in
    it could reach the target or be reached by anyone else. Forty-nine review
    findings later that proof was still open, and each finding was real: a
    bind under an allowed prefix, a tmpfs whose root proves nothing, a mount
    stacked on a safe one, a task in no top-level listing, a socket carried in
    from another namespace, a relay forgotten by one check in three. The
    tables of a container someone else built can be arranged in any number of
    ways, so the question has no bottom, and five of its holes were being
    recorded as limits rather than closed. What was being verified was, in
    practice, the Docker profile's own container started by the operator
    instead of by pbps — so the profile now says exactly that. The operator
    names a container under a Docker-API runtime pbps can reach as root;
    admission reads the daemon's record (no privilege, no network, read-only
    root, tmpfs mounts only, bounds present), pins its id, init, start time
    and image, decides target separation on the actual processes before
    anything else, and measures the kernel against the rows the profile names:
    every mount must be one of them, every task at the profile's identity and
    privileges inside the init's cgroup, only loopback in the network
    namespace, and nothing sharing its namespaces that is not in its PID
    namespace except this run's own forwarders. Equality with a layout is
    decidable where containment of an arbitrary one is not, and Docker's and
    Podman's layouts were measured and pinned. The engine is reached as the
    Docker profile reaches its own: a run-owned forwarder from the container's
    image into its network namespace, one TCP session, bound to the one
    established pair the forwarder's processes hold and exactly one engine
    process serves. Because that namespace has no route out, the kernel's
    census of it is complete for what reaches the engine, which the earlier
    shape's Unix-socket channel could never be (its accepted end lived in the
    caller's tables); the engine's session list and cumulative counter remain
    the second signal, since a session that opened and closed between reads
    leaves no row. The cleanup capability is data, not a handle — the
    credentials, the daemon path and the pinned container — so no failure of
    the analysis can drop it; a cancelled await drops only the session it was
    on, and cleanup opens a fresh one. The operator gives up nothing that a
    scratch server needs: storage is a tmpfs bounded by the container's memory,
    and the container stays warm across runs.

*Superseded by [DEC-1636.1](#dec-1636-1): measured supplied-server admission
and its private forwarder have been removed.*

<a id="decision-520"></a>

520. **The analysis scope is qualified by comparing measured facts, reproducing
     the deployer, and reading loaded executable content — not by trusting
     versions (issue #610, ADR-0016 cases 5, 14, 16, 21, 23).**

     A resolver run compiles only in a scratch environment measured equivalent
     to the target's, as its own deployer would see it. `pg-analysis-scope-v1`
     compares patch-level version, encoding, the provider's *actual* collation
     version, every installable extension and its native libraries, the
     effective settings the dialect does not pin, and the deployer's effective
     visibility — all as three verdicts, where `Unknown` (a fact a side could
     not read) refuses like a provisioning failure and never reads as a match.
     A version string or an image tag is not an input to the rule, so neither
     can pass a check.

     Executable identity is content, not version: the engine image is hashed
     through the held `/proc/<pid>/exe`, a loaded library through
     `/proc/<pid>/map_files` (root, which the inspector has), and a required
     but unloaded library as a disk candidate resolved the way the loader
     would; a library replaced under a running process is caught by inode
     identity between `maps` and the path, never by device number, which
     overlayfs reports from different filesystems.

     The deployer is the planning connection's `current_user`, never the
     scratch administrator. Its authorization is reproduced on scratch with
     run-local roles named `pbps_role_<n>_<token>` — renamed freely because the
     emitter's write path cannot contain `"$user"`, so identity is carried by
     a role map, not the name — created NOLOGIN with the measured attributes
     and memberships, reachable only under an explicit `SET ROLE`. Compilation
     as the setup administrator fails the negative control. The reproduction is
     verified by re-reading it as the mapped deployer; anything unreproduced is
     a mismatch, and the plan's own preceding grants run on scratch as that
     deployer, so a grant it could not make on the target does not take there
     either. The target's facts and authorization are read in one catalog
     snapshot, so the sealed scope never holds half of a change committed
     between them. The scope is sealed to the target and scratch connections,
     so a reopened session cannot inherit it, and requalified on every check so
     an in-place change invalidates the run. SQL Server is the twin step, 521.

     *Amended (#1997) by [DEC-1634.1](types-and-probes.md#dec-1634-1):
     `xmloption` left the compared settings when it became a pin, which the
     rule's own definition already required ("the effective settings the
     dialect does not pin") and the list did not follow. Measured on 16.15 and
     18.6 with a target whose `xmloption` was `document`, as a database
     default and as a server-level value, a valid plan was refused twice
     over. A server-level value was a `setting:xmloption` mismatch against a
     scratch on `content`, the scratch being given copies of the database and
     role defaults but not that. And a database default, which the scratch is
     given, was refused at the capture: the capture sets `xmloption` for its
     own transaction (`catalog::capture_path`), so the setting read as
     `content` inside the read and as the database's value after it, which the
     capture takes for a session input that changed. Nothing the resolver
     reproduces runs under the target's value — the compile runs under
     `session_pins` and the captures under `capture_path`, both `content` —
     so it is neither compared nor replayed, and the pin is not repeated in
     the capture session. The list is checked against the dialect's pins and
     the capture's, so a setting pinned later cannot stay in it.*

     *Amended (#2012) by [DEC-2012.1](#dec-2012-1): the rule's identifier moves
     whenever the set of facts it compares does, and a reader accepts only
     the identifiers it lists. Its PostgreSQL identifier is now
     `pg-reported-scope-v2`.*

     *Amended (#3437) by [DEC-3437.1](#dec-3437-1): versions are compared by
     major alone, and the provider's actual collation version and the preload
     settings are named limitations, not compared facts. Its PostgreSQL
     identifier is now `pg-reported-scope-v3`.*

*Superseded in part by [DEC-1528.1](#dec-1528-1) and
[DEC-1636.1](#dec-1636-1): compatibility still compares reported catalog
facts and the deployment context, but executable and library identity and
process-bound qualification have been removed.*

<a id="decision-521"></a>

521. **SQL Server's analysis scope is qualified by the engine's own answers:
     a family gate, an edition limitation, mapped packages as the engine, and
     grants run only after the reproduction is verified (issue #611, ADR-0016
     cases 5, 14, 16, 21, 23).**

     The twin of 520, under its own versioned rules `mssql-analysis-scope-v1`
     and `mssql-auth-v1`, measured on SQL Server 2025 (17.0) for Linux. Four
     things are not PostgreSQL's and are decided here.

     *The product family is a premise, the edition a limitation.* Azure SQL
     Database, Managed Instance, Synapse and Edge report version numbers of
     their own that name no boxed build, so an `EngineEdition` outside 2–4 is
     unknown on either side and the comparison stops there; nothing maps a
     hosted version to an image by guess. Inside the boxed family an edition
     difference is not a binding difference — a Developer scratch resolves
     names exactly as an Express target does, measured on two real instances of
     one build — but it is a capability difference. It verifies with a named
     limitation: the target's own edition and capability checks stay the
     authority, and a statement the scratch accepts proves nothing about them.

     *The engine is its mapped packages.* SQL Server for Linux runs its Windows
     binaries out of `.sfp` packages the platform layer maps into the process
     (measured: `sqlservr.sfp`, `system.common.sfp` and others, thousands of
     ranges), so `/proc/<pid>/exe` is only the loader. The engine router names
     `.sfp` as engine code and the packages are hashed like any loaded library;
     without that, two builds with one loader would be the same engine.

     *Effective answers are the engine's.* The context is read as the deployer:
     `fn_my_permissions` for the database and each in-scope schema,
     `IS_ROLEMEMBER` for its roles. DENY, role nesting, ownership and the fixed
     roles are the engine's to combine; a second implementation would be a
     second thing to keep right. The grant rows it can see are what the
     reproduction replays, under their own grantors (`AS`). What it cannot see
     is why a grantor could grant: a session is shown only the rows that
     concern it. It need not be shown. Measured, a grant made through
     `CONTROL`, `db_owner` or `db_securityadmin` records the securable's owner,
     a database-level grant option cannot grant on a schema, and taking a
     grant option back cascades; so a row naming any other grantor proves that
     grantor holds that permission with the grant option on that securable,
     and the replay gives the mapped grantor exactly that when no visible row
     does. `verify` still reads the result as the deployer. The engine's
     built-in principals — `dbo`, `public`, the fixed `db_` roles — keep their
     identity, as predefined roles do in 520: a clone of `db_ddladmin` would
     carry none of what membership grants. The session's language is the
     login's default, which decides the date format and the first day of the
     week a literal is read under, so the run login is given the deployer's.

     *The plan's grants run after verification, not before.* PostgreSQL records
     a grant under a grantor the engine chooses, so 520 projects the grants
     onto the context and verifies against the projection — and the projection
     was where most of #688's findings lived. SQL Server refuses a grant the
     deployer cannot make outright (error 15151, measured), so the reproduction
     is verified against the target as read and only then does the engine run
     the grants as the reproduced deployer. Nothing predicts a grantor. The
     sealed fingerprint is the context as read together with the grants, and a
     later check compares the scratch side with what was sealed once the scope
     settled, since a scratch that ran the grants no longer equals the target.

     The lifecycle is shared. Every engine-specific step routes through
     `pbps-cli`'s `resolver::scope`, so the run lifecycle and the target
     binding name no engine and a third engine is a compile error in each
     function there rather than a branch someone forgot (#714). SQL Server's
     catalog views are not a snapshot under any isolation level, so its target
     read is bracketed — read twice, and the two must agree — where 520 uses one
     transaction. Qualification is not a binding adapter; SQL Server's stays
     unimplemented (#619, #620).

*Superseded in part by [DEC-1636.1](#dec-1636-1): SQL Server's executable
step and process-bound lifecycle have been removed; the catalog comparison
remains as `mssql-reported-scope-v1`.*

<a id="decision-522"></a>

522. **A process walk passes over a child that is *over*, and refuses
     anything still alive.** `process_scope` reads a node's `children`, opens
     each pid and reads its `stat`, and refused the whole walk when that
     `stat` named a different parent. Two very different things look like
     that, and refusing both made a valid deployment intermittently refused:
     `socket_owners` walks this for every `SocketOwnerLease::check`, so the
     operator was told "the target this run was aimed at changed" about a
     target that had not moved (#674, three occurrences, both engines).

     **Measured**, walking a shell that spawns and reaps two children in a
     loop: 785,426 walks produced 1,055 refusals, every one at this branch.
     Classified over 1,155,160 walks, 2,769 of 2,771 occurrences were a
     process in state `X` or `Z` — the child caught mid-exit, its `stat`
     already reparented to the reaper while `/proc/<pid>` still answers.

     A process that is over is the one case that can be passed over without
     asking anything else: it holds no descriptor, runs no code and owns no
     socket, so no caller of this walk has a question it could answer. What
     decides that is `exited_stat`, which this file already had, and not a
     state test written at the branch — the count matters as much as the
     state, because a dead leader can retain live threads and a surviving
     thread can hold the socket or have descendants of its own. A second,
     weaker answer to one question was the first shape of this and review
     caught it.

     **`exited_stat` accepts a thread count of none, which it used to refuse.**
     `aa7315d2` wrote it to admit "a dead leader with no surviving threads"
     and then refused `num_threads` 0, and its test pinned the refusal.
     Measured here, that is precisely what a child caught mid-exit reports: a
     complete fifty-field `stat`, state `X` or `Z`, `num_threads` **0**, 1,409
     times. The guard was refusing the case the function set out to admit, one
     value further on, and with it in place this walk still refused every
     dying child — 234 refusals per 197,000 walks with the branch otherwise
     correct. A count that cannot be read is still an error, because that is a
     reading nobody made; a count of none is a reading.

     **Anything still alive refuses, as it did before.** The first shape of
     this fix skipped a pid the parent no longer listed, which is not proof of
     exit: a live descendant reparented to a subreaper leaves its old parent's
     list while remaining in the scope, and passing it over would hand
     `PrivateChannelLease::check` and `check_kernel_parts` an incomplete scan
     that reads as a complete one. Review caught that, and the answer is that
     absence from a list is not an exit — the same distinction 519 is about,
     one question further on.

     Measured after the fix: 1 or 2 refusals per 200,000 walks against 267
     before it. The residual is a pid **reused** between the two reads by a
     process outside the tree, which cannot be told from a reparent without
     comparing the opened process's `starttime` against the moment the list
     was read. Refusing is the fail-closed answer to that ambiguity and stays;
     closing it needs a clock-tick conversion behind a `rustix` feature this
     workspace does not enable, which is #729 rather than a line here. A
     passed-over node's live descendants can still leave the result silently,
     through this branch and through the two `process_gone` branches that
     reach it four times more often, which is #730.

     **The second window is the table, not the tree.** With the reads named,
     CI named one: `peer-server-absent`, the engine's established row missing
     from `/proc/self/net/tcp`. Iterating that file is a `seq_file` walk over
     hash buckets and not a snapshot, so a row can be repeated as well as
     dropped. Measured against a loopback pair held open while four threads
     churned 7.3 million connections: **1,413 of 43,311 reads returned the
     same pair twice, every one carrying the same inode**, and two different
     inodes for one four-tuple was never seen — which is what a four-tuple
     being one socket requires. Refusing the repetition was refusing a read of
     the table rather than a change to the socket, at 14% of reads under that
     load, so a repeated row is now one socket seen twice and only a differing
     inode is the table contradicting itself.

     **The walk does not drop a row, which is the other half of that and was
     worth finding out.** A skipped row was the obvious reading of the
     `peer-server-absent` CI named, and it is wrong: a pool of 3,000
     connections filled and emptied repeatedly with `RST` closes, so that a
     close is an immediate removal, missed nothing in 2,451 reads, and 200
     established pairs held open while four threads churned 8,664,700
     connections missed nothing in **2,202,800 row observations** — while a
     third of those reads carried a duplicate. It re-emits on insertion and
     does not skip on removal. So an absent row is the engine's end not being
     established, which is the check being right rather than a read to be
     hardened, and the refusal stays. What it could not say is *which* absence:
     no row at all, or a row in another state. `PeerServerState` carries
     `/proc/net/tcp`'s own `st` column for the second, read **of the engine's
     row**, which is where the direction lives and is easy to invert.
     **Measured** on a loopback pair, and pinned by
     `the_engines_row_says_which_end_closed_first` rather than left in a
     comment: closing this verifier's end left the engine's row at `08`, and
     closing the engine's end left it at `04` or `05` depending on whether the
     read caught it before our ACK. So on the engine's row `08` (`CLOSE_WAIT`)
     means it is holding *our* FIN and has not closed, while `04`/`05` and
     `06` mean the engine closed first. The first draft of this said the opposite, and a
     refusal that names the wrong end sends the next investigation to the
     wrong process — worse than naming none.

*Superseded by [DEC-1636.1](#dec-1636-1): process and socket observation
have been removed with the measured profiles.*

<a id="decision-528"></a>

528. **Observe a pinned PID-namespace procfs view without claiming a complete
     process tree (issue #740).** A parent's exit can reparent a living child
     behind a descendant walk's cursor without making any read fail. A procfs
     view tied to the selected namespace avoids that dependency and bounds a
     private container's enumeration without translating every local PID by
     scanning the host. The anchor, namespace handle, procfs filesystem and
     exact mount are pinned; hidden-process views and unverified mount layouts
     refuse. Ordinary paths cannot cross a mount, including a same-filesystem
     bind over one numeric process entry.

     Task coordinates carry their namespace. A local number is neither an
     observer PID nor a live identity; held task directories and start times
     bind status reads, and per-thread reads include surviving workers after
     their leader exits. A proven exit differs from an unreadable live task,
     unknown view, or replaced identity. Sequential observations are still not
     an atomic snapshot or continuous containment. Namespace membership,
     cgroup membership, engine origin and connection ownership remain separate
     questions, with launch controls enforcing restrictions between reads.

     The primitive is introduced before caller migration (#741), the verified
     launch boundary (#742), and native target integration (#743). It does not
     certify those later contracts or replace the existing production callers
     in this stage. See [the contract, pre-implementation measurements and
     repeatable fixture](../RESOLVER-NAMESPACE.md).

*Superseded by [DEC-1636.1](#dec-1636-1): namespace-scoped process
observation has been removed with the measured profiles.*

<a id="decision-529"></a>

529. **Container admission checks tasks through their held namespace view;
     process identity and privilege exceptions do not use a bare PID (#741).**
     Runtime-exec tasks may have parents outside the container, and a surviving
     worker may have credentials different from its group leader. Workload and
     forwarder checks therefore inspect every task from the qualified procfs
     view. Supplied-server engine discovery counts process leaders separately;
     a credential match is not evidence of engine origin. Pre-engine membership
     uses the same source rather than a descendant count.

     A namespace-derived lease retains its procfs view for relative parent
     lookups and cannot supply an observer PID. Across procfs instances, the
     same live task has different directory device/inode pairs: identity uses
     the innermost task number, start time and retained namespace handles, with
     both live leases checked before and after comparison. This binds the root
     lifetime guard's exception to the actual task and refuses exited/reused
     identities. Capture and callback failures are ignored only when that held
     incidental task is proven to have exited.

     Production consumes each held task before opening the next; collecting
     all task-directory descriptors first would refuse an otherwise admitted
     container whenever its task count exceeded the observer's descriptor
     budget. Engine discovery retains at most two candidates, enough to refuse
     ambiguity without making descriptor use proportional to the task count.

     Cgroup subtree/resource limits and foreign network/mount/IPC accounting
     remain separate; enumerating a cgroup cannot discover a namespace entrant
     outside it. The foreign-sharer check still uses the observer's wider view.
     Socket ownership remains #743, and launch enforcement remains #742. These
     observations do not establish an atomic inventory, engine provenance or
     protection against the provisioning administrator. The measured Docker
     recipes and namespace fixtures qualify these distinct questions separately.

*Superseded by [DEC-1636.1](#dec-1636-1): measured container admission and
task observation have been removed.*

<a id="decision-531"></a>

531. **The launch drops to a shared workload identity before bootstrap; the
     root deadline retains a separate, necessary authority (#742).** The
     Docker runtime creates storage for the final UID/GID, so the fixed waiter,
     initialization and engine need no ownership privilege. Launch arguments
     and native qualification use one workload identity: PostgreSQL 999/999
     with no capabilities, SQL Server 10001/0 with NET_BIND_SERVICE, and the
     forwarder 65534/65534 with none; each clears supplementary groups. The
     guard's ceiling is SETUID/SETGID/SETPCAP/KILL, adding NET_BIND_SERVICE only
     for SQL Server. Measured PostgreSQL startup, SQL and forwarding still pass
     after removing that unnecessary bit from its guard.

     A maximum mask is not required authority: without effective CAP_KILL,
     root timeout cannot kill its differently owned child (#634). Require the
     bit before releasing the waiter and during later channel qualification,
     and check the final workload's groups as well as all UID and capability
     sets. The guard's own group 0 is permitted; no other task inherits its
     exception. Wrong-group and missing-KILL real-container regressions failed
     before these checks and passed after them. Independent deadline and
     detached-child tests retain the actual termination control.

     The supplied Docker PostgreSQL recipe uses direct uid/gid 999 and
     cap-drop ALL with its runtime-prepared storage. Podman 4.9 rejects Docker's
     tmpfs uid option; its measured component alternative chowns a fresh tmpfs
     root and drops before initialization with only CHOWN/SETUID/SETGID/SETPCAP
     (plus NET_BIND_SERVICE for SQL Server). This does not admit a Podman daemon
     (#686) or turn an operator assertion into runtime evidence.

     Parent, thread, fork and exec measurements preserve the final credential
     and capability ceiling, no-new-privileges and the respective workload or
     forwarder seccomp behavior. They establish inherited restrictions, not
     atomic or permanent namespace membership. Keep task, cgroup, foreign
     namespace, socket and exclusivity observations; runtime-exec entrants are
     provisioned by the trusted administrator, not descended from the dropped
     waiter. Exact policy attestation, provenance and source-handling follow-ups
     remain independent gates. No model, driver boundary, public schema or
     deployment authorization changes here.

*Superseded by [DEC-1636.1](#dec-1636-1): the measured launch boundary,
workload identities and root deadline have been removed.*

<a id="decision-533"></a>

533. **A socket holder is observed; target identity is positively bound under
     trusted provisioning, not proved by an exhaustive census (#743).** Real
     acknowledged FD handoffs kept at least two holders alive throughout a
     flat scan while it observed one, including four repeated passes with
     unchanged process identities and socket cookies. The user approved
     withdrawing the universal uniqueness promise. Kernel/administrator and
     selected engine provisioning are trusted against deliberate endpoint
     sharing; native target observation does not freeze or change production.

     Enumerate the selected service's pinned procfs view and read every visible
     task's descriptor table. Capture executable/process leases for matching
     thread groups only: unrelated host programs need not have root-installed
     executables, and shared SQL Server thread tables must not count as many
     engine processes. A worker's unshared table remains observable. Stable
     siblings and reparented holders remain visible without descendant walks.
     Required unreadable evidence refuses; retaining more than three holder
     leases is unnecessary because the most permissive caller, the fixed
     forwarder, permits three. An empty observation gets one fresh pass for
     late backend visibility, not repeated scans as a completeness proof.

     Native binding separately follows the held holder's parent relation to
     the selected service. Sharing an executable or namespace does not make
     it that service's backend. Retain the actual TLS connection identity,
     endpoint/socket pair, held service/backend identities and engine-owned
     identity query; invalidate replacement, reconnect, canceled checks and
     discarded witnesses. Known alias/proxy and instance-separation negatives
     remain required; they do not prove absence of every cooperating proxy.

     All private-channel and supplied-server holder consumers use the same
     explicitly limited observation. Launch restrictions, cgroup limits,
     foreign namespace accounting, scratch/target separation and engine session
     evidence retain their independent roles. The synchronized two-holder
     omission is documented and tested as a limit of observation, while stable
     extra holders, reparenting, shared/unshared thread tables and a backend
     appearing behind the scan have real-kernel regressions. No saved-plan,
     dialect, driver or deployment authorization boundary changes here.

*Superseded by [DEC-1636.1](#dec-1636-1): native target binding and process
and socket observation have been removed.*

<a id="decision-542"></a>

542. **The resolver qualifies inherited seccomp behavior before releasing its
     fixed bootstrap, without tracing processes (#633).** A real filter that
     allows `connect` or TCP Fast Open still has mode 2 and a filter count of
     one. Both pinned engine images admitted these incorrect policies through
     the old native waiter check. Docker's reported JSON is not independent
     evidence of what the kernel installed.

     Native target separation and containment come first. A fixed source-free
     probe then checks prohibited calls through x86-64, i386 and x32, including
     multiplexed connect and all three Fast Open send calls. A distinct
     acknowledgement precedes rechecking the retained native leases and
     releasing initialization. Each owned forwarder runs its corresponding
     probe before the fixed protocol program. Failed, unavailable, incomplete
     or canceled evidence cannot release the engine or restore a discarded run.

     The tiny fixed ELF is generated in safe Rust and executed from a sealed
     anonymous file by the images' existing Perl. There is no host compiler,
     additional image, persisted helper, writable executable mount, or new
     unsafe-code exception. Fork/clone/exec inheritance maintains the measured
     restriction for the fixed bootstrap's engine descendants; this adds no
     lifetime process census and does not certify a preexisting supplied
     engine's policy (#684).

     Kernel BPF reads were measured too: they need an unfiltered privileged
     ptracer and a stopped tracee. Equivalent policies also showed different
     architecture-dispatch ordering, making a raw hash unsuitable as a portable
     policy identity. Fixed behavioral checks fit DECISIONS 533's trusted
     provisioning premise; they do not promise arbitrary BPF equivalence or
     protection against an administrator deliberately manufacturing
     probe-specific behavior. Real-engine compilation, additional loopback
     connections, valid-socket Fast Open attempts, wrong-policy bootstrap
     refusal and actual removed-probe controls pin the supported contract.

*Superseded by [DEC-1636.1](#dec-1636-1): measured containment and its
seccomp bootstrap probes have been removed.*

<a id="dec-804-1"></a>

**DEC-804.1. Private resolver names are qualified in the actual held UTS namespace,
independently of runtime files and Docker configuration (#804).** Both
pinned engines can start with three empty runtime files while arbitrary
kernel hostname/domainname values remain visible. PostgreSQL SQL reads
both; SQL Server's `MachineName` exposes the hostname (its measured procfs
bulk reads fail). Merely restricting the empty-file branch would leave the
same independent kernel inputs unchecked under generated fixed files.

A process lease therefore retains UTS identity alongside its other
namespace handles. A short-lived scoped thread enters only that held UTS
namespace using safe rustix, reads `uname`, and terminates before the
observer continues. A target-root procfs path, even pre-opened, answers for
the reading thread's UTS namespace instead. Moving an async worker and
trying to restore it would introduce an unnecessary recovery obligation.
Unknown permission, failed entry or replaced identity refuses admission.

The complete hostname is `pbps-resolver`; the complete NIS name is empty,
`(none)` or `localdomain`. These literal generic values contain no
operator-specific data. Empty Docker configuration is not an alternative
proof: on the measured daemon it retains `localdomain`. Each workload and
forwarder has its own qualified view, including both supplied forwarders;
existing task observations require the corresponding UTS membership.
Name loss discards live analysis even if the name is later restored.
This adds no continuous census or privileged target write, and retains
DECISIONS 533's trusted-provisioning boundary between observations.

<a id="dec-612-1"></a>

**DEC-612.1. Target capture separates the owned catalog snapshot from rendering,
session and native-build observations (#612).** A PostgreSQL repeatable-read
snapshot can retain an old stored tree while `pg_get_*` prints names from a
newer catalog. Reading the witness again in the same snapshot proves nothing.
The capture therefore closes its owned read before a fresh tuple-witness
observation; a changed row version refuses even after a name was restored.
These physical coordinates are private interval witnesses, never fingerprints.
Canonical and relevant user-context settings are transaction-local, session
inputs are checked across the read, and actual collation-provider versions are
separate from recorded metadata. Native capture encloses a fresh coherent read
with actual executable-content and process/socket checks. Cancellation takes
the complete bound connection away before the first await. Acquisition and
compilation start only after capture has released the target transaction.

<a id="dec-612-2"></a>

**DEC-612.2. A resolver input is a complete logical property record and a complete
membership predicate, not an object name or dependency edge (#612).** Stored
PostgreSQL trees supply observable historical bindings, including pinned
builtins absent from `pg_depend`. Snapshot rows resolve names/signatures and
columns; no cross-database OID or live-cache name stands in for logical
identity. The requested closure includes class-specific properties, referenced
prerequisites and owned/extension members, with explicit empty candidate sets.
Full catalog descriptors and serialized node fields qualify the measured
16/18 layouts. Unknown required properties/classes refuse. Only selected,
qualified definitions and datum/type-modifier output may be rendered.
Versioned cryptographic comparison includes complete definitions and literals,
baseline identity/state and effective session facts. Identity-preserving cast,
type, operator, extension and authorization changes therefore invalidate inputs.

<a id="dec-612-3"></a>

**DEC-612.3. Connected capture stays private until the confidential artifact path
can enforce its contract (#612).** Captured source, canonical properties and
SHA-256 guessing verifiers have no ordinary `Debug`/serialization path or public
verifier getter. Comparison reports contain logical objects and conditions
outside semantic Schema equality. Runtime-bound routine bodies remain named
limitations rather than empty dependency proofs; C routines still name native
file prerequisites even without extension membership. A catalog read is not a
native runtime qualification, a scope request is not proof of complete SQL
analysis, and neither creates an applyable artifact. Reconstruction, compilation,
ordering and sealing the keyed evidence (#614, DEC-952.1) remain separate gates.


<a id="dec-643-1"></a>

**DEC-643.1. Resolver pseudo-filesystems need the identity of the exposed kernel
object; devpts origin remains a provisioning premise (#643).** A cgroup v2
filesystem device identifies the shared hierarchy, not the exposed subtree.
The supplied profile compares its visible root's device and inode with the
already-held bounded cgroup directory. The factory profile instead requires
an actually empty `/sys`, making the underlying cgroup mount unreachable.
Both profiles pin the mqueue root obtained through a detached read-only view
of the held IPC namespace, and compare the visible root on every recheck.
The view is created on a short-lived thread: the ordinary observer never
moves namespaces, no mount is attached, and no target queue is read or written.
Missing permission or kernel support refuses admission.

Measurements on Docker rootful and Podman rootless stock-image layouts confirm
the cgroup and mqueue identities; the latter is a filesystem measurement, not
native Podman daemon admission. Owned namespace probes show that devpts creates
a distinct instance for each filesystem creation even in the same namespaces. An older
instance transferred into a new private mount namespace has the same ordinary
root, flags and propagation fields as a fresh one. Neither a new probe nor
absence of a live foreign holder establishes its origin. Trusted provisioning
must supply the private devpts instance and exclude transferred foreign
terminals; unknown origin requires reprovisioning. The profile's kind/flag
checks do not certify that historical premise.


<a id="dec-876-1"></a>

**DEC-876.1. Native capture transfers an operation, not source-bearing path
strings (#876).** Removing Debug/Serialize from a public record did not hide
its fields: a downstream crate could still extract `probin`, preload names and
`dynamic_library_path`. A callback receiving those strings would preserve the
same escape. Requirements and resolved candidate spellings therefore stay
inside engine-owned opaque types. A read operation accepts an already-held
root and the lifecycle's mapping inventory, returning only a supplied mapping
index or an opaque reader. The reader has no File/raw-handle getter or ordinary
formatting/serialization; even File's Debug can reveal its path. This is API
encapsulation against accidental source disclosure, not an isolation boundary
against privileged code that can independently inspect the same process.

The engine owns PostgreSQL loader rules and the narrowly scoped confined open;
CLI retains process leases, complete loaded-content observations, off-runtime
hashing, inode/size/content alias correlation and cancellation. Candidates open
sequentially, preserving the descriptor bound and first-opened-file behavior.
Exact mapped candidates retain loaded evidence even after their disk name
vanishes. An opened but unreadable file never falls through to a later file.
The selected candidate position and opaque resolution preserve comparison
identity without exporting a path hash. No public verifier, provisioning code,
source publication path or protected ledger storage is introduced.


<a id="dec-882-1"></a>

**DEC-882.1. Closing target capture compares the complete safe public role
record without authentication-catalog access (#882).** `pg_roles` has no
`xmin`, so the owned catalog read's physical witness did not cover an
identity-preserving authorization change. Both supported PostgreSQL majors
accept such changes during the first snapshot. Capture now projects the same
qualified public role fields (excluding the masked password field) in its raw,
rendered and fresh closing reads. The closing cursor shares one new snapshot
across public role values, complete role membership/absence and the existing
physical witnesses; unreadable input refuses rather than becoming empty.
Canonical settings keep timestamp-valued properties comparable without changing
the caller's settings. `pg_auth_members` retains its physical tuple witness.

This public-value comparison preserves ordinary-reader support without
requiring password-verifier access through `pg_authid`. It detects a changed
closing role record, not every intervening ALTER ROLE: changing a public field
and restoring it before the fresh snapshot can compare equal. That measured
limit is explicit; this observation is not a continuous authorization-history
proof or an enabled resolver-backed apply path.


<a id="dec-882-2"></a>

**DEC-882.2. Foreign mount/IPC accounting excludes known PID members before
executable qualification (merge-group repair for #978).** The merge group's
PostgreSQL guard-limit test refused its valid DDL control with a
`capture-executable` / `Containment(Accounting)` failure. Ten isolated engine
repetitions passed, so the original timing-dependent failure was not reproduced
locally. A deterministic kernel control nevertheless demonstrates the extra
requirement: a live known PID member with an executable that cannot earn a
ProcessLease was rejected by a check whose only question is namespace ownership.

The foreign-sharer scan now compares the held task's PID namespace first.
Known members belong to the separate scoped credential/cgroup qualification;
this scan does not open their executables again. Foreign tasks still require
qualification and caller disposition, unreadable namespace evidence refuses,
and the selected anchor must remain live. The regression exercises actual
private namespaces, a normal-user-built executable, foreign mount/IPC sharers
and anchor loss. Removing the production membership filter restores its failure.
This neither relaxes occupant credentials nor makes the live census atomic.


<a id="dec-974-1"></a>

**DEC-974.1. Ordinary capture evidence does not grant its producer's native
source capability (#974).** Opaque fields did not close the public
`runtime_inputs()` conversion: measured downstream PostgreSQL 16/18 captures,
recaptures and native capture distinguished guessed singleton mappings,
accepted an irrelevant root, read crafted-root files and exposed candidate
precedence. Each is a source observation even without a path getter.

Only a fresh `capture_with_runtime_inputs(connection, scope)` issues the
separate RuntimeInputs capability. The engine performs its ordinary coherent
read, then extracts requirements privately for that producer. The ordinary
CapturedInputs result cannot recover, construct or unlock the capability;
NativeTarget keeps it inside its owned capture operation and returns only
ordinary evidence. A downstream recipient cannot apply a new guessed mapping,
root or candidate probe to an existing result. A caller with its own database
connection already has authority to query those source catalogs directly;
this is source authority, not native process admission or isolation of
privileged Rust code. Opaque operations must not be offered to ordinary report
consumers merely because their parameters and results contain no raw path.

The lifecycle still supplies its actual held root/mappings, checks process and
socket leases, correlates loaded content and owns cancellation. Loader rules,
sequential opens, unlinked mapped content and unreadable-first-candidate refusal
are unchanged. No kernel qualification/provisioning moves into the engine or
transport; no caller boolean, forged trait, global secret or protected storage
is introduced. HMAC plan fingerprints do not authorize this in-memory access.

<a id="dec-726-1"></a>

**DEC-726.1. A planned grant's principal is resolved to the catalog's
spelling through `USER_NAME(USER_ID(..))`, not through
`sys.database_principals` (#726).** On a case-insensitive SQL Server database
`readers` and a catalogued `Readers` are one principal, and `PUBLIC` is
`public`; keyed as planned they were two, so the reproduction cloned a second
principal for the plan's spelling, the planned grant landed on the clone, and a
built-in in another casing was cloned as a user. The target's context read now
takes the planned principals and, within each half of its bracketed read,
records each catalog spelling that differs (`AuthorizationContext::spellings`), which the principal map, `is_built_in`
and `apply_planned` use; it is part of the sealed digest, so a rename before a
check moves it. The catalog view was the obvious lookup and is wrong for an
ordinary deployer: it shows only the principals the deployer may see, so a role
it merely grants to has no row and would stay as planned. The metadata
functions answer for every principal (measured on 17.0 as a user holding no
permission), and they are what spells every grantee in the context already. A
name with no principal behind it stays as planned, since the plan may create
it.

<a id="dec-1013-1"></a>

**DEC-1013.1. Every planned principal's resolution is recorded, absence
included (#1013, amending DEC-726.1).** DEC-726.1 recorded a spelling only
where the catalog's differed from the plan's, so a principal spelled exactly
as planned and one that did not exist both left nothing behind. Dropping such a
principal after `qualify`, when nothing else in the context named it, then
read back as the same empty answer, and requalification accepted the scope.
`spellings` now maps every planned name to `Some(<catalog spelling>)` or to
`None`, so presence and absence are sealed apart; the principal map still uses
the planned spelling for `None`.

<a id="dec-613-1"></a>

**DEC-613.1. The desired namespace is the emitter's bootstrap, reordered only
so that expressions wait for modules, and its order is qualified afterwards
from what the engine bound (#613).** The plan's class order creates tables with
their defaults, checks and indexes before any module (`order_key`), so an
expression calling a managed function either fails or, worse, binds whatever
else of that name already exists; a scratch compiled that way answers the
wrong question without an error. Parsing references to order the compile is
the grammar work ADR-0016 refuses. So scratch runs the differ's bootstrap of
the declarations through the ordinary emitter, with a table created bare, its
foreign keys and its indexes without a predicate after every table, the
modules in the differ's name-scan order, and each default, CHECK, predicated
index and trigger last. An index's key columns are plain names, so without a
predicate it needs only its table; created before the modules, it lets a
module that names it through an OID-alias constant compile and be refused by
the capture for that constant, naming the constant's type, not for a missing
relation (#1042). The scan can miss a
reference, and a module compiled before a same-named object it would have
preferred binds the other one silently. That is detected from the captured
bindings instead of prevented: a module that bound any name first made
nameable later in the reconstruction, by an object that could have been
resolved in its place, is unresolved: a later relation, with its row type, for a relation,
a type or a call; its generated array type, read back from the catalog because
the engine may clip or respell `_name`, for a type or a call only a single argument can reach (its row type can take `t(x)`), a later routine for a routine
or a function-style cast, a later index for a relation only, and only one in
the schema the binding named or on the declaration's path. The check is by name within those kinds, so it is
conservative — a qualified reference it cannot tell from a bare one is
flagged too — and a `depends_on` edge that moves the other object first
removes it. Measured on PostgreSQL 16 and 18: f(integer) whose body calls
`f('x'::text)` binds f(character varying) through an implicit cast when f(text)
is compiled after it. Scratch order builds the namespace; it fixes no
deployment order (#614). Grants, roles and rows are not reproduced, since none
changes a binding; the deployer's path and schema privileges are the analysis
scope's (DECISIONS 520). A run compiles once, into its own database, as the
reproduced deployer, and is read back through an administrative session,
because the capture reads settings a least-privilege deployer need not see and
the reading role changes no stored binding. A failed or cancelled compile ends
the analysis; a second question needs a fresh run.


*Amended by [DEC-1274.2](modules.md#dec-1274-2): a table whose generated column
calls a declared function joins the modules phase after that function, and a
foreign key naming it waits for the end of the modules.*

<a id="dec-613-2"></a>

**DEC-613.2. A binding verdict holds only where scratch reproduced every
candidate for the names the surface bound; everything else is unresolved
rather than guessed (#613).** Equal bindings prove nothing if the target has a
candidate scratch lacks: the target would pick it on the next creation. The
candidate sets are derived from what scratch bound — each bound relation,
routine, type, operator, collation or operator class/family name, looked up in
every schema of the deployer's effective path as the analysis scope measured it
(`pg_catalog`, then the write path's schemas it may use; an extra without
`USAGE` is not searched) and in the schema it bound into; a bound type name
is looked up as a routine too (only overloads a single argument can reach,
since a cast has one), and a bound routine a one-argument call can
reach (its declared count less defaults, or variadic) as a type, since `t(x)` is an exact call, else a cast to `t`, else the
best-matching call, and a cast takes exactly one argument —
plus every cast, which routine, operator and coercion resolution consults with
no name, for a surface that looked any of those up. Only a binding some
name lookup selected counts. Every type, operator, routine and relation field the node allowlist admits is classified by node and field:
an operator's implementation, result and transition types, a column's, field's
or placeholder's type, operands' common types, a query's output types, an SQL
value function's fixed type, a grouping's inferred operators and a derived
collation follow from other parts of the tree, which are compared themselves.
A constant's or coercion's type, a written column definition and a named
operator or routine can be a name in the source, stored no differently when
they were not, so they count. The same holds for a call's form: a stored tree
does not say whether `foo('x'::text)` matched `foo(text)` exactly, which a
type `foo` cannot displace, or was written `foo('x')`, which it can; nor
whether `1` was written `'1'::int4`. Both forms are therefore treated as
looked up, and a same-named type the target alone holds leaves either
unresolved. This is a known limitation, kept on purpose: the written form is
not in the catalog, the engine exposes no raw parse tree (measured on 16 and
18), and recovering it would take a SQL parser (ADR-0016 refuses grammar work)
or probe types planted on scratch. The conservative answer records nothing
wrongly, but it does block a plan whose affected surface only an exact call or
a cast constant binds, since an unresolved verdict prevents a deployable plan
(SPEC §9.3.2). The remedy is the operator's: remove or rename the unmanaged
type the target alone holds (#1062). A declaration the plan leaves unchanged has the same text on both sides and
resolves the same names; only the selected objects can differ, and that is
what the bindings carry. On the target each member must be an engine object
scratch has with the same properties, role references removed because the
bootstrap superuser's name is the installation's; or a member of a user schema
that is the project's own: one of its managed objects by name (a type only as
a table's or view's row type, never for an index, and never an array type,
whose generated name an earlier type may hold), or an object the target records, through
an internal dependency, as made by one (an identity column's sequence, a row or
array type). An automatic dependency does not say that, since any index has one
on the columns it covers, and neither does a constraint's index, since an
unmanaged constraint on a managed table makes one; an unnamed key's index is
therefore not accepted. The same identity on scratch is not
enough: an unmanaged routine the plan creates again, or an unmanaged sequence
that took an identity column's generated name first, shares scratch's identity
without being what scratch made (#1041). A routine is managed only as an exact overload:
the one scratch compiled for a declaration the plan keeps, or, for one the plan
drops and so never compiles, the routine its declared signature names on the
target, found with the engine's own signature lookup (`to_regprocedure`) under
the routine schema's write path, as the plan's `DROP` resolves it, inside the
target capture's own snapshot so that it is read coherently with the
candidates it is assessed against (#1148), and only
if it is of the declared kind: an aggregate holding a declared function's
signature is not that function, and the plan's `DROP FUNCTION` refuses it
(#1126). A declaration whose kind the plan changes under the same signature is
dropped as its old kind, and the target's routine is held by that identity,
not by what scratch compiled for the new kind (#1182). On the
target and not on scratch, because scratch holds the desired namespace, where
a type the plan adds can shadow the one the `DROP` finds and a table's array
type keeps the name an unmanaged type holds on the target (#1124). A signature
that names no routine there holds nothing. Counting the dropped overloads instead let an unmanaged overload stand
in for a declared one the target had lost (#1063). An unmanaged overload
beside a managed one, a routine planted
in `pg_catalog` and a built-in cast whose context was changed each leave the
surface unresolved, measured on both majors; so does an extension's object,
because nothing but managed declarations is reconstructed until retained
external input is handled privately (#617). Capturing whole schemas instead
would refuse on unmanaged objects no surface can reach, and would pull their
arbitrary closures into a capture that must refuse what it cannot qualify.
Runtime-bound bodies are compared by header only and are named, never counted
as proven by silence (ADR-0016 decision 3); one the plan creates is named too,
though the target has nothing to compare it with (#1064).

<a id="dec-1011-1"></a>

**DEC-1011.1. The SQL Server authorization context reads and replays grants on
database principals, apart from granted `IMPERSONATE`.** A grant on a principal
(class 4) decides what the deployer sees. For example, `VIEW DEFINITION ON
ROLE::Readers` makes that role's schema grant rows visible to a deployer that
is not in the role. Unreplayed, the reproduction saw fewer rows than the target
and reported `schema:<name>:grants` for an ordinary deployer.

- The rows are read for the same holders as the database grants: the
  deployer, its roles, and `public`.
- They are replayed after the principals exist. Each row is replayed under its
  own grantor, with each principal replayed as its own securable. Each
  principal is replayed under its owner, because the engine records that
  owner as the grantor of what `dbo` grants on it (measured on 17.0). A user
  owns itself. With the owner left as `dbo`, a row granted under a role the
  deployer is in needed a synthetic grant-option row for that role, which the
  deployer then saw.
- Ownership is also visibility with no grant at all: a role the deployer owns,
  or a role it is in owns, shows the deployer that role's grant rows. So the
  owner is kept for every role the context names, not only the roles these
  rows are on. It is read, restored on scratch with `ALTER AUTHORIZATION`, and
  compared as `principal:owners`. Only an owner other than `dbo` is kept.
  `dbo` owns every role scratch creates, so a database whose roles `dbo` owns
  keeps the context it had.
- They are compared under the key `principal:grants`.
- Granted `IMPERSONATE` stays out, because the impersonation list already
  replays it. A `DENY` of it is read like any other row.

Measured on 17.0: a `GRANT` on a principal makes that principal's row visible
to the grantee, and a `DENY` does not. So a principal named only by a `DENY`
has no kind the deployer can read. It is reproduced as a user, as every unseen
owner and grantor already is. A `DENY` shows the deployer nothing either way.

The field is left out of the canonical form when it is empty, so a context
that has no such rows keeps the fingerprint it was sealed with.

Pinned by `a_grant_on_a_principal_is_replayed_so_the_deployer_sees_what_it_sees`
(`crates/pbps-mssql/tests/support/resolver.rs`, live), and by the
`principal:grants` cases and
`a_context_without_principal_grants_keeps_its_canonical_form` in
`crates/pbps-mssql/src/resolver/authorization.rs`.

<a id="dec-614-1"></a>

**DEC-614.1. Persist a checked resolver contract and the final typed order, beside Schema.**
A resolver result cannot be an optional metadata bag: omitting it would let a
binding-dependent deployment be read as an ordinary plan. Saved-plan version 12
requires `analysis`, and resolved database provenance requires the complete,
transactional evidence variant. The model checks the versions, required scope
and absence predicates, logical-property closure, binding occurrences,
authorization step inventory, projected closing manifest and exact ChangeSet
order. Engine readers separately recognize the adapter, major version and
qualification rules they can enforce. This adds no resolver I/O to the differ
or pure dialect, and no transient observations to semantic `Schema` equality.

Persisted catalog properties, session and baseline observations use the target
environment's configured HMAC key (DEC-952.1), with its identifier alone in the
artifact. A distinct environment-key type excludes the process comparison key.
The PG sealing operation is private on a captured result: making it public
would let a recipient choose a known key and test guesses about private source.
The public operation instead performs a fresh authorized catalog read. The CLI
key loader refuses a missing key with the `pbps key generate` remedy. Private
source never becomes a serialized property map.

Measured on PostgreSQL 16 and 18, a new table's default cannot name an absent
routine, while an SQL-standard routine cannot bind an absent table. Splitting
new-table defaults, CHECKs and indexes into existing typed changes lets the bare
table precede the routine and the expressions follow it. ADD COLUMN DEFAULT
stays atomic because it fills existing rows. On a rebuilding dialect, module
replacement is explicit DROP/CREATE, with the ordinary differ's grant and
PUBLIC-execution obligations retained. Observed binding edges combine with
structural, identity, reference-data, authorization and restoration edges;
independent tables do not inherit a false dependency from alphabetical order.
A stable topological order refuses cycles before emission. Emitters and apply
receive that sealed sequence, never instructions to discover another order.
Ordinary planning still uses its existing ordering path. Table/column renames
connect current and desired expression owners only through their recorded UIDs:
teardown uses the old name, restoration the approved final name, and both keep
the final owner's strategy. Comparing surface names alone lost these dependent
rebuilds; PostgreSQL refused the resulting routine drop with `2BP01`.

*Amended by DEC-1274.1: the closing manifest keeps the plan's own records only
as identity-and-bindings placeholders, not as predicted properties.* The
expected closing manifest is projected from approved typed changes and
engine-observed ownership transitions. It preserves untouched external
properties and changes only the approved objects' properties, candidate
membership and lookup results; row changes cannot authorize a catalog change.
Schema grant transitions have their own namespace surface. An unprovable
transition is a planning refusal, not an apply-time choice. Qualified lifecycle
and ownership/binding inventory production remain #615, transactional checking
#616 and plaintext handling #617. Until the apply guard exists, the CLI refuses
resolved deployment artifacts before executing changes.


<a id="dec-614-2"></a>

**DEC-614.2. Check transitions against independent per-record ownership facts.**
A transition's surface name cannot authorize every identity in its inventory:
a valid view transition could carry a retained external prerequisite in both
sets and replace the target's fingerprint with the scratch fingerprint. The
closing manifest would then reject a valid deployment or accept that unrelated
drift. PostgreSQL 16/18 measurements distinguish a view's internally owned
rule/row type from its normally referenced table/function; replacement and drop
leave those external properties and objects intact.

Each prerequisite therefore requires a typed ownership observation, separate
from the proposed transitions. Projection checks every opening record against
the opening manifest and every closing record against the compiled manifest.
Only the named surface, its proved table/column parts, or owners related by
explicit typed renames may participate. Logical addresses remain opaque to the
pure model; name/signature similarity does not prove ownership. The adapter
must qualify the mapping, including engine-internal records. Raw PG catalog
capture records ownership as unqualified: useful read evidence, no authority to
change a record. The complete qualified producer/mapping remains #615. No
optional default turns omitted or unknown ownership into permission.


<a id="dec-1302-1"></a>

**DEC-1302.1. A PG16 supplied server names a child-only storage profile and
proves major 16 on its qualified administrative channel.** The pinned PostgreSQL
16 image declares a VOLUME at `/var/lib/postgresql/data`: putting a tmpfs at its
parent leaves an anonymous host-backed child, which both the daemon and the
complete kernel table must refuse. A real Docker 29.8.1 measurement instead
mounted one fresh tmpfs at that exact child, with root `/`, rw/nosuid/nodev/noexec,
UID/GID 999 and mode 700. The engine reported `160015` and data directory
`/var/lib/postgresql/data/run-data`; the daemon had no volume/bind Mounts and
owned cleanup was confirmed. This storage observation is not resolver evidence
or the held producer's supplied acceptance.

`linux-dedicated-pg16-v1` therefore names that exact child layout for PostgreSQL
only. Its fixed bootstrap uses `/usr/lib/postgresql/16/bin`. Admission first
selects the explicit name and Driver, preserves process separation and every
daemon/kernel control, then reads the numeric version through the already
qualified administrative StreamConn. Only `160000 <= server_version_num < 170000`
meets the new profile. A basename or image tag cannot supply this observation;
unreadable/null/query-error results refuse through the existing admission
cleanup, retaining any unconfirmed forwarder name. The existing sealed query
primitive lets the numeric engine reader answer without exposing transport
internals or adding version to InstanceObservation.

Both existing `linux-dedicated-v1` layouts remain unchanged: PostgreSQL's parent
storage and SQL Server's storage, identities and bounds acquire no new version
query or requirement. Every later runtime/channel check retains the selected
profile and full current mount table; there is no accepted prefix, second
writable storage mount or skipped volume row. Saved readers recognize the exact
new name as a known contract, never an unknown name or an admission substitute.
The fixed fixture selects pinned PG16/PG18 recipes explicitly, defaults to 18,
and retains the ordinary SQL Server recipe. This does not admit a Podman-native
daemon, arbitrary layouts, publish the held producer or enable resolved apply.

<a id="dec-1274-1"></a>

**DEC-1274.1. Seal the resolved producer's exact observations under its selected environment key.**
The key is fixed before the authorized fresh target and scratch reads. The
producer keeps the captures that justified the binding verdict, seals them
inside those read boundaries, and returns no capability to rekey a retained
capture. Managed ownership is proved per catalog record from recorded UIDs
and kind-specific dependency rules; a reference or automatic dependency alone
never authorizes a transition. The resolved evidence format is version 2: its
opening target-environment fingerprint covers complete raw `CatalogFacts`, and
its closing fingerprint covers the approved grant projection of that same
observation. Both use the same versioned canonical input and HMAC component,
so a target-only recheck can compare each phase directly. The final ordered
grant changes must match the projection request or production refuses.

Authorization metadata is not a binding input, and the producer does not
predict it. Measured on PostgreSQL 16 and 18, revoking EXECUTE on the chosen
overload from PUBLIC, giving it to another owner, or revoking every privilege
on a referenced table and changing its owner leaves the view, default and CHECK
bindings unchanged. Revoking the deployer's USAGE on an earlier schema does
change the binding: name lookup skips that schema. Capture rule
`postgres-catalog-inputs-v2` therefore drops owner and ACL fields, and the
`pg_shdepend`, `pg_init_privs` and `pg_default_acl` rows, from every
prerequisite. The deployer's effective schema privileges stay in the
engine-computed authorization condition. The earlier design fingerprinted that
metadata, so every transitioned record needed a predicted closing owner, ACL,
grantor and shared-dependency edge, including the default privileges applied at
creation. That was a second implementation of PostgreSQL's permission rules: it
took most of this issue's commits and review findings, and each round surfaced
another catalog case to model and measure, such as empty default ACLs (#1304).
The same rule leaves a table's TOAST relation out of the capture, with its
index, columns and dependency rows. It is out-of-line storage, physical as the
table's relfilenode already is: no expression binds it, and its name embeds the
table's OID, so scratch compilation and the target never name it alike.
Captured, it was an unowned record that a dropped table still listed in the
closing manifest, and the valid drop failed its recheck.

A rebuild that would drop a routine grant
option is the ordinary connected rebuild guard's refusal
(`modules::before_a_rebuild`), not the producer's.

A foreign key's internal RI triggers are named after their own OID, so a
created or dropped key's triggers could never match between scratch and
target. Measured on PostgreSQL 16 and 18, each has an internal dependency on its
constraint, and its relation, constraint and trigger function are unique, a
self-referencing key included. An internal constraint trigger is identified by
those three, its name is neither a property nor part of its rendered definition,
and it belongs to the table surface that owns the constraint.

The closing manifest does not predict what the plan changes. Scratch reproduces
only what the declarations say; the target also keeps what they do not: names
PostgreSQL generated when the table had another name (an unnamed primary key
and its index, an identity sequence, a PostgreSQL 18 NOT NULL constraint; a
rename keeps all of them, measured on 16 and 18), its physical column order,
storage and compression settings, a column's stored missing value, relation
options. Each review round of this issue found another such property, because
the projection took the plan's own records from scratch and had to correct them
one case at a time.

The closing check exists to catch a concurrent change to an input the plan did
not change, a wrong resulting binding, and an authorization change (ADR-0016
case 22). So the closing manifest keeps every prerequisite the plan does not
change with its full fingerprint, and keeps each record the plan installs only
as a placeholder: identity, ownership and bindings, no property fingerprint
(`MANAGED_CLOSING`), and only when it carries bindings or a kept record,
candidate member, runtime limitation or signature lookup names it. Candidate
membership still adds the plan's own members, which are declared names. An
installed record nobody names, such as an engine-named key or sequence, is left
out. Its declared properties are the ordinary managed revalidation's to check
at apply (DECISIONS 423), and a property no declaration states, such as a
storage setting, does not change a binding. The reader cannot see the compiled
records, so it checks the opening side of every transition and that the closing
manifest is exactly the untouched opening records plus placeholders of
installed records; the closing-side inventory and ownership checks run when the
plan is sealed. The closing manifest's read scope lists every record it holds as
a retained root. An untouched record can lose the only expression that reached
it, as `count` does when a routine's new body no longer calls it, and the
closing read must still reread it rather than miss it.

Every desired surface that binds something at creation needs its binding
verdict, including one the target does not hold yet: one the plan creates, or
relocates through a parent rename. Nothing on the target compares with it, but
its creation binds against the target's candidates, so the assessment checks
that scratch reproduced them, as it does for an existing surface, and calls the
surface `Created` when it did. An unmanaged overload scratch did not
reconstruct leaves the new surface unresolved, and the plan is refused instead
of sealing scratch's fallback as the binding. A surface that binds nothing at
creation, such as a routine whose string body binds only at run time, has no
lookup a candidate could change, and needs none.

The table is the unit of the closing inventory (#1466). One DDL statement
reaches past the surface it names: a retype rebuilds the keys and indexes over
the column, ADD or DROP DEFAULT flips the column's own `atthasdef`, and a rename
rewrites another table's foreign key, its RI triggers and their dependency
rows. Each catalog change therefore carries, besides its exact per-surface
inventory, the rest of every table it touches: the table's whole owned tree,
and every record a dependency row ties to it or whose identity names one, to a
fixed point. The adapter proves each tie. The model accepts such a reference
only on a table-family transition that a catalog change touches, and only for a
record that a table-family surface owns. A view or routine tied to the table
keeps its own transition or its full fingerprint, and an unqualified record
never rides. Referencing still confers no authority anywhere else (DEC-614.2).
The trade-off: a concurrent writer that changes an undeclared, non-binding
property of an untouched sibling inside a touched table is no longer caught by
the closing recheck. Such properties are already the operator's, and the
ordinary apply guard still compares every declared one (SPEC 7.6).

A GRANT, REVOKE or PUBLIC execution change makes no transition. Owners and ACLs
are not fingerprinted, so its target's catalog record does not change: it stays
an untouched input with its full fingerprint, and a concurrent change to it
still fails the closing recheck. Whether the grant took is the ordinary apply
guard's to check: it compares every declared grant the plan touches (SPEC 7.6).
The authorization condition covers only the deployer's schema authorization,
which is what name lookup depends on; an object grant does not change a
binding.

*Amended by [DEC-3075.1](#dec-3075-1): the copies PostgreSQL keeps on a
partition for an ancestor's declared objects belong to that partition, and are
sealed without bindings.*

*Amended by [DEC-3079.1](#dec-3079-1): the closing check also admits a record
the adapter proves is of the engine's copy of an index, exclusion, unique
constraint or primary key the plan adds, where a table is proved to own it.*

*Amended by [DEC-3127.1](#dec-3127-1): a constraint's internal trigger belongs
to the surface that owns the constraint, which for an exclusion is its index
surface and not the table's.*

<a id="dec-1498-1"></a>

**DEC-1498.1. The resolver's ordering graph tells tables apart by recorded UID, and an observation keeps each side under its own spelling.**

A plan can give a table's name to another table: it drops `app.a` and renames
`app.b` to `app.a`. The graph's same-table rules (an expression change follows
its table's rename; a removal precedes its table's drop; a removal precedes the
restoration it makes room for) compared names, so the renamed table's check
removal read as a change to the dropped table, and the three rules closed a
cycle no order has. Each step's table is now its recorded UID. A step of the
ordinary plan spells a table as it is named where the differ placed the step,
so the UID is that of the latest earlier rename to the name or creation under
it, and otherwise the base table's. A binding rebuild the resolver appends
after the ordinary plan does not follow its position: it spells its teardown by
the base name, so that the teardown can precede the table's rename, and its
restoration by the final name. Its UID is therefore the base table's for a
teardown and the desired table's for anything else. Read by position, the
teardown of the old `app.b` in a rename chain (`app.b` to `app.c`, then `app.a`
to `app.b`) would belong to the table that took its name. A rule fires only
when the names match and, where both UIDs are known, the UIDs match too. This
only removes the false edges between two tables that share a name in turn; it
adds none. Since DEC-1871.1 the UID is read from where each step came from, not
from a history the graph keeps.

The observation edges read the same owners. An observation names its opening
record by the base spelling when the base holds the surface, and otherwise by
the final one. A step releases or makes it only if the step changes that table
by UID, and a release may be spelled by the surface's final name: the renamed
table's check removal, spelled `app.a`, releases the `app.b` observation, and
the dropped `app.a`'s observation does not claim it.

The observations need no such re-keying (#1499). A `SurfaceResolution` holds
the opening record under the surface's base spelling and the compiled record
under its desired spelling. When names swap, one spelling therefore pairs two
tables. That is the contract coverage checks: the base surfaces under their
removal spellings, and the desired surfaces as they are. The rebuild check
reads it through recorded UIDs, comparing the opening record of a base surface
with the compiled record of the surface it becomes (`forward`). Pairing the
records inside one observation by UID would make that check map twice.

<a id="dec-1514-1"></a>

**DEC-1514.1. A connected plan finds the target's engine service from its own connection, and names no PID in configuration.**

`NativeTarget::establish` binds a target to one service process. Until #1514,
only test fixtures supplied that PID. A configured PID or pid file was the
obvious source, but it would let one setting point the binding at a process
other than the one serving the connection. `NativeTarget::connect` therefore
derives the service from the verified connection:

- the loopback pair's server end in this host's TCP table;
- the one process holding that socket, read from the host init's PID
  namespace, so its PID is one this observer can capture;
- that process's ancestors, while they run the same executable.

`establish` then verifies every premise of the result, as before.

Each failure is named and refuses:

- a target reached other than over loopback is not on this host;
- no holder means this host does not run the target;
- more than one holder leaves the service unidentified;
- an unreadable process table needs the observer's permission.

None of these reads as "no resolver needed". The target must be on the same
host, which is the premise RESOLVER-RUNTIME already states; a remote target
needs its own measured profile.

`resolver::server::produce` is the one production run (#615 sub-issue 1):

1. bind the target;
2. open the profile's scratch run, a supplied server or a container on the
   native daemon's `/var/run/docker.sock`;
3. produce the sealed order and evidence;
4. close the run before any result leaves.

A refusal reports either what the run released or the exact names whose
cleanup was not confirmed. The supplied path does not retry a server that is
still settling into exclusivity; that refusal is the profile being
unavailable. Connected planning does not call `produce` yet: #1515 adds lazy
acquisition.

<a id="dec-1540-1"></a>

**DEC-1540.1. The daemon socket check reads the descriptor that held the socket last time first, and only its naming the socket answers yes.**

RESOLVER-RUNTIME checks the daemon's ownership of the accepted socket on every
API request and every poll of an attach stream. One resolver run checks it
about 17,000 times. Each check read dockerd's whole descriptor table, about 60
entries on a CI runner: one run spent 5.7 s of its 25 s there (#1540).

Checking less often was the obvious saving. It would change the premise:
traffic would no longer be checked on every poll. Instead, each check reads
first the descriptor number that held the socket last time.

- If that descriptor still names the socket, the daemon holds it, which is
  the same yes the whole table would give.
- Any other reading of it falls back to the whole table, as before. That
  covers a closed descriptor, or a number reused for something else.
- The table also finds a socket the daemon moved to another descriptor, and
  that descriptor is remembered next.

The remembered number is never an answer by itself.

The process checks around the read, and the sock_diag peer check, are
unchanged.

<a id="dec-1550-1"></a>

**DEC-1550.1. A native run checks its premises per request and per step, not on every read: the attach stream before each write, the target's sole holder once per check, the scope once per resolution.**

#1540 measured a producer run at about 25 s, about 17 s of which went to
re-verifying the same premises. DEC-1540.1 made each check cheaper without
changing what it establishes. This entry lowers how often three of them run.
Each change gives up a short window, between two full checks, in which a
change that appears and disappears again is not seen.

- **The attach stream's daemon end is checked before each write, not on each
  read.** A read is the answer to a write that was checked. The bulk of a
  capture arrives in thousands of reads; a run makes about 175 API requests,
  so nearly all of its 17,000 daemon checks were stream polls. Giving up the read window requires dockerd
  itself to pass its end of the stream to another process mid-response, and
  dockerd is inside the provisioning trust boundary (RESOLVER-RUNTIME).
  Opening the stream and every API request are checked as before.
- **A target check observes the socket's sole holder once, before the
  identity query.** After the query, it confirms only that the socket is
  still the same inode and the retained owner still holds it, reading the
  descriptor that held it as DEC-1540.1 does for the daemon. Only that yes
  answers; anything else is the full observation, as before, which also finds
  a socket held in a worker's own descriptor table. A target witness checks
  the same way. The window given up is a
  second holder that appears for the length of one identity query and is gone
  at the next check's opening scan. Producing that needs root on the host, and
  the holder scan was never exhaustive (DECISIONS 533). In the CI fixture the
  service's PID namespace is the host's, so each scan walked every task on
  the host; a run made 60 of them.
- **A resolution re-qualifies the scope once, after its last read and before
  its outcome is sealed.** The steps before that, after compilation and after
  the desired capture, check the runtime, the channels, exclusivity and the
  target binding, as every check does. They publish nothing, and a scope
  change that is still in place when the last check runs refuses the run as
  before. Before compilation the scratch session re-enters the deployer
  `qualify` sealed, so the compilation's role does not depend on the skipped
  requalification. An explicit check still re-qualifies every time.

What stays caught is every change that is still in place at the next full
check: a restarted process fails its lease, a restarted engine its identity
query, a replaced connection its cookie or TLS session. Under #1528 the
measured profiles are the advanced tier, so this cost falls only on users who
choose them.

<a id="dec-1559-1"></a>

**DEC-1559.1. What a session this run retired still holds stays this run's
until it leaves: its forwarder's tasks, matched by the PID namespace its
guard's lease holds open; its two socket ends; and its engine session row.**
Within a run, a step finishes with its administrative or scratch session and
retires it. The connection is dropped at once, but three things go away only
when the processes holding them exit:
- the forwarder's tasks in the engine's network namespace (the container
  itself is removed at cleanup);
- both ends of the session's socket in the engine's TCP table;
- the backend in the engine's session list.

Each check knew only the live sessions. So whenever the run's next check came
before those processes exited, it read the run's own leftovers as an intruder
and refused for good. On CI this showed up as `Containment(Accounting)` on the
supplied producer tests. For an afternoon it failed most runs of
`resolver (pg, second)`, `master` included (#1559).

Retiring now records the session's guard lease, its socket pair and its
session key. Each check treats them as this run's own:
- The network census accepts a task whose PID namespace is a retired guard's
  namespace. It is matched by identity alone, without the liveness check a
  live anchor gets, because the guard may already have exited. That is still
  exact. The lease holds the namespace file open, so the namespace is never
  freed and its identity cannot be given to anyone else's. And a PID
  namespace whose init has exited admits no new process.
- The socket census skips a retired pair's inodes. A retired pair is neither
  foreign nor required, so a live session's missing end is still
  `MissingChannel`. Socket inodes come from the kernel's running counter and
  are not reissued within a run's lifetime.
- The session list must still report every live session. Any further key must
  be a retired one.

Both the supplied and the container profiles retire this way and record the
same things. The trust argument for live forwarders (#681) carries over
unchanged.

Waiting in the fixtures was rejected, as was having the product retry the
refusal. The refusal was the product misjudging its own run, the same check a
user's `plan --db` makes after the same retirement. The accounting part was
the observed failure. A review of the first fix showed that the socket census
and the session list are the same race one gate later.

The tests:
- `a_retired_session_may_linger_but_never_answers_for_a_live_or_foreign_one`
  holds the session-list rule.
- `a_retired_forwarder_still_in_the_engines_network_is_this_runs_own` uses
  the dedicated-server fixture. It sets a session aside exactly as retiring
  does, but holds the session's stream open, so everything it holds is
  certainly present. The test checks that the network census and the socket
  census each refuse without the retired record, and that the run's whole
  check passes with it.
<a id="dec-1515-1"></a>

**DEC-1515.1. A selected resolver runs only when the lightweight assessment needs it; with none selected, ADR-0013 keeps deciding.**

SPEC 9.3.2 refused deployable output whenever a required resolver was
"unavailable", which reads as including "not configured". ADR-0016 also says
existing protections stay until a tested replacement exists. The maintainer
decided (2026-09-28, on #615) that only a **selected** resolver can refuse a
plan. Refusing every plan that raises a binding question would refuse almost
every project with a view the moment a column arrives, for want of a tool it
never asked for. Connected planning therefore has three cases, separate in
code (`resolution::Case`), output and tests:

- **Case 1: no resolver selected.** The assessment does not run. ADR-0013's
  candidate rebuild and the unmanaged-dependent gate decide, the plan stays
  `PlanAnalysis::Ordinary`, and the report carries no resolver field, so
  nothing claims a resolver answered.
- **Case 2: selected, not needed.** The ordinary plan, with nothing the
  resolver owns opened: no fingerprint key, Docker socket or scratch
  connection. The summary keeps `resolver_selection.status: not_acquired`
  and adds `resolver_assessment` with `need: not_needed`.
- **Case 3: selected and needed.** The key is read first, so a missing one
  costs no container. Then `resolver::server::produce` runs. The answer
  splits as DECISIONS 485 and SPEC 9.8 do:
  - **Findings (exit 2):** an unresolved declared surface, an analysis scope
    measured incompatible (`Error::Incompatible`, split from an unreadable
    one), a supplied server measured short of its profile, an engine with no
    binding adapter (SQL Server), a selected profile whose runtime this host
    cannot provide, and a missing key.
  - **Unanswerable (exit 1):** connecting, acquiring, starting, an
    unreadable scope and an unconfirmed cleanup.
  - **An answer** is not yet published: `resolver.publication-unavailable`,
    writing neither file, until #1516 adds the fresh recheck.

**The assessment** is a pure function of the typed plan
(`pbps_diff::resolver::assess`); it reads no catalog. The questions are the
surfaces the target holds and the plan keeps.

- **Rebuild:** a surface the plan recreates from its own declaration,
  including one whose table or column it replaces under a new recorded UID.
- **Unaffected:** every other surface, but only when no change in the plan can
  move a name lookup. Such changes are relations, columns and their types,
  index names where they share the relation namespace (PostgreSQL, not SQL
  Server: DECISIONS 453), modules, and schema grants (a lookup skips a schema
  its role may not use). The list is an exhaustive match, so a new kind of
  change is classified rather than defaulted.
- **Resolve:** every other surface when some change can.

The maintainer chose this coarse rule (2026-10-05) over narrowing by path,
dependency or name. Each narrowing needs reasoning ADR-0016 leaves to the
engine: a qualified overload call, column notation, a relation-namespace
arrival. A wrong narrowing is a silent wrong answer; a wide one costs a
resolver run the project opted into by selecting one.

**ADR-0013's candidate rebuild of an unchanged module is a question, not an
answer.** Read as proof, it would answer the very question the resolver
exists to ask. On the resolver's path the differ therefore adds no candidate
rebuilds (`Rebinding::Evidence`). `pbps_diff::resolver::plan` and the
producer's scope request share that plan (`resolver::ordinary`). A module is
rebuilt there only when the evidence shows its binding moving, or a managed
input being replaced. This is the motivating pair: the irrelevant arrival no
longer rebuilds the view, so its unmanaged dependent no longer refuses the
plan, while the view whose binding moves is rebuilt. Ordinary planning keeps
the candidate rule unchanged.

**The seam is profile-neutral** (#1528). The cases, the assessment, the key
and the refusal classes hold for every profile; only the producer behind
`resolution::resolve` is profile-specific. Today's producers are the measured
profiles, which bind the target by observing its engine service
(DEC-1514.1); that same-host premise is theirs, not resolution's. An
operator-trusted profile plugs in beside them without reshaping the cases.

<a id="dec-1528-1"></a>

**DEC-1528.1. Selecting a resolver gives the operator-vouched resolver; the
measured profiles are frozen.** The measured profiles were built to prove
their own isolation. That needs root, a same-host engine observed through its
socket, executable identity and verified channels, and it still fails on any
existing database whose managed objects reference anything outside the
managed set. #1616 measured three real schemas: no tier answered any of them,
because the scratch compile itself failed. So the default must be one an
ordinary CI runner or laptop can use, and it must answer partial adoptions.

**Three tiers.**
1. No resolver: ADR-0013's conservative rebuild. This stays the default
   (ADR-0013).
2. The operator-vouched resolver: the selection whenever a resolver is
   selected without naming a profile.
3. The measured profiles: frozen now, and to be removed by #1636 once the
   operator-vouched resolver covers every path.

**The operator vouches for what pbps does not measure:** the scratch's
isolation, the confidentiality of what it compiles, and its channels. Both
connections use whatever TLS the operator configured. The evidence names the
profile, so a reviewer can always tell a vouched answer from a measured one.

*Amended by [DEC-1672.1](#dec-1672-1): the target is told from scratch by the
engines rather than the strings, a scratch on the target's cluster needs a
confined account, and the account decides the layout. The cluster
identifier read below needs no privilege after all.*

**It keeps exactly two separation checks.** The first runs before the
run-owned database is created; the second reads that database once it is
created, before any other DDL.
- **Scratch is never the target:** its host, port and database are not all the
  target's, its credential variable differs, and there is no fallback to
  target credentials. That is the mistake an operator can make by accident,
  and it is cheap to catch.
- **Scratch is empty, read in the run-owned database as created rather
  than in a template** (scratch is cloned from `template0`, not `template1`): a
  polluted scratch changes what the declarations bind to.

A third check, that scratch is another engine instance (`system_identifier`),
was dropped. It needs a privileged read, and it guards against a choice the
operator already vouched for. So a scratch database on the target's own
cluster is allowed.

**The shared compatibility qualification is not one of the things vouched
for** (#610, #611). It compares the facts both engines report: version and
build string, extensions, encoding, collation and the deployment context.
These decide whether scratch binds a name the way the target would. That
is a question about meaning, not about isolation, and every reported fact
can be compared. So it runs for the operator-vouched resolver as for every
other, and an incompatible or unreadable fact refuses (#1652 review).

What it cannot compare is executable content. Reading it needs the
observed process (DEC-1514.1, DECISIONS 520), and the target may be remote.
So two builds that report the same facts are taken to bind alike, for
example a same-version build with a parser hook. That much is vouched for
(#1657).

**The scratch database takes the target's encoding and locale.** The encoding
decides how a name is cut to the 63-byte identifier limit (#1627, #1640). A
scratch in another encoding would answer for another database. This is not a
user option.

**Objects outside the managed set are staged from a reviewed baseline,
compared with the target.** Leaving them out (managed-only) fails every
partial adoption, which is #1616's finding. Reconstructing them by reading
their full definitions sends routine source no reviewer approved.
- The baseline is a SQL file in the repository. It runs on scratch only.
- **It runs whole and first, before any managed object is staged** (#1664).
  It runs as the setup role, in its own session. *Amended by
  [DEC-1673.1](#dec-1673-1): it runs after the authorization reproduction,
  still before any managed object, in both layouts.*
  - An earlier draft interleaved it with the managed declarations, so that
    an external routine could take a managed table's row type. That forced
    a confined role to keep the baseline away from objects already staged.
    Review then found, one round at a time, a legitimate external object
    the role could not create: a foreign key, a routine over a managed
    type, a cast, an operator or aggregate. Each needed one more privilege,
    and each grant opened a path back into managed state.
  - Run first, the baseline meets no managed object, so no privilege rule
    is needed, and any SQL may be written.
  - The same order is its contract: a baseline's statements name nothing
    managed. A legacy view over an adopted table is written as a shape
    view. An object whose own shape uses a managed type is left out:
    scratch needs it only in the chain below. A statement that fails names
    itself and the remedy (#1652 review).
- **The cost is a chain through the boundary.** A managed object binds to an
  external one whose compared shape names a managed object: a column,
  attribute or argument of a managed type, a managed parent relation, or a
  cast over a managed type. Such a chain
  refuses, naming it, with two remedies: adopt the middle object, or select
  no resolver. A view's query and a routine's body never form a chain, since
  neither is compared; a view over managed tables is staged as a shape view
  (#1652 review).
  - Measured on pagila, AdventureWorks and GitLab: no adoption split by
    kind (tables first; tables and types; views and routines) or by schema
    produced one. Only foreign keys and triggers pointed back, and neither
    is compared.
  - Random half-splits do produce them, through columns typed with a
    shared managed domain.
  - Automatic fill, the third step, generates each object itself. It can
    order them between managed objects from the target's `pg_depend`,
    without parsing SQL, which lifts the refusal for what it fills.
- **Every object it creates is compared with the target, by what a
  creation-time binding can read.**
  - Compared: an object's own class properties as the manifest
    fingerprints them; of a relation's children, its columns, the
    primary-key and unique constraints and indexes a `GROUP BY` or
    `ON CONFLICT` relies on, and its inheritance and partition parents, which
    a row-type coercion such as `c::ext.parent` relies on (#1652 review).
  - Not compared: foreign keys, CHECKs, defaults, triggers, policies, rules,
    non-unique indexes, nor the source text of a routine's
    body or a view's query.
  - So a baseline may omit what only guards or computes, and the common
    back-pointing foreign key and trigger need not be staged. Earlier
    drafts listed compared properties of their own and missed one per
    review (routine defaults, column collations); the manifest's
    definition, cut to what binds, ends that. The recheck still compares
    the target's complete fingerprints.
- **A view is staged as a shape view** (its output columns over typed NULLs,
  returning no row), **never as a table.** A table's system columns change
  what a name binds to. Measured on 18: `v.xmin`, with a function
  `xmin(ext.v)` in scope, binds the function on a view and on a shape view,
  but the system column on a table of the same columns. This replaces "a
  view becomes a table of its output columns" in the design on #1528; the
  point, shapes only and never the original SQL, is unchanged.
- **Everything the baseline leaves behind is accounted for.** An uncompared
  object, a mismatch or a baseline object in the managed set refuses. The
  compatibility qualification reads scratch after the baseline, so a
  setting it changed must match the target too. A wrong or stale baseline
  therefore refuses instead of answering for a database that does not
  exist.
- pbps itself never sends routine source. A routine reaches scratch only
  through the baseline, under what the operator vouches for.
- Two later steps reuse the same comparison: a reviewed draft generated from
  the target (shapes only; a view as a shape view of its output columns), then
  automatic fill of missing shapes, where the baseline wins on overlap.

**Naming.**
- Users see the operator-vouched resolver as plain "resolver".
- SPEC, ADR, DEC text and code always call it the operator-vouched resolver,
  `vouched` (the `Vouched` variant, tests prefixed `vouched_`).
- The frozen tier is "the measured profiles". Containment, process and socket
  observation, executable identity and verified channels belong to them
  alone.
- Text written before this entry that says "resolver" for those means the
  measured profiles. That covers SPEC §9.3.2 and ADR-0016 as first written,
  and issues and entries such as DEC-1514.1, #1541, #1542, #1404, #1411, #617,
  #619, #620 and #1381.
- A reused bare word would let a later reader carry a measured guarantee over
  to a profile that makes none.

Recorded in SPEC §9.3.2 and ADR-0016's amendment. The design and the
maintainer's decisions are on #1528. Pinned by the acceptance tests ADR-0016's
amendment lists, which land with the producer.

<a id="dec-1672-1"></a>

**DEC-1672.1. The operator-vouched resolver tells its scratch from the target
by the engines, and the scratch account decides the layout.** Implemented by
#1672 on the maintainer's decision on #1667.

**The target is told from scratch by the engines, not by the strings.**
*Amended by [DEC-1685.1](#dec-1685-1): the cluster identity decides first, and
the target connection must reach the cluster the plan was read from.*
- Two connection strings can spell one server two ways (`localhost` and an
  address, a DNS alias, a pooler), so comparing host, port and database
  answers the wrong question.
- **Each session marks itself.** Each sets `application_name` to a
  run-generated token, and the scratch session reads `pg_stat_activity` for
  both tokens. Any role sees another session's `pid` and `application_name`
  there; only its query and timings are hidden (measured on 16 and 18).
  - A target mark the scratch session sees, on the target's backend, is the
    same cluster. On the target's own database as well, it is the target, and
    the run refuses.
  - The scratch session must see its own mark. Otherwise the view shows
    nothing on that cluster, and "not seen" would read as "another cluster".
  - **Both sessions hold a transaction across the check**, and the marks are
    transaction-local. A transaction-pooling proxy releases a backend
    between transactions, so without one the scratch session could be handed
    the target's backend, overwrite its mark and read "another cluster"
    (#1678 review).
  - **The run keeps the scratch backend it checked.** The same transaction
    records that backend: its process ID, its start time and its
    postmaster's start time, which a session reads about itself. A
    connection keeps its socket, not its backend, so the supplied layout
    rechecks it in the transaction that holds its checks, and again before
    compiling. It refuses if the backend moved, and asks for a direct or
    session-pooled connection. The cleanup's `DROP OWNED` runs in one
    transaction with that check, so it is never sent to another backend
    (#1678 review).
  - The identity's times are compared as epochs. Their text follows
    `TimeZone` and `DateStyle`, which the compile pins, so text would make
    one backend read as two.
- **Rejected: a `pg_database` row with the target database's name and
  OID.** Two clusters started from one image with one `POSTGRES_DB` hold
  identical rows, which is an ordinary CI layout. That check would call them
  one cluster and refuse a valid setup.
- **Rejected: `system_identifier`.** A cluster restored from a physical
  backup, or an image with its data directory baked in, shares it.
  - DEC-1528.1 dropped this check because it needs a privileged read. That
    premise was wrong: `pg_control_system()` is executable by `PUBLIC` on 16
    and 18. It is still not the separation check, for the reason above.

**On the target's cluster, the scratch account must be confined** (#1667).
- Confined means nothing the account can do reaches outside its
  database. A compiled definition runs before the plan is approved, so
  whatever the account can do, a declaration can make it do (#1678
  security review).
  - **What it can use.** The privileges of every role it can `SET ROLE`
    to, itself included, of every role one of those inherits from, and of
    PUBLIC. `SET` chains start at the session user, so a role reached by
    `SET` and then inherited counts though neither `USAGE` nor `SET` from
    the login reaches it (measured on 16 and 18; #1678 review).
  - **Attributes.** Neither the account nor any role it can `SET ROLE` to
    has `SUPERUSER`, `CREATEROLE`, `CREATEDB` or `REPLICATION`. A
    replication slot holds WAL for the whole cluster (measured on 16 and 18
    for a non-superuser after `SET ROLE`). A role it can become is as good
    as holding the attribute. The attributes are never inherited, so a
    membership granted `SET FALSE` does not count: the login can neither
    become that role nor use its attribute (#1678 review).
  - **Predefined roles.** It can use no predefined role outside a short
    list whose privileges stay in the database or only read statistics and
    settings: `pg_database_owner`, `pg_read_all_data`,
    `pg_write_all_data`, `pg_maintain`, `pg_monitor`,
    `pg_read_all_settings`, `pg_read_all_stats`, `pg_stat_scan_tables` and
    `pg_use_reserved_connections`. Every other one is refused, a role a
    later version adds included, until it is known. A predefined role's
    privileges are inherited, so inheriting one counts: measured on 16 and
    18, an `INHERIT TRUE, SET FALSE` membership of
    `pg_execute_server_program` runs `COPY ... TO PROGRAM`.
  - **Shared objects.** No role it can use, nor PUBLIC, holds authority
    over a shared object other than the database it is in:
    - ownership of another database or a tablespace;
    - `ADMIN OPTION` on a role;
    - a grant option on a database or tablespace;
    - `ALTER SYSTEM`, or a grant option, on a parameter.

    Each lets a compiled definition write outside the database:
    `ALTER DATABASE` through an inherited membership of its owner, `GRANT`
    of the role, `GRANT` on the database (measured on 16 and 18; #1678
    review). A subscription is the exception: only a session in its own
    database can alter or drop it (measured), and one in this database is
    the emptiness check's. On another cluster none of these is the
    target's, so they are not checked there.
  - **Other sessions.** It can use no login role but its own, and it is
    not the target session's login. A backend may be cancelled or
    terminated by any role with its login role's privileges, from any
    database (measured on 16 and 18 through an `INHERIT TRUE, SET FALSE`
    membership; #1678 review). The scratch login's own sessions elsewhere
    are the operator's to keep apart: it is the scratch database's login.
- Reproducing the deployer's authorization creates roles server-wide, some
  possibly `SUPERUSER`. On a shared cluster that is a write to the target's
  cluster, and only an account that cannot make it is safe there.
- An unconfined account on the target's cluster refuses before any write,
  naming the attributes and memberships to remove.

**The account decides the layout.**
- **Run-owned.** A login that is itself a superuser, on another cluster,
  gets the measured run's
  layout: a run-owned login and a database from `template0` with the target's
  recipe, the deployer's authorization reproduced, and a compile as the
  reproduced deployer. All of it is dropped afterwards.
  - Only a superuser. A `CREATEROLE` login is granted `ADMIN` on the roles it
    creates but not `SET` (the default `createrole_self_grant`). So it can
    neither hand them the database nor replay grants as them, and it cannot
    reproduce a superuser deployer at all (#1678 review). It takes the
    supplied layout instead.
  - Nor a member of a superuser role. `SUPERUSER` is not inherited and the
    run never `SET ROLE`s, so it runs without it. Membership still makes the
    account unconfined on the target's cluster.
- **Supplied.** Any other account compiles as itself in the database its
  connection names. *Amended by [DEC-1708.1](#dec-1708-1): the database is
  put into a declared standard state at the start of each run and back into
  it at release.*
  - "As itself" is enforced: the first statement on every connection the
    run opens as the scratch login is `SET ROLE NONE`, the run-owned
    layout's provisioning connection included. Every step that switches role
    and back returns with `SET ROLE NONE` too, never `RESET ROLE`, which
    returns to the role the login's defaults name.
  - A connection the run opens as a login it created carries none of the
    operator string's startup `options`. Those are the operator's session
    settings for its own login: a `-c role=` there would be refused for
    the new login, and the new login gets the settings the run gives it
    (#1678 review). A role set by the login's defaults or its
    connection options would own what the run creates, out of reach of
    `DROP OWNED BY SESSION_USER`. It would also hide the session's own
    backend timings (#1678 review).
  - It must own that database.
  - The database must hold nothing initdb did not create: no object at or
    above `FirstNormalObjectId`, a subscription created in it included,
    and no large object at all. A large object's OID is its creator's to
    choose, so no cutoff applies, and initdb makes none (#1678 review).
  - **Every write goes through the connection the checks were made on**,
    the cleanup included. A second connection from the same string need not
    reach the same server: a name may resolve to several hosts, or to a
    balancing proxy. `DROP OWNED` there would empty something unchecked
    (#1678 review). The cleanup first ends a failed transaction and resets
    the role.
  - The deployer's role and database defaults become session settings. The
    path, the preload lists and any setting the login may not set are left
    for the comparison to report. So is a setting the session took from its
    startup packet: the target's session, through the same driver, gets the
    same override. The driver always sends `client_encoding=UTF8`, so a
    stored `LATIN1` never takes effect on the target either (measured on 16
    and 18; #1678 review).
  - Each replayed value is an `E'…'` literal with its backslashes and
    quotes doubled. The replay runs before any framing pins
    `standard_conforming_strings`, and the login's own default may turn it
    off. Under that, a plain literal's backslash escapes its closing quote,
    and the rest of a stored value would run as SQL (#1678 review).
  - No role is reproduced. A deployer that differs in schema visibility
    refuses through the compatibility comparison.
  - `DROP OWNED BY SESSION_USER` empties the database afterwards, whether
    the run answered or refused.
  - **Nothing outside the database is within the cleanup's reach.**
    `DROP OWNED` acts on the shared dependencies recorded on the login, so
    the run reads those (`pg_shdepend`) before compiling, once the database
    is in its standard state (DEC-1708.1), and refuses,
    naming them, while any remains other than the run's own. These count:
    every entry in this database, and every shared entry other than
    ownership. A privilege or membership is revoked; a database, tablespace
    or subscription the login owns is not dropped. The login's own entry on
    the database it compiles in is the run's own.
    - Measured on 16 and 18, this one read covers each case review found
      one at a time before it: a grant to the login on another database,
      tablespace or parameter; a role membership the login granted, to
      another role or to itself; an object it owns here, a large object
      with a chosen low OID included (#1678 review).
    - Left out, as measured: ownership of another database, which
      `DROP OWNED` keeps, a grant the login made on another database's ACL,
      and a membership granted to the login.
- **The cleanup confirms the database is empty.** After `DROP OWNED`, the
  emptiness inventory is read again, and anything left fails the run,
  named, instead of returning a plan. A compiled definition may `SET ROLE`
  to a role the login can become and create objects that role owns, which
  `DROP OWNED BY SESSION_USER` does not reach. `pg_database_owner` is such
  a role for every owner, and `DROP OWNED BY pg_database_owner` is refused
  ("required by the database system"; measured on 16 and 18), so refusing
  such roles up front cannot cover it (#1678 review).
- **The cleanup also reads the login's own defaults.** A confined login
  can still `ALTER ROLE CURRENT_USER [IN DATABASE ...] SET` its defaults,
  and they outlive the database's contents; its connection limit,
  validity and comment it cannot change (measured on 16 and 18). The run
  reads them before its first write and again after `DROP OWNED`, and a
  change fails the run, named (#1678 review). Its password is the one
  self-change the login cannot read back: the next connection fails on it.
- **The deployer's unusable schemas are given up.** The supplied login
  owns every schema it compiles in, so it uses all of them. For each
  in-scope schema the deployer cannot use once the plan's grants and
  revokes have run, the login revokes its own `USAGE`. An owner may, and
  the schema then leaves its effective path as it leaves the deployer's
  (measured on 16 and 18). Otherwise the comparison sees a schema the
  deployer will not, and a valid plan is refused (#1678 review).
  - initdb's `public` is the one schema a supplied database holds that the
    login does not own. The login reaches it through `PUBLIC`, its
    membership of `pg_database_owner`, and any role whose privileges it
    holds that the owner granted `USAGE`. It revokes all of those as
    `pg_database_owner`. Release grants them back by putting `public` into
    its standard state, and fails the run, named, if it is not then
    standard (DEC-1708.1).
  - What no per-schema revoke reaches refuses the run, named, before
    anything compiles: `pg_read_all_data` and `pg_write_all_data` grant
    `USAGE` on every schema (measured on 16 and 18), and an entry another
    grantor made is not the owner's to revoke. The schema would otherwise
    stay on the login's path while it leaves the deployer's, and every
    comparison would be a mismatch (#1678 review). What was given up is
    still granted back.
  - The path read that compares visibility runs before any framing pins
    the string mode, so its literal is the setting-independent `E'…'`
    form. A backslash in a schema name otherwise took the schema off the
    path under the login's `standard_conforming_strings = off`.
- **Why ownership is required.** `DROP OWNED` also revokes what was granted
  to the login on the database, and only an owner keeps its rights through
  that.
- **`DROP OWNED` never runs as a superuser.** A superuser either provisions
  (another cluster) or refuses (the target's), so it never reaches this
  layout. Run as the bootstrap superuser, `DROP OWNED` would reach every
  object initdb made.
- **A run that dies part-way** leaves the supplied database non-empty. The
  next run then refuses on emptiness instead of compiling over the
  leftovers. What it changed of `public` and the database's own properties
  the next run puts back into the standard state (DEC-1708.1).

**The comparison is rule `pg-reported-scope-v1`:** every catalog fact
`pg-analysis-scope-v1` compares, and no executable.
- Evidence naming the vouched runtime must name this rule, and measured
  evidence the other. A rule that claims coverage the run did not have is
  refused by the artifact reader.
- **The build string, `server_version`, is recorded, not compared.** It
  names the packaging as much as the build: a managed or distribution-packaged
  target and a container scratch of one version report two strings
  (`18.6 (Debian 18.6-1.pgdg13+2)` from the official image). That is the
  common pairing, and refusing it would refuse most real setups. The version
  number, extensions, collations and settings, which decide binding, are
  compared. A packaging that patched name resolution apart within one
  version is part of what the operator vouches for. A differing string is a
  named limitation of the report and is in the build fingerprint; an
  unreadable one is unknown (maintainer's decision on #1678).
- The build fields carry keyed fingerprints of what each engine reports: its
  version number and build string, and its installed extensions at their
  versions.

Recorded in SPEC §9.3.2 and ADR-0016's amendment. Pinned by the `vouched_`
live tests in `resolver::server::vouched`.

*Amended by [DEC-3437.1](#dec-3437-1): of the version number only the major is
compared, so a patch release apart is accepted like another packaging, and the
rule is `pg-reported-scope-v3`.*

<a id="dec-1685-1"></a>

**DEC-1685.1. The resolver binds the target by its cluster identity, read at
planning; a scratch connection's session pinning is operator-vouched.**
Decided by the maintainer on #1685.

**The problem.** A connection string names an address, not a server. One
name can reach more than one cluster: through DNS round-robin, a balancing
proxy, or a cloud reader endpoint. DEC 229 already refuses a string that
names several hosts, but not a single name in front of several clusters.
- The resolver opened a target connection of its own for the separation
  check. That connection could reach another cluster than the planning
  read, and the marks would then read "another cluster".
- A superuser scratch on the cluster the plan was read from would then
  provision roles and a database there (#1678 review; reproduced live: with
  the check removed, the run answers).

**The rule.**
- **The planning read records the target's `system_identifier`** when a
  supplied server is selected; the Docker profile does not read it and so
  does not demand its grant (#1718 review). It comes from
  `pg_control_system()`, which a plain login may execute by default
  (measured on 16 and 18). initdb chooses the identifier, so it names the
  cluster a connection reached, not the address that reached it.
- **The resolver's target connection must report the same identifier**, or
  the run refuses before any scratch write, naming both identifiers.
- **A scratch reporting the target's identifier is on the target's cluster**,
  whatever the marks show. A physical standby must share its primary's
  identifier to replicate, and keeps the primary's database OIDs. So a
  scratch on the primary with the target connection on a standby, which no
  mark crosses, is the same cluster, or the target itself when the database
  OID matches. Otherwise the marks decide as before.
- **An unreadable identifier refuses, naming the grant**: `GRANT EXECUTE ON
  FUNCTION pg_catalog.pg_control_system() TO` the role that was refused.
  Falling back to the marks would reopen the case above.

**Why not the alternatives.**
- **Keeping the planning connection open for the resolver** binds one `plan`,
  but apply (#616) is another run. The identity has to be recorded anyway.
- **Declaring the target's identifier in `pbps.yml`** repeats what the
  connection string already says: which database to manage. What it would
  add is protection against a wrongly set address, a different problem.
- **Comparing resolved addresses** cannot see behind a proxy.

**What changes the identifier.**
- A failover keeps it: a streaming standby must share it.
- A dump and restore, a logical-replication move or a blue-green switch
  makes a new cluster, so a plan in flight is refused and planning again is
  the remedy.
- #1516's recheck and #616's apply compare against the same identifier.

**The scratch side is operator-vouched.** Transaction pooling on the scratch
connection could still move a write between the backend checkpoints:
- at the checks;
- before compiling;
- in the cleanup's own transaction.

A per-transaction binding was rejected. The residual risk is writes landing
on another backend behind the same operator-supplied scratch connection,
never on the target, which the identity check guards. Like the scratch's
other channels (SPEC §9.3.2), a session-pinned scratch connection, direct or
session-pooled, is part of what the operator vouches for. The checkpoints
stay and still refuse a move they see. The target side's counterpart, a
target connection that stays on one cluster, is DEC-1720.1.

Pinned by:
- `vouched_refuses_a_target_connection_on_another_cluster_than_the_plan_was_read_from`;
- `vouched_refuses_a_scratch_that_may_not_read_its_cluster_identity`;
- `one_cluster_identity_is_one_cluster_whatever_the_marks_show`;
- `an_unreadable_cluster_identity_names_the_grant_only_when_it_was_refused`.

<a id="dec-1708-1"></a>

**DEC-1708.1. A supplied scratch database is put into a declared standard
state at the start of each run and back into it at release; its own ACL is
kept as the run found it.** Decided with the maintainer on #1708.

**The problem.** A supplied scratch database is reused from one run to the
next. Its cleanup was defined by its mechanism: `DROP OWNED`, plus one check
for each change review found it missed. Review on #1678 kept finding one
more change that survived it:
- `public` renamed, re-owned, commented or granted;
- the database's connection limit, template flag, comment or settings;
- the login's own settings in the database.

Each time the cleanup reported success while the next run started from a
changed database, and a run that died before cleanup left the same changes,
which the next run could not tell from the operator's setup.

**The rule.** The scratch database has a standard state: what `CREATE
DATABASE ... TEMPLATE template0` makes, unless the resolver entry declares
otherwise under `standard:`.
- **At the start of a run**, after the separation, confinement, ownership
  and emptiness checks, the run puts the database into it, re-reads it, and
  refuses naming each difference it could not put back. A declared value
  the account cannot apply refuses before the first write: a grant to a
  role that does not exist, or a setting it may not store on its database.
- **At release**, after `DROP OWNED` and the leftover inventory, it puts the
  database back and re-reads it whole. A difference fails the run, named,
  never reported as a clean release.
- **The database's ACL is the exception.** Operators harden it, for example
  `REVOKE CONNECT ... FROM PUBLIC`, and an ACL is awkward to declare. The
  run reads it once the database is standard, and release puts it back to
  that.
- **The run-owned layout** applies the same declared state to the database
  it creates, so both layouts compile under one state. Its connection limit
  goes on last and alone, once the run login's session is open: the
  superuser's own session counts toward the limit though it is not held to
  it, and the reproduction has by then rebuilt what it scopes on that state.

**Why the state is finite.** A persistent change needs ownership of the
changed object or a grant option on it. The database owner acts as owner of
exactly four things in its database:
- **What it creates**, which `DROP OWNED` removes and the emptiness
  inventory proves gone.
- **initdb's objects owned by `pg_database_owner`.** In a database from
  `template0`, the only low-OID object of any owner-bearing catalog not
  owned by the bootstrap superuser is `public` (measured on 16 and 18, and
  pinned by a live test that finds the catalogs by their owner column, so
  a release that adds one fails the test). The standard covers its name,
  keyed by OID 2200, its owner, ACL and comment.
- **The database itself:** its connection limit, template flag, comment
  and settings, for every role and for the login. `ALLOW_CONNECTIONS
  false` on the current database is refused by the engine, and renaming
  needs `CREATEDB`, which confinement refuses.
- **The login's own role.** Its defaults are compared, as before
  (DEC-1672.1); its password stays the documented limit.

**How it is put back,** measured on 16 and 18:
- Every statement runs as the login, never under `SET ROLE`. The owner acts
  for `pg_database_owner`, and renaming a schema also needs `CREATE` on
  the database, which `pg_database_owner` lacks.
- An owner change rewrites the old owner's ACL entries as the new owner's,
  and a superuser's grant on an owned schema is recorded as the owner's, so
  the login can revoke both. An entry another role granted, with a grant
  option, is that role's to revoke, and may carry grants that depend on it:
  the ACL is then left as it is and each such entry is named, for the
  operator to remove.
- Settings are put back one at a time. `ALTER DATABASE ... RESET ALL`
  silently keeps a setting the session may not remove, so only the
  re-read is the verdict.
- A database already standard costs no statement.
- At the start of a run, a database that is not standard is first put
  into its declared state inside a transaction that is rolled back, each
  statement under a savepoint, and read back there. Anything the engine
  refuses, or reads back otherwise than declared, refuses the run before
  its first write. The engine judges each declared value, so a value it
  cannot parse, or one this code spells or reads back wrongly, is named
  before any write instead of after a partial one. A release does not try
  first: its repair is wanted even in part.

**Not covered: a connection limit of 0.** It locks the login out, so a run
that died after setting it cannot connect again, and only a superuser can
lift it. A run that finishes puts it back through the connection it still
holds. The declared limit is `-1` or at least 1.

**Declared settings are operational**, such as timeouts. The settings that
decide the resolver's answer come from the target: the deployer's role and
database defaults are replayed as session settings, which override the
database's.

**A database-wide setting is an explicit every-role slot in the capture.**
Its `pg_db_role_setting` row has `setrole = 0`, which the capture records as
a `pg_authid` identity with no name. Normalizing the compiled side's roles
refused that identity, which refused every scratch database with a setting
of its own, as a declared standard makes it. It is kept as the slot it is.

**Why not the alternatives.**
- **A photograph of each scratch, stored in git.** It is environment
  specific: CI's scratch, each developer's and staging's differ. It would
  have to be retaken on every legitimate change, and the first photograph
  of a scratch an interrupted run had already changed would bless the
  change.
- **More checks on `DROP OWNED`.** That is the mechanism-defined cleanup
  this replaces: each review found the next piece.

**What it replaces.** The give-up's restore of `public`'s grants and the
release-side comparison of its ACL: putting `public` back into the standard
grants back what the give-up took.

Recorded in SPEC §9.3.2. Pinned by the `vouched_` live tests in
`resolver::server::vouched` and the live tests in `resolver::standard`.

<a id="dec-1673-1"></a>

**DEC-1673.1. The baseline runs after the authorization reproduction and
before any managed object; what it created is the difference around it.**
Decided with the maintainer on #1673.

**The problem.** #1664 ran the baseline whole and first, on the empty
database. The run-owned layout then reproduces the deployer's authorization
by dropping and recreating every in-scope schema, `public` included
(#688). A baseline that ran first would lose what it put there. Adopting
the baseline's schemas instead would keep `public`'s template ACL against a
target whose recreated `public` has none, the difference #688 removed.

**The rule.**
- **The file** lies under the project root, named relative to it. An
  absolute path is refused, and so is a relative one that resolves outside
  the root through `..` or a symlink, so a plan never runs SQL the project
  does not hold.
- **Order.** The baseline runs after the reproduction (run-owned) or after
  the in-scope schemas are created (supplied), and before any managed
  object is staged. That is what #1664 protects: the baseline meets nothing
  managed. A baseline that writes into an in-scope schema writes
  `CREATE SCHEMA IF NOT EXISTS`. A baseline that disturbs the reproduced
  authorization is refused by the reproduction's own comparison.
- **What it created** is the difference between two inventories of every
  object initdb did not make, taken around it. A root is an object that
  lives on no other: a table's row and array types, its indexes and owned
  sequences and a range's constructors come with their root. An extension's
  members are no root's parts: each is compared on its own (#1783).
- **USAGE on a schema it created**, an extension's own schema included,
  is the target deployer's answer, reproduced as an in-scope schema's is
  and checked as the compile session.
  The baseline does not grant it: it cannot know a run-owned deployer's
  generated name, and a supplied account owns what it creates, so its
  usage is the owner's and nothing would compare it.
- **Both layouts.** The run-owned one runs it in a fresh session as the
  scratch superuser. The supplied one runs it on the checked connection,
  where every write goes, then `DISCARD ALL`, so its `SET`s do not reach
  the compile on that session. Both run it inside one `REPEATABLE READ`
  transaction pbps opens and commits, on the empty path every pbps session
  pins (DEC-1564.1): the file names its schemas or sets the path, as
  `pg_dump` output does, and a refusal for want of a schema says so.
- **One script** (decided with the maintainer on #1769). The file is sent
  whole, through a `DO` block's `EXECUTE`, and the engine decides where each
  statement ends. `EXECUTE` refuses transaction control (`BEGIN`, `COMMIT`,
  `ROLLBACK`) before it runs (measured on 16 and 18), so the file cannot
  commit part of itself ahead of the checks after it; a simple query could,
  and what it committed, a role included, would outlast the refusal. So it
  is one transaction: a statement that cannot run in a
  transaction block (`CREATE INDEX CONCURRENTLY`, `VACUUM`) is refused by
  the engine, and a refused file leaves nothing. And it is read whole under
  the session's settings when it starts: a setting it changes, such as
  `standard_conforming_strings`, does not change how the rest is read. A
  refusal carries the engine's error, which names the object or token.
- **Nothing outside the scratch database** (decided with the maintainer on
  #1783). Roles, role memberships, role settings and other databases'
  settings, shared comments and security labels, tablespaces, other
  databases, parameter privileges and replication origins are read before
  and after the file. The catalogs are the engine's own list of shared
  catalogs, so one no rule names is read whole; left out are `pg_shdepend`
  (derived from database objects) and `pg_subscription` (created in the
  current database only, where the inventory finds it), and `pg_authid` is
  read through `pg_roles`, which a supplied account may read. Another
  database is compared by its whole row except `datfrozenxid` and
  `datminmxid`, which VACUUM updates in place, past any snapshot. All are
  read under the transaction's one snapshot, so another session's writes
  meanwhile are in neither read (measured on 16 and 18). The second read
  runs after `RESET ALL`, so the file's own `SET`s (a time zone that renders
  a role's expiry with another offset, a timeout) do not make it differ from
  the first. Each is compared by a key of OIDs and its row, never by a
  rendered name, which reads past the snapshot. A difference rolls the
  transaction back and refuses, naming each object, so nothing is left to
  clean up. The scratch database's own settings, attributes and comment are
  its own and go with it; the compatibility qualification reads its
  settings. A role's password is not in the views a supplied account reads,
  and is not compared. The guarantee is about catalog state. On the
  run-owned layout the file runs as the scratch's superuser, which can act
  outside catalogs and transactions (a replication slot, a server file,
  `COPY ... TO PROGRAM`); no read sees that and `ROLLBACK` does not undo it.
  Such effects cannot be listed, so none is checked one by one: they are the
  operator's, under the vouching DEC-1528.1 gives for the scratch's
  isolation, and the file is reviewed in git like the declarations (decided
  with the maintainer, 2026-10-11). Running the file as a non-superuser, or
  only on a Docker scratch, is weighed on #1824 with #1674.
- **The accepted shapes are checked against the sealed capture** (#1755).
  The comparison reads the target once, and the opening capture the plan
  seals reads it again. A writer between them would leave scratch compiled
  against one shape while the evidence seals another, and every later
  recheck compares against that evidence, so none would notice. The shapes
  the comparison accepted are kept, the same projection is taken from the
  opening capture, and any difference refuses as a target that changed
  under the run. Holding one snapshot across both reads is not taken: each
  capture opens its own read-only transaction and refuses a caller's open
  one (`capture::read`), and the
  scratch compile runs between the two, so one transaction would stay open
  on the target for the whole compile.
- **Chains are one hop**, read from the target's `pg_depend` before
  compiling, as §9.3.2 words them. A chain refuses when the compile fails,
  and the refusal names it: the target's dependencies are the current
  declarations', and a desired one may no longer read through it. A
  binder routine is managed by its declared signature, looked up on the
  target, not by its name. A deeper chain fails as a baseline statement,
  since its shape names a managed object that does not exist yet, and that
  failure names the shape-view remedy.

**How it is compared.** Both sides are read with the capture's owned
snapshot, so the identities are those the sealed manifest uses, and the
comparison is a projection of the manifest's properties.
- A root the capture has no identity for (a conversion, a large object, a
  subscription, a default privilege) or a foreign table is refused as
  uncompared. Text search objects have identities since #1786: a parser,
  template, dictionary or configuration by namespace and name, and a
  configuration's mapping row by configuration, token type and order.
- A root with a managed relation's or row type's name is refused as
  managed. A routine is not matched by name, since an unmanaged overload
  may share one; a baseline routine with a declared signature fails the
  compile, which never replaces a routine.
- An enum's labels are compared by their place: the engine's sort keys
  differ with the order the labels were added in.
- **Accepted means compared** (#1783). An object counts as reconstructed
  in the assessment when it was compared itself, or is a part of one that
  was: its row and array types, indexes, owned sequences. Extension
  membership is no such part. **Every part of a compared object is compared
  except what this entry leaves out** (foreign keys, CHECKs and constraint
  triggers, column defaults, triggers, policies, rules, non-unique indexes,
  bodies), however it hangs off the object: by its identity, a reference,
  or the same internal or automatic dependency `carries` follows, so
  whatever the assessment accepts on an object's account was compared. An
  operator class's header, an identity column's sequence and an operator
  family's members are parts like any other. A routine, operator, cast,
  collation or operator family is named in its own right: the types its
  signature names do not hold it, so a routine over a compared type is not
  a part of the type. Each extension member is
  compared on its own, with the roots' projection. A member the capture has no identity for (a
  foreign-data wrapper, as `postgres_fdw` brings) refuses, naming it: a plan that
  reads an extension seals all its members, and the capture refuses one it
  cannot read rather than leave it out. An operator family's operators and support
  routines are compared with it, by strategy and support number. A
  same-named routine the target has, that neither the project nor the
  baseline does, names the routine-source remedy.
- A routine body is checked against the views it writes when it is created
  (measured on 18: `cannot insert into view`, SQLSTATE 55000), so a write
  through a view staged as a shape view fails the compile; that failure
  names the remedy, the view's real definition.

**Answered or not.** A refused baseline is configuration the operator
fixes, like a scratch that cannot be used as configured, so it is
unanswerable rather than `resolver.unresolved`. The routine-source case is
a binding verdict and stays unresolved.

**Why not the alternatives.**
- **Run first, then adopt the baseline's schemas** in the reproduction:
  reopens #688 on `public`.
- **Let the baseline grant USAGE:** wrong for both layouts, above.
- **Take an extension's version for its members.** A member the target
  altered in place, or one the baseline adds with `ALTER EXTENSION ... ADD`,
  leaves the version as it was (#1754's review, #1766).
- **List what to compare, or which shared catalogs to read.** Whatever a
  list missed passed unseen: an operator family's members, an operator
  class, an owned sequence, parameter privileges (#1754's review, rounds 9
  to 17). Listing what is left out instead makes a miss refuse.
- **Detect afterwards that the file ended its transaction.** What it
  committed before ending it is already in the cluster (#1754's review).
- **Compare the shared state across separate transactions.** Other runs on
  a shared scratch cluster create and drop their own roles meanwhile, so it
  would refuse at random.
- **Split the file in pbps** and run each statement on its own. Where a
  statement ends is the server's lexer and grammar, which depend on its
  version and on settings the file can change. A client-side copy refused
  valid files on ever narrower inputs in #1754's review (a `begin` name, a
  continued `E''` string, a qualified `ext.end()` in a `BEGIN ATOMIC` body).
  Letting the engine confirm each cut needs savepoints and protocol rules;
  PostgreSQL's parser as a library pins one version's grammar and adds a C
  dependency; a stricter file format breaks `pg_dump` output.

Recorded in SPEC §9.3.2 and ADR-0016's amendment. Pinned by the
`vouched_` baseline live tests in `resolver::server::vouched`, and by the
tests in `resolver::baseline` and `resolver::capture::staged`.

<a id="dec-1674-1"></a>

**DEC-1674.1. A Docker entry is the operator-vouched resolver on a
container pbps starts for the run; either kind's baseline may be allowed to
write outside the scratch database (#1674).** A `kind: docker` entry ran the
frozen measured profile `linux-amd64-v1`, and #1636 cannot remove the
measured profiles while it does.

- **What the container is.** A PostgreSQL server started from the entry's
  `image` through the runner's own `docker` command, which may be Docker,
  rootless Docker or Podman. Its port is published on loopback only and
  its superuser password is generated, so the run is DEC-1672.1's
  run-owned layout. Every check a server entry gets still runs: the
  container is a separate cluster by construction, but a check skipped
  because it "cannot fail" is one nobody re-reads when that stops being
  true.
- **The operator vouches for the image and the runtime**, as for a server
  (DEC-1528.1): containment, isolation, log handling, channels. The
  evidence records the image reference as configured and claims no
  digest. A digest pbps read from the runtime would be one more unverified
  claim, and pinning or verifying images is outside this entry.
- **The target is bound for a Docker entry too** (DEC-1685.1). The measured
  profile bound it by process observation, so the planning read recorded
  no `system_identifier` for a Docker entry; now it does, and the run
  checks it before starting anything.
- **The container is removed whatever the outcome.** The run names it
  before asking for it, so one a failed or cancelled `docker run` created
  is still the run's to remove. `kill`, then `rm --force --volumes`, then
  a read that confirms it gone: only the runtime's "no such container" is
  absence, and anything else fails the run naming the container, as any
  unconfirmed cleanup does. `kill` first, because `rm --force` waits out
  the runtime's stop grace; `--volumes`, because the image declares its
  data directory a volume, which `rm` alone leaves behind (both measured
  under Podman). The release reads the volumes first and confirms each
  gone too: Docker deletes the container's record before its volumes and
  only logs a volume it could not delete. A `docker run` that did not
  finish is never a clean release, because the daemon may still complete
  the create; the container is named, to be removed if it appears. A run
  that ends otherwise, by a panic or a cancelled future, still asks for
  the removal from a drop guard, which does not wait on the runtime. That
  is best effort: a create still in flight when it runs can land after
  it. Every scratch container carries the label `pbps.resolver=scratch`,
  so such a leftover is found with `docker ps --all --filter
  label=pbps.resolver=scratch`.
- **`outside_writes: refuse | allow`, on both kinds.** `refuse`, the
  default, is DEC-1673.1's rule. `allow` skips the before-and-after
  comparison of the shared state, and keeps what the baseline wrote there:
  a Docker scratch drops it with its container, and on a server scratch it
  is the operator's to clean up. In the supplied layout, the defaults the
  baseline gave the login are the release's starting point, so the check
  that the compile changed none still runs; `DROP OWNED` at release still
  revokes a membership the login granted, which is cleanup the supplied
  layout cannot skip. The choice is the user's and is sealed
  into the evidence, which `explain` shows. A role the target lacks is
  then not caught here; #1516's target-side checks catch it.
- **Docker is the documented default.** The documentation and the example
  configuration lead with a Docker entry; a server entry is for a managed
  target no community image matches, a CI without a container runtime, or
  an engine with no Linux image. `kind` stays required.

**Why not the alternatives.**
- **Keep the measured profile for Docker.** It brings admission,
  containment and observation the one resolver does not claim, and blocks
  #1636.
- **Let the kind decide the outside-write check**, off for Docker because
  the container goes away. The kind says where the scratch is, not whether
  the user meant the baseline to create a role; a missing role would then
  show only on one kind. The switch says it, for both.
- **Clean up a server scratch's outside writes.** pbps cannot tell a role
  the baseline created from one another run created meanwhile on a shared
  cluster without the comparison `allow` skips.
- **Derive the image from the target's version, and pull by default.**
  Left for after this issue: the image is the operator's to vouch for, and
  a guessed one is a claim nobody made.

Recorded in SPEC §9.3.2. Pinned by the `vouched_docker_` live tests and
`vouched_baseline_outside_writes_allow_keeps_a_created_role` in
`resolver::server::vouched`, and by
`either_kind_takes_a_baseline_and_an_outside_write_choice` in
`pbps-config`.

<a id="dec-1636-1"></a>

**DEC-1636.1. The measured resolver profiles are removed; the resolver the
operator vouches for is the only one, is called plainly "resolver", and
runs on every platform pbps supports (#1636).** #1528 froze the measured
profiles (DEC-1528.1) after #1616 found that they answered nothing the
other resolver could not, on three real schemas. The baseline (#1673)
replaced their source transfer, and the Docker scratch (#1674) their Docker
profile.

- **What went.** The profiles `linux-amd64-v1`, `linux-dedicated-v1` and
  `linux-dedicated-pg16-v1`, and everything only they used:
  - containment and admission;
  - process and socket observation;
  - executable and library identity, including the rule
    `pg-analysis-scope-v1` that compared them, SQL Server's executable step
    and `doctor`'s requirements for them;
  - the native target capture and its runtime-input capability;
  - the stream transport into a private channel;
  - the peer-verified connection type (#607), which refused any string not
    asking for a verified handshake. The resolver uses whatever TLS each
    connection string asks for, and the TLS fixtures now pin the ordinary
    connection's verification instead;
  - the root-only CI job and its fixtures.

  `ResolverRuntime` keeps one variant. `Container` and `Supplied` are
  deleted, not kept as variants that refuse on read: there is no release
  and so no saved plan to protect, and a variant that no longer exists
  fails to deserialize, which is itself a refusal.
- **The distinction ends with them.** "Operator-vouched" named the resolver
  against a measured one. With nothing measured beside it, the word only
  suggests a second resolver. Code, tests, user text and living docs say
  "resolver". The evidence's runtime tag is `scratch`, and `explain` prints
  the scratch's kind. DEC entries keep their words.
- **A removed profile is refused by name.** A `--resolve-with` naming one
  that is not configured, or an entry carrying a `profile` field, is
  refused with a message that says the profiles are gone and names the
  resolver. An unknown-name or unknown-field message would leave the
  operator guessing what replaced them. A resolver configured under one of
  those names is still selected.
- **SQL Server's compatibility rule** keeps its catalog comparison and drops
  the executable step. It is renamed `mssql-reported-scope-v1`, because a
  rule's coverage is part of its name. No evidence seals it yet (#620).
  *Amended by [DEC-3437.1](#dec-3437-1): within a major the build, and the
  host platform, are named limitations (`mssql-reported-scope-v3`).*
- **Every platform.** The resolver reaches its scratch with SQL alone, and a
  Docker scratch with whatever `docker` command the runner has, so nothing
  in it is gated to Linux.

**Why not the alternatives.**
- **Keep the measured profiles frozen.** Frozen code still compiles, still
  needs a root-only CI host, and is still read by every reviewer, while no
  question needs it.
- **Keep the `vouched` name in the code.** It contrasts with something that
  no longer exists, and two names for one thing are what the rename
  removes.

Recorded in SPEC §9.3.2–9.3.3, ADR-0016's amendment and RESOLVER-DELIVERY.
Pinned by `a_removed_measured_profile_is_refused_naming_the_resolver`
(`pbps-config`), `a_server_resolver_reaches_its_producer_on_every_platform`
(the CLI's dispatch, which CI's Windows job also runs),
`discovery_names_only_the_requirements_the_resolver_checks` (`pbps-db`),
`a_docker_scratch_is_recorded_by_its_configured_image` (`pbps-model`), the
removed-runtime cases in `explain_resolver`, and the `resolver_` live tests
in `resolver::server::scratch`.

*Superseded in part by [DEC-3406.5](#dec-3406-5) (#3406): a removed profile
is no longer refused by name. An unconfigured selection of one is an unknown
resolver, an entry's `profile` field an unknown field, and
`a_removed_measured_profile_is_refused_naming_the_resolver` is now
`a_measured_profile_name_or_field_is_refused_as_unknown`.*

<a id="dec-1516-1"></a>

**DEC-1516.1. A resolver's plan is published after the ordinary connected
checks and a fresh recheck of the target, sealed in the order those checks
leave, with the target's cluster identity and the run's accepted limitations
(#1516, #1700).** Until #1516 a plan the resolver answered was refused as
`resolver.publication-unavailable`: nothing confirmed that the target was
still what the run read, and none of the ordinary connected checks had seen
the resolver's plan.

**What was decided.**
- **The order is: run, release, ordinary passes, recheck, seal, write.**
  The resolver's plan goes through every connected pass an ordinary plan
  does. A pass that adds or moves changes, such as the module-dependents
  pass or the ordering of role drops, runs before sealing, on the
  resolver's plan, so the sealed order holds its result (decided with the
  maintainer, 2026-10-11). The resolver's order edges are carried to the
  positions the passes leave, matched change by change: a change is what
  it does, except the facts the connected plan reads from the target and
  writes into it, of which a dropped role's members are the one. A pass that
  removes a change the resolver ordered, or puts one of its edges the
  other way round, is a defect in pbps: the plan is refused, never sealed
  in an order its proof does not hold.
- **The recheck runs on a new session**, as the run's own did, because a
  target name can reach another cluster on a new connection. It must
  report the `system_identifier` the planning read recorded (DEC-1685.1).
  The reported facts under `pg-reported-scope-v1` and the deployer's
  authorization are read again and must equal the run's opening read. The
  opening capture's scope, which holds the objects the baseline staged,
  and its dropped signatures are captured again and must equal it. Each
  read is coherent in its own right, as the run's were (ADR-0016). A
  difference is the finding `resolver.recheck`, exit 2, naming each change;
  a failed read is `unanswerable`.
- **A skipped recheck cannot be sealed.** Only `Rechecked::seal` seals,
  and only a passed recheck makes a `Rechecked`. It holds the run it
  rechecked, so one run's recheck cannot seal another. The library's
  `produce` rechecks too, so every sealed answer has passed one.
- **An index the evidence rebuilds takes over its parameter change.** The
  resolver's rebuilds get the normalization the differ's and the
  dependents pass's get (`drop_parameter_changes_of_rebuilt_indexes`): a
  `SetIndexStorageParameters` on an index the plan drops and adds again
  would run against the dropped index, and the add carries the declared
  parameters.
- **The evidence seals two more facts.** The target's `system_identifier`
  is keyed under the project key (`pbps/pg-cluster-identity/v1`), never
  written in clear (decided with the maintainer, 2026-10-11); #616 keys
  the apply session's identifier the same way and compares. Every
  limitation the compatibility rule accepted is sealed by name and
  description (#1700). The evidence version moves to 3. The plan format
  version does not: no build before this one ever wrote a resolved plan,
  and an ordinary plan is unchanged.
- **No new plan beside an old script.** Both files are rendered before
  either is written, and the SQL is written first, so a failed write never
  leaves a new plan behind; a plan whose own write fails leaves an old plan
  beside a new script, which `apply` never reads without its plan. Each is
  written in place, so it keeps its owner, group, permissions and ACL. This
  holds for every connected plan, not only a resolved one.
- **A dependent the evidence does not cover refuses.** When the
  module-dependents pass finds a declared module the plan leaves alone over
  one it drops, an ordinary plan is planned again with that module rebuilt.
  Planning again without the resolver would drop its answer, so a resolved
  plan refuses by name instead. The resolver itself rebuilds a module whose
  managed input it replaces (DEC-1515.1), which is the common case.
- **`--staged` refuses a plan that needs the resolver**, before the run:
  the evidence describes one transaction.
- **The connected summary reports `need: resolved`.** The published schema
  set moves to 42.

**Why not the alternatives.**
- **Seal the run's answer and only check it afterwards.** Then a pass that
  must add a change, such as a dependent view's rebuild, would have no way
  to reach the sealed plan except as a refusal, and a valid plan would be
  refused.
- **Recheck on the planning session.** It has already proved its cluster;
  the point of the binding is a session that might not reach the same one.
- **Write the plan, then the SQL, as before.** A failed SQL write then
  left a new plan beside an old script.
- **Write each beside its path and rename it into place.** A rename
  replaces the file: it takes the writer's group and default mode, drops
  an ACL, and needs room for a longer name. Keeping all of that is more
  code than the property is worth, and in place it holds already.

Recorded in SPEC §9.3.2 and §9.8, README, STATUS and RESOLVER-DELIVERY.
Pinned by the live tests `resolver_recheck_binds_the_target_by_engine_identity`,
`resolver_recheck_refuses_a_prerequisite_created_after_the_run`,
`resolver_recheck_refuses_a_captured_routine_mutated_in_place_after_the_run`,
`resolver_recheck_refuses_a_compared_setting_changed_after_the_run`,
`resolver_recheck_refuses_an_extension_created_after_the_run`,
`resolver_recheck_refuses_a_schema_owner_changed_after_the_run`,
`resolver_recheck_refuses_an_external_shape_changed_after_planning` and
`resolver_seals_an_accepted_build_limitation_and_rechecks_it`
(`resolver::server::scratch`), `resolver_publishes_its_rechecked_plan_in_the_exact_order`
and `resolver_plans_pass_the_ordinary_connected_checks` (`flow_pg`), the
`remap_tests` in `resolver::server::producer`, and
`an_accepted_limitation_is_sealed_and_its_removal_changes_the_checksum`
(`pbps-model`).

<a id="dec-1517-1"></a>

**DEC-1517.1. A resolved plan explains its evidence from the file alone, and
the cases the resolver does not answer refuse by name (#1517).** A reviewer
holding a resolved plan could see only `resolver: server scratch`, in the
human output only: the JSON, which the viewer reads, said nothing of where
the evidence came from or what it sealed.

**What was decided.**
- **The provenance is sealed, not looked up.** The runtime records the
  `pbps.yml` entry that ran and the layout the run used (`run-owned` or
  `supplied`) beside the scratch's kind and outside-write choice. The run
  finds the layout itself, from the account it was given, so the evidence
  says what happened rather than what was configured. The evidence version
  moves to 4; no release wrote version 3.
- **`explain` reads one field.** `Explanation.resolver` holds the entry,
  kind, layout, the qualification's rule and key identifier, the facts it
  seals by name, the accepted limitations, each surface's verdict, the
  order edges with their reasons, and the prerequisites. The human line,
  `resolver: <entry> (<kind> scratch, <layout>)`, the evidence section and
  the viewer are all rendered from it. An ordinary plan has no such field.
- **A verdict is what the sealed sides say.** The evidence keeps each
  surface's current and desired bindings, not the run's verdict, so
  `explain` derives it: only desired is created, only current is removed,
  both with equal bindings is unaffected, both with different bindings is
  rebuilt. The run could only seal those four; an unresolved surface
  refuses before sealing.
- **No fingerprint value is shown.** The qualification's digests are
  named, not printed; a prerequisite shows its identity and whether it
  carries a fingerprint. The prerequisites are the target's records, from
  the opening manifest, and the records the plan itself installs, which only
  the closing manifest holds, without a fingerprint. The JSON lists each
  one by its structured identity: a signature component has a class and
  signature of its own, so no flattened string is unambiguous. The human
  output counts them by catalog class: the capture's scope includes the
  system catalog, thousands of records a reviewer would scroll past.
- **The gates are `resolver.unresolved` findings that name themselves**,
  SPEC §9.8's known unsupported cases, refused before any deployable output:
  - SQL Server resolution, until #619 and #620; the remedy is to select no
    resolver, so the existing protection keeps deciding (DEC-1515.1);
  - `--staged` with a plan that needs the resolver. It was an unanswerable
    error until now; it is the user's choice to change, so it is a finding,
    exit 2;
  - a retained external object the baseline does not stage. Before, only a
    routine was named, and only when the entry had a baseline. Now an object
    of any candidate class is named, with or without a baseline, together
    with the declaration that could bind it and the remedy, add it to the
    baseline. A candidate is named with its signature, a routine with its
    argument types and a cast by its two types, and only an overload the
    declaration's call could reach is named. The resolver transfers no target source, so only the operator
    can stage it.

**Pinned by** `a_resolved_plan_explains_its_provenance_and_sealed_qualification`
and the viewer case in `explain_resolver`; `assert_explained`,
`resolver_publishes_its_rechecked_plan_in_the_exact_order`'s `--staged` case
(`flow_pg`); `sql_server_resolution_is_refused_by_name` (`resolution`);
`an_unstaged_external_object_of_any_class_is_refused_by_name` (`pbps-pg`
binding tests); the layout cases of the run-owned and confined-account
resolver tests; and
`a_docker_scratch_is_recorded_by_its_entry_image_and_layout` (`pbps-model`).

<a id="dec-2007-1"></a>

**DEC-2007.1. The resolver's baseline file is named `externals` (#2007).**
"Baseline" named two unrelated things: `pbps baseline`, which records the
database as it stands as the ledger's new starting point, and a resolver
entry's SQL file that stages the external objects the declarations read, on
scratch only. #1778's draft command would have added a third use of the
word for the second kind.

**What was decided.**
- The entry's field is `externals:`, and the file is "the externals file"
  in every message, remedy and document that describes current behavior.
  The file's contents and rules are unchanged.
- An entry still naming `baseline:` is refused by name, with the field it
  became. No alias is kept: nothing has been released, so no configuration
  in use depends on the old name (#1636 removed the measured profiles the
  same way). The envelope's echo of the entry says `externals` too, so
  set 45 is the first set the wire rule checks envelopes against
  (DEC-1734.1).
- Code identifiers and test names that name this file move with it; the
  other senses keep "baseline": the plan's baseline, the ledger's
  `baseline` state, and the capture's recorded baseline.
- Decision records keep their words: an entry before this one that says
  "baseline" of a resolver means this file.

**Pinned by** `an_entry_naming_baseline_is_refused_with_its_new_name` and
`a_server_entry_names_its_externals_file_relative_to_the_project`
(`pbps-config`), and the schema/loader agreement cases in `integration`.

*Superseded in part by [DEC-3406.5](#dec-3406-5) (#3406): an entry naming
`baseline:` is no longer refused by name with the field it became. It is an
unknown field, named by the parse error, which lists `externals` among the
fields the entry takes; the test is now
`an_entry_naming_baseline_is_refused_as_an_unknown_field`.*

<a id="dec-1871-1"></a>

**DEC-1871.1. The ordering graph reads a step's table from where the step
came from, and refuses a plan whose names it cannot follow.** DEC-1498.1 tells
tables apart by recorded UID, and the graph found that UID itself. For an
ordinary step it replayed the earlier steps for the last rename into the name
or creation under it. For an appended step it took the base table for a
removal and the desired one for anything else. That was a second copy of the
plan's name history, kept over the prepared steps rather than the plan they
came from.

Each prepared step now carries its origin (DEC-1961.1), and the origin says
which names the step spells by:
- a whole change spells them as they are at its position in the logical plan;
- a split part spells them as they are once its change has run;
- a teardown spells them by the base names, and a restoration by the final
  ones.

`PlanOwners` answers the UID from the logical plan's `PlanNames` and the two
identity files. The graph asks it and keeps no history of its own. A step that
is split, appended or reordered keeps its origin, so its owner survives all of
them.

The logical plan is the differ's order, which is executable, so its names can
be followed. A plan `PlanNames` refuses is therefore refused here too
(`Error::Names`), not ordered by guessed owners. A name no managed table holds
at that position still leaves the owner unknown, which keeps every edge the
shared name draws, as before.

Measured by comparing the two readings step by step on every resolver plan of
the workspace tests and of the resolver's live suites (`pbps-pg`'s library
tests, the scratch tests, `cli_bin` and `flow_pg`): 922 steps (613 ordinary,
309 appended) and no difference.
The edges, plans and checksums are therefore those of before. Today's differ
spells an ordinary step after the renames it depends on, so its name reads the
same at its position as at the end. A step ahead of a rename chain is
therefore pinned with a hand-built plan.

**Pinned by**:
- `an_ordinary_removal_ahead_of_a_rename_chain_belongs_to_the_table_there`;
- `a_restoration_belongs_to_the_final_holder_of_its_name` and
  `a_restoration_into_a_reused_name_follows_the_rename_into_it`;
- `a_plan_whose_names_cannot_be_followed_is_refused`;
- the rename chain and reused name cases of DEC-1498.1, which each fail when
  one role's spelling is changed.

<a id="dec-2012-1"></a>

**DEC-2012.1. The reported-scope rule's identifier moves whenever the set of
facts it compares changes, and a reader accepts only the identifiers listed in
`ACCEPTED_RULES` (#2012).**

Evidence seals the rule's identifier, and a reader accepts evidence by that
identifier alone. #2010 removed `xmloption` from the compared settings
(DEC-1634.1) and left `pg-reported-scope-v1`, as nine pinned settings had left
`pg-analysis-scope-v1` before it. A build from before the change then went on
accepting evidence sealed by one that no longer compared what it demanded
(DECISIONS 520 defines the rule as comparing what the dialect does not pin,
and that is why each list was right to change; the identifier did not follow).

**What was decided.**
- **The policy, for both rules** (`pg-reported-scope-v<n>` and the twin's
  `mssql-reported-scope-v<n>`, DECISIONS 521). A name added to or removed from
  the observations, the settings or a family of facts the comparison reports
  (extensions, collations, visibility, assemblies) gives the rule the next
  identifier. PostgreSQL's is now `pg-reported-scope-v2`. SQL Server's stays
  `v1`: no evidence seals it yet (#620), so no reader holds the identifier,
  and its set is pinned from here.
- **A reader reads the newest identifier only.** `validate_evidence` lists
  the identifiers it accepts (`compatibility::ACCEPTED_RULES`), which is one.
  Evidence under an earlier one is refused by name with the remedy:
  `EvidenceError::Rule` says which rule sealed it and that the plan is made
  again with this build. An older build refuses the newer identifier as an
  unknown rule, so it never reads evidence whose set it did not compare.
  Nothing is accepted on the chance that a later set is a superset.
- **Saved plans.** A resolved plan sealed under `v1` is refused by `explain`
  and `apply` and has to be planned again. No plan that could be applied is
  lost: `apply` refuses every resolved plan until #616. The plan-format version
  stays, because the evidence's shape is unchanged and an older reader refuses
  the rule by name. Builds between #2010 and this change sealed `v1` over the
  smaller set; an older build still accepts those, which cannot be undone, and
  no build after this one does.
- **The guard.** `the_compared_facts_move_with_the_rule_identifier`, in each
  dialect, pins the names a matching pair is compared on beside the
  identifier in `RULE_HISTORY`, and fails when either moves alone, naming the
  facts that differ and what to change. It cannot see a fact whose verdict
  changes under the same name, as the build string did when it became a
  limitation (DEC-1672.1); such a change is a new identifier too, and review
  is what catches it. Once review has, the entry says so (#2047): `RULE_HISTORY`
  gives each entry a third field, the fact whose verdict the entry changed, and
  `refuse_history` accepts an entry over the same names only when it declares
  one that it and the entry before it both list. An entry over the same names
  without it is refused, as is a fact outside either set or on the oldest entry.
  The declaration records a revision; it does not detect one.

**Why not the alternatives.**
- **Keep the identifier and rely on the evidence version.** The evidence
  version (`EVIDENCE_VERSION`) covers the evidence's shape, which did not
  change; bumping it, or the plan-format version, would refuse every plan to
  record that one list moved.
- **Accept the earlier identifier.** That is the defect: the evidence names a
  set this build does not compare.

**Pinned by** `evidence_sealed_under_another_qualification_rule_is_refused_by_name`
(`pbps-pg` evidence tests), `the_compared_facts_move_with_the_rule_identifier`
and `a_history_entry_over_the_same_names_is_accepted_only_for_a_declared_revision`
(`pbps-pg` and `pbps-mssql`), and
`a_plan_sealed_under_the_previous_qualification_rule_is_refused_naming_it`
(`explain_resolver`).

*Amended by [DEC-3437.1](#dec-3437-1): both rules are now at `v3`.*

*Superseded in part by [DEC-3406.5](#dec-3406-5) (#3406): the guard no
longer keeps a history of retired identifiers. `RULE_HISTORY`, `refuse_history`
and the declared revised fact of #2047 are gone, with
`a_history_entry_over_the_same_names_is_accepted_only_for_a_declared_revision`.
The current identifier and its facts are pinned together in `PINNED_RULE`, and
a bump replaces that record instead of appending to it. A reader still accepts
only the identifiers `ACCEPTED_RULES` lists.*

<a id="dec-1778-1"></a>

**DEC-1778.1. `pbps resolver externals` drafts the externals file from the
target, shapes only (#1778).** The externals file (DEC-1673.1) was written
by hand. The draft is its starting point, and the decisions below are the
maintainer's (2026-10-15).

**What was decided.**
- **Scope:** the dependency closure of the managed objects the target
  holds, read from its `pg_depend`, with the shapes those objects need in
  turn. A part folds into what carries it (`i`, `a`), an extension's member
  into the extension. A managed object's every dependency counts, since the
  compile creates it whole on scratch; an external object's only through
  the parts the comparison reads (#1783), since it is staged as its shape.
  `--schema <name>` adds every unmanaged object of a schema.
- **Written as SQL:** tables (columns, types, order, keys, NOT NULL
  constraints by name, owned and identity sequences, own options), views
  as shape views, enums, domains, composite types, extensions with their
  version. These are the common classes, and the shapes the comparison
  reads of each are known. An enum or a domain the project declares is a
  managed type and never drafted or filled (DEC-2407.1).
- **Listed, never written:** routines by signature, since pbps sends no
  routine source to scratch; casts, operators, collations, operator
  classes and the table structures the draft does not write, for the
  operator to write by hand. Whatever the file holds is compared with the
  target the same way, whoever wrote it.
- **A chain** is listed with its reason and the two remedies, and written
  as no SQL; so is an object whose shape names one that cannot be staged.
- **Output:** stdout, or a new `--out` file. An existing file is replaced
  only with `--force`, and the file a resolver entry names never is, nor
  one the project reads: it is reviewed and may hold what was written by
  hand.
- The reader is new code in `pbps-pg`: the plan model and emitter hold no
  types, domains, enums, extensions or shape views.

Fill, the second step, is DEC-1778.2.

**Pinned by** `resolver_stages_an_externals_file_drafted_from_the_target_unchanged`
and `resolver_draft_lists_a_routine_and_a_chain_and_writes_neither` (live,
16 and 18), the `resolver::draft` unit tests, and
`resolver_externals_drafts_what_a_managed_view_reads_and_never_replaces_the_externals_file`

<a id="dec-616-1"></a>

**DEC-616.1. Apply rechecks a resolved plan from the target connection alone:
each capture runs inside the apply's `READ COMMITTED` transaction, with its
signature lookups as separate statements bracketed by a one-statement manifest
read and a one-statement `(ctid, xmin)` witness read (#616).**

A resolved plan's evidence names the target it was sealed against: its key,
cluster, reported facts, the deployer's authorization, and an opening and a
closing manifest of every prerequisite a binding read. Apply has to compare
the target with all of it before the first statement and again after the
last, and the apply transaction is `READ COMMITTED` (SPEC 7.6), where each
statement reads its own snapshot.

Measured on PostgreSQL 16.15 and 18.6 with two sessions (the table is on
#616):

- **A signature lookup does not read the statement's snapshot.**
  `to_regprocedure` resolves through the syscache, the latest committed
  catalog: under `REPEATABLE READ` it returned an OID the transaction's own
  snapshot could not see, and on 16 a session's search-path cache kept
  answering with a role membership another session had already revoked.
  So no placement inside one statement binds a lookup to the scan beside it,
  and the single-statement form is rejected.
- **The per-statement form is chosen.** Inside the caller's transaction the
  capture opens a savepoint, sets its read-only session state locally, reads
  the manifest through one cursor (DECISIONS 423), runs each lookup as its
  own statement, and ends with one statement reading every witnessed row's
  `(ctid, xmin)`. It rolls back to the savepoint and releases it, so the
  caller's settings and writable transaction are as they were, and it sees
  the transaction's own DDL. Apply accepts only when the witness sets are
  equal, each lookup's result is in the manifest, each result equals the
  sealed one, and the inputs a lookup depends on (candidates, namespaces,
  their ACLs, membership) equal the sealed ones. A lookup is a function of
  those inputs, so a transient change — a candidate created and dropped
  between the reads, a grant and its revoke — can only produce a result that
  differs from the sealed one and refuse; it never matches falsely. Checking
  only that the previously returned routine is unchanged is not enough: a
  grant can move the lookup while that routine's tuple stays the same.
- **What is compared, and when.** The key before connecting; the cluster
  before the deployment lock, so its refusal writes nothing; the opening
  manifest, facts and authorization under the lock, after the routine and
  schema locks the statements take, before the first statement; the closing
  manifest, facts and authorization after the last statement, before
  recording. The ledger's latest entry, which the planning capture reads, is
  not compared: every failed attempt adds one, and comparing it would refuse
  every retry of a valid plan; the ordinary drift check holds the recorded
  state.
- **The closing manifest admits what the plan installs, under the target's
  names.** A record the seal holds keeps its sealed bindings; a sealed
  placeholder nothing binds to and no lookup names may be missing, since an
  engine-chosen name (a key's, a sequence's) can differ between the scratch
  and the target; a record the seal lacks must be owned by a change of the
  plan: its surface, a part of the same table, or a record a table's change
  carries as a reference on the terms sealing admitted it (DEC-1274.1), such
  as another table's foreign key a rename rewrites, with its RI triggers. A generated relation's
  system attributes go with it, as a declared table's do: the closing read
  finds an identity sequence the target named `n_id_seq1` while the scratch
  named it `n_id_seq`. A partitioned table's key row and a partition's
  inheritance row are their table's.
- **The opening seals what the plan will newly reach.** The planning target
  capture retains every built-in object the desired managed objects reach on
  scratch: the first `gin` index reaches the access method, its operator
  class and their operators and support routines, which nothing on the
  target reached before. Unsealed, the closing read would find them arriving
  with no owner and refuse a valid plan. They are the engine's own and
  present on every target; anything else reached outside the managed set is
  what the externals file stages, already retained.
- **Platforms.** Every recheck reads the target connection: no native
  inspection, resolver, scratch or Docker socket is needed, so resolved apply
  has no platform limitation of its own.

**Why not the alternatives.**
- **A `LATERAL`/`set_config` single statement.** PostgreSQL does not
  guarantee subexpression evaluation order, and the lookup reads the syscache
  regardless of where it is placed.
- **Parse `regprocedure` signatures and resolve them from the manifest.** A
  second name resolver beside the engine's, which is what the resolver
  exists not to be.
- **Revalidate only the returned routine.** Refuted by the grant case above.

**Pinned by** `the_capture_in_a_callers_transaction_refuses_a_commit_between_its_reads`
and `the_apply_capture_reads_the_callers_transaction_and_binds_each_lookup_to_the_seal`
(`pbps-pg`), `a_record_of_the_table_a_rebuilt_part_belongs_to_is_owned_by_that_change`
and `a_record_another_tables_change_carries_as_a_reference_is_the_plans`
(`pbps-model`), and, live through the binary,
`resolver_plans_apply_with_their_sealed_checks`,
`a_resolved_plan_is_refused_before_ddl_when_a_sealed_input_moved`,
`a_resolved_plan_rolls_back_when_its_closing_check_finds_another_writer`,
`a_resolved_plan_closes_over_what_it_installs_under_the_targets_names`,
`a_resolved_plan_renaming_a_referenced_table_closes` and
`a_resolved_plan_closes_over_what_it_newly_reaches`
(`flow_pg`).

<a id="dec-2049-1"></a>

**DEC-2049.1. The run-local roles are created, granted and dropped 250 to a
round trip, and a batch that cannot be dropped is retried a role at a time
(#2049).**

A superuser deployer's closure is every role in its cluster, and the run
reproduced each one with its own `CREATE ROLE`, `GRANT` and `DROP ROLE`: about
9 ms a role, almost all of it waiting (110 s at 11,000 roles against about 10 s
of server time). The reproduction, the comparison and the rule identifier are
unchanged; only the statements travel together.

**What was decided.**
- **A batch is 250 statements** (`pbps_pg::resolver::ROLE_BATCH`), one
  multi-statement `batch_execute`, so one implicit transaction. `CREATE ROLE`
  and `DROP ROLE` each hold one lock until the transaction ends (one `pg_locks`
  row per role, measured on 18.6), and the shared lock table holds
  `max_locks_per_transaction` x (`max_connections` + `max_prepared_transactions`)
  entries, 6400 by default and shared with every other session (#2050). 250 is
  4% of that; ten thousand roles take 40 round trips. A batch the table cannot
  hold (`53200`, a small `max_locks_per_transaction` or a busy cluster) is sent
  again in halves down to one statement, and the batches after it keep the size
  that fitted, so a plan the one-statement transactions could run is not
  refused for the batch size.
- **A failed batch leaves nothing of its own,** and the engine's error for the
  failing statement is the one returned. The batches before it stay, which is
  why the run records every role name before creating the first (it always
  did): cleanup drops by recorded name, so it reaches every batched role.
- **Cleanup retries a failed batch one role at a time.** `DROP ROLE` for a
  role that owns something fails the whole statement and so its batch; the
  batch is then dropped role by role, which names exactly the roles that
  cannot go and drops the rest, as `drop_roles` always reported.
- **`RoleMap::logical_of` reads a reverse map built with the map,** where it
  scanned the map for each reproduced role, quadratic in the cluster's roles.
- **Not done:** reproducing fewer roles (for a superuser, whose answers do not
  depend on its memberships). That changes what the sealed authorization
  context compares and would move the rule identifier; it needs its own design
  and is revisited only if batching proves insufficient.

**Measured** on PostgreSQL 18.6 (lane-1 servers, the test profile, a loaded
machine): a run at 10,000 cluster roles took 186.7 s against 29.2 s at 1,000
before, and 30.0 s against 14.5 s after. The reproduction itself is 0.9 s at
10,000 roles; what remains is the captures, the recheck and the seal reading
the role catalog, about 1.5 ms a role.

**Pinned by** `resolver_run_owned_reproduction_stays_linear_in_the_clusters_roles`
(live), `recon2049::a_reproduction_that_fails_partway_names_the_failing_role_and_leaves_none_after_cleanup`,
`recon2049::cleanup_names_exactly_the_role_that_cannot_be_dropped_and_drops_the_rest`
and `recon2049::a_batch_the_shared_lock_table_cannot_hold_is_sent_in_halves`
(live, `pbps-pg`), and the unit test
`the_logical_role_of_a_run_local_one_is_a_lookup_not_a_scan`.

<a id="dec-619-1"></a>

**DEC-619.1. A SQL Server capture reads the catalog with plain statements,
one component at a time, and is compared at the opening and at the closing
read after the last statement; no witness object and no schema lock is
added (#619).**

SQL Server's catalog metadata is not versioned, and nothing on the reading
side holds it. Measured on 17.0 with two sessions
(`docs/RESOLVER-MSSQL.md` §3, `crates/pbps-mssql/tests/live/binding619.rs`):

- **No isolation level or hint.** A `SERIALIZABLE` transaction reading
  `sys.objects`, `sys.sql_modules`, `sys.database_permissions`,
  `sys.database_role_members` and `sys.sql_expression_dependencies` with
  `HOLDLOCK` holds only a shared database lock. Another session's `CREATE`,
  `ALTER VIEW`, `GRANT`, role-membership change and `DROP` all commit at
  once, and the next read sees them. Under `SNAPSHOT` the catalog views see
  the new object too, and touching it dooms the transaction (3961).
- **No single statement.** Two scans of `sys.objects` in one `SELECT`,
  around a spinning scalar function, see a table committed between them.
- **No change marker.** `modify_date` moves on a rename and rename back and
  on an `ALTER` to the same text, but a grant and its revoke leave it as it
  was. A transient object created and dropped between two reads leaves
  nothing to compare. So an optimistic double read keyed on it does not
  observe a change-and-restore.

Two mechanisms that do hold or witness the catalog were measured and
rejected by the maintainer (2026-10-16):

- **A schema lock.** `ALTER AUTHORIZATION` of a schema to its own owner,
  inside the apply transaction, holds a schema modification lock to the end:
  another session cannot create, alter or grant in that schema, and cannot
  read it either. It needs `TAKE OWNERSHIP`, which a deployer with `ALTER` on
  the schema does not hold, nor does `db_ddladmin` (15151). It holds nothing
  at database scope: a role membership changes beside it. A new permission
  demand, an outage of every read of the schema for the apply's length, and
  still not the whole manifest.
- **A DDL witness on the target.** A database DDL trigger writing a row to
  an IDENTITY log counts every change and restore of an object, grant, role
  membership, default schema, synonym and database-scoped configuration. The
  witness has to count every row, with `READCOMMITTEDLOCK`, because
  `MAX(id)` misses a lower identity committed after a higher one. But it
  counts no `ALTER DATABASE` option and no `sp_refreshview`, which changes a
  view's columns. And it is a failure point for everyone's DDL: the trigger
  runs as the caller, so every user needs `INSERT` on the log, and once a
  user may no longer write it — a `REVOKE` from `public`, a `DENY`, a full
  or read-only filegroup — that user's DDL fails and rolls back. Dropping or
  renaming the log while the trigger is enabled rolls itself back. pbps
  would have to install the trigger before planning, exclude it from every
  read, and leave an object on the target that other tools see.

**Why plain reads are enough.** The PostgreSQL bracket of DEC-616.1 makes
one capture represent one instant, which PostgreSQL offers almost free. On
SQL Server a capture is a run of component reads a few milliseconds apart,
and a commit between two of them does one of three things:

- **It reaches a later component.** That component then differs from the
  seal, and the comparison refuses. This is the safe direction.
- **It touches only components already read.** That is a change after
  their last observation, which SPEC §7.6 already excludes for both engines:
  the guard is a detector, not a lock, and no capture promises anything after
  its last read. The difference is only that this observation boundary is
  each component's last read rather than the capture's end.
- **It is changed and restored between the reads.** Nothing lasting
  remains.

The closing capture runs after the apply's last statement, before the
commit, and compares everything again. So a change with a lasting effect
before a component's last read is found, and a mismatch rolls the apply back.
A lasting effect a transient object leaves on the apply's own statements is
read by the closing capture itself, because it is a property of what the
apply created: a column keeps the type it bound to. A seal taken at planning
from a mixed read can only be matched by a real state: apply compares the
actual target with it, opening and closing.

This is ADR-0016 case 9 on SQL Server: a collection need not be one
instant, but no comparison may pass on a state that differs before the
compared component's last read.

**Pinned by** `no_isolation_level_or_hint_holds_the_catalog_against_another_session`,
`one_statement_does_not_read_the_catalog_at_one_instant`,
`modify_date_moves_on_a_restored_definition_but_not_on_a_restored_grant`,
`a_schema_lock_needs_ownership_a_deployer_lacks_and_misses_database_scope_changes`,
`a_ddl_witness_trigger_misses_some_changes_and_fails_other_users_ddl`,
`a_commit_between_component_reads_reaches_a_later_read_or_follows_the_earlier_one`
and `the_apply_transaction_reads_its_own_ddl_and_does_not_lock_out_another_writer`.

<a id="dec-619-2"></a>

**DEC-619.2. On SQL Server a one-part name in a module body that is not
schema-bound is runtime-bound: an object reference's candidates are the name
in the module's schema and in `dbo`, of every object type, a procedure
call's are the executing principal's default schema and `dbo` unless `sys`
holds the name, and the resolver reports what a plan-created object captures
instead of deciding a rebuild (#619).**

PostgreSQL binds a view's relation reference at creation, so a rebuild
decision exists there. SQL Server does not:

- **A body re-resolves when it runs.** A table arriving in a view's own
  schema changes what the unchanged view reads, with no DDL on it. A
  procedure follows the same way.
- **The catalog stores no creation-time binding.**
  `sys.sql_expression_dependencies.referenced_id` for a one-part name is
  resolved when the catalog is read: it follows an arrival without a compile
  and returns after a drop. `dm_sql_referenced_entities` reports no schema.
- **An object reference's path is the module's schema, then `dbo`.**
  Neither the caller's default schema nor `EXECUTE AS` changes it.
- **A procedure call's path is `sys`, then the default schema of the
  principal the module executes as, then `dbo`.** It is never the module's
  schema.
  - A system procedure is never captured.
  - A module without a fixed `EXECUTE AS` can run as any database
    principal, so every principal's default schema is a candidate.
  - Those default schemas enter the manifest.
- **Every object type occupies the name.** A scalar function arriving under
  a table's name breaks the view (208), rather than being passed over.

So rebuilding cannot pin such a reference, and there is nothing to decide.
What the resolver can find is a plan-created object that captures one:

- a captured **managed** module is reported as that module's binding
  change, with no statement;
- a captured **unmanaged** module refuses, as PostgreSQL's
  unmanaged-dependent gate does.

Creation-bound references are compared by id, as PostgreSQL's are. They are:

- `WITH SCHEMABINDING` modules;
- the function a computed column, DEFAULT or CHECK calls, which must be
  two-part;
- types.

The rest is fixed as follows:

- A statement-level one-part name, outside a module, resolves in the
  executing user's default schema, so scratch reproduces it.
- `QUOTED_IDENTIFIER` and `ANSI_NULLS` are fixed at creation and enter the
  module fingerprint.
- A built-in function is never shadowed.
- A synonym is named in the dependency and followed when the module runs, so
  its `base_object_name` is part of the manifest.
- A cross-database name refuses by name.
- The schema-bound blocks become SQL Server `engine_effects` and `Catalog`
  edges for `settle` (#1776, #1959): 5074/4922 on a read column, 3729 on a
  dropped target or a called function. No reorder pass is written, as the
  maintainer decided on 2026-10-14.

**Pinned by** `an_arrival_in_a_modules_own_schema_rebinds_its_one_part_names_and_no_other_arrival_does`,
`a_modules_one_part_names_resolve_in_its_schema_and_a_statements_in_the_users`,
`a_procedure_call_in_a_module_resolves_in_sys_then_the_executing_users_schema`,
`the_dependency_catalog_resolves_a_one_part_name_when_it_is_read`,
`schema_bound_references_are_held_by_the_engine_and_plain_ones_are_not`,
`a_modules_set_options_are_fixed_when_it_is_created` and
`synonyms_and_other_databases_are_named_and_built_ins_are_never_shadowed`.

<a id="dec-619-3"></a>

**DEC-619.3. SQL Server scratch is told from the target by a live global
temporary marker, not by a reported identifier; a same-instance scratch
runs every scratch statement in a loginless database sandbox, in the
supplied layout, sends only DDL pbps renders unless the entry allows an
externals file there, and is proven empty against the measured
fresh-install inventory as `db_owner` (#619).**

- **No reported identifier proves separation.** `master`'s `family_guid`
  differs between two installations of one image, but a `podman commit`
  copy of an installation keeps it, with `@@SERVERNAME`. `master`'s
  `database_guid` and `msdb`'s broker GUID are the image's own and equal
  everywhere. `MachineName` and the start time differ in the copy, but they
  are not identities: two containers started 4 ms apart.
- **The evidence seals `master`'s `family_guid` as the target identity.**
  Like PostgreSQL's `system_identifier` (DEC-1685.1), it names a lineage,
  and a copy passes. The opening manifest comparison then judges the copy's
  state.
- **A global temporary table is visible to every login on its instance,
  and to no other.** The scratch session creates `##pbps_<nonce>` before
  any other scratch write, and the target session looks for it.
  - It needs no privilege: a login with only `CONNECT SQL` sees it.
  - It ends with its session, so a stale marker cannot match.
  - Seen means one instance. Then scratch is not the target database, and
    the sandbox's three reads below must pass.
- **Every scratch statement runs in a database sandbox.** The supplied
  account, `db_owner` of the scratch database, creates a user without a
  login there, `db_owner` of that database only. It impersonates the user
  `EXECUTE AS USER … WITH NO REVERT` before the first baseline or externals
  statement.
  - The sandbox sets scratch up: the baseline, the externals file, and the
    deployer's reproduction (#611), a second loginless user carrying only
    the target deployer's default schema, role memberships and database
    permissions.
  - The declared objects then compile as that user, entered from the
    sandbox `WITH NO REVERT`. Compiling as `db_owner` would admit a creation
    the deployer cannot make: without `CREATE VIEW` the reproduced deployer
    is refused (262), and it can return neither to the sandbox (15517) nor
    anywhere (15196).
  - Measured from an `sa` session, the sandbox holds no server permission.
  - It cannot create a login or a database, impersonate a login, revert,
    or trust its database or chain it.
  - It still runs every kind of DDL a run needs.
  - The supplied account's own server reach stays outside, whatever it is.
- **Three reads before the first write cover what still reaches out.**
  Each is a property of the instance or of the scratch database, not of an
  account:
  - **Guest admission.** The sandbox enters, and writes, a database whose
    `guest` admits it.
    - The supplied session lists every database; the sandbox sees only
      `master`, `tempdb` and its own.
    - The sandbox reads `HAS_DBACCESS` for each. Only scratch, `master`,
      `tempdb` and `msdb` may admit it; this is #1667's "no access to
      another database".
    - The list counts only while the supplied session holds
      `VIEW ANY DATABASE`, read with `HAS_PERMS_BY_NAME`. Under a `DENY` the
      query still succeeds and silently omits the target, so a list that
      cannot be shown whole refuses.
  - **The scratch database's options.** Its whole `sys.databases` row must
    read as a fresh database's, identity columns aside, with the collation
    and compatibility level compared with the target instead.
    - Checking chosen flags missed one after another: `TRUSTWORTHY` lends an
      `EXECUTE AS OWNER` module `CONTROL SERVER`, and `LEDGER = ON` makes
      every later table a ledger table a drop only renames.
    - Two fresh databases, and a used one, differ only in identity, so the
      comparison by default refuses nothing valid.
  - **The system databases.** In `master`, `tempdb` and `msdb` the
    sandbox's token must be `guest` and `public` only. Their grants and
    ownership must equal the fresh-install inventory, which is identical on
    Developer and Express.
- **Why a sandbox and not a confined login.** The design first read the
  supplied login's reach against an allowlist, PostgreSQL's form (#2085).
  - Review found, one round at a time, reaches no read of a login's token,
    server permissions and grants shows, each measured on 17.0:
    - `IMPERSONATE` on an administrator's login, which becomes `sysadmin`
      by `EXECUTE AS LOGIN`;
    - a user in another database, including a `db_owner` user in `msdb`;
    - a server role the login owns and may add itself to.
  - Certificate-signed modules, linked servers and Agent proxies are further
    known routes. A SQL Server login's reach has no closed list. The
    sandbox's has three entries, all read without privilege.
  - The maintainer chose the sandbox on 2026-10-16.
- **PostgreSQL keeps the confined account (DEC-1672.1).** This is the
  measured engine difference behind not following the PostgreSQL side here:
  - a PostgreSQL connection enters one database, with no `USE` and no
    three-part name;
  - its cluster-wide authority is the closed set `REACH` reads;
  - `SET ROLE` is undone by `RESET ROLE`, so it offers no sandbox a
    declared statement cannot leave.
- **The target's instance shares `tempdb`, and the sandbox reaches it.**
  - **Measured:** a global temporary table has no permission check. The
    sandbox reads, writes and drops one that another session is still
    using, and can take a `##` name first.
  - **Why it cannot be blocked:** nothing denies creating a temporary
    table, and dynamic SQL defeats a parse of an externals file.
  - **So the run is limited there instead.** Without an externals file,
    pbps renders the externals from the target's catalog, with quoted
    identifiers, and sends only DDL it renders: no DML, no `EXEC` of a
    module, no user SQL.
    - Such DDL runs no body that reaches a `##` table. A function or view
      cannot name one (2772, 4508), and a function cannot run dynamic SQL
      (443).
    - A trigger or procedure body runs on DML or `EXEC`, not on DDL.
  - **An externals file there refuses** unless the entry sets
    `same_instance: allow`. The default is `refuse`. The evidence seals the
    choice and `explain` shows it, as with `outside_writes`
    (DEC-1674.1).
  - **The maintainer chose this on 2026-10-17.** A company is unlikely to
    set aside an instance for pbps. A Docker container or, on Windows, a
    per-user LocalDB instance is another instance without one; #620 (b)
    qualifies LocalDB.
- **The run-owned layout** needs `ALTER ANY LOGIN` and `CREATE ANY
  DATABASE` (`securityadmin`, `dbcreator`), so it never runs on the target's
  instance.
- **An empty scratch is the fresh-install inventory**
  (`docs/RESOLVER-MSSQL.md` §7), measured from a pristine installation of
  the pinned build, identical on Developer and Express. A table or user
  added to `model` appears in the next database.
  - It is read per securable class the engine reports in
    `sys.fn_builtin_permissions` whose scope is the database (the
    `DATABASE` class and those whose parent is `DATABASE` or `SCHEMA`), 23
    on the pinned build, each from its own catalog. A class with no known
    catalog refuses.
  - The objects that are no securable are read too: partition functions
    and schemes, plan guides, event notifications, audit specifications,
    files.
  - A list of catalogs written by hand misses what `sys.objects` never
    holds, such as a master key, a certificate, an asymmetric key or a
    partition scheme.
- **The check reads as `db_owner`.** Metadata visibility shows a non-owner
  no user object where one exists, so its "empty" is hidden, not absent. The
  supplied account must be `db_owner` of its database, and a check that
  cannot read as one refuses.

**Pinned by** `a_global_temporary_table_marks_one_instance_to_every_login_on_it`,
`a_login_reads_its_own_server_reach_without_privilege`,
`a_login_reads_every_database_it_can_enter`,
`a_scratch_sandbox_holds_no_server_reach_and_enters_only_where_guest_admits_it`,
`a_sandbox_on_the_targets_instance_reaches_another_sessions_global_temporary_table`,
`rendered_ddl_on_an_empty_scratch_runs_no_body_that_reaches_a_global_temporary_table`,
`the_reproduced_deployer_compiles_inside_the_sandbox_with_only_its_own_rights`,
`a_database_list_without_view_any_database_hides_the_target_and_says_so`,
`a_guest_login_reads_what_guest_and_public_hold_in_a_system_database`,
`a_login_reaches_the_server_through_a_role_it_owns_or_a_trustworthy_database`,
`a_database_born_from_model_holds_only_the_fresh_install_inventory`,
`a_database_holds_securables_no_object_catalog_lists`,
`a_scratch_databases_options_are_compared_whole_with_a_fresh_databases` and
`an_account_that_is_not_db_owner_cannot_see_what_its_database_holds`.

<a id="dec-619-4"></a>

**DEC-619.4. The SQL Server externals file is compared on every property
the engine reports, minus what no creation reads, a cross-database
reference refuses by name,
and the reported-facts rule stops comparing CLR assemblies: a CLR object a
managed object reaches is an unstaged external object (#619).**

The comparison is #1673's (DEC-1673.1) in PostgreSQL's form, as `pbps-pg`'s
`capture/staged.rs` does it (#2085). It covers every property the engine
reports for an object and its children:

- the columns of a table, a view and a table-valued function's result;
- parameters;
- primary keys, unique constraints and unique indexes with their key
  columns;
- a type's facets;
- a synonym's base object;
- `sys.sql_modules`' flags and the `OBJECTPROPERTYEX` properties of its type.

It skips only what no creation in another object reads, as `projected`
skips a body and defaults there:

- module definitions (a view may be staged as a shape view);
- column defaults and CHECK bodies;
- foreign keys, non-unique indexes and triggers;
- ids, dates and owner names, which differ on scratch by construction.

A property or class no rule names is compared, not passed.

**Owner equality is compared, owner names are not.** SQL Server reads
ownership at creation as an equality: a `PERSISTED` computed column refuses
a function whose effective owner is not the table's (4988), whoever owns
either. PostgreSQL reads no such equality, which is why its projection can
drop roles outright.

- Scratch reproduces the target's grouping of schemas by effective owner,
  managed and external alike, with one loginless user per distinct target
  owner.
- The comparison checks that two schemas, or two objects with their own
  owner, share an owner on scratch exactly when they do on the target.
- Without it, a scratch where the sandbox owns everything admits a column
  the target refuses.

**Why compare by default.** The design first listed what to compare, and
review found four properties it missed, one round at a time. Each is read
when another object is created, measured on 17.0:

- a view's schema binding: a schema-bound caller refuses a plain view or
  function (4513), and a synonym (2788);
- a table-valued function's result columns: a view over it breaks (207)
  when they change;
- a referenced table's candidate keys: a foreign key binds one by
  `key_index_id` and is refused without one (1776). #1673 already compares
  them on PostgreSQL;
- a function's determinism: a `PERSISTED` computed column refuses a
  non-deterministic function (4936), which no signature shows.

An omission from a list of what to compare admits a stub the target would
refuse. An omission from a list of what to skip refuses a valid plan, which
is the safe direction. The maintainer decided on 2026-10-16 that SQL Server
follows PostgreSQL's form here.

A three-part or four-part name is recorded with no id. An externals file
stages one database and cannot stand in for another, so such a reference
refuses by name.

**CLR assemblies.** DECISIONS 521 compared user CLR assemblies by content
as a reported fact. In the one-resolver model that comparison decides
nothing:

- The scratch database is empty (DEC-619.3), so equality means "none on
  either side", and any target assembly refuses the whole target.
- Content equality is not what makes a binding right. A CLR object a managed
  object reaches is an external object the externals file must stage. It
  cannot stage one without the assembly's binary, so the object refuses by
  name as an unstaged external object (#1517).
- An assembly nothing reaches binds nothing.

So the rule drops assemblies, and with them the two open gaps of its
inventory read: #721, where an identity covered only the manifest file, and
#718, where an assembly the deployer cannot see read as absent. #620 (b)
makes the change, which moves the rule identifier (DEC-2012.1).

**Pinned by** `schema_bound_references_are_held_by_the_engine_and_plain_ones_are_not`
(4513), `a_table_valued_functions_result_columns_are_what_a_view_over_it_binds`,
`a_foreign_key_binds_a_candidate_key_and_a_persisted_column_a_deterministic_function`,
`a_persisted_column_needs_its_functions_owner_to_be_the_tables`
and `synonyms_and_other_databases_are_named_and_built_ins_are_never_shadowed`
(the three-part name).

<a id="dec-1778-2"></a>

**DEC-1778.2. Fill stages what the externals file lacks, in scratch's
order, and splits the compile around the managed tables for a chain it
lifts (#1778).** The maintainer chose this on 2026-10-17. It corrects the
2026-10-14 plan that fill would order its objects as `Catalog` edges for
`settle`.

**Why not `settle`.** `settle` orders the sealed plan, and refuses a node
that is no change of it (`Refusal::Outside`, `Refusal::Mismatch`). A
filled object exists on the target already, so it never enters the plan.
Scratch is built by the reconstruction instead: the plan from an empty
schema, sorted into types, tables, keys, modules and expressions. Fill is placed
in that order, so the plan's ordering gains no edge and no pass (#1776).

**What was decided.**
- **What it stages.** Fill reads what the draft reads without `--schema`, at
  plan time and from the target. It runs the draft's SQL for every object
  the externals file did not create. It runs after that file, in its session
  and in a transaction of its own, before any managed object.
- **The externals file wins on overlap.** Objects are matched by catalog and
  by `pg_describe_object` under the empty path, which names an object alike
  on both databases. A file's copy that differs from the target therefore
  still refuses: fill never replaces it.
- **What it creates is compared, sealed and rechecked** like what the file
  created. The evidence gains no field.
- **The file's outside-write rule holds for fill.** Something the file
  created, such as an event trigger, runs on fill's statements too. So fill
  runs in a `REPEATABLE READ` transaction with the same shared-state reads,
  and a write outside the scratch database is rolled back and refused. Both
  reads come after a `RESET ALL`: a chained fill runs on a session the
  compile pinned to the target's zone, and a role's `VALID UNTIL` would
  otherwise render differently in the two.
- **A filled object that differs from the target is named as fill's.**
  Fill installs what the target's managed objects depend on now, whether or
  not the desired declarations still need it: which ones they need only
  the compile tells, and the comparison precedes it. A target object
  altered in place (an extension's member made `VOLATILE`, say) differs
  from a new one, and the comparison refuses. The refusal names fill and
  its remedy: write the object in the externals file as the target has it,
  and the file holds it. It is a rare, detectable combination with a named
  remedy, so the plan is refused rather than fill's scope narrowed. Every
  refusal of the comparison names who created the object, fill or the file:
  a difference, an identity the target does not have (a member renamed in
  place), and a kind the comparison cannot read (an extension's
  foreign-data wrapper), each with fill's own remedy.
- **An extension never waits.** An extension's script runs code of its
  own, an event trigger among it, and creates operators, casts and other
  names. Ahead of everything both are covered: the outside-write check is
  around it, and the staged comparison refuses an uncovered member before
  any compile. Between two parts of the compile neither is, and the order
  check models only relations, types and routines. So an extension that
  would wait for a managed relation, its own shape or one it names, is not
  filled, and is named in the findings.
- **A reset leaves the session's empty path pinned.** `pbps-db` pins the
  empty path with a plain `SET`, which `RESET ALL` and `DISCARD ALL`
  clear, and what runs on the session after the commit relies on it: the
  backend check's `::text`, the compile, the cleanup reads. A type fill or
  the file created may be named `text`. So every reset, in fill and after
  the externals file's discard, pins the path again for the session, not
  the transaction. Fill also resets its session after the commit, as the
  file's discard does, so a `SET` an event trigger made there reaches
  nothing that runs next; it leaves the role as it is.
- **The managed routines are found with the run's write path.** Fill looks
  up a declared routine's signature with the request's write-path extras,
  as the run's other lookups of the managed routines do, so a type named
  through an extra schema is found and filled.
- **An object one of whose parts the file created is not filled.** A file
  that stages an owned sequence alone keeps it, and fill does not create
  the table that carries it again. An extension's members are its parts, so
  no `CREATE EXTENSION` recreates a member the file staged. The object
  itself exists nowhere, so a shape naming it is not filled either.
- **A chain is lifted for what fill writes.** A shape that names a managed
  relation's row type is created between two parts of the compile:
  - the deployer's session compiles up to the step that completes the last
    column shape of every relation those shapes name, and commits;
  - the setup session creates the shape, as the externals file's owner
    would;
  - the deployer's session compiles the rest.

  That step can be among the modules: under DEC-1503.1 a split table creates
  its prefix before a declared function its generation calls, then adds its
  suffix after that function. Fill waits for the complete column shape.
  The split waits for every managed relation the shapes name, not the one
  the chain keeps. Each
  chained object carries its own prerequisites, so one waiting for a
  relation the compile does not create (a base table the plan renames) is
  dropped with what names it, and the rest are still filled. In the supplied
  layout fill runs on the compiling session, and its check ends in `RESET
  ALL`, so the deployer's reproduced settings are applied again before the
  rest compiles. The order
  check that leaves a binding unresolved when a same-named object came later
  (`Reconstruction::later_names`) counts the chained shapes' names, read
  from scratch's catalog after fill, as created at the split. A module
  compiled before it that bound, say, a routine the target's call casts to a
  domain instead is then unresolved, never sealed.
  - A generated expression compiles at the step installing its real text:
    CREATE TABLE, ADD COLUMN or SET EXPRESSION after the shared expansion
    (DEC-1503.1). The check finds that step from the column and counts what
    came after it, including modules or filled names. A
    plain default, a check or an index expression compiles after every
    module, so it keeps the rule it had.
  - Filled names are classified as the step names are. A sequence, like an
    index, has no row type (measured on 16 and 18), so it shadows only a
    relation. Which declarations read a
  chained shape only the compile tells, since a new one has no recorded
  dependency. So a declaration scratch compiles before the split, and that
  fails, refuses with a finding naming what waits for what, and the two
  remedies.

  Those shapes are compared after the compile. A chain through a routine,
  through what the draft lists for writing by hand, or through a foreign
  table still refuses. When the compile fails, each object fill could not
  stage is named, with the externals file as the remedy.
- **It always runs.** An entry without an externals file is filled whole.

**Pinned by** `resolver_lifts_a_chain_through_an_object_fill_stages`
(run-owned, and supplied on 16 and 18),
`resolver_lifts_a_chain_through_a_table_that_compiles_after_its_function`
(and its named refusal),
`resolver_refuses_an_outside_write_fill_sets_off_and_leaves_none`,
`resolver_leaves_unresolved_a_binding_a_chained_shape_would_take`,
`resolver_leaves_unresolved_a_generated_column_a_chained_shape_would_take`,
`resolver_resolves_a_call_named_like_a_chained_sequence`,
`resolver_compiles_after_a_chained_fill_under_the_deployers_settings`,
`resolver_reads_a_roles_expiry_alike_around_a_chained_fill`,
`resolver_keeps_the_empty_path_after_the_outside_write_check`,
`resolver_fills_what_a_routine_declared_through_the_extras_needs`,
`resolver_refuses_a_chain_through_an_object_the_externals_file_holds_naming_it`,
`resolver_fills_the_external_objects_no_externals_file_stages`,
`resolver_refuses_a_routine_fill_cannot_stage_naming_it` and
`resolver_compiles_a_managed_view_over_an_externals_table` (the file's
copy is not filled over), live; and the `resolver::draft` unit tests
`fill_stages_what_the_externals_file_lacks_and_leaves_what_it_holds`,
`a_shape_naming_a_managed_row_type_is_filled_once_the_managed_tables_exist`
`what_fill_cannot_stage_is_named_with_what_names_it` and
`an_object_whose_part_the_externals_file_created_is_the_files` and
`a_chained_shape_waits_for_every_managed_relation_it_names`,
`what_names_a_partly_staged_object_is_not_filled`,
`an_extension_never_waits_for_the_managed_tables`,
`resolver_names_fills_altered_extension_member_and_its_remedy`,
`only_the_chains_waiting_for_an_absent_relation_are_dropped` and
`an_extension_whose_member_the_externals_file_created_is_the_files`, with
`reconstruct`'s
`chained_shapes_wait_for_the_step_that_creates_what_they_name` and
`names_created_between_steps_are_later_only_for_modules_before_them` and
`a_generated_columns_later_names_follow_its_expression_step`.

<a id="dec-2141-1"></a>

**DEC-2141.1. The SQL Server target capture binds only id-bound references,
leaves a one-part name to its candidates, lets the engine match every name,
and needs both VIEW DEFINITION and SELECT on the dependency catalog
(#2141, #620 (a)).** It implements DEC-619.1 and DEC-619.2 in
`pbps-mssql/src/resolver/capture/`, in the shape of `pbps-pg`'s capture.
Planning does not use it yet (#2143).

- **A dependency row is one of four things**, measured on the pinned
  build:
  - a name in another database or server, which refuses by name;
  - a one-part `EXEC` (`is_caller_dependent`, no id, `EXECUTE AS` or not).
    A call to a system procedure leaves no row at all, even when `dbo`
    holds a procedure of that name;
  - a one-part name in a body that is not schema-bound. Its row carries the
    id it resolves to *now*, which is no binding: the module is recorded as
    runtime-bound and the name's candidates stand for it;
  - an id-bound reference, schema-bound or two-part, which is a binding.
    With no id the name does not exist yet, and it refuses: nothing can say
    what it will bind.

  A one-part *type* in a body, such as a local variable's, is the same
  case: its row's id moves to a type arriving in the module's schema
  (measured), so it is runtime-bound, with `sys.types` candidates in the
  module's schema and `dbo`.

  Types bind where they are used: a column's from `sys.columns`, which
  the dependency catalog does not list, and a parameter's from
  `sys.parameters`.
- **A runtime-bound name's candidates** are DEC-619.2's. A call's sets are
  asked whatever `sys` holds, and the assessment (#2142) reads them in the
  engine's order: whether `sys` holds the name is that set's own
  membership, sealed with the rest.
- **The engine matches every requested name**, by a join under `COLLATE
  DATABASE_DEFAULT`. Names compare under the database's collation, usually
  case-insensitive and possibly accent-insensitive. A match folded by hand
  would answer differently from the resolution it stands for.
- **Both permissions are required.** Without SELECT on
  `sys.sql_expression_dependencies`, which only `db_owner` holds by
  default, the read is refused (229). With SELECT but without VIEW
  DEFINITION on the database, it reads no rows, which cannot be told from no
  references. This is measured on #2141 as a `db_ddladmin`; #619's §4 named
  only the second. Each missing permission refuses by name before the read.
- **Schemas and principals are complete sets.** A call's candidates are the
  principals' default schemas, and every owner is a principal. An object the
  engine owns that something names, such as a `sys` view or a system
  procedure, is in the capture by identity only.
- **What cannot be read is refused, not sealed.** A module created `WITH
  ENCRYPTION` reads its definition as NULL even to `sa`, so it refuses by
  name. A user-defined table type is captured with its columns, CHECKs and
  keys. Its own table object is the engine's (`is_ms_shipped = 1`), so the
  ordinary object reads never list it, and a type rebuilt with another shape
  would otherwise read as unchanged.
- **A key is its ordered columns.** A PRIMARY KEY or UNIQUE constraint is
  captured with its key columns and its index's kind, and a table with its
  unique indexes that are no constraint. A foreign key binds its table and,
  by index id, the key it references; its column pairs and actions are
  properties. A key rebuilt under the same name on another column would
  otherwise read as unchanged, though no column did.
- **A state that keeps its text is a property.** A CHECK disabled with
  `NOCHECK`, or enabled without `WITH CHECK`, keeps its definition; so does
  a disabled trigger or a disabled key index. Each stops enforcing what it
  says, so its disabled (and a CHECK's trusted) state is captured, as a
  foreign key's is.
- **A seal needs its runtime candidates.** `capture_qualified` refuses, by
  the module's name, a scope that lacks a set its runtime-bound names need.
  Sealed so, a later recapture would reuse the short scope, and an object
  arriving under the omitted name would rebind the module with no difference
  to show. A set asked and found empty is a required absence; one never
  asked is no answer.
- **Replication and identity are part of the shape.** An identity's seed,
  increment and `NOT FOR REPLICATION` are captured, a table type's columns
  included, as is `NOT FOR
  REPLICATION` on a CHECK, a foreign key and a trigger. On a CHECK or a
  foreign key it also marks the constraint untrusted (measured), so either
  property shows the change.
- **Ownership matches the catalog's spelling.** A declaration spelled
  differently owns nothing, which leaves its record unqualified, never
  another object's.

**Pinned by** `mssql_each_surface_gets_the_engines_answer`,
`mssql_a_one_part_names_candidates_see_an_arrival_in_the_modules_schema_only`,
`mssql_a_schema_bound_binding_is_the_targets_observed_one`,
`mssql_unreadable_dependency_metadata_never_verifies`,
`mssql_a_procedure_calls_candidates_follow_sys_and_the_executing_principals`,
`mssql_a_recapture_finds_a_lasting_change_from_another_session_and_not_a_restored_one`,
`mssql_ownership_follows_the_declaration_and_an_owner_change_is_a_difference`
`mssql_a_candidate_is_matched_under_the_databases_collation`,
`mssql_an_encrypted_module_refuses_by_name` and
`mssql_a_table_types_shape_is_captured_through_the_procedure_that_takes_it`
`mssql_a_keys_columns_and_a_foreign_keys_target_key_are_captured` and
`mssql_a_checks_disabled_and_untrusted_states_are_differences` and
`mssql_a_one_part_type_in_a_body_is_runtime_bound_with_type_candidates`,
`mssql_a_seal_without_its_runtime_candidates_refuses` and
`mssql_an_identitys_seed_and_not_for_replication_are_differences`, live;
and the `resolver::capture` unit tests.

<a id="dec-2153-1"></a>

**DEC-2153.1. The SQL Server capture compares every column a catalog view
reports, minus a reasoned skip list (#2153, in #2150).** The maintainer
agreed on 2026-10-18, after #2150's seventh review round. It applies
§8's rule (DEC-619.4) to the capture, and the capture rule moves to
`mssql-capture-v2`.

**Why.** From round b on, every finding was one column the capture's
hand-written projection did not read:

- a key's columns;
- a CHECK's, trigger's and index's disabled state;
- an identity's seed;
- `NOT FOR REPLICATION`;
- a table type's identity;
- a unique index's filter.

An unread column compares as unchanged, so an object rebuilt with only that
column changed recaptured as the same. A hand-written list misses one
column after another, which is why §8 rejected it for the externals file.

**The rule** (`pbps-mssql/src/resolver/capture/columns.rs`, `whole.rs`):

- **Each view is read whole.** The 17 views the capture's objects come
  from are `sys.objects`, the module, synonym, constraint, key, foreign-key
  and trigger views, the three column views, the index views,
  `sys.parameters` and the two type views. Each is read from its own column
  list in `sys.all_columns`, and each row is filed under the object, column
  or type it describes.
- **Values are read without loss.** A value is converted to text in a style
  that keeps it whole:
  - ISO 8601 with milliseconds for a date or time, since the default
    style keeps a `datetime` only to the minute;
  - 17 digits for a `float`;
  - hex for a binary value.
- **What a rule does with a column.**
  - **An id is compared as the identity it names:** a schema, principal,
    object, type, column, index, data space, XML schema collection or
    column encryption key. A table type's own table object is named by its
    type.
  - **Some columns ending in `_id` are compared as reported,** each for a
    reason. A position (`column_id`, `parameter_id`, `index_column_id`,
    `constraint_column_id`) is the same on every database of the same
    shape, and `system_type_id` is an engine constant.
  - **A few columns are skipped:**
    - `create_date` and `modify_date`, which differ by construction;
    - an identity's `last_value`, a status;
    - each row's own key;
    - a table type's own table object, read through its columns.
  - **Any column no rule names is compared as reported**, so a column a
    later build adds is compared before anyone names it.
  - **An id column no rule names refuses by name.** Compared raw, it would
    compare one database's numbering.
- **A table type's own objects bind nothing to follow.** Its computed
  column, DEFAULT and CHECK may not call a user function on the pinned
  build (2785, 4105, measured), so its dependency rows name only its own
  columns. Should a build allow more, the capture refuses that type by name
  rather than leave the function out of its closure. A constraint on its own
  table object, such as a column's DEFAULT that `default_object_id` names,
  stands as its type's, since its name is the engine's and its definition
  is in the type's structure. This answers #2150's second ready review.
- **A bound DEFAULT or RULE is a binding.** A standalone DEFAULT or RULE
  bound with `sp_bindefault` or `sp_bindrule` is what its column or alias
  type runs. So a column's or a type's `default_object_id` or
  `rule_object_id` naming one is a binding, and its object, definition
  included, joins the closure. The type pass and the object pass alternate
  until neither finds anything new, since a type can bind a rule. This
  answers #2150's third ready review. The same review's
  engine-generated-name finding is deferred to #2157, for #2142's
  target-versus-scratch comparison.
- **A sequence and an XML schema collection are compared too.**
  `sys.sequences` is one of the views read whole: a sequence a DEFAULT
  draws from is compared on its declaration. Its `current_value`,
  `last_used_value` and `is_exhausted` are skipped as status. A typed
  `xml` column's collection is named together with the schemas it holds
  (`XML_SCHEMA_NAMESPACE`), so `ALTER XML SCHEMA COLLECTION … ADD` differs.
  This answers #2150's fourth ready review.
- **A data space and a column encryption key are named with their
  definitions.** A partition scheme carries its function, boundaries and
  destinations, a NEXT USED filegroup included, since `SPLIT RANGE` moves
  rows without renaming anything. An encryption key carries its values and
  their master keys. A `sql_variant` is read in style 126, which keeps a
  date to the millisecond. This answers #2150's fifth ready review.
- **No stand-in can collide.** An object's indexes are a list in name
  order, a heap (which has no name) as `null`, since any text could also be
  an index's name. A system-procedure candidate must name `sys`, the only
  schema that holds one; any other refuses rather than seal `sys` members
  under it. This answers #2150's sixth ready review.
- **Each kind's own view is read whole.** `sys.tables`, `sys.views` and
  `sys.procedures` add what only that kind has: a table's temporal, ledger,
  lock-escalation and durability settings, a view's CHECK OPTION, a
  procedure's startup flag. A table's `max_column_id_used` is skipped as
  history, since the same shape reads differently by the columns it once
  had. This answers #2150's seventh ready review.
- **Every catalog view is classed** (`catalog.rs`). Each of the 311 views
  the pinned build reports, the dynamic management views aside, is read
  whole, read as the definition an id names, read by the typed reads,
  refused by name, or set aside with its reason. The refused are CLR
  objects and types, external tables and numbered procedures. The set
  aside include compatibility views, instance scope, telemetry, Service
  Broker, authorization (read by #611's context), derived usages and
  documentation. The audit, at the maintainer's request, added 21 views
  read whole: masking, trigger order, periods, change tracking, full-text,
  the per-index views, partitions, edge constraints and security policies.
  A security policy on a captured object joins its closure. A full-text
  stoplist is compared by its words and a search property list by its
  properties.
- **An object a row names joins the closure.** Every object of the
  database's own that a translated row names by id, such as a temporal
  table's history table, a ledger view or an edge constraint's tables, is
  read too. Its own properties are then compared, not only its name.
- **A retained identity must be one the capture can look up:** an object
  or a type by schema and name, or a schema or principal. Any other
  refuses, rather than being sealed as asked yet never read. This answers
  #2150's ninth ready review.
- **Every dependency class a module can report binds.**
  - **Class 7, an index,** binds its table, whose properties hold the index.
  - **Class 10, an XML schema collection,** binds the collection with the
    schemas it holds.
  - **Class 21, a partition function through `$PARTITION`,** binds the
    function with its parameters and boundaries. A partition function has
    no schema, so its schema-less name is no runtime-bound name (measured).
- **Settings without a name of their own.** A full-text catalog is compared
  with its accent sensitivity and default flag. A full-text index's system
  stoplist (`0`) and no stoplist (`NULL`) stay distinct. Two partition
  schemes sharing a function each carry the whole function. This answers
  #2150's tenth ready review.
- **The typed reads stay.** The dependency classification, the closure,
  the candidates and ownership read them (DEC-2141.1). The whole rows are
  what a capture compares.

**Pinned by** `mssql_every_catalog_column_has_a_rule_or_is_compared` (every
column the pinned build reports for every view has a rule or may be compared
as reported), `mssql_a_column_no_rule_names_is_compared` (a unique
index's filter and a column's `SPARSE`) and
`mssql_a_table_types_expressions_call_no_user_function` and
`mssql_a_bound_default_or_rule_is_a_binding_and_its_definition_is_compared`
and `mssql_a_sequences_declaration_and_an_xml_collections_schemas_are_compared`,
live; and
`a_dependency_of_a_table_types_own_objects_refuses`,
`a_heap_and_an_index_named_like_a_stand_in_are_both_kept` and
`a_system_procedure_set_naming_another_schema_refuses`. Each test fails with its part
of the rule removed. The rebuilt-alike case of
`mssql_an_identitys_seed_and_not_for_replication_are_differences` fails if
the dates are compared.

<a id="dec-2236-1"></a>

**DEC-2236.1. SQL Server scratch mirrors the PostgreSQL lifecycle, with a
live instance marker, a loginless sandbox, a catalog-driven empty check
without a build-keyed baseline, and one inventory for
reverse-dependency cleanup (#2236).**

- **Separation precedes setup.** The scratch session creates a generated
  global temporary marker, proves it can see the marker itself, and asks
  the target to look for it. Visibility proves the same instance; equal
  database IDs there refuse the target itself. The target is bound to the
  planning read by `master`'s `family_guid`, which is a lineage identity,
  never proof of separate instances. Backend checks keep the original
  marker session pinned, and a new setup or cleanup connection must see
  that live marker and the recorded database identity.
- **The layout follows the measured boundary.** A capable account on
  another instance creates the run's login and database. The CLI records
  their cleanup obligation before the first creation, including partial
  failure. On the target's instance only a supplied database qualifies.
  Its initial inventory must already be clean; existing contents refuse
  without being dropped. After acquisition a refusal still cleans setup.
  Unlike PostgreSQL, SQL Server keeps the run-owned database with its
  creator: the sandbox executes setup, not the generated login. Measured
  with `ALTER ANY LOGIN` and `CREATE ANY DATABASE`, transferring ownership
  to the new login fails with 15151 without `IMPERSONATE`. That extra
  permission is unnecessary and is not added to the acquisition contract.
- **Two fresh-option sources, no permission invented.** The run-owned
  administrator creates a generated reference database beside scratch,
  reads its whole `sys.databases` row and drops it immediately, on read
  failure too. Both databases inherit that instance's `model`.
  A supplied owner need not be able to create a database: it uses `model`'s
  row with only the measured creation-decided bits replaced. Broker,
  full-text and data retention start enabled; mixed-page allocation,
  read-only, clean shutdown, trust, chaining, broker priority, accelerated
  recovery and optimized locking start disabled. The live measurement
  enumerates every reported column, toggles model options where accepted,
  creates a database, and restores and verifies `model` after every case.
- **READ_ONLY model is a named refusal.** Measured on 17.0.4075.5:
  `ALLOW_SNAPSHOT_ISOLATION OFF` on a read-only `model` reports ON, but its
  newborn reports OFF. Explicit ON produces an identical model row and
  a newborn reporting ON. The visible row cannot recover the persisted
  bit, so supplied scratch names the state and the remedy
  `ALTER DATABASE model SET READ_WRITE`. It never guesses an inherited
  option. This is the rare, detectable-state refusal authorized by the
  maintainer's standing rule.
- **Every unnamed database column is compared.** Values retain SQL types,
  booleans, numbers and NULL; no string sentinel stands in for absence.
  Identity excludes only `name`, `database_id`, `create_date`,
  `physical_database_name`, `service_broker_guid` and `owner_sid`.
  `log_reuse_wait` and `log_reuse_wait_desc` are statuses: FULL recovery
  waiting for `LOG_BACKUP` qualifies. Collation, compatibility level,
  containment and ANSI settings are compared with the target instead.
  A test holds those exclusions exactly to §9's reported database facts,
  so the two comparisons cannot contradict one another.
- **Option C for emptiness.** Each database-scoped securable class
  reported by `sys.fn_builtin_permissions` must have a known catalog.
  A sweep of `sys.all_views` on pinned 17.0.4075.5 also covers partition
  functions and schemes, plan guides, event notifications, audit
  specifications, filegroups and files, Always Encrypted keys and values,
  every extended-property class, broker priorities, conversation endpoints
  and orphan groups/transmissions, external data sources/file
  formats/libraries, database and table change tracking, FILESTREAM
  settings, automatic tuning mode/options, Query Store hints/forced
  plans/per-query tuning, and ledger digest locations. Historical digest
  locations have no safe cleanup rule and refuse by name. A populated ledger
  digest location could not be tested because it needs external storage;
  the guard refuses any returned row. Parent removal was measured for search
  properties, sensitivity classifications,
  security predicates, XML/JSON/spatial/columnstore indexes, ordinary
  columns/constraints/statistics/parameters/dependencies and external
  library files. Full-text catalogs can be created and dropped, but stoplist
  and index creation fail (7609); empty child catalogs are not a
  parent-removal measurement. Ledger history retains
  soft-deleted objects, so their names still refuse. Outside the accepted
  residuals below, no user-created row qualifies. The fixed schemas,
  principals, membership and database grants must be present; engine-created
  broker objects and the system-owned R/Python languages
  are the measured built-ins. A denied or unreadable catalog refuses by
  name, never as an empty inventory.
- **Accepted residual: database encryption key with encryption OFF.** The
  whole `sys.databases` row is unchanged; reading the key needs server-level
  `VIEW SERVER SECURITY STATE` (15562 as the loginless `db_owner`). No object
  creation, binding or compilation depends on it. Encryption ON changes
  `is_encrypted`, so the whole-row comparison refuses. pbps never creates
  a database encryption key, so cleanup cannot leave one behind; run-owned
  and Docker databases start new.
- **Accepted residual: granular Query Store options.** `db_owner` can change
  `QUERY_CAPTURE_MODE`, `MAX_STORAGE_SIZE_MB` and similar options without
  changing `sys.databases`. Fresh defaults vary by version with no
  `is_default`, so a baseline would be build-keyed. They govern plan
  collection, never object creation, binding or compilation. Hints, forced
  plans and per-query tuning that affect execution remain inventoried and
  cleaned. Neither residual adds a read, permission or baseline.
- **System-view SELECTs have a measured reason.** A fresh user database's
  232 system-object grants are all SELECT on catalog views; 24 are hidden
  from `sys.all_objects` but report `IsMSShipped` and `IsView` through
  `OBJECTPROPERTYEX`. A system object cannot be schema-bound (2720), and
  DENY SELECT on `sys.objects` still permits creation of a view, inline
  function, procedure and computed column. The loginless `db_owner` user
  can grant, deny and revoke those SELECTs itself. They are skipped;
  every other system-object permission must be absent. Procedures,
  functions and DMVs refuse grants in a user database (4629), CONTROL or
  ALTER on a catalog view refuse (4606), and a system-type grant refuses
  (15151). A catalog read under DENY still errors and refuses by name.
- **The sandbox is the execution boundary.** An owner creates a user
  without a login, adds only its `db_owner` membership, and enters it
  `WITH NO REVERT` on a dedicated connection. The setup CONNECT grant
  SQL Server gives the new user and that membership are the only added
  baseline entries. Before plan DDL, the source account must prove
  `VIEW ANY DATABASE` and list every database. The sandbox reads
  `HAS_DBACCESS` for each; NULL is unreadable, and admission anywhere but
  scratch, `master`, `tempdb` and `msdb` refuses by name. In each system
  database its token must be exactly guest/public. The system-database
  grant-equality choice in DEC-619.3 is superseded by the fixed rules below.
- **System-database permissions follow rules, not a build's list.** In
  `master`, `tempdb` and `msdb`, database permissions must be exactly the
  CONNECT GRANT to guest and the two VIEW ANY COLUMN MASTER/ENCRYPTION KEY
  DEFINITION GRANTs to public. Every object permission must resolve as
  ms-shipped; a GRANT must be public's object-level SELECT or EXECUTE.
  A DENY qualifies because it only narrows reach; a denied required read
  still errors by database and catalog name. No other permission class,
  permission on a non-ms-shipped object or guest role membership qualifies.
  In particular, public must not execute an administrator's own
  `EXECUTE AS OWNER` procedure. Guest owns only its schema, public owns
  nothing, and every violation names its database, grantee, permission and
  object or role.
  - `sys.all_objects` omits hidden system views even for an administrator.
    `OBJECTPROPERTYEX(major_id, 'IsMSShipped')` resolves them inside each
    database; NULL refuses as unresolvable, never absent. Object names come
    from `OBJECT_SCHEMA_NAME` and `OBJECT_NAME` in that same context. The
    live test requires a nonempty set of grants resolved only this way.
  - **Accepted residual:** an administrator's added public GRANT on an
    ms-shipped object is indistinguishable from a shipped one. Measured
    EXECUTE grants on `sys.xp_cmdshell` and `sys.sp_helptext` differ in no
    `sys.database_permissions` column except `major_id`. Every login on the
    instance already holds this public reach, including the supplied
    account, so the sandbox gains nothing. This residual is accepted;
    there is no build-keyed system-database permission list.
- **Cleanup shares the inventory.** Extended properties precede grants
  and memberships; schema-bound dependents precede their dependencies;
  foreign keys precede the keys they reference. Owned roles precede their
  owning roles or users (dropping an owner first is engine error 15421).
  Catalog-ID dependency edges, without changing ranks, put mapped users
  before their certificate or asymmetric key by SID (15559), signatures
  and counter-signatures before their signer, and keys before their owners
  and master-key protectors. They also order symmetric-key encryption
  chains, assembly references, table types using alias types and external
  models using credentials. Bound types/columns precede standalone rules
  and defaults; standalone defaults use `DROP DEFAULT`. Dependency cycles
  retain their named refusal; cleanup gains no password or encryption
  change to break them.
  Modules, tables and types
  precede schemas, which precede owning roles/users. Partition schemes
  precede functions, and encryption keys precede master keys. Conversations
  end before broker parents are dropped; external tables use their own DROP
  syntax before data sources/formats/credentials. Security policies precede
  their tables and functions. Table change tracking is disabled before
  primary keys (3735), and database tracking after tables. Tuning mode
  returns to AUTO before options return to DEFAULT (15715); runtime actual
  state is not a baseline. Hints and forced plans are cleared before Query
  Store query removal (12456). Unknown
  cleanup kinds refuse with their names. A fresh administrator session
  drops the sandbox last and re-reads the full inventory. All other cleanup
  DDL stays in a `NO REVERT` sandbox, guarded on each statement: database
  DDL triggers must not gain the supplied account's server authority.
  The final privileged drop first verifies that no other object remains.
  A failed
  cleanup takes precedence over the run's refusal and names what may
  remain.
- **No binding answer is fabricated.** Acquisition and checks now reach
  the CLI path, then return `Error::Binding` naming the unimplemented
  SQL Server externals step (#2237). PostgreSQL retains fill before
  preparation; its orchestration moves inside its engine arm so MSSQL
  can acquire before refusing. Ordinary planning without a required
  resolver gains no new read or connection. Full reconstruction,
  compatibility qualification and assessment remain #2238.
- **Docker and fixtures keep the existing runner.** SQL Server supplies
  EULA acceptance, generated policy-compliant credentials, loopback 1433
  publication and login plus `SELECT 1 AS ok` readiness. LOGIN, Docker
  environment and connection use the same fixed-prefix derivation from
  generated entropy, without logging it. A second fixture uses the same
  immutable image and server collation as the primary. `resolver-mssql`
  owns these live tests in CI, joins `ci-gate`, and is omitted on PR runs
  under DEC-1835.1. Every ignored test has an execution owner.

**Pinned by**
`model_inheritance_is_measured_and_read_only_model_refuses_with_its_remedy`,
`fresh_row_exclusions_are_exactly_the_database_facts_compared_with_the_target`,
`unknown_columns_nulls_and_sql_types_remain_part_of_the_comparison`,
`numeric_tokens_and_a_textual_null_do_not_lose_their_distinctions`,
`supplied_options_compare_every_column_and_allow_log_backup_status`,
`inherited_model_objects_refuse_and_the_model_is_restored_before_assertions`,
`scratch_inventory_reads_every_catalog_and_cleans_contained_dependencies`,
`assembly_references_drop_dependents_before_providers_as_owner`,
`cyclic_symmetric_key_protection_refuses_by_name_and_preserves_the_keys`,
`system_catalog_selects_are_creation_independent_and_other_system_permissions_refuse`,
`sandbox_checks_all_database_names_and_the_complete_system_contract`,
`system_database_permissions_follow_fixed_rules_and_restore_each_change`,
`only_shared_shipped_grants_or_narrowing_denials_qualify`,
`unresolved_or_non_system_objects_refuse_even_when_denied`,
`a_live_marker_distinguishes_instances_and_pins_the_backend_before_any_setup`,
`mssql_supplied_acquisition_refuses_target_and_cleans_after_the_externals_refusal`,
`mssql_run_owned_acquisition_removes_its_login_database_and_reference_on_refusal`,
`mssql_run_owned_acquisition_needs_only_login_and_database_creation_privileges`,
`failed_database_creation_and_failed_reference_reads_release_every_recorded_resource`,
`mssql_supplied_guest_admission_dirty_inventory_and_persistent_options_refuse_by_name`,
`mssql_supplied_owner_needs_no_creation_and_changed_visibility_or_system_context_refuses`,
`mssql_docker_supplied_inventory_and_sandbox_use_the_same_contract`
and `mssql_docker_removes_the_container_on_success_failure_and_cancellation`,
with negative cases and live engine measurements.

<a id="dec-2263-1"></a>

**DEC-2263.1. Scratch emptiness checks only rehearsal-observable and separation
state, with fixed definitions for mutable built-ins.** The closed sets are
§7 of `RESOLVER-MSSQL.md`: user-created securables/non-securables, resolution,
ownership/permission chains and compilation options; and the sandbox's token,
grants, signatures, execution paths and possible outside sends. Physical
allocation, plan collection and unused key material fall outside both sets:
file growth/size/maxsize, primary autogrow, granular Query Store options and a
DEK with encryption OFF pass without new reads, permissions or version baselines.
In-set built-ins excluded by name or ID must exist; their alterable relevant
columns equal one fixed definition across builds. Cleanup resets a known
definition or refuses by name; it never recreates a missing built-in, including
a revoked fixed database grant. The measured route, guest and fixed-role
changes can be reset. System assembly and language ownership cannot: their
fresh owner is `sys`, but even loginless `db_owner` gets 15151 assigning it
back. They refuse with the changed owner and the remedy to supply a new scratch
database; cleanup sends no ALTER or DROP for them. Live variants pin restoration,
unchanged refusals and residual admission through supplied acquisition.
This supersedes the matching empty-check and residual rules in DEC-2236.1.

<a id="dec-2267-1"></a>

**DEC-2267.1. Reproduce database authorization inside the sandbox, entering
scratch dbo irreversibly only for a captured dbo deployer with TRUSTWORTHY
OFF.** Database reconstruction is separate from login defaults; compile
sessions restore the captured effective language, date and SET settings and
read them back. Ordinary deployers remain loginless users. A db_owner
stand-in for dbo is wrong: an object DENY stops the member and does not stop
dbo. Both routes enter from the sandbox `WITH NO REVERT`; the dbo route
checks `is_trustworthy_on = 0` both before and after entry. This amends
DEC-619.3's statement that both execution users are loginless.

Measured on SQL Server 17.0.4075.5 on 2026-10-22, with both sa and ordinary
owner logins, TRUSTWORTHY OFF makes entered dbo equal to the sandbox on every
escape probe: another database (916), msdb (229), CREATE DATABASE (262),
CREATE LOGIN (15247), server roles (15151), EXECUTE AS LOGIN (15406),
TRUSTWORTHY and DB_CHAINING (5069), BULK (4860), REVERT (15196), and linked
servers with fixed/self mappings (15274, measured on 16 because the 2025
Linux provider cannot connect). Owner-login controls have the owner's
reach. With TRUSTWORTHY ON, entered dbo gains that reach: an sa owner gives
sysadmin and an ordinary owner gives access to its other database. The
ordinary sandbox does not gain the same reach.

The original BULK probe sends entry and SELECT in one batch and reports
4860. The same SELECT in a later batch after entry reports 4834 (bulk-load
permission denied). Both paths are measured and tested; neither returns
the file bytes. Token `usage` is fixed-width, so the readers remove its SQL
padding before matching `DENY ONLY`.

The dbo entry adds only DENY ONLY owner-login/server-role entries to
`sys.login_token`, and dbo/db_owner DENY ONLY entries beside guest/public
in each system database's `sys.user_token`. Only the validated dbo route
accepts these measured entries; grant-capable or unrelated additions refuse.
The sandbox and ordinary deployer retain the strict guest/public token rule,
and all routes retain the existing guest/public ACL and ownership rules.

Staged-object authorization retains effective answers and visible grantor,
grantee, object and column identities. Object states are typed GRANT,
GRANT_WITH_GRANT_OPTION or DENY; column REVOKE is a distinct typed exception
replayed after object grants. The authorization rule is `mssql-auth-v2`.
Effective owners reuse capture's explicit/parent/schema resolution. A
partition over every held schema and staged object, anchored to deployer and
dbo, compares only equality relationships. Trusted setup sets ownership
before ACLs because ALTER AUTHORIZATION clears object permissions. A
file-supplied contradictory owner refuses without mutation. Final settlement
re-reads database authority and staged effective permissions and ACL rows.
The CLI still refuses at the externals boundary; this adds no fabricated
prepared or binding certificate.


<a id="dec-2268-1"></a>

**DEC-2268.1. Staged SQL Server comparison projects a canonical capture with
an explicit OBJECTPROPERTYEX manifest, and screens multipart references in
one catalog-based check (#2268).** Semantic function properties cannot be
recovered from a signature or from skipped module text. Retain them in the
ordinary target capture, moving its rule to `mssql-capture-v3`, so the final
capture and later opening/closing checks seal the facts scratch relied on.
The named API has no property enumeration: every supported manifest name has
an explicit disposition; future scalar catalog columns still compare by
default. NULL is a value, whereas an unreadable object or incomplete result
refuses. Owner and schema IDs, fulltext catalog IDs and key-column IDs become
logical identities. Data/progress counters never enter the seal.

Projection removes every representation of skipped bodies, defaults and the
named child summaries. A mixed index-presence summary is redundant too: the
retained unique indexes are compared directly. Retained properties have no
build-keyed expected values. Cascade closure follows external CASCADE edges
in both directions, independently for DELETE and UPDATE, and includes only
matching INSTEAD OF trigger barriers on referencing tables. It preserves the
engine's legality decision rather than implementing a second cascade checker.

The maintainer's 2026-10-22 choice supersedes the planning document's source
parser recommendation. Dependency rows with server/database qualifiers refuse,
including current-database and deferred-missing references; synonyms use
`PARSENAME(base_object_name)` at the same boundary. Other-database `sys`
objects leave no dependency row, an accepted residual under build equality.
Dynamic SQL is outside creation-time binding. Keep this one named check for
#2280 to relax for declared dependencies; no parser or source heuristic tries
to close the documented residual.

Names are resolved by the engine under the database collation, including
managed declarations and cascade seeds; stored spelling is still a compared
property, since measured `SELECT *` result columns and recorded bound names
carry it. A root resolved on both sides refuses by its two spellings rather
than being reported absent; case-sensitive absence remains absence. The
accepted handoff retains exact target catalog identities, with no case or
accent normalization.


<a id="dec-2269-1"></a>

**DEC-2269.1. Externals execute in a dedicated irreversible sandbox session,
complete inventory deltas pass staged comparison, and managed dependencies
wait for reconstruction (#2269).** An outer transaction is not containment:
measured dynamic EXEC commits it and its DDL survives a later error. The CLI
records owned cleanup before setup, drops file/compile sessions before release,
and inventories through a separate bounded owner session, so a file's DENY or
session settings cannot certify an empty inventory. Only generated setup
identities are excluded; object/column ACL rows belong to their created root
and are checked by the authorization verifier. Unknown standalone inventory
classes refuse by name. A sys.objects row alone does not qualify an object
kind whose dedicated catalog is skipped; file-created Broker queues refuse
even when both names exist. Ordinary GO
is a quote/comment-aware client separator; directives and repetition refuse
before any batch runs. No shell client is involved.

Automatic staging consumes catalog structure, never original module bodies,
assembly bytes, computed/default expressions, filtered-index predicates or
cross-database text. Alias types, ordinary table columns and unique B-tree
keys, nullable shape views, sequences, constant scalar-function templates and
external CASCADE constraints have bounded templates. Full staged comparison
still qualifies every produced shape and refuses any unreproduced property;
semantic properties are never skipped to make a template pass. In particular,
a non-nullable view column refuses the nullable template. File-supplied owners
are checked without repair; only renderer-created objects receive trusted
owner reconstruction, before ACL replay. ACL-only principals discovered after
the file extend the map without renumbering already-created principals.

The legal DELETE CASCADE chain a -> managed -> x cannot be staged before
managed reconstruction: creating x_managed then reports 1767, while creating
the managed table in the externals file is a managed-set overlap. The
maintainer chose a named refusal in #2269. The missing external root or
cascade prerequisite names itself and its managed dependency and says it waits
for reconstruction (#2238); the renderer makes the same refusal before DDL.
Only initially held schemas are set up before the file. Missing required
schemas are filled afterwards without changing a file-created schema's owner;
its target grants are replayed after owner comparison. This lets the file
create an external schema, including one required by a managed binding.
The renderer's trusted ALTER AUTHORIZATION also measured a duplicate owner
representation: sys.tables.principal_id becomes explicit dbo where the target
inherits dbo from its schema. Project this field from each named sys.objects
subview as well as sys.objects; effective owner equality remains compared.
No dependency is removed from comparison and no deferred staging capability
is fabricated. #2238 lifts the refusal through chained staging, following
DEC-1778.2, and compares each external after its managed prerequisite exists.

<a id="dec-2269-2"></a>

**DEC-2269.2. Supplied scratch cleanup removes type ACLs with a recorded
DROP TYPE rather than independently revoking their rows.** On SQL Server
17.0.4075.5, the real staged replay produces class-6 GRANT, DENY and grant-option
chains under mapped owners and grantors. REVOKE with the recorded grantor
works while its capability remains, but revoking a grant option with CASCADE
first removes downstream rows and that grantor's capability: a later REVOKE
from the same inventory snapshot then fails with 15151. The catalog scan does
not promise the reverse grant order. After dependent objects are removed,
plain DROP TYPE succeeds with those ACLs still present and removes all of
them. ALTER AUTHORIZATION ON TYPE also clears existing class-6 rows, so trusted
ownership reconstruction must still precede ACL replay.

Associate each class-6 row with its catalog type identity. Omit its independent
cleanup entry only when the inventory contains cleanup SQL for that exact
type ID. An unreadable type name refuses, and a row without its own recorded
type drop remains an unsupported cleanup entry. The final inventory read is
mandatory: a failed type drop or any surviving row must still refuse release.
Parent-carried ACL names remain in the inventory's diagnostics, so that read
reports surviving permission rows as well as their type without scheduling
an independent REVOKE.
This exception is specific to measured type ACLs; it does not relax cleanup
for other permission classes or certify an unreadable catalog as empty.

<a id="dec-2270-1"></a>

**DEC-2270.1. SQL Server seals an applicable same-instance file policy, and
reported scope v2 omits user assemblies entirely.** The optional server-entry
setting distinguishes omission from an explicit PostgreSQL setting, which
refuses even for `refuse`. Docker rejects the field. SQL Server resolves
omission to `Refused`; its scratch adapter refuses `NotApplicable` and admits
a same-instance file, including an empty one, only for `Allowed`. Target
database refusal precedes file admission. Every sandbox and staged comparison
still runs, and `outside_writes` supplies no consent for this boundary.

The shared runtime carries `SameInstance::{NotApplicable, Refused, Allowed}`.
Only `NotApplicable` is omitted on the wire, preserving legacy PostgreSQL
serialization and plan identity. A missing value reads as `NotApplicable`,
never `Allowed`. Applicable choices enter the existing qualification/runtime
identity and plan checksum, and human and JSON explain show both choices.
The first SQL Server evidence reader (#2143) must require `Refused` or
`Allowed`, admit only `mssql-reported-scope-v2`, and refuse a missing or
inapplicable policy. This extends the existing carrier without an evidence
version bump or enabling the unbuilt SQL Server planning path.

On SQL Server 17.0.4075.5, an unused user assembly has a sys.assemblies row but
no sys.assembly_modules row. A CLR scalar function is type FS, and a managed
view records its dependency on that function. Environment reads no longer
query or hash assembly binaries; v2 removes the assembly fact family and
retains the v1 history unchanged (DEC-2012.1). Capture still refuses a reached
CLR object by name because its binary cannot be staged. Binary staging
remains #2106. This implements DEC-619.4 and closes the manifest-only identity
and hidden-assembly issues #721 and #718 without treating hidden code as absent.

*Superseded in part by [DEC-3406.5](#dec-3406-5) (#3406): the v1 history is
no longer retained; the tests pin only v2 and its facts.*

<a id="dec-2270-2"></a>

**DEC-2270.2. Staged authorization uses the same designated-child skip list
as staged shape comparison, retaining every explicit child root.** On SQL
Server 17.0.4075.5 a target table with an authored DEFAULT was rendered without
that DEFAULT, as the comparison rule requires, but OwnerPartition included
the captured constraint as another mandatory subject. The target and scratch
table both had effective owner dbo, their database owners both had SID 0x01
and login sa, and PrincipalMap mapped dbo to dbo. Only the target partition
contained the DEFAULT constraint. Removing the DEFAULT made the unchanged
supplied same-instance path pass; this was a comparison-scope bug, not a
fixture-owner difference or an engine limit.

Use one predicate for parented DEFAULTs, CHECKs, foreign keys and triggers,
the existing staged skip list. The complete target capture and its sealed
facts stay intact; only authorization subjects omit an unretained designated
child. An explicit root still participates, including the cascade and INSTEAD
OF trigger prerequisites retained by cascade_scope. The CLI final ownership capture also retains the required external roots,
because inventory carries a child with its newly created parent. Standalone
defaults, keys, user types and unknown kinds are not skipped. Ownership and ACLs of
all retained subjects still compare, and file-supplied ownership is never
repaired. Filtering only the renderer would leave the same false refusal in
the other OwnerPartition callers.


<a id="dec-2323-1"></a>

**DEC-2323.1. Declared cross-database rehearsal retains per-dependency placement
in SQL Server's preparation handoff.** Same-instance scratch binds the real
other database without creating a companion, as measured on SQL Server
17.0.4075.5 and approved on #2323. B1's comparison and its `declared, not
compared` label remain unchanged. A run-owned scratch on another instance
creates a same-named companion containing the declared objects. Readable
objects use catalog rendering and staged comparison; unreadable objects use
the declared shape. A declared view selects a private shape table, preserving
kind V and exact nullability. A nullable literal view loses NOT NULL, while a
shape-preserving literal view leaves write dependency metadata incomplete;
neither replaces the private table. Creation and cleanup belong to the run,
outside the irreversible compilation sandbox. Supplied scratch on another
instance, name collisions and undeclared three-part references refuse by name.

The typed preparation record distinguishes binding against the real database
from a companion rendered from the catalog or the declaration. Tests assert
that handoff directly. This changes no plan format or published schema;
#2238 carries the record into sealed evidence when SQL Server reconstruction
is delivered. The `runtime.same_instance` file-admission policy is not a
placement observation and is never reused for this record. DEC-619.3's live
marker and sandbox boundary are unchanged.

The 2026-10-24 maintainer decision supersedes the private-table choice above
for a readable declared view. Object-level VIEW DEFINITION is sufficient for
its own catalog inputs; this path does not require database-wide capture
privileges. Follow dm_sql_referenced_entities through every readable object.
Rebuild tables from V4 facets, including computed expressions, identity,
collation and rowversion; replay view definitions unchanged, recursively;
reproduce INSTEAD OF verb presence. Compare output metadata and obtain any
needed physical source grouping with describe_first_result_set in the
companion, where the run owns the objects. An unreadable object is named in
a partially-unverified limitation. Replay errors, metadata mismatches and
unavailable physical lineage likewise retain their reason and fall back to a
single source group. A fallback cannot leave a dependent declared root
verified against the replaced shape. UNION lineage can stop at the view
itself even with is_updateable=true; that is not a physical table group.

Catalog reads on the target never include INSERT, UPDATE, DELETE or MERGE
text, or NOEXEC, PARSEONLY or FMTONLY probes. DDL and trigger-presence templates
run only in the owned companion sandboxes. Hidden base computation and
hidden nested views made equal output metadata silently insufficient in
measurement round 4; checking the whole closure makes those named
limitations instead of claiming verification. Typed closed verification and
limitation variants travel with the placement in Prepared. #2238 b4c carries
them into ResolverRuntime::Scratch later; this slice adds no evidence field,
plan format or Schema member. Apply's real-object transaction boundary and
B1 comparison labels remain unchanged.

V4's binding-relevant view index metadata is retained throughout the readable
closure: index names, uniqueness, clustered/nonclustered kind, key order and
direction, and included columns. Names are binding input to INDEX hints;
schema binding alone cannot admit NOEXPAND without a unique clustered index.
Read sys.indexes and sys.index_columns under object VIEW DEFINITION, create
the unique clustered index first, and compare the complete readable view
index set before recording verification. An unreadable name or key,
unsupported reconstruction or differing set names the view and index in a
typed limitation. A single-source fallback remains schema-bound and
recreates readable indexes where possible. If that also fails, the index
limitation retains its prior hidden-object or replay cause; a managed hint
may fail rehearsal by name rather than acquire a false verified outcome.
Apply's real-object binding remains DEC-2322.1. Class-7 INDEX references name
their owning relation and follow that relation's visibility and rendering.

An unchanged stored definition can still carry the old name after a rename.
Replay each relation in a companion-only transaction and confirm that the
expected relation exists before committing it. Otherwise roll back that DDL
and retain the replay limitation before building the fallback. This keeps an
unexpected CREATE name from leaving an untracked support view; the target
still receives catalog reads only.

Output-shape fallback materializes unsupported generated, hidden, sparse,
column-set, graph and masked columns as ordinary columns, retaining their
native output type, collation and nullability. Alias columns use their readable
native base type, and incomplete identity metadata omits identity rather than
guessing its specification. Strict replay still refuses unsupported facets;
fallback retains that original replay limitation and never grants verification.
Unreadable native types and unsafe collation names still refuse rendering.

<a id="dec-587-1"></a>

**DEC-587.1. Preview rehearsal shares the resolver's scratch acquisition and
configuration, without manufacturing a target or binding evidence (#587).**
The maintainer chose one configured scratch entry and target-less separation
option (b): `dev: { resolver: name }` refers to the same entry connected planning
selects. Legacy dev settings and inline flags remain anonymous server/Docker
entries. Anonymous Docker spellings retain pull-if-missing behavior; named
entries honor their configured pull policy. Any supplied account, including `sa`, is accepted; separation from
production is operator-vouched and reported. The account still chooses the
layout, and the shared acquisition enforces supplied ownership, fresh inventory
(including inherited model objects), backend continuity and exact cleanup.
The SQL Server adapter exposes this acquisition separately from reconstruction;
preview never supplies a fictitious target or weakens the resolver's checks.

A shared entry's externals are staged before the preview baseline and compared
with nothing, because there is no target. The maintainer explicitly chose this
behavior over refusing such an entry. Human and JSON reports state that they
were staged and not compared with any target. Preview results remain outside
deployment qualification. Interrupt and termination signals unwind the workload
and await the shared release; acquisition finishes recording its obligations
before cooperative cancellation can release them. Abrupt process death still
cannot run supplied-database cleanup (*amended by [DEC-2410.1](#dec-2410-1) for
PostgreSQL: the next run does*). Docker readiness diagnostics are shared
with the resolver so consolidating acquisition retains preview's measured
startup refusals and password redaction.

<a id="dec-2379-1"></a>

**DEC-2379.1. The rehearsal record is a plan-level optional field, externally
tagged, and sealed by the plan fingerprint without a version bump (#2379).**
The rehearsal also runs for a plan that needs no resolver, which carries no
resolver evidence, so the record is `SavedPlan::rehearsal`, not part of the
evidence. It is `Converged { entry, scratch, layout, spelling }` or `Off`, and
the field is omitted when absent, as `same_instance` is (DEC-2270.1): the
wire fingerprint hashes the whole file, an older reader refuses the unknown
field through `deny_unknown_fields`, and the plan version stands. The scratch
reuses `ScratchSource` and `ScratchLayout`, so a docker image is sealed as
configured and unverified, as in the evidence; the field is named `scratch`
because the shared type already carries a `kind` tag.

The enum is externally tagged because serde's internally tagged unit variant
drops fields it does not know, where `Off` must refuse them (#1843). A record
naming no entry, or a docker scratch naming no image, is incomplete and is
refused by `validate_analysis` like an empty evidence runtime. Absent, `Off`
and `Converged` are three different statements; nothing reads absence as
either. A failed rehearsal refuses the plan, so there is no failed outcome.
`explain` shows the record in the human summary and as `rehearsal` in the JSON
envelope (published schema set 61), and `apply` only displays it. The core
moved out of `dev` into an engine-neutral `rehearsal` module that takes the
base state as an input; the git baseline is its only base until the connected
rehearsal lands, and `--dev` output is unchanged.

<a id="dec-2374-1"></a>

**DEC-2374.1. SQL Server splits a new table through `generated_table_parts`,
and the shared constraints order the parts.** The ordinary plan order is not a
compile order: a table's `CREATE` carries its computed columns, defaults and
checks inline, and one that names a declared function fails there (4121 for a
computed column or a check, 342 for a default; measured on 17.0). The ordinary
planner refuses a plan that creates such a table and its function together
(`ComputedFunctionChanged`), so `expand` never receives one. The scratch route
does, and DEC-1503.1's seam handles it: `Mssql::generated_table_parts` cuts the
table at the first computed column whose expression calls a planned function
(the plain columns precede the computed ones, so the cut is among the computed
columns): the columns before it stay in the `CREATE`, every later one is an
`AddComputedColumn`, and a key, index, check or default that names a late
column or calls a planned function is its own part. `generated::constraints`
orders the parts, as it does PostgreSQL's: the bare table, the late columns in
declared order, each part that names them, a function before each part whose
text calls it, and a module after the columns it reads. Defaults and checks
need the functions they call and no other module (measured: they compile after
the function, before or after any unrelated module), which the function edges
express; "after every module" was only a stand-in. A reader waits for the
columns it names (`Dialect::generation_column_names`, which returns the
identifiers of its code with variables and parameters removed, since the
dialect's name test reads `c` out of `@c`) and for every column when it
projects `*` (a view or an inline table-valued function binds its column list
when it is created; `EXISTS (SELECT * ..)` projects none). A call is found by
the two-part name SQL Server requires of a function in an expression (a
one-part call is 195, measured), exact by schema (`Dialect::generation_calls`).
Every default is `None` or the leaf test, so PostgreSQL's route does not change.
Roles, grants and rows are skipped: none changes what a name binds to, and the
plan's schema grants, the only kind it carries, are replayed before anything
compiles (measured: a deployer that does not own its schema fails 229 and
15247 without `REFERENCES`, and compiles identically with the schema-level
grant). No SQL Server reorder pass exists (DEC-1959.6).

<a id="dec-2374-2"></a>

**DEC-2374.2. The declarations compile one `Statement` per batch, in
autocommit, on the deployer's connection.** PostgreSQL compiles in a
transaction per range. Measured on 17.0 through the real driver: after
`CREATE TABLE`, `@@TRANCOUNT` is 0 and another connection sees the table, a
failed statement (4121, 4513, 208, 262, 2760, 15247, 111, and 2714 inside a
hand-opened transaction) leaves the session's user, database and
`@@TRANCOUNT` unchanged and the next statement runs, and a module statement
must be a batch of its own (111 and 156 when joined). A transaction would
buy nothing on a disposable scratch, and autocommit means a later step, or
the setup session that reads a managed table, needs no commit before it.
Apply sends one `Statement` per `execute` too, so this is its framing. A
failure carrying a server code is a verdict on the declaration unless the code
names a deadlock, a lock or a resource limit; a failure with no code is a
transport failure and never a verdict.

<a id="dec-2374-3"></a>

**DEC-2374.3. Both captures read under one scope that settles over what each
side reads.** A runtime-bound name needs its candidate sets in the scope the
capture is sealed under, and a module only the target holds, one the plan
drops, binds names scratch never read. Taking the scope from scratch alone
made the target's opening capture refuse, a valid plan refused. The scope is
therefore the union of both sides' runtime candidates, read until a pass adds
none (bounded; an unsettled scope is a read failure). The sealed scratch read
runs on a fresh bounded sandbox connection, because the deployer's cannot
leave its context and may lack `VIEW DEFINITION`, and every declared root that
compiled must appear in it: a root absent from its own capture is an
incomplete read, never a declaration with nothing to compare.

<a id="dec-2374-4"></a>

**DEC-2374.4. A SQL Server run stops at assessment, naming planning from
evidence.** Reconstruction, the compiled capture and the target's opening
capture exist; what to conclude from their difference is the assessment
(#2375) and planning from evidence (#2143). The run states that boundary at the
first step that needs it, `assess`, and `surfaces` states it again, rather
than assessing with an empty answer: an empty `Assessment` reads as "nothing
differs", which is the absent-versus-empty confusion the repository rules
forbid. Compatibility is wired (`mssql-reported-scope-v2`), an edition
difference is a recorded limitation and a hosted family refuses by name; the
reported build is a keyed fingerprint of the product version, level and
update level, with an RTM build's absent update level a known absence and an
unreadable one no fingerprint.

<a id="dec-2374-5"></a>

**DEC-2374.5. Computed columns are added in declared order, and a declaration
that cannot be is refused by name.** `sys.columns.column_id` is compared as
reported, `ALTER TABLE ADD` appends a column, and nothing reorders columns:
measured on 17.0, for `(id, v, c AS app.f(id), d AS id + 1)` the target created
inline has `c=3, d=4`, adding `c` then `d` reproduces it, and adding `d` then
`c` gives `d=3, c=4`. So the declared chain is hard (DEC-1503.1's suffix rule,
for the computed columns). A table whose earlier column calls a function that
reads a later one, `c AS app.f(id)` declared before `d AS id + 1` with `f`
reading `d`, has no order that compiles and reproduces the positions: `d` must
precede `f` and `f` precede `c`. It refuses by name, with the remedy: declare
the column the function reads first (a column named to sort before `c`, since
declared order is name order). A soft chain, dropped when it cycles, was
rejected: the scratch table would then differ from the target in an opaque
capture difference instead of a named refusal. A cycle that only looks like
one, because a function shares a name with a column through an alias or another
table's column, is a lexical over-read and refuses the same way, naming the
alias or column to rename.

<a id="dec-2407-1"></a>

**DEC-2407.1. A declared type is built on scratch in a phase of its own, owned by a
surface of its own, and managed in the capture (#2407).** A resolver-backed
connected plan of a project that declares an enum or a domain was refused
outright: the reconstruction of the desired namespace from the empty-to-desired
bootstrap listed `CreateType` among the changes "a bootstrap has none of", and
every binding question of the plan went unanswered. Three parts fix it.

- **A Types phase.** `Phase::Types` precedes `Tables` in the scratch route
  (`pbps-diff/src/order/scratch.rs`), and `CreateType` is a step of it through
  the ordinary emitter, so scratch creates a type before any table, view or
  routine that names it. Peers keep the differ's order, which already puts a
  domain after its base. A domain whose check calls a declared routine fails to
  compile there, as it does in a real plan (types are class 7, modules 14), and
  the refusal names the type. The label operations, `DropType`, `RenameType`
  and `EnumRebuild` stay refused: a bootstrap holds none of them. The schemas
  of the declared types are in the qualified scope, so a schema that holds
  only types exists on scratch.
- **`Surface::Type(TypeRef)`.** A declared type owns its `pg_type` row, its
  array type (the measured internal edge), its labels and its domain
  constraints, matched by its recorded UID, like a module. Without a surface a
  view that binds the type, by its column or by a constant of it, had a binding
  target the closing manifest could neither find on the target (the plan makes
  it) nor install, and the evidence could not be sealed. `CreateType`,
  `DropType`, `RenameType`, the label operations and a rebuild's create and swap
  are now catalog changes of that surface (a rebuild's retype is its column's),
  so the projection, the transitions, the ownership and the explain all account
  for them. The evidence version moves to 6, since an older reader refuses the
  new surface kind.
- **A managed `pg_type`.** The managed set names declared types: they are held
  by name, captured as candidate sets on both sides, and not created by an
  externals file; fill and the draft treat a declared enum or domain, and the
  array of one, as managed, and a chain through a declared domain is no chain.
  A type nobody declares stays external, staged by the externals file or drafted
  as before.

**Rejected: a narrower exemption.** Dropping the bindings whose target is a type
the plan creates, because the type pins already hold its definition, would have
been smaller. It would also leave the sealed evidence silent about what the view
resolved, for a name-resolved binding as much as an identity one, and the
closing read would have no record to find. The surface keeps the evidence
complete, at the cost of a new surface kind.

**Pinned by** `a_resolved_plan_builds_declared_enums_and_domains_on_scratch`
(live, 16 and 18: control, enum, domain, a type already on the target, a type in
a schema of its own, an undeclared external type, a label added, an enum
rebuilt; each plans, seals, applies and re-plans clean), the `reconstruct`,
`type_ownership`, `draft`, `externals`, `assess` and `transitions` unit tests,
and the `projection` and `ownership` tests of the model.
<a id="dec-2271-2"></a>

**DEC-2271.2. A Windows LocalDB instance is the SQL Server resolver's other
instance by discovery: the operator provides and starts it, the engine finds
its pipe once per run, and the ordinary driver does the rest (#2271).**
LocalDB accepts only a named pipe whose name changes at every start, so a
connection string can name the instance but never its endpoint.
- **Selector.** The scratch server's variable holds
  `Server=(localdb)\<name>;Integrated Security=SSPI;...`, under the existing
  `kind: server` entry. Only a named instance is accepted (letters, digits and
  `_`); the default, shared and versioned forms are refused by name rather than
  guessed. The target's connection never takes a selector: the driver still
  refuses `(localdb)` (DEC-2271.1).
- **Discovery** (`pbps_mssql::resolver::localdb`). It runs
  `SqlLocalDB.exe info <name>` once (and `info` alone only when no pipe is printed, below): a fixed path in the qualified major's
  directory (`170`), not a `PATH` search; no shell; the name as one argument;
  no SQL, credential or target string; output capped at 16 KiB; one deadline
  (`CONNECT_TIMEOUT`); a helper that overruns either is killed. Only a pipe is
  read from the output (`np:\\.\pipe\LOCALDB#<hex>\tsql\query`), because every
  label in front of it is translated. The outcomes stay apart: a selected
  instance, a resolved endpoint, and one failure per fact (not installed, would
  not start, timed out, too much output, the helper's error, no pipe because
  the instance is stopped, two pipes, a pipe of another shape). No pipe is a
  failure, never an empty result, and nothing is retried: a retry would guess
  at an instance state nobody has measured. Instances are never created,
  started or stopped.
- **Rewriting is the driver's.** `pbps_db::LocalDbSelector` reads the selector
  with the same reader admission uses and returns the string with the pipe for
  its server, in the canonical spelling. `pbps-mssql` therefore parses no
  connection string, and the result is admitted by `Conn::connect` like any
  pipe string: a selector skips no check. A selector that could never become a
  valid pipe string (no integrated authentication, a credential, off Windows)
  is refused before the helper runs.
- **One endpoint per run.** `produce_unsealed` resolves the selector once,
  before the first scratch connection, and every connection of the run (setup,
  externals, compile, cleanup) opens that string. An instance restart or a
  vanished pipe therefore fails the next open, and a restarted instance has
  lost the marker (`tempdb`), which every connection checks. The run is
  invalid; it never rediscovers and continues, and cleanup on a different
  instance is never authorized. A new invocation discovers again and
  qualifies from the start.
- **Layouts.** Unchanged and unforced. Which one the dedicated user's
  privileges select is reported by the Windows job, which qualifies whichever
  it is.
- **The job** (`resolver-localdb`, `scripts/localdb_qualify.py`). A pinned
  SQL Server 2025 (17.x) LocalDB installer, checked by SHA-256; a dedicated
  ordinary Windows user; three private instances (a target, a scratch and a
  disposable one for the cases that stop and restart an instance). It runs
  on pull requests as well as the merge group, so it adds no omission to
  DEC-1835.1's set. A failed install or discovery, a case that did not run
  (libtest passes a filter that selects nothing, so each run is held to the
  cases it listed), a timeout and a skip all fail it.
- **TLS (measured, maintainer decision 2026-10-25).** LocalDB 17.0.4025.3
  offers no encryption on its pipe: a string that requires it fails with
  "Server does not allow the requested encryption level", and `Encrypt=false`
  still asks for an encrypted login, so the server drops the pipe (os error
  233). pbps keeps its rule that an omitted `Encrypt` means required and that
  nothing is ever downgraded, so a LocalDB selector names the driver's no-TLS
  spelling, `Encrypt=DANGER_PLAINTEXT`, explicitly. The traffic stays on a
  local pipe and the login is SSPI, with no password on the wire. pbps never
  writes that setting for the operator.
- **Windows groups in the owner's token (measured, maintainer decision
  2026-10-25).** As dbo of a database a Windows login owns, `sys.login_token`
  also lists that login's Windows groups, such as `\\Everyone`, all DENY ONLY.
  A DENY ONLY entry can only subtract reach, so the scratch check admits a
  `WINDOWS GROUP` entry exactly when it is DENY ONLY. A GRANT-capable group,
  another login and every other kind still refuse. The LocalDB job prints the
  whole token it measured.
- **Express creates databases with AUTO_CLOSE ON (measured on 17.0.4075.5).**
  Whatever model says, CREATE DATABASE on EngineEdition 4 sets AUTO_CLOSE
  ON, and LocalDB is that edition. A supplied scratch's reference therefore
  predicts `is_auto_close_on` true there. Predicting from model alone refused
  every fresh LocalDB database. Every other `sys.databases` column of a fresh
  Express database matched the existing prediction. Idle, an AUTO_CLOSE
  database reports `is_cleanly_shutdown` 1, but acquisition reads the
  options from inside the database, where it is 0.
- **The run-owned reference is read from inside it too.** A closed Express
  database also reports NULL for most option columns. The reference was
  created and then read from master, and Express closed it in between: the
  Windows job refused its own fresh scratch on nine of those columns. Both
  sides of the comparison now read from inside, so the result no longer
  depends on how soon the engine closes an idle database.
- **A missing instance is told from a stopped one (measured on the Windows
  job).** The 17.x helper answers `info <name>` for an instance that does not
  exist with a success status and no pipe, the same answer as for a stopped
  one. Only when no pipe is printed, discovery runs `info` once more and reads
  the instance list. Names are the one part of that output no display
  language translates. An unlisted name fails as missing, with the create
  remedy. A listed one fails as stopped, with the start remedy. Both runs
  share the one deadline.
- **Not widened.** The platform comparison is unchanged: a Linux target with a
  Windows LocalDB scratch stays a named platform mismatch, and major 16 is not
  admitted. Edition differences remain recorded limitations (§9).

Rejected:
- **Native discovery through a wrapper of the LocalDB API.** It would avoid
  reading utility output but adds a dependency and a DLL-loading obligation
  that nothing shows is needed; the output is read for one language-independent
  token. Revisit it if the Windows job shows the utility's output is not
  reliable.
- **Discovery inside the driver.** Keeps the helper out of `pbps-mssql`'s
  boundary and makes the driver spawn processes.
- **Resolving before every connection.** A restarted instance would be
  silently continued under evidence from the old one.
- **Rewriting the string in `pbps-mssql`.** A second reader of the connection
  string is the disagreement DEC-2271.1 closed.

Pinned by `localdb::tests` (output reading, bounded and terminated helper,
no-instance and unsupported-form refusals) and `localdb_selector_tests` on
every platform, `resolver::server::tests` for the producer's endpoint, and by
the `localdb2271_*` cases and the shared SQL Server suites in the Windows job.
**Unmeasured until that job has run:** the utility's real output and exit
codes, the install path of its tools, whether the installer property and
silent flags are as written, the dedicated user's privileges and so the layout
chosen, SSPI over the pipe, every instance
restart timing, and which of the shared suites' cases pass on LocalDB. Nothing
in this entry was run on Windows by the machine that wrote it.
<a id="dec-2410-1"></a>

**DEC-2410.1. A later run removes what a killed run left, proving the owner
gone from a session that carries the run's token (#2410).** Three facts
decide the design, each measured on PostgreSQL 16 and 18.

- *The proof is a session, not a lock or a lease.* An advisory lock is private
  to one database, so it reads free for a run whose session sits in another
  database of the cluster (held in one, `pg_try_advisory_lock` returned true
  in another). A lease needs a clock and declares a stalled live run dead.
  `pg_stat_activity` is cluster-wide and every role sees every session's
  `application_name` (not its `backend_start`, `state` or query), so the
  identity is a token in the name, and no clock is read. A reader that cannot
  see its own session proves nothing, and keeps everything.
- *The name is the record.* Every run-owned resource carries the token, so
  there is no moment at which one exists without it and the listing needs no
  catalog write. The login is made first and dropped last, so a token with no
  login is not an unfinished run and what carries it is not touched; the
  names the earlier version generated (independent suffixes) are not
  recognised. A supplied database has no cluster-level names, so its record is
  a schema made first and holding the state the release restores
  (`pbps_claim`); the creation is atomic with its comment and is the
  arbitration between two runs. Without a claim, objects are not pbps's.
- *One recoverer at a time, and the record goes last.* Two runs can read the
  same dead claim; the one that cleans second would empty what the first,
  now live, made. A run therefore takes a session-level advisory lock in the
  supplied database before it reads the claim, and holds it until its own
  claim is made (released explicitly after it and on every error before it;
  a session that ends releases it anyway). An advisory lock is private to its
  database, which is why liveness does not use one and why this does. The
  cleanup's `DROP OWNED` would take the claim with the rest, and with it the
  ACL snapshot, before the ACL is restored; the claim is put back in the
  cleanup's own transaction and dropped by the release as its last step, so a
  kill anywhere in between leaves a claim the next run finishes from. A
  release that fails leaves it for the same reason.
  What the claim records is what the run found, and the one baseline the run
  later moves is the account's defaults, when `outside_writes: allow` keeps an
  externals file's change to them: the claim is rewritten in that file's own
  transaction, under the settings and empty path pbps pins again after the
  file (its `SET`s and role do not apply), so no commit holds the kept change with the old baseline, or
  the reverse. The ACL is not moved: the release restores it whatever a file
  granted.
- *Keeping is the safe error.* The sweep never forces: `DROP DATABASE`
  refuses while a session is connected (`being accessed by other users`), so
  a wrong decision still cannot close a live run's connection. A removal that
  fails keeps the rest of that run's resources and its record, and is a
  warning naming the resource and the statement that removes it, never a
  refusal of the run that found it. The only refusals are the ones that
  already existed (a supplied database that is not empty), now naming a live
  claim when that is why.

The keeper is the scratch admin session. Its name is a startup parameter,
which `DISCARD ALL` leaves (it takes a `SET` name); its four keepalive
settings are `SET`s, which `RESET ALL` and `DISCARD ALL` take, so the two
places that run one send them again. They bound what a vanished client costs:
a killed client's idle session left the server in under 100 ms; one inside a
long statement was not noticed at all without the check interval and in
under 0.5 s with it; a cut network was not noticed in 25 s by default and in
about 6 s with keepalives of 3/2/2. The values chosen, 30/10/3 and 10 s, are
measured in the PR (see its body). SQL Server (its `##pbps` marker table is
the same proof already) and docker (a container, and a window before the
first connection that has no sound answer) follow in #2410.

<a id="dec-2410-2"></a>

**DEC-2410.2. SQL Server recovers a killed run by the marker table it already
makes, and records its companion databases in a property (#2410).** The
design of DEC-2410.1 holds, and three facts about the engine decide the rest,
each measured on SQL Server 2025.

- *The proof is the marker table.* `##pbps_<token>` is created on the
  session the run keeps open, before anything else, so the token that names
  the run's resources is the token of the marker (a test reads both from one
  run). A global temporary table is visible to a login with no privilege and
  is gone 285 ms after its session was killed; without `VIEW SERVER STATE` the
  session views show a login only its own session, so they are not used. A
  vanished client was noticed after 36 s by default, and the instance needs no
  tuning. As on PostgreSQL, a reader that cannot see its own marker proves
  nothing.
- *The sweep never forces.* A `DROP DATABASE` on a database with a session
  connected is refused (error 3702), so a wrong decision still cannot close a
  live run's connection; the release of a run's own database keeps
  `SINGLE_USER WITH ROLLBACK IMMEDIATE`, which only the owner may use. A
  database or login another login owns is refused (3701, 15174) and is named
  with its `DROP`.
- *A companion cannot carry the token.* It has the dependency's own name, so
  that cross-database references resolve, and a leftover one refuses every
  later run that needs the name. The scratch database holds the record, a
  database-level extended property written before each companion is created,
  and the companion is marked with the run once it exists; the emptiness
  check leaves both properties out, since they are the run's own. The record
  lives in the scratch database, so the release removes companions first and
  keeps the scratch database and the login while one is left. A database
  named in the record that does not carry the run's mark is not provably the
  run's and stays, with everything that names it.

The supplied layout is cleaned through the dead run's sandbox user: the
release already empties a database as that user, and the sweep runs it with
the user it finds. A sandbox whose run is alive refuses the new run, naming
it; objects with no sandbox user are not pbps's and are refused as before.
The sweep runs once the placement is known and before the first write, from
the end of the scratch constructors, not from `acquire`: the cleanup is the
deepest call in the run and belongs near its top. Two runs that start
together on one supplied database are serialised by an application lock
(`sp_getapplock`, owner `Session`, exclusive) that a run takes on that
database before it reads what a dead run left and holds until its own
sandbox user exists. Without it two runs would read the same dead sandbox:
the first would clean it and start working, and the late one would run the
cleanup over the first's objects; and two fresh runs would both find the
database empty. The lock is scoped to the database it is taken in (held in
one database, free in another), a second session in the database is refused
at once with a timeout of 0 and after the wait otherwise, a waiter is woken
when the holder releases, and a killed holder frees it within a poll
(215 ms), all measured. A run that cannot get it in 30 s refuses naming the
lock. Releasing a lock not held is an error (1223), so the release is best
effort, on every error path and when the run ends; the session's end frees it
anyway. The sandbox user is the supplied record and goes last: the release
empties the database as that user and drops it only after the cleanup has
fully succeeded, and a cleanup that fails keeps it.

<a id="dec-2379-2"></a>

**DEC-2379.2. A connected PostgreSQL plan is rehearsed on the selected entry's
scratch, comparing what is structural apart from how the engine spells it
(#2379).** The maintainer decided: on by default when an entry is selected, an
off switch (`rehearse: false`, `plan --no-rehearse`) sealed as `off`, one
scratch and not two containers, a failed rehearsal refuses the plan, and apply
only displays the record. Built as follows.

*One acquisition path.* `resolution::Entry` holds the selected entry for the
run. The resolver and the rehearsal both ask it for the scratch, so a `docker`
entry is one container (`Held`, confirmed removed before the plan goes on or is
refused; the container's drop guard covers any other way out), and each use
makes and releases its own database on it. A rehearsal reads no fingerprint key
and reaches no compatibility verdict: it answers whether the statements run and
converge, and a scratch of another build proves syntax and convergence only.

*What is rehearsed.* The base is the plan's own base side, lowered from empty
(`lower_from_empty`), and the plan runs as apply runs it. Measured on PostgreSQL
18.6 and 16.15: tables with serial keys, foreign keys, checks and partial
indexes, a view over a function, and declared rows all lower from empty and
compile in one pass, so the scratch route's reconstruction ordering is not
needed for the base.

*Authorization, by role naming that follows the scratch's placement (the
maintainer's option C, then G in #2432).* A role is a cluster object. Leaving
authorization out, as the first draft did, is not an answer: a wrong grant or
policy would pass the rehearsal and fail at apply. What a name means depends on
whose cluster the scratch is, so there is one naming for each placement
(`Naming`, decided from the scratch's `Placement` and its source, in one
function):

- **The target's own cluster** (a supplied, confined account): `Existing`. The
  roles are the target's real ones and are there, `plan` having refused any it
  lacks. The run uses their names and creates, records and asks nothing: not
  even `CREATEROLE`, which this layout forbids the account. Every grant, default
  privilege and policy lives in the scratch database, so the `DROP OWNED` that
  empties it takes them, after a kill too, by the claim. Measured on 16.15 and
  18.6 as the confined account: `GRANT` to a role it is not a member of,
  `GRANT USAGE`, `ALTER DEFAULT PRIVILEGES` (with and without a schema), `CREATE
  POLICY ... TO` with `current_user` and a literal role name in the `USING`, and
  `REVOKE` all succeed; `pg_authid`, `pg_auth_members` and `pg_db_role_setting`
  are unchanged; after the cleanup no ACL, policy or default ACL names the role
  and the shared catalog's dependencies on it are what they were. Two costs,
  accepted and written in SPEC 9.3.2: while the run lives, or after a kill until
  the next run cleans up, `DROP ROLE` of a real role the plan grants fails with
  `role "x" cannot be dropped because some objects depend on it` (the shared
  catalog `pg_shdepend` names the role); and a LOGIN role can `CONNECT` to the
  scratch database (PUBLIC holds it unless the operator revoked it, and the run
  does not revoke it) and read what it was granted, which is the declared schema
  and rows. No `REVOKE CONNECT` is added.
- **A container**: `Created`. It is a cluster of this run's own, never shared or
  reused (a fresh name, password and loopback port for each `Container::start`,
  held by one plan's `Entry`). The real names are made, but only those the
  cluster lacks: the bootstrap superuser `postgres`, the engine's `pg_*` roles
  and a role the externals file made already exist, and creating them fails
  (`role "x" already exists`). What is made is recorded in
  `Created::RunOwned.roles`, which the release drops after the database.
- **A cluster other runs and other tenants use** (a run-owned `kind: server`, or
  an account on another cluster): `Mapped`, the run-scoped mapping of the first
  version of this entry. Real names collide between runs (`role "x" already
  exists`), a grant to a real name another tenant owns succeeds silently, and a
  superuser's release would drop a tenant's role. Each role the plan, the base or
  the declarations name maps to `pbps_rehearsal_<n>_<token>` (`RoleMapping`, in
  `pbps-model`, the engine-neutral half that PR 3 reuses beside SQL Server's
  `PrincipalMap`; the engine's own `pg_*` roles keep their names).

All three share one lowering and one comparison: the mapping is applied to the
model, with `RoleMapping::unchanged` the identity where the names are real, and
the plan is lowered again at the one place it needs to be
(`OrderedPlan::under_role_names`, which renames roles and nothing else and makes
the ordering proof again; the maintainer kept it over renaming at emit time).
Role, grant and row-security policy changes therefore run and are compared like
every other change. A name inside a policy's `USING` is an expression: on the
mapped placement it is not mapped and runs as written. That cannot fail a valid
plan, measured: a table with policies cannot declare rows, so nothing is read
back through a policy, and `FORCE ROW LEVEL SECURITY` with `pg_has_role(
current_user, 'x', 'member')` converges on every placement. (Run directly as the
table's owner, the same text fails with `role "x" does not exist`; a test pins
that nothing in the rehearsal reaches it.)

*The planner's check, again.* The planner refuses a declared role and a policy
recipient the target lacks. A role dropped since is refused before a scratch is
started, in the planner's own words and with its `CREATE ROLE`
(`pbps_pg::roles::missing_roles` and `refuse_missing_cluster_roles`), because a
scratch given the target's names must not make a role the target lacks: the
rehearsal would pass a plan that fails at apply. The resolver's capture does not
list the plan's roles (it holds the deployer's role closure and the in-scope
schemas' owners and grantees), so it cannot be asked.

*Ownership of mapped roles.* The mapped roles are the run's resources, recorded
before they are made. A run-owned run adds them to the roles its release drops
after the database, so the login, the record, outlives them and a failed drop
names the role left. A supplied run adds them to its claim (`Claim::roles`,
omitted when none, so no claim changes shape for a run without them), because
the claim is what a later run finds the run dead by and the role is the cluster's:
the release drops them after emptying the database, which revoked what they were
granted, and the claim goes last. The run-owned sweep already recognises
`pbps_rehearsal_<n>_<token>` by its token (DEC-2410.1). Measured with a real
SIGKILL on a run-owned scratch and on a supplied account holding `CREATEROLE`:
a killed rehearsal leaves its roles, and the next run removes exactly them, once
the server has seen the dead run's sessions go, while a live run's roles stand.
On the target's own cluster a kill leaves no role, and the claim it leaves is
cleaned by the next run: no ACL, policy or default ACL names the real role
afterwards.

*Downgrade.* Only the mapped placement needs the scratch account to make roles:
`SUPERUSER` or `CREATEROLE`, asked before anything is recorded (dropping a role
takes the same attribute, so a recording made by an account that could never
create the role could never be released). A run-owned scratch has a superuser.
An account on another cluster without `CREATEROLE` gets the rest of the
rehearsal, the plan is not refused, and the record says `not_rehearsed` with the
reason. A project that names no role has nothing to leave out and is recorded as
rehearsed. Authorization errors the downgrade cannot see are not claimed: the
record says it did not look. The confined account on the target's own cluster,
which the first version of this entry downgraded as the rule of that layout, is
no longer downgraded.

*The authorization field.* `Converged` carries `authorization`: `rehearsed`, or
`not_rehearsed { reason }`. The field is required, not defaulted: a record that
does not say what ran about authorization is refused, not read as either answer
(DEC-2270.1 reads a missing value as the conservative one; there is none here,
since no `Converged` record existed before this field, and a required field
cannot be read wrongly). `plan` (human and JSON), `explain` and `apply` print
it with the one line they share, and a skipped class adds `authorization NOT
rehearsed` to it and a note of its own, so it cannot be read as a full
rehearsal. Published schema set 63.

*What differs.* PostgreSQL stores a check, a default, an index predicate and a
module body as its parser deparses them, so a textual comparison finds a
difference in nearly every declaration. Structure is what remains once the
declared text stands in for the stored one (`Declared::overlay`, as `plan --db`
compares against the ledger); the respelling is what is sealed and printed.

*Refusals.* A statement the engine rejects is `rehearsal.statement` and a
structural difference `rehearsal.structural`, both findings that write nothing.
A scratch that cannot be used, an externals file the target does not match, or
a catalog read that fails is an error, as for the resolver, and so is a role
that may not read the cluster's identity, with the grant and the switch named.
The externals comparison reuses the resolver's reconstruction and runs only when
something is staged. A fill chained to managed relations is refused with the
switch named. A declared type is not: it is created with the base and compared,
and the fill never sees it (DEC-2407.1); the first version of this entry refused
it, while master did not yet build declared types on the scratch.

*The record.* `Converged` carries the entry, the scratch, the layout the run
found, the spellings and the authorization field above; `Off` is sealed only where an entry is selected and the
engine rehearses. SQL Server selects `Skip` for any entry and any switch until
its own rehearsal lands, so its plans carry no record and acquire nothing. The
`explain`, `plan --format json` and `apply` displays share one line.

<a id="dec-2410-3"></a>

**DEC-2410.3. A Docker scratch is recovered by the session its run keeps in the
container's server, with one window that has no sound answer (#2410).** The
`Drop` guard that removes a container on a panic does not run on SIGKILL, and
a killed run left its container running, with its generated superuser password
in its environment, for good. The design of DEC-2410.1 carries over: the
container is named `pbps-scratch-<token>`, labelled with the token and its
engine, and its run keeps a session named by the token in the server (a
PostgreSQL `application_name`, SQL Server's `##pbps_<token>` table), read by
the same reads the engines' adapters make. A container is the dead run's when
it has exited; or it is running and its keeper, which once connected (the
server keeps a persistent mark of that, a comment on the `postgres` database or
an extended property in `master`), is gone. That needs no wait, and the first
version of this rule, which waited for every container whatever it had seen,
would have kept the container of a run killed a second after it connected.

*The window.* From `docker run` to the keeper's first connection there is no
keeper, and a dead run in that window cannot be told from one that has not
connected yet. A container that is running, answers, and has never had a keeper
is presumed its run's until it is older than the readiness deadline and two
minutes, on the container's own clock, which the daemon's host shares, so no
cross-machine skew can decide it. A live run suspended for longer than that
while it starts fails loudly, its container gone, and corrupts nothing; that
is the one place a clock decides, and the alternative, keeping the container
until an operator removes it, leaves a running server with a known
password behind. Past the deadline a live run would have removed the container
itself, so the rule is never reached by one that is working.

*What is not judged.* A running container whose server this run cannot reach
(the daemon may be shared by processes that see another loopback) is neither
removed nor presumed alive: it is reported with the exact `docker rm` that
removes it. A container without the token label, or whose name is not its
token's, is another tool's, or an earlier version's, and is never touched; the
containers an earlier version left are removed by hand once. Removal is the
run's own (`kill`, `rm --force --volumes`, and a read that confirms the
container and its volumes gone), and a failure is a warning, never a refusal.


<a id="dec-2314-1"></a>

**DEC-2314.1. Supplied-scratch release restores a recorded visibility baseline through a retained bounded dbo session before returning to the original sandbox.**
A fresh connection under the same principal retains database-persistent DENYs;
reading as the provisioning login also fails to establish the sandbox's
visibility and would lend its server authority to file-created DDL triggers.
After the accepted empty inventory, acquisition retains a dedicated connection,
enters the sandbox and then dbo irreversibly through the same TRUSTWORTHY-OFF
and token checks as DEC-2267.1, and records the closed visibility ACL set.
It covers database/schema CONTROL, SELECT and definition visibility, object
CONTROL/VIEW DEFINITION, and SELECT on ms-shipped catalog views. Baseline
rows retain securable, grantee, grantor and grant/deny/grant-option state.
Release removes file changes, restores only recorded rows (including grants
lost to CASCADE), and restores the run-created sandbox's db_owner-only role
membership. It leaves unrelated permissions and the ordinary inventory's
unrestorable-built-in rules alone. The capability binds its retained backend,
live marker, database GUID/owner and original sandbox ID/SID/creation time;
every repair statement checks these and TRUSTWORTHY before and after execution.
Failure certifies no cleanup and takes the existing named-residual path.
After exact baseline verification, the connection irreversibly re-enters the
original sandbox and passes its ordinary strict context checks. Only then does
the existing inventory order and guarded DROP cleanup run; the fresh supplied
account drops the sandbox only after its existing empty checks. No file SQL
runs on the repair connection. Hidden post-file inventories still refuse.
This is in-process release recovery, not recovery after losing the process.

Measured on the pinned SQL Server: direct/public/inherited catalog denials,
revoked grant-option chains and covering CONTROL denials repair to the exact
original ACL. Guest can be a catalog grantor; REVOKE of a DENY can erase the
original GRANT, so a generic unconditional GRANT is insufficient. Database DDL
triggers see dbo without server or outside-database authority during repair,
then the original sandbox during DROP, for sa-owned and ordinary-owned
databases. Re-entering the sandbox removes dbo's deny-only system-token extras
and passes the existing separation checks. A retained execution context does
not prevent DROP USER, so checking the original principal is mandatory.

The inventory's table-valued `sys.fn_builtin_permissions` is server-scoped:
SQL Server rejects a scratch-local SELECT DENY with 4629. Its permissions
belong to master's existing separation contract, not this database repair set.

<a id="dec-2375-1"></a>

**DEC-2375.1. SQL Server unnamed constraints are identified by their declarations, with private CHECK text represented by an environment-keyed token.** Engine-generated names differ on target and scratch, so they cannot identify the same declared key, CHECK, DEFAULT or foreign key, or the index behind a key. The producer fixes the environment key before capture; one canonicalization mechanism derives identities from the table and declaration under `pbps/mssql-constraint-identity/v1`, with the constraint kind as the component domain. CHECK text stays in a private structural value that implements neither Debug nor Serialize. Duplicate unnamed declarations on one table are detected by structural equality and refused, never coalesced. A CHECK token uses the catalog's canonical definition, not a source parser or an ordinal that shifts when another CHECK is added. Ordinary diagnostics name the table, kind and eight hexadecimal characters of the keyed token, and suggest naming the constraint; they never print its definition. A named constraint retains its catalog name. All capture consumers, staged comparison included, use the same identity and `mssql-capture-v4`. Compiled captures retain the producer's key and cannot be rekeyed when sealed. This implements the maintainer's 2026-10-27 decision on #2375.

<a id="dec-2162-1"></a>

**DEC-2162.1. Catalog capture shares its coverage check; translation and catalog-reading policies remain engine-owned.** The approved #2162 translator extraction was prototyped against pre-extraction golden maps. It preserved bytes but increased the mechanism's size once its native adapter was included, triggering the maintainer's coverage-only stop rule. `pbps_db::resolver::capture::rules::unclassified` checks engine-supplied dispositions for reported columns or catalog classes. Missing dispositions and exceptions with empty reasons are uncovered. SQL Server's live coverage tests and PostgreSQL's frozen-layout test and runtime qualification use that same check. SQL Server still compares unnamed non-id scalars and refuses unnamed ids; PostgreSQL still requires its exact qualified layout, including order, type and type namespace, and refuses unknown reference fields. The native rule tables, translators, lossless value conversions, catalog SQL and read consistency remain in their engine crates. A new column rule remains a change to one engine's table. Existing fingerprint rules and canonical property bytes are unchanged; a future translator extraction must justify its total cost including adapters.

<a id="dec-2465-2"></a>

**DEC-2465.2. Scratch refusal diagnostics retain transient typed facts at their source.**
The driver preserves the primary message, supplied object fields and P or internal
p/q without adding DETAIL, HINT or CONTEXT. Display stays unchanged; internal query
text is redacted from Debug. Reports retain the Driver as a source, and ledger
rendering redacts report frames as well as the driver. P counts characters in the
exact submitted statement; p counts characters in q, which is shown only when it
maps to this run's own declaration text. Carets follow inert escaping and terminal
width. No identity is extracted from message prose. Unqualified, unsupported or
ambiguous tokens leave labelled candidates, never a guessed identity.

Checked loading captures a typed declaration-to-file index beside the model.
The CLI joins routine identities using the dialect's normalization and owns path
and YAML rendering; absent indexes say "source file unavailable". Scratch keeps
edge provenance and the exact dropped guesses, their SCCs and removal stages.
Each actual diagnosis snapshots its statement ordinal, success generation, unmet
soft preferences and local successes. Failed-range successes are labelled rolled
back, separately from a committed earlier range. Hard-blocked declarations carry
no invented engine verdict. True creation cycles require a declaration change;
they receive no hard-cycle annotation or two-plan suggestion. A module remedy was
available only for a sole positioned named-module provider outside the refused set,
when adding its hard edge is acyclic and no fill is pending; DEC-2469.9 supersedes
that: no real run could print it, so the refusal prints no `depends_on:` line. A
positioned routine family alone is not an overload identity. None of these facts enters Schema equality, saved artifacts or evidence.


<a id="dec-2465-3"></a>

**DEC-2465.3. A recovery interruption is never a creation verdict.** Test the
statement's SQLSTATE classification before the PG16 syntax-recovery branch
preserves its initial refusal. A terminated backend, connection loss, timeout
or resource failure answers nothing about the declaration (SPEC §9.8), including
when an earlier attempt returned 42601. A real PG16 event-trigger probe first
raises 42601, permits a later table to compile, then terminates its backend on
recovery: the former branch reported a Refused result containing recovery
57P01. It must return Interrupted and publish no metadata. A P0001 raised by the
trigger remains an engine refusal; during recovery it retains the original
42601 and the later P0001 as context. Neither failure is retried again.

<a id="dec-2134-1"></a>

**DEC-2134.1. Chained Fill is scratch work, with its own identity and exact prerequisites.**
The canonical SQL-free scratch route places each Fill after the complete
managed relation shapes and other Fill entries it names, retaining managed
source identities and immutable lowered groups. A generated suffix is part
of relation readiness. Only proven unavailable prerequisites prune a Fill
and its transitive dependants; independent Fill entries remain. A named cycle
refuses the whole program. Fill never invents a deployment change or saved
plan field. The PostgreSQL runner commits before setup, checks outside writes,
restores the registered session and compares every created shape after
compilation before accepting binding evidence; supplied sessions are borrowed sequentially.

<a id="dec-2134-2"></a>

**DEC-2134.2. Target recipes name roots and explicit parts; the existing inventory names engine-generated carried objects.**
The maintainer chose option A on #2134 on 2026-10-29. PG16.15 and PG18.6
produce array `_c_1` for `c` when `_c` is occupied, but `_c` without that
collision, and refuse directly renaming the array type. Therefore target
array names cannot stand for scratch's actual names. This narrow exception
to target-derived names reads typed Nameable/schema/name fields in the
existing per-Fill inventory query and publishes them as Fill step metadata;
there is no separate nameables query or extra round trip. Only known engine-generated
arrays and TOAST storage/indexes carried by an expected recipe object qualify.
TOAST names also contain scratch OIDs: they cannot be copied from the target. Unknown carried
creations or unreadable ownership fail closed, never seal incomplete names.

A later explicit type can also displace an earlier implicit array. Its typed
name delta belongs to the later Fill event; ownership must remain unchanged.
Unexpected removals and changes to existing explicit names refuse. This
preserves complete later-name checks across repeated Fill boundaries without
parsing catalog descriptions or mutating immutable managed groups.

The runner retains per-Fill inventory provenance and performs the existing
staged comparison once after the complete program. Comparing immediately
per Fill would let a later setup mutate an earlier accepted shape and seal
against a stale comparison, as a real PG negative probe reproduced. The final
comparison refuses that case and adds no catalog round trip.

<a id="dec-720-1"></a>

**DEC-720.1. SQL Server impersonation candidates require the current deployer's effective permission.**
Positive class-4 IMPERSONATE grant rows enumerate candidates, not effective
rights: a direct DENY can override a public or inherited GRANT. In that same
query and on the same deployment connection, project HAS_PERMS_BY_NAME for
each candidate. Validate its target name first, admit exactly 1, exclude
exactly 0, and refuse unreadable, NULL or malformed answers. Preserve query
and conversion errors. SQL Server combines permissions; Rust does not infer
precedence from catalog rows. This bounded candidate set does not claim to
inventory implicit CONTROL or ownership rights. Its changed meaning uses
mssql-auth-v3; the generic fingerprint domain and saved formats do not change.

Raw principal grants remain a separate obligation. Existing capture, mapping,
replay and comparison retain the DENY's target, grantee, grantor and state,
even when the effective set is empty. Both target acquisition and scratch
verification use the corrected reader. Persistent SQL Server resolver
authorization remains unsupported; this does not enable its admission path.

An ordinary-login probe and the connected recon611 regression on pinned SQL
Server 17.0.4075.5 show public GRANT permitting impersonation and direct DENY
refusing it. Existing DENY replay already preserves that refusal; the original
wider-scratch execution symptom is historical. Separate healthy and denied
reconstructions verify equal. An administrative row oracle checks the mapped
DENY independently of effective refusal. Removing only that row names
principal:grants even when execution remains denied; adding DENY to the healthy
scratch names impersonation independently. Unrelated denials do not suppress
a healthy candidate. Copy-based revert witnesses separately remove effective
admission, DENY replay, each comparison and strict unknown-answer refusal;
each reaches its specific failing assertion before the source is restored.


<a id="dec-695-1"></a>

**DEC-695.1. Publication also checks qualified, readable surviving catalog rows; ordinary deployers keep a named role-history limitation.**
The maintainer chose option B on #695 on 2026-10-30. Endpoint equality alone
cannot witness an intervening committed change restored before publication.
Keep all existing catalog, authorization and native-capture value checks, and
carry a separate PostgreSQL-only observation from the producer's original
opening read to its fresh publication recheck. Both scope reads collect the
observation in their own short repeatable-read snapshot. No transaction or
target lock spans the scratch run; a refused run retains its original baseline.
An ordinary scope read and saved-plan apply keep their existing value contract.

The inventory follows the compared inputs: the current database; declared and
write-path namespaces, extension namespaces and user-collation namespaces;
installed extensions; extension dependencies and their C-library membership
rows, procedures and languages; the compared user collations; database/role
setting rows under the existing current-database/session-login predicates; and
membership edges whose member is in the deployer's captured role closure.
Where readable, protected role rows cover that closure and both principals.
Logical keys are structured tuples, with an OID where the catalog has one,
plus the row version. Empty readable inventories have completion markers;
missing, malformed, duplicate or otherwise failed reads are Unknown and
refuse. Identity changes, removals, arrivals and changed surviving versions
name their catalog class and logical object, never their physical tokens.
Whole-row versions conservatively notice updates to columns outside the
compared projection too.

An actual restricted role query runs inside a savepoint. Only its measured
42501 permits recovery followed by the fixed `target.role-history` limitation:
public role values remain checked, but a role change restored between reads
can be missed when protected row versions cannot be read. Recovery, release,
other read failures and incomplete readable role inventories refuse. This
exception does not disable readable membership, namespace or other history.
Ordinary deployers need no new protected-catalog grant. A change in readable
role-history coverage between reads also refuses.

A raw `xmin` is a 32-bit ID, including on a tuple whose frozen header preserves
an old raw value. Qualify its most recent possible full-ID origin strictly
before the snapshot's oldest active top-level ID, less than 2^31 transactions
behind that horizon. All active writers and their children start at or beyond
that horizon. Require the closing next-ID horizon to remain less than 2^31
from every qualified origin and the opening horizon; reject reversals,
ambiguous origins and expiry. No intervening writer can then reuse a qualified
low 32-bit value. Bootstrap/frozen special IDs are not allocated to writers.
Do not use top-level snapshot visibility functions as a subtransaction proof.
A long-lived unrelated transaction or an old row can make qualification
Unknown: end the old transaction where appropriate and start a fresh plan;
never silently waive history. The boundaries are unit-tested; no live
wraparound experiment is claimed. PostgreSQL documents snapshot horizons and
subtransaction limitations in [transaction information functions](https://www.postgresql.org/docs/18/functions-info.html);
its [PG16 tuple attribute implementation](https://github.com/postgres/postgres/blob/REL_16_STABLE/src/backend/access/common/heaptuple.c)
returns raw xmin for the system column.

The guarantee is surviving-row history inside that qualified interval, not a
catalog audit log. A row absent at both endpoints leaves no witness (for
example a default created and removed between reads). Runtime settings,
provider binaries and other off-catalog state retain endpoint checks only.
Unreadable role history has the named limitation above. The opaque run-local
carrier has no Debug or Serialize implementation. Physical OIDs, versions and
snapshot horizons enter no saved evidence, fingerprint or checksum; only the
public limitation description is sealed and shown by existing explain paths.
No format or qualification-rule bump changes apply's semantics.

The existing native producer/recheck regression runs on PostgreSQL 16 and 18:
schema GRANT/REVOKE restores semantic values but refuses publication; a
SQL-only fixture extension really updates 1.0 to 2.0 and back, exercising
both scripts and refusing the restored extension row. Ordinary logins still
publish unchanged or rolled-back plans with their named limitation; readable
schema history and standing public role-value checks remain enforced.

<a id="dec-2376-1"></a>

**DEC-2376.1. Chained SQL Server externals are native scratch steps.**
Scratch accepts additive SQL-free auxiliary facts alongside its managed parts.
One shared settlement places each auxiliary immediately after its last
prerequisite and before its consumers. Auxiliary nodes have no Change, UID or
managed origin. Empty auxiliary input preserves the existing route. External
templates are lowered by the SQL Server renderer only after settlement.
Auxiliary steps execute inside the same compile ranges, on the setup connection;
their interleaved positions impose hard predecessors and successors on managed
trial compilation. A trial cannot overtake or retry them without an explicit
executor opt-in. This is case (a) of the #2465 coordination contract.
Every stage reuses the environment key fixed by the producer before capture.
Each successful stage is compared again and merged without overwriting an
earlier accepted target shape. Cross-engine staging compares owner partitions;
private observations of the same target retain its owner identities, so adding
a staged member cannot masquerade as a target change. A prerequisite absent from reconstruction is a
refusal naming the external and the managed object.

The externals file permits one complete `-- pbps:deferred` marker line outside
quotes and comments. Its suffix runs on the setup connection after all managed
steps; file interleaving is not supported. Duplicate markers and a failing
numbered deferred statement refuse. Inventory is read after partial execution
so those objects remain in the run's cleanup obligation.

<a id="dec-2376-2"></a>

**DEC-2376.2. Dependency placement describes the observed rehearsal.**
Scratch runtime evidence carries a map from the three-part DependencyName to
Bound or Companion with a Compared/Declared shape source, copied from the
SQL Server preparation handoff. It is distinct from the same-instance file
policy. Empty maps are omitted without a format-version change; existing
PostgreSQL bytes remain unchanged. SQL Server artifact readers require exactly
the plan's declared dependency keys, rejecting both missing and extra records;
PostgreSQL readers reject any placement record. Explain displays each placement
and shape source. Its published schema-set metadata advances separately;
saved-plan, evidence and envelope wire versions do not. Apply performs no
new dependency query. Full SQL Server
evidence sealing/admission remains #2143's boundary.


<a id="dec-2376-3"></a>

**DEC-2376.3. Chained externals wait for their actual key prerequisite, not every index on a referenced table.** A plain table reference needs the bare table; holding it behind unrelated split keys or indexes can invent a cycle through a managed function and later computed columns. Foreign-key capture already records the referenced constraint identity or unique-index name. The SQL Server blueprint uses that private fact to retain the corresponding provider edge on the referenced table itself (a same-named key on another table is no provider), including an unnamed primary key's producer-issued identity, while leaving unrelated keys out. A missing or unreadable captured foreign-key fact is never inferred from statement text. A live regression creates the legal base-table/view/function/computed/key order on the target, then compiles the same native scratch route with a referenced unique index, unique constraint, named primary key and unnamed primary key. Ordinary diff's computed-function limitation is unchanged.


<a id="dec-2376-4"></a>

**DEC-2376.4. External prerequisite walks stop at managed providers.**
The external-to-external graph stops at both managed providers and external
roots, then returns only the external boundaries it reaches. A managed
provider's own dependencies belong to its settled operations; walking through
its not-yet-created children can invent a cycle between independent external
readers of the same bare table. Managed prerequisite discovery still traverses
externals to find their managed anchors. The native four-key regression uses
two external views before their managed function and computed-column consumers;
a lexically earlier true external relay also retains its required provider edge.

<a id="dec-2513-1"></a>

**DEC-2513.1. Docker recovery confirms in-progress removal using retained identity and volume evidence.**
Measured on Docker Engine 29.1.3 (API 1.52), deletion passes through `removing`;
inspection still returns the immutable ID and mounts, while a second
`rm --force --volumes` refuses because removal is already in progress.
Neither that refusal nor container-record disappearance proves volume cleanup.
The recovery listing captures ownership-checked ID and volume names before
liveness. Subsequent observations and removal use that ID, never a reused name.
Missing identity or volume metadata remains a named warning.

An explicit `removing` observation is re-read for at most five seconds, with
one atomic status read per attempt; only the daemon's missing-container
response proves absence. The bound includes stalled daemon calls. A keeper
probe that loses a race to removal re-observes the runtime; a live keeper
still prevents recovery. Each captured volume must separately be confirmed
absent, with a bounded three-second wait. Persistent removal, unknown/denied
responses, foreign ownership and unconfirmed volumes stay named and conservative.
Human and JSON recovery messages say that removal was confirmed, without
attributing another remover's work to this sweep.
Completion before listing needs no finding; metadata lost before its read
remains a warning without invented volume evidence.

The SIGKILL fixture waits for an active, identifiable externals query as well
as the marked keeper: the keeper intentionally outlives normal teardown.
The native race regression retains an actual `removing` observation across the
listing/liveness boundary and confirms container and volume absence. A volume
held by another owned container cannot count as recovered.

The post-probe runtime read also accepts an ownership-checked observation of
that same immutable ID as `exited` or `dead`: a competing remover may have
stopped the engine before its record enters `removing`. This proves death at
once under DEC-2410.3; a still-running unreadable server remains unprovable.
Native PostgreSQL and SQL Server regressions retain a running observation,
stop the engine, and require immediate recovery with confirmed absence.


<a id="dec-717-1"></a>

**DEC-717.1. Capture the target-qualified SQL Server fallback domain, including known default-schema absence.**
The maintainer chose option B on #717. Every complete authorization read
covers requested schemas, `dbo`, the configured default and the independently
reported `SCHEMA_NAME()` fallback. SQL Server resolves their catalog spelling
and equality in one left-join statement under its database collation; Rust
does not case-fold names. Requested schemas still must exist. A configured
default may be catalog-confirmed absent: retain its name and explicit absence,
create only present replay schemas, and preserve ordinary bare-name fallback
to `dbo`. Do not fabricate a schema or treat NULL as generic success.

The private canonical schema question inventory is independent of mutable
schema replay rows. Re-reading and both legacy/staged verification preserve
that inventory when a wrong recipe or changed scratch default would omit a
question. Presence, absence and a missing/unreadable answer remain distinct.
Before verification or a target-domain reread, require exactly the captured
present sections as complete facts. A partial setup recipe cannot also become
its own verification expectation: a live correlated recipe erasing dbo keeps
the public database grants, gains actual UPDATE, and must refuse for omitted
required facts. Creating only a private question list without checking its
corresponding answers would still let that wrong recipe verify.
Every catalog question requires exactly one complete ordinal answer; failed,
incomplete, duplicate, ambiguous or malformed reads refuse. Staged extensions
add their target-qualified questions without replacing an earlier contradictory
presence observation. Existing raw grants, grantors, options, DENYs, owners and
engine-effective permission checks remain separate obligations. The existing
special reproduction of engine-owned `dbo` remains intact.

The canonical contract changes from `mssql-auth-v3` to `mssql-auth-v4`.
The generic authorization fingerprint domain and saved wire formats do not
change. Persisted SQL Server authorization and resolved apply remain refused;
there is no route that silently reseals an older profile. CLI retains the
context through existing mapped replay and verification boundaries, rather
than deriving a smaller scope from the scratch deployer's current default.
SQL Server's existing bracketed double reads retain their consistency limits;
this is no catalog audit log or lock on the target.

Pinned Linux SQL Server 17.0 ordinary-login controls exercise unrequested
`dbo` DENY, an existing unrequested default with its owner, database-collation
deduplication, actual bare-name binding and actual UPDATE refusal. Removing
the scratch DENY exposes executable extra UPDATE and names both its grant and
effective-permission differences. Creating a target-absent default, dropping
a target-present default, or changing the current default cannot erase the
required question. The engine refuses changing the built-in `dbo` schema's
owner on this fixture (15150); that failed setup is not a regression witness.
These SQL-login measurements do not qualify Windows-group effective defaults;
#725 follows the same known-absence policy with its own qualification.


<a id="dec-1519-1"></a>

**DEC-1519.1. A supervisor owns resolution and release independently of the request future.**
The maintainer chose option A on #1519 on 2026-10-30. The public producer
entry point stays unchanged; an owned request runs in an independent Tokio
task with the original checked scratch connection and backend. Cancelling
or dropping the caller closes its result receiver; the supervisor finishes
resolution and release. Neither is raced against cancellation: dropping an
in-flight SQL future could abandon a claim before its ownership assignment,
or leave the checked session inside an unfinished transaction. Input declarations, IDs, hints and the
fingerprint key belong to the supervisor, so their caller cannot invalidate
its cleanup obligation. No engine-specific SQL moves into this owner.

A reply owns an unobserved cleanup failure until the caller consumes it.
Dropping that reply reports its exact recovery names to stderr and the
existing process recovery collector, including when cancellation races with
a completed send. An uncancelled caller receives the same cleanup error as
before. Process death and runtime shutdown cannot run in-process cleanup;
#2410's durable recovery remains their fallback, and the fallback for a
cleanup the checked backend could not confirm. It is not a substitute for
finishing a cancelled request's release in a live server.


<a id="dec-725-1"></a>

**DEC-725.1. Reproduce the session-effective default schema, retaining a configured name only for independently confirmed absence.**
The default used for an existing schema is the deployer session's
`SCHEMA_NAME()` answer. Principal metadata is a replay input for known absence,
not an interpreter of Windows-group precedence or a source of catalog
spelling. An ordinary SQL login can already expose the distinction: a
configured spelling equivalent under the database collation can differ from
the catalog name the session reports. The same shared reader selects the
target and mapped scratch defaults and names a changed effective default.

Option B from #717 also governs this read. A NULL effective answer may retain
the configured name only after the target-qualified schema-domain mechanism
independently confirms that name is absent. Replay must leave it absent; bare
statements keep their measured `dbo` fallback. A missing effective answer and
missing configured name refuse, without inventing `dbo`. The configured seed
and immutable questions from DEC-717.1 still reach both complete bracketed
reads, target rereads and both verifiers; changing the replay choice does not
replace their independent observations or raw grant/owner obligations.

The concrete contract advances from `mssql-auth-v4` to `mssql-auth-v5`. The
generic authorization fingerprint domain and saved formats do not change.
Persisted SQL Server authorization and planning/apply remain refused until
their separately governed delivery; no old profile is silently resealed.

The connected regression measures ordinary SQL logins on the pinned Linux
SQL Server 17.0 fixture, omitted and explicit defaults, catalog-equivalent
configured spelling, known absence, actual bare-name binding, mapped scratch
verification, setup-owner and changed-default negatives, restoration and an
unreadable observer. Its effective-name assertion fails under the historical
principal-row selection on that real fixture. These controls do not qualify
Windows-domain authentication, group-default inheritance or multiple-group
precedence. A domain-backed profile claim still requires that native domain
evidence; the engine's documented group rules are not a Linux measurement.


<a id="dec-699-1"></a>

**DEC-699.1. Preserve default and explicit PostgreSQL schema ACLs through authorization qualification.**
The maintainer chose option A on #699: `SchemaAcl::Default` or
`SchemaAcl::Explicit(Map)`. Default cannot carry entries, and an explicit
empty map cannot imply the owner's ordinary CREATE or USAGE. PostgreSQL 16
and 18 distinguish NULL `nspacl` from `{}`: an owner can revoke both ordinary
privileges while retaining the implicit grant options that allow self-grant.

The existing snapshot reader retains one namespace header with a left lateral
join, a mandatory NULL/default flag and a separate nullable entry OID.
PUBLIC's OID zero is an entry; a NULL entry marker is not. Missing, failed,
partial, malformed or inconsistent observations refuse rather than become
an empty ACL. Multiple grants repeat the same header and retain grantor,
grant option and deterministic ordering.

Replay recreates ordinary schemas with their mapped owners. Default leaves
the fresh NULL ACL untouched; every Explicit ACL clears PUBLIC and the
mapped owner's ordinary defaults before replay, including Explicit(empty).
Grantor-specific replay and its refusal for unreachable grant options stay
in force. System schemas retain the existing effective-privilege-only
contract; this change does not replay their owners or ACLs.

The first planned GRANT or REVOKE materializes owner defaults only from
Default, including a no-op REVOKE. Explicit(empty) gains only actual grants;
removing its last grant stays Explicit(empty). Zero-operation and repeated
projection preserve mode. Ownership supplies grant options independently
of the ordinary privilege answers.

Canonical authorization includes the mode, and ordinary-schema verification
compares it as part of the named `schema:<name>:acl` condition after mapping
roles. Default versus Explicit(empty) must differ even when the principal,
owner and all effective answers are identical; Default versus an explicit
full owner ACL also remains distinct. The adapter authorization identifier
advances from `pg-auth-v1` to `pg-auth-v2`. Existing evidence admission refuses
the old identifier; no enclosing saved-plan, evidence, state or schema
format changes, legacy fallback or silent resealing is introduced.

Native controls use actual nonsuperuser deployment identities on both
supported PostgreSQL majors, independent raw catalog/DDL observations,
a mode-only verifier negative and measured grant/revoke projection. Each
reader, replay, projection, canonical and verifier fix has a separate
compiling fix-removal witness. These are authorization qualification facts,
not a catalog history log or a broader concurrency guarantee.

<a id="dec-1454-1"></a>

**DEC-1454.1. Seal selected object-grant postconditions independently of binding inputs.**
This amends the object-grant boundary described by DEC-1274.1. Owners and ACLs
remain outside catalog binding fingerprints: a grant does not change a binding.
Resolved evidence version 7 additionally requires exactly one typed question for
every approved non-schema GRANT, REVOKE and PUBLIC execution decision. Each
question carries its change index, endpoint target and principal, and a keyed
answer for each endpoint. Explicit absence differs from a present empty grant;
a failed or unexpressible read refuses. The endpoint phase label, question and answer are sealed under
the selected environment key and the distinct `pbps/object-grant-condition/v1`
domain. The deployer-context digest incorporates these fingerprints under
`pbps/authorization-with-object-grants/v1`; plans with no such questions retain
the existing authorization-context domain. Schema-grant admission and projection
remain the adapter's existing responsibility.

The producer retains a private fresh canonical PostgreSQL catalog read at its
publication recheck because final ordering passes may still add grant steps.
Sealing selects only the final plan's written permissions, rather than exporting
an ACL or predicting untouched grants. The ordinary canonical reader and shared
effective-grant expansion supply the answers; no ACL decoder or effective-user
permission simulation is duplicated. Tracked tables, columns and roles use
PlanNames at the grant's actual position and the two endpoints. Routine questions
retain their exact overload and follow ordered create/drop and type-name changes.
PUBLIC is a distinct principal from a role literally named `PUBLIC`. A table
slot that is vacant can hold a named module: its canonical opening inventory
and indexed create/drop history prove presence at the grant. This covers both a
new view using a moved table's old name and a standing view before a future table
occupies its name; table history alone proves neither module's absence. Repeated writes use
the final approved writer of each selected permission.

Target-only apply rereads the canonical catalog inside its transaction before
statements and before recording. It checks the selected answers together with
the deployer context, independently of the ordinary schema/grant guard; a removed
grant names its object-grant postcondition. PostgreSQL 16 and 18 regressions
publish a resolved table-grant plan, require its own before/after keyed answers
to differ, apply it successfully, then remove the grant inside a transaction and
require the resolver closing guard alone to refuse. Private engine measurements
distinguish direct ACLs from inherited PUBLIC access and confirm that the closing
read sees its transaction's own grant changes. Persisted SQL Server authorization
retains its existing explicit unsupported refusal. This changes neither the plan
format version nor public editor schemas, and never broadens binding inputs.

<a id="dec-1527-1"></a>

**DEC-1527.1. PostgreSQL role identities need no resolver gate while they stay externally managed.**

PostgreSQL roles belong to the cluster and remain human-managed
(ADR-0010 §3, DECISIONS 211). `Postgres::manages_roles()` is false and the
ordinary differ therefore emits no `CreateRole`, `DropRole` or `RenameRole`.
A declaration adopts a role that already exists; a rename requires external
completion; removing a declaration revokes this database's managed grants,
without dropping the role or removing its membership edges.

The bridge example in #1527 does not provide a reachable counterexample:
with `deployer -> bridge -> reader`, removing a grantless bridge declaration
leaves the real role and its chain intact. The connected plan correctly
reports zero changes and `not_needed`. A direct SQL `DROP ROLE bridge` can
change schema visibility and bindings, but that is not an operation this
PostgreSQL plan performs. A new assessment flag, relevance gate, finding or
run-local identity metadata would add no protection at that entry point.
Existing schema grant/revoke assessment and ordinary protection remain.

Tests pin all three identity deltas through the real PostgreSQL ordinary
planner, with grant/revoke controls, and the live bridge case. SQL Server's
role-only connected plan retains its measured `not_needed` route.

Revisit trigger: any change that makes PostgreSQL manage role identities
must bring resolver assessment and authorization handling with it. It must
account for membership topology rather than projecting changes onto the
current flattened closure, and qualify the resulting bindings on the engine
before claiming those transitions are supported. No format changes or new
role-transition support are introduced here.

<a id="dec-1566-1"></a>

**DEC-1566.1. Carry a partition's inherited columns under its own table UID.**
A partition declaration has no independent column declarations. Its validated
ancestor chain supplies the root's recorded column shape; a captured user
attribute of that exact partition, with readable physical provenance, belongs
to the partition's recorded table surface. An extra physical column outside
that shape stays unqualified. Missing ancestors, cycles, missing recorded UID
authority and unreadable provenance cannot supply ownership. An automatic
PostgreSQL 18 NOT NULL constraint inherits this qualified user column's owner
only through its exact column and relation; system attributes, normal edges,
ordinary constraints and defaults acquire no new authority.

Measured on PostgreSQL 16 and 18, detach preserves each inherited column's
physical address and data while making it local. The existing table detach
transition already includes its qualified children. Its opening and closing
inventories therefore carry these addresses while their owner kind changes;
they are not fresh installations. Transition validation still refuses an
opening record relabelled as an unaccounted installation.

That public acceptance first needs partition-bound capture. The closed node
layouts admit PARTITIONBOUNDSPEC and PARTITIONRANGEDATUM on those two majors
only, with every field required and no unknown field accepted. Their nested
values use the existing recursive type/collation reference and qualified datum
output checks. No Datum or Var decoder rule changes. Real RANGE, LIST, HASH
and DEFAULT bounds and unknown/missing-field mutations qualify these layouts.

Capture rule `postgres-catalog-inputs-v3` names this ownership/coverage contract.
The adapter's exact rule check rejects v2 evidence rather than interpreting an
old opening inventory using the new authority. The enclosing evidence, plan,
state and public schema formats do not change.


<a id="dec-1731-1"></a>

**DEC-1731.1. A supplied release performs no restoration on an unconfirmed backend.**
A failed checked-backend cleanup does not authorize restoration. The release
keeps backend refusal distinct from a cleanup statement's error; it does not
classify an error by its display text. A changed or unreadable backend stops
restoring writes and retains the named recovery obligation.

A successful cleanup commit does not pin the transaction that follows it.
Restoration therefore begins a fresh transaction, verifies the original
backend there, and keeps restoration and its verification in that same
transaction. Required later cleanup writes retain an equivalent checked
boundary. No new connection is a replacement for the checked supplied one.

The standard's existing partial-repair behavior is preserved with savepoints:
an individually refused standard statement is named and does not conceal
other repair or verification results. A failed or unknown backend check never
becomes an empty database, a verified standard or permission to remove a claim.

Run-local roles retain DEC-2049.1's `ROLE_BATCH` transaction bound. Savepoint
release does not release their object locks, so standard restoration commits
before role cleanup. Each role batch, each independent retry after a failed
batch, and final claim removal begin with a fresh check of the original
backend. A role failure preserves completed repairs and the claim; a backend
refusal stops later writes. The final claim is removed only after every named
obligation has been discharged. Native controls observe the real held role
locks and transaction IDs, and refuse hops between batches or before claim
removal.

This closes an unsafe write after the existing backend refusal; it does not
qualify transaction-pooling proxies as supported resolver layouts or change
the operator's session-pinning obligation in DEC-1685.1. Native positive and
negative controls cover both refusal before cleanup and a backend change
after cleanup, together with same-backend repair and retained recovery names.

<a id="dec-2541-1"></a>

**DEC-2541.1. Chained consumer facts are finite creation-order hints, not
binding evidence: structural identities, qualified references, and nearest
bare FROM/JOIN names in views and inline TVFs (#2541).** The maintainer chose
the narrowed lexical producer (A-prime), rather than a desired-definition
engine probe. A probe cannot compile a desired view before its inputs exist
with the right shape; stubs would need an independent fidelity proof and a
second namespace would add a lifecycle obligation. The final scratch catalog
read remains the authority for the binding that is compared and recorded.
The hints only place a renderer before a managed creation that needs it.

- **Creation need is narrower than runtime reference.** Measured on pinned
  SQL Server 17, a view or inline TVF fails to CREATE without its relation;
  an ordinary procedure, DML trigger, or non-schema-bound scalar function or
  multi-statement TVF body can name that absent relation and still CREATE.
  Those deferred bodies add no lexical consumer edge, even for qualified
  names. Schema-bound scalar functions and multi-statement TVFs instead need
  their referents at CREATE and retain the same qualified-reference tier;
  they never gain bare-name hints. A trigger's
  `attached_to` identity is still a structural prerequisite, as is a foreign
  key's referenced table. The exact captured foreign-key key/index binding
  and the provider distinction in DEC-2376.3 are unchanged.
- **Three finite tiers.** Structural identities come first. The existing
  dialect qualified-name scan covers two-part function calls, schema-bound
  references and expressions in computed/default/check changes. Bare names
  are admitted only immediately after FROM/JOIN in non-schema-bound views
  and inline TVFs. A function is classified by its header's depth-zero
  RETURNS clause, with AS, RETURN or BEGIN as the body boundary; a
  parameter or return-type name cannot supply SCHEMABINDING; EXECUTE AS
  stays in the header until the actual body boundary. Module headers,
  comments and literals do not supply body consumers. Three- and four-part
  references add no local edge; the two-part suffix of one is not local.
- **One lookup policy.** DECISIONS 317's `bare_name_rank` selects the nearest
  candidate with that leaf: the module schema, then dbo. The domain includes
  managed creations and both prefix and chained external roots, rather than
  just the chain being placed. An object of another kind occupies its name
  too. The consumer itself is not an occupant that exists before its own
  creation. An explicit qualified reference does not use the bare rank.
- **The limit is named.** Unreadable lexical text and an unclassifiable
  function header refuse with the managed declaration (and the external
  identity for a consumer hint), a reason and a correction remedy, never
  source text. The shared Lexicon
  still supplies comment/string rules and the dialect's comparison. This is
  no general SQL parser: a FROM/JOIN CTE name can over-include an external;
  an alias used only in a projection cannot. An over-inclusion that closes a
  hard cycle is refused by name. A missed edge fails the engine's CREATE,
  and no accepted capture is produced from that failed reconstruction.
- **The boundary stays logical.** Scanned source and emitter observations
  are discarded before the SQL-free blueprint. Existing logical operation
  and external-root coordinates feed the same single shared settlement;
  renderer templates lower afterward. No fake Change, UID or managed origin,
  additional probe namespace, resource owner or production NOEXEC is added.
  DEC-2376.1's case-(a) execution and DEC-2465 trial boundaries are unchanged.

The creation-need table is independently checked by a test-only NOEXEC
differential: the actual reconstruction's predicted position is compared
with the engine compiling the same consumer with and without its external.
The oracle verifies that NOEXEC creates no consumer, resets the setting
after a failed compile, and rejects a deliberately missing positive
prediction. Native contracts cover supplied and Docker scratch, the original
one-part refusal, competing managed/prefix namespaces, deferred function
bodies, alias/CTE controls, named refusal and successful reuse after failure.
The existing chained contracts retain transitive consumers, exact keys,
managed traversal boundaries, shape comparison, cleanup and placement data.


<a id="dec-2541-2"></a>

**DEC-2541.2. Prepare the target candidate domain before deriving chained
roots; complete it by fresh whole reads, never by joining observations
(#2541).** A one-part non-schema-bound reference is still a runtime name,
not an id-bound reference. Its membership alone was not a survey request:
the original `dbo.c -> v -> dbo.t` case consequently had no external root
and failed CREATE with 208. The desired view/inline-TVF FROM/JOIN scan now
asks both the module schema and dbo, even when the target's old definition
has no such reference. This uses the same private lexical producer as the
creation hints, including delimited identifiers and named refusals.

Candidate sets use the existing catalog capture to materialize members and
their ordinary binding closure. Runtime questions reached through external
members enlarge that request until closed. Obsolete managed target bodies
do not enlarge the desired domain. Each expansion discards its
observations and captures the entire enlarged domain again. Only the final
complete capture supplies roots and prerequisites. Only metadata visibility covering the requested namespace can prove
absence; an empty membership cannot certify that an unreadable object is
absent. No cached definition or membership is merged into a later
read, and an unrelated module is never a reason to survey the whole database.
This is target preparation, not a change to runtime binding classification,
recorded evidence, trial settlement or scratch resource ownership.

The contracts require desired-only questions, transitive materialization, irrelevant
and absent names, hidden definitions and restored visibility, and changes to
already-read definitions between passes. The original one-part case must
reach native reconstruction on both supplied and Docker scratch. Test-only
NOEXEC remains an independent creation-need oracle, never a production probe.


<a id="dec-2541-3"></a>

**DEC-2541.3. Target preparation proves absence only with a readable effective
DENY inventory on the name-resolution path (#2541).** The maintainer approved
the narrow DENY-aware proof after measurements on SQL Server 17. Database
VIEW DEFINITION remains required by capture. Effective database VIEW SECURITY
DEFINITION is also required before interpreting the DENY inventory: denying it
can hide direct DENY rows even while database VIEW DEFINITION remains effective.
A missing permission refuses by name, never as an empty inventory.

The current `sys.user_token` supplies the direct, nested-role and public
grantees. Object, schema and database DENY entries for VIEW DEFINITION, VIEW
PERFORMANCE DEFINITION and CONTROL can hide metadata. The path consists of the
principal's default schema, dbo, and the plan-named schemas, compared by SQL
Server under its database collation. A resolved schema outside that path is
ignored. An on-path DENY, or an object DENY whose schema is unreadable, refuses
with its grantee, permission and securable; an unreadable name is reported as
a hidden major_id, never filled from an owner's privileged observation. Both
remedies are named: lift the DENY for the pbps principal only, or use a separate
catalog-reader account. A genuine empty membership without such a DENY stays
absent. Catalog errors remain unreadable, distinct from an empty list.

The proof precedes the initial managed-name survey and brackets every fresh
target capture, including every enlarged-domain read. No DENY inventory is cached across passes. It does not grant permissions,
change the catalog property rules or their version, bind desired definitions,
or add an execution or scratch lifecycle boundary. Native contracts cover
direct/role/public hiding, off-path schema controls, security-definition
blindness, genuine absence and restoration on both scratch routes.


<a id="dec-1587-1"></a>

**DEC-1587.1. A partition's own default has its own binding surface; an
inherited copy belongs to its partition's table.** Capture ownership consumes
`Table::expression_columns`, as the other resolver inventories already do.
Its `pg_attrdef` address is qualified through its recorded column or the
validated inherited-column root, then owned as `Surface::Default` at that
partition and column. The internal/automatic dependency cannot replace this
explicit surface with its containing column's owner.

Without an own expression, a captured copy authorized by an ancestor's
expression belongs to the partition's table UID, following DEC-1566.1 for
inherited columns. It creates no independent default surface. An extra
default without that declared ancestry remains unqualified; missing column
provenance or UID authority supplies no ownership. Ordinary defaults and
generated expressions use the same inventory, while a serial's engine-owned
`nextval` keeps its column owner. This changes ownership of existing captured
rows, not their properties, decoder coverage or wire formats.

<a id="dec-1896-2"></a>

**DEC-1896.2. A resolver step that `weave` split is present through its
expansion, and its edges name the half they concern.** `weave` turns a default
edited in place (`AlterColumnDefault`, `SetPartitionDefault`) into a release
half and a restoration half when the function it calls is dropped. The step the
resolver ordered then equals nothing in the final plan, and matching by what
a change does read that as "a planning pass removed a change the resolver
ordered", refusing a valid plan. `resolver_remap` now places each resolver step
once, for the proof edges and for identity restoration alike. A step the
resolver holds as `Origin::Whole(l)` is found as the final plan's
`Origin::SplitPart(l)` steps when no `Whole(l)` is left and the resolver holds
no `SplitPart(l)` of its own. At least two must remain, each acting on the same
subject; one leftover half is a removal. These are matched before the equal-change
pass, because a half can equal another step the resolver ordered (its teardown of
the same default).

A binding edge runs from the release of the old binding to what invalidates
its input, or from what makes the new binding's input to its creation
(`resolver/graph.rs`). It therefore leaves a split step from its first half
and enters it at its last. An edge of any other reason concerns the step as
a whole, so it enters the first half and leaves from the last. Both are the
edge's own half and never a position the final order does not hold: an
inversion is still refused. A split step keeps no operation identity of its
own; its halves are new steps with fresh identities, as `weave` allocated them.
The CLI's duplicate of the matching, kept as a test oracle, is removed: its
tests call the one function. No format, version or wire field changes.

<a id="dec-2143-1"></a>

**DEC-2143.1. SQL Server's sealed authorization after-state is read from the
verified scratch reproduction, never projected from the plan's grants (#2143).**
The maintainer chose this over a pure row-edit projection after five cases were
measured on SQL Server 17.0.4075.5. A GRANT under schema CONTROL records the
schema owner as grantor, not the deployer. A GRANT that rests on WITH GRANT
OPTION records the deployer. A plain GRANT leaves an existing WITH GRANT OPTION
row unchanged. REVOKE of a WITH GRANT OPTION row without CASCADE is refused with
4611. Revoking a DENY changes the effective schema, object and column access
from false to true and adds no row. Row edits get every one of these wrong, and
an evaluator in Rust would re-derive what Decision 521 and DEC-720.1 leave to
the engine.

The scratch reproduction executes the plan's grants through `apply_planned`
as the reproduced deployer. The reader then captures the authorization rows and
the effective schema, object and column permissions, and translates every
scratch principal back to the target's name. A principal or object that cannot be
translated refuses by name; a scratch name or identifier never reaches sealed
evidence. The target's before-state is read in a bracket around the scratch
read, and the publication recheck compares it again. A refused statement
produces no condition. The five cases are live tests that compare the scratch
after-state with a real target's, by digest.

<a id="dec-2143-2"></a>

**DEC-2143.2. The shared sealing and reading code asks the engine for its
vocabulary (#2143).** The producer is typed by the planning dialect and takes
the catalog classes of binding records, the dependency edge and the cluster and
channel labels from the engine adapter. A literal such as `pg_attrdef` in shared
code matches nothing on SQL Server, and "nothing found" reads as a complete
sweep. SQL Server's reader requires the reported-scope rule, the capture
adapter, the authorization rule, an engine major in the measured set, a
reproduced authorization and a non-empty target cluster, and answers a surface
with no SQL Server mapping with no class instead of a guess. A computed column
is the Default-compatible surface of its column, as a PostgreSQL generated
column is, with `Generated` part effects for the column it creates or drops.
A filtered index is no surface there: its predicate binds only its own table's
columns and the capture holds no index record, so the engine's
`filter_binds_expression` is false and an inventory skips an index whose only
expression is its filter.

<a id="dec-2143-3"></a>

**DEC-2143.3. A build that reads SQL Server resolver evidence but cannot
enforce it at apply refuses to apply it, and `explain` says so (#2143).** The
reader and `explain` accept the evidence, so offline review works. `apply` of a
SQL Server resolved plan refuses by name before it connects, and `explain`
reports it as not applyable with no `approve_with`. The existing `applyable`
field carries this, so the published schema contract gains no field. #2144 lifts
the barrier when apply enforces the evidence.

<a id="dec-2143-4"></a>

**DEC-2143.4. Every scratch session re-reads the compared reported facts and
must read what the run's first session read (#2143).** The marker and the
database identity cannot tell a reconnect that reached another backend from one
that did not. A different product version, collation, database option or session
setting makes the run unusable and names the fact. Visibility is left out of the
comparison, because it follows the principal and the plan's own grants. The
check needs no new state in the evidence: the run is invalidated, and no
evidence is sealed from it.

<a id="dec-2143-5"></a>

**DEC-2143.5. The closing scope follows from the plan's transitions, not from
the two captures reading one scope (#2143).** PostgreSQL's opening and compiled
captures share one scope, so the projection required the scopes to be equal. A
SQL Server run reads two databases: the scratch retains a root the plan creates,
and the target a root the plan drops. Requiring equality made every plan that
creates or drops a managed object unsealable, and only a plan that touched no
root could be sealed.

The projection now requires equal candidates and accounts for every difference
between the retained roots: a root only the opening capture retains must be a
record the plan removes, and a root only the compiled capture retains must be a
record it installs. The closing scope is the opening roots, less the removed
ones, plus the created ones, and the reader derives the same scope from the
sealed transitions. Any other difference is refused as an invalid projection,
so a scope that no transition explains cannot be sealed. Equal scopes behave as
before, which PostgreSQL's runs always satisfy; a PostgreSQL plan that drops a
managed view was measured to seal unchanged.

<a id="dec-2143-6"></a>

**DEC-2143.6. The opening capture also reads the engine's own records that the
compiled closure binds to (#2143).** A created table's columns bind built-in
types such as `sys.int`. The target holds them on every instance, but its
opening capture never reached them when no standing object used them, and the
plan does not install them, so the closing manifest had nowhere to put them and
a created table could not be sealed. The maintainer chose to read them on the
target rather than to relax the closing projection or to refuse such plans.

A built-in is a type the engine ships (`user_defined` false) or an engine-owned
object; a user-defined type is never one, and stays unresolved unless a capture
or the externals file reads it. The compiled capture names its built-ins and
the producer adds them to both scopes as retained roots, so they are kept
records in the opening and the closing manifest and are compared for real at
apply. One that is missing on the target is a compiled-only root no transition
installs, and the projection refuses it. The tests cover a created table over
`int`, a changed built-in record refused at closing, and the exclusion of a
user-defined type.

<a id="dec-2143-7"></a>

**DEC-2143.7. A plan that creates an object a runtime-bound module's names will
resolve to reports that module's binding change; an unmanaged module that would
bind it refuses (#2143 c2).** A procedure or function body that names an object
with one part binds at run time, not when the module is created, so creating
the object later changes what the module reads without any statement for the
module. The engine's catalog cannot show that before apply, and the plan must
not hide it.

For a managed module the compiled capture already holds the candidates of each
runtime-bound name on scratch and on the target. A candidate scratch holds and
the target lacks is an object the plan creates; when it becomes the first match
on a lookup path of the module's names (the same paths as for an unmanaged
module below), the assessment lists it per module as a rebind. The producer seals it as a named limitation,
`binding-change:<module>`, which `plan` and `explain` print under the limitations
the plan accepted and which the seal digest covers. It is not a new envelope
field: design item 6 asked for a typed list in the assessment output, and the
sealed limitations are that list for evidence (#2144 apply reads the created
object's `ObjectTransition`, not a new field), so no schema-set or state bump
is spent. The report says nothing about statements: the module's binding changes
when it runs whether or not the plan also alters its body.

An unmanaged module is outside the capture's scope and cannot be compared
without reading it. The target is read for the modules that mention a created
name (a name filter, the engine matching under the database collation), those
modules are captured with the reader the managed modules use, and the lookup
rules are the ones the managed assessment uses, in `select::runtime_paths`
(#2665): an object or type reference reaches the module's own schema, then
`dbo`; a call reaches the executing principal's default schema, then `dbo`,
for the module's fixed principal or for every principal when it runs as its
caller. A created object rebinds a module when it becomes the first match on
such a path, so a name that already resolves earlier on its path is not
rebound by an arrival later on it. There is no second model of the lookup.
Only an arrival counts: the scratch bootstrap creates every declared object, and
the roots the target already holds take no name, and objects scratch was never
given are no drop the plan makes. A match refuses by naming the
module and the object. Without database `VIEW DEFINITION` the view returns
nothing for modules the account cannot see, and nothing must not read as "no
dependents", so that read refuses instead.
The tests cover a managed rebind reported for a module the plan keeps and not for one it creates, a created
name nothing uses, an unmanaged module refusing by name, a shadowed `dbo`
fallback, the call path through a principal's default schema, a fixed principal
whose default schema already holds the callee, a name that resolves earlier than
the arrival, and a plan that creates nothing sealing despite the roots it keeps.

<a id="dec-2143-8"></a>

**DEC-2143.8. A resolver plan orders a schema-bound caller by the callees the
engine bound, not by the lexer's guess at its text (#2143 c3, design item 5a).**
`Mssql::engine_effects` builds a schema-bound module's requirements from its
text (`schema_bound_callees`): a lexical match that over-approximates, so a
false yes costs an edge. One of those false edges is a cycle: a schema-bound
function that reads column `app.v` of a table aliased `app` is read as calling
the view `app.v`, and an edit that makes that view call the function then waits
on itself. The scratch capture already holds the truth, `is_schema_bound_reference`
with the id the engine bound at creation (DEC-2141.1), and it is what a resolver
plan exists to use.

The capture records each schema-bound module and the objects it was bound to,
including a module bound to none. The producer maps both sides to the declared
modules by name: the target now (the opening capture) and the declarations as
they compiled on scratch. That `pbps_model::operation::Captured` goes to the
dialect through a new defaulted parameter of `engine_effects`, an input of the
same kind as the catalog facts: typed data, no query, the dialect stays pure.
A caller present in the map has exactly the listed callees and the lexer is not
consulted for it; an absent caller, an offline plan, a plan with no resolver and
a PostgreSQL plan keep the lexical match, so none of them changes.

**It is plan-time data and is kept out of the evidence.** The order is decided
when the plan is made and sealed in it; `apply`, `explain` and the evidence
reader never order a saved plan again, so they need no map and the sealed
format is unchanged (no schema-set, plan or state number). The map does have to
reach every pass that orders the plan after the resolver. The plan carries it
(`PlanningPlan::with_captured`, copied wherever the plan is rebuilt, like its
annotations), so the rewrite settlements, `catalog_requirements` and the
dependents schedule `plan --db` runs on the resolver's order read the same
bindings without each being handed them. Only the debug observer judges a
finished `ChangeSet`, so it is given them from the run. A pass that left them
out would read the lexical edges back into a plan ordered without them, which
the review of #2680 found in `catalog_requirements`. `rehearsal` orders a
baseline with no resolver, and the frozen `dependents::schedule` oracle orders
by the lexical match alone, so it is compared only where no capture applies.

Pinned by `a_captured_caller_does_not_wait_for_the_view_its_alias_column_is_spelled_like`,
`a_captured_callee_the_text_does_not_name_is_still_waited_for` and the negative
`a_caller_without_a_capture_keeps_the_lexical_order` (`tests/captured_bindings.rs`),
and on the engine by `mssql_a_changed_schema_bound_callee_is_rebuilt_around_by_its_bound_caller`
(Case 24 through the resolver). The alias-column case does not reach planning on
the engine: the scratch bootstrap creates the declared modules in an order the
lexical match chose, before any capture exists, and it fails the same on a tree
without this change. That ordering is c3b of #2143.

*Superseded by [DEC-3406.6](diff.md#dec-3406-6) (#3406): the frozen `dependents::schedule` oracle is deleted; every test-build schedule runs the production route alone.*


<a id="dec-2674-1"></a>

**DEC-2674.1. Recovery waits out a stop the runtime is finishing, and judges a stopped process as dead.**
`a_docker_run_killed_during_use_is_confirmed_while_another_remover_runs` kept a
container with `was not removed: it is stopping`: the sweep read the container
in the middle of the other remover's stop and took the runtime's name for a
state no one could judge. `stopping` is Podman's. Measured on Podman 5.7.0,
`rm --force` holds a container there for its whole stop timeout (about 100 ms
for an idle PostgreSQL server, 400 ms or more once the shutdown checkpoint has
dirty buffers to write, 2.1 s under `--stop-timeout 2`, 10.1 s for a PID 1 that
ignores SIGTERM), then through `stopped` (the process has exited, the container
is not yet cleaned up) to `exited` or to gone. Docker has none of these: its
`rm --force` kills at once, and the race it has is the `running` server that is
unreadable because a remover killed it (DEC-2513.1). A scan of the sweep
against a remover started 25 ms to 400 ms earlier, on a server holding a
3,000,000-row table, kept the container as `it is stopping` at 12 of 17 offsets
before this change and at none of 51 after.

A status the runtime itself moves a container out of is not a verdict on its
owner. `removing` already waited (DEC-2513.1); `stopping` is now waited out the
same way, in the same two places a sweep reads the runtime (the first
observation, and the re-read after an unreadable keeper probe), and the status
it ends in is judged like any other: gone is dead, `exited`, `dead` and
`stopped` are dead (a server that is not running serves no run), `removing`
waits again, `running` goes to the keeper probe. The wait is a read of the
container's own status every 100 ms, bounded at fifteen seconds: Docker and
Podman give a server ten seconds to stop by default before they kill it, and a
removal then gets the five seconds DEC-2513.1 allows. One stalled call is
inside the bound. Only the runtime's missing-container answer is absence: a
failed read, a container that is another's by now, and a stop that outlasts the
bound keep the container, named `its stop did not finish within 15000ms` with
the command that removes it. `remove_with_volumes` confirms absence the same
way: after its own `kill`, `stopping` is a status to wait on, not a container
that was left. `paused`, `configured`, `unknown` and any status not named here
stay unprovable.

The decisions are tested without a runtime (the wait against an answering
runtime's every ending, `stopped` as dead, `stopping` as pending in
`container_absent`), and on Podman against a container the runtime holds
`stopping`: a sweep that begins inside the other remover's stop confirms the
removal once the stop ends, from both reads; one that cannot outlast a stop of a
minute inside a one-second wait keeps the container with that reason.
Docker has no `stopping` to observe, so those tests say so and return there.
#2689 is not this: a `running` container whose server read failed with a
transport error has no status in transit to wait for.

<a id="dec-2143-9"></a>

**DEC-2143.9. SQL Server scratch treats a name matched in a text as a guess,
and the engine corrects it by creation trials (#2143 c3b).** The scratch
bootstrap orders the declared modules before any capture exists, so DEC-2143.8
cannot reach it. A function whose body reads column `dbo.v` of a table aliased
`dbo` names the view `dbo.v`, and the view calls the function: the text of each
names the other, and the lexer cannot tell a call from an alias. Measured on
17.0.4075.5, the order the schedule settles for the pair creates the view first
whether the text edges are guesses or not (the route states no module-to-module
edge for it), and the engine refuses that order (4121). Only the engine can say
which name is a call, so the engine is made the judge.

Two changes, both mirroring PostgreSQL. The trial cursor below is what corrects
the pair. `Mssql::scratch_text_edges_are_guesses` is true, as DEC-2389.4 has it
for PostgreSQL, so that the edges that do exist cannot force a refusal either: an edge that rests only on a name
matched in a text (a module another module's text names, a call in a computed
column or a default, a column a function reads) gives way where it closes a
cycle, so the plan's order decides there. Stated edges stay hard: `depends_on:`,
the declared-order column chain, a table's own parts and keys. And
`Engine::trial_order` is true: order issues the branded trial cursor of
DEC-2465.1 and `Reconstruction::compile_steps` runs the group it selects. A
group whose first statement fails with 208 (invalid object name), 4121 (no
column or function of that name) or 4513 (a schema-bound caller of an object
that is not bound) is deferred whole and tried again after another group
succeeds in its range, with every hard predecessor still required. Any other
error, a deadlock, a lock or resource limit is not retried and surfaces as it
did. A pass in which no group can progress refuses by name, naming each
declaration with the last sentence of the engine and what it waits for
(`ReconstructError::Stalled`); the loop is finite, by the cursor's own budget
of n(n+1)/2 attempts per range.

Differences from PostgreSQL, each measured. A failed statement leaves nothing
behind in autocommit (DEC-2374.2) and there is no savepoint, so only a group
whose *first* statement failed is retried: a later statement failing leaves the
earlier ones in place (a view's index after the view), and that is a verdict.
SQL Server publishes nothing per range: its observations are read from the
catalog after the run (DEC-2143.8), so there is no commit receipt beyond the
cursor's own progress. A setup-connection step (chained externals) is a hard
boundary between two ranges and is never retried. 4513 needs the callee to
exist (measured: a missing callee is 208 or 4121), and a callee that exists
does not change in a bootstrap, so a 4513 group is deferred like the others and
ends in the stall that names it with the engine's sentence; it is kept in the
class because the engine states the same fact for it.

A plan that refused before SQL for a cycle of text guesses (a function reading
the column that calls it, an alias spelled like the column) is now left to the
engine: an alias compiles, and a pair that truly needs each other stalls with
both names. Their `Cycle` text and its remedy are unchanged for the cycles
that remain stated. The resolver's bootstrap plan comes from `pbps_diff::bootstrap`,
the differ from nothing whose order the debug observer does not judge, as it
does not judge the resolver's other intermediate plans: nothing runs that order,
and the alias pair has no lexical order for the observer to find. An ordinary
plan from nothing is still observed. The plan the run seals is ordered by the
captured bindings (DEC-2143.8); deployment keeps its certified sequence and
never runs a trial.

Pinned on the engine by `a_view_that_reads_a_view_its_text_only_names_is_created_after_it_on_208`,
`a_view_that_calls_a_function_its_text_only_names_is_created_after_it_on_4121`
and `a_schema_bound_view_over_an_unbound_function_is_deferred_and_refused_on_4513`
(one per class), `mssql_an_alias_column_spelled_like_a_view_is_no_call_of_it`
(the motivating pair, through the resolver), and the negatives
`an_error_that_is_not_a_missing_object_is_not_retried`,
`a_stated_edge_is_never_overtaken_by_a_trial`,
`two_views_that_really_read_each_other_are_refused_naming_both` and
`mssql_two_modules_that_really_read_each_other_are_refused_by_name`; offline by
`only_a_missing_object_class_is_retried`, `a_stated_loop_is_refused_before_anything_compiles`
and the two `bootstrap` tests of `captured_bindings.rs`.

<a id="dec-2144-1"></a>

**DEC-2144.1. A resolved SQL Server plan is applied under the same sealed
checks as a PostgreSQL one, built from plain reads compared at both ends.**
`resolver::apply::{Keyed, Guard}` dispatch on the connection's driver, so an
engine without an arm cannot compile. Before the lock: the key, then the
instance's `family_guid` under its own label (`pbps/mssql-instance-identity/v1`).
Inside the apply's transaction, before the first statement: the target's reported
facts, the deployer's authorization and the opening manifest; after the last
statement and before recording: the same for the closing manifest. The
reads are `recheck_opening` and `capture_closing`, the manifest's own scope read
again on the apply's connection and sealed under the plan's key, which the model
compares with the seal (`opening_differences`, `closing_differences`). Apply
starts no resolver and opens no scratch. The barrier of DEC-2143.3
(`enforceable`, `MSSQL_APPLY_PENDING`) is gone; staged resolved apply stays the
model's `EvidenceError::Staged` refusal.

Measured on SQL Server 17.0.4075.5 (image sha256:4bab24f3…), each pinned by a
test below:

- Run as the principal that planned, the apply's own framing (`SET XACT_ABORT
  ON; BEGIN TRANSACTION;`) reads exactly what planning sealed: user, default
  schema, `ANSI_NULLS`, `QUOTED_IDENTIFIER`. Another principal differs.
- A sealed scope rebuilds the exact request (`CandidateClass::of_catalog`; a
  catalog this build does not read refuses). Apply passes the declarations the
  plan retains (DEC-2322.1) so a module naming a declared database is not read
  as an uncovered name; it still reads no dependency.
- The plan's own engine-named keys, defaults and checks read equal on the
  target and on scratch: no name special case, and a changed DEFAULT still shows.
- No lock timeout is set. Another session's uncommitted DDL in the schema holds
  the read: with `LOCK_TIMEOUT 1500` it failed after 1.63 s with 1222, and without
  one it waited 4.5 s until the other session committed, then read what it
  committed. The apply's own DDL waits on the same locks, and the deployment
  lock already serialises pbps deployers, so only a session outside pbps can
  hold it; an operator sees it in `sys.dm_exec_requests`. A timeout would be a
  new knob for that case.
- Under `XACT_ABORT ON` a failed read leaves `@@TRANCOUNT` 0 (the engine rolled
  back) and a plain `ROLLBACK` is error 3903; the framing's `IF @@TRANCOUNT > 0
  ROLLBACK TRANSACTION;` tolerates it, and the refusal text is formed in Rust
  first. A deadlock victim (1205) was not forced; it takes the same path.
- A read the engine refuses keeps its number and text: `CaptureError::Engine
  { number, text }` replaces six `|_| CaptureError::Read` conversions in
  `pbps-mssql`, so the refusal says 1222, a permission or a deadlock instead of
  "could not read a required catalog". The grants measured as needed are in the
  remedy of both permission refusals: schema `CONTROL` alone reads neither, and
  `GRANT VIEW DEFINITION` plus `GRANT SELECT ON sys.sql_expression_dependencies`
  reads.
- The closing seal retains the columns of the objects the plan creates; the
  closing read reads each with its retained object and a column whose object is
  not retained still refuses as an identity the capture does not look up.

The authorization digest is the one part apply could not recompute from the
scope read. What planning seals (`authorization().before`) is the deployer's
context over a question inventory that `prepare` builds: the scope read (3221
bytes, schemas `{dbo}`) re-read in its own domain, the planned principals'
kinds, and the permissions the staging leaves to authorization over the
externals' owner partition, which names every system schema (INFORMATION_SCHEMA,
`db_*`, `guest`, `sys`) and makes it 6577 bytes. Apply derives the same inventory
from the sealed manifests: the managed set is what they prove owned by a
surface, the externals are `ExternalInputs::of` (the one derivation of the roots,
shared with `required_externals_declared`), `excluded()` is the managed objects
and the externals that wait on them, and `staged_inventory` is the one function
that builds the context, called by planning and by apply. Planning's bytes are
unchanged by the extraction, and a plan created by an older build seals the
same digest. Object grants and the routine identities of `Guard::routines` stay
PostgreSQL's: SQL Server's object permissions are part of the authorization
context (DEC-2143.1), its evidence carries no object grant, and a record that
claims one is refused rather than read through a PostgreSQL reader.

#2087 (a closing capture missing a change made after an earlier component was
read) stays the deferred review DEC-619.1 answers; a double read is not added
here. No format number: the manifests, the evidence and the plan are unchanged.

Pinned on the engine by `the_opening_recheck_in_the_apply_transaction_finds_only_a_lasting_change`,
`the_closing_capture_finds_another_writers_lasting_change_and_not_a_restored_one`,
`the_unnamed_objects_a_plan_installs_compare_equal_to_scratchs`,
`a_read_waits_for_another_sessions_uncommitted_ddl_and_then_reads`,
`an_engine_refusal_during_the_read_keeps_its_number_and_text`,
`a_deployer_missing_the_dependency_grants_is_refused_with_both_named` and
`a_different_deployer_differs_at_the_opening_recheck`; through the guard by
`mssql_a_resolved_plan_applies_without_docker`,
`mssql_a_name_that_arrived_after_planning_refuses_before_the_first_statement`,
`mssql_an_external_property_change_invalidates_the_plan`,
`mssql_a_resolved_plan_rolls_back_when_its_closing_check_finds_another_writer`,
`mssql_a_role_removed_after_planning_refuses_at_the_opening_check`,
`mssql_another_key_or_another_instance_refuses_before_anything_is_read`,
`mssql_a_plan_that_creates_unnamed_keys_and_defaults_applies_and_closes` and
`mssql_the_planned_authorization_inventory_is_what_planning_sealed_before`
(3221 and 6577); offline by `a_candidate_class_round_trips_through_its_catalog_and_an_unknown_one_is_none`
and the `explain_resolver_mssql` tests, including the staged refusal.

<a id="dec-2379-3"></a>

**DEC-2379.3. A connected SQL Server plan is rehearsed on the entry's scratch,
with the base built by the resolver's creation trials and no principal made on
the instance (#2379 PR 3).** The maintainer decided, as for PostgreSQL
(DEC-2379.2): on by default when an entry is selected, an off switch sealed as
`off`, one scratch, a failed rehearsal refuses the plan, apply only displays the
record. SQL Server follows PostgreSQL where a measurement does not say
otherwise (leon, 2026-10-16). There is no format number: the record's fields
(`entry`, `scratch`, `layout`, `authorization`) already say everything this
engine needs. Measured on SQL Server 17.0.4075.5 (image `sha256:4bab24f3…`).

*The base.* `lower_from_empty` is not a compile order here. A table whose
default or check calls a function the target also holds is created before the
function and the engine refuses it (342); a computed column calling one is
refused by the planner itself (`ComputedFunctionChanged`). The rehearsal builds
the target's managed namespace as the resolver builds the declarations: the
bootstrap of the base goes to `Reconstruction`, and the engine's creation
trials (DEC-2143.9) pick the order, so no second ordering exists
(`Binding::compile`, on the deployer's session). What the namespace leaves out,
the roles, their grants, the row-security policies and the declared rows, is
the plan from the base without them to the base, written by the ordinary differ
and scheduler and run after the namespace. A target the planner cannot form
from nothing is refused as the resolver refuses it, and the message names
`rehearse: false` and `--no-rehearse`.

*Sessions.* The statements run as the deployer the scratch reproduces
(`Prepared.compile`), as an apply's do, so what the deployer may not run fails
here too. The comparison reads the scratch on a second connection bounded to
the scratch database (`Reach::open`), because the deployer's cannot leave its
context and may lack `VIEW DEFINITION`. `rehearse_in` takes that reader as an
optional argument; PostgreSQL passes none.

*Principals.* A role and a user are database-scoped on SQL Server. Measured as
a login that may only create databases: it makes the same role and user names
in two databases at the same time, and after `DROP DATABASE` the instance's
server principals are as many as before (32 and 32). So there is no mapping,
no `CREATEROLE` downgrade and nothing to sweep: the scratch database holds the
target's own names and goes with the run. pbps declares roles and the grants to
roles (ADR-0005) and the emitter writes no server-scope statement (no
`CREATE LOGIN`, `ALTER SERVER ROLE` or server-scope `GRANT`), so no statement
of a plan names a login. Logins and server roles, asked about for both kinds of
scratch, come to the same: on `kind: server` the target's logins exist on the
instance and on `kind: docker` they do not, and neither matters, because a user
`FOR LOGIN` and one `WITHOUT LOGIN` carry identical rows in `sys.database_permissions`
(connect, object and schema grants, `WITH GRANT OPTION`), the same schema owner
and the same role memberships (measured, both on one instance), which is the
resolver's own reproduction of the deployer. `CREATE USER ... FOR LOGIN <absent>`
fails (15007) and a server-scope `GRANT` is refused outside `master` (4621), so
a rehearsal never creates, alters or names a login. If a plan did name a
principal that is neither declared nor built into every database, the
rehearsal runs without authorization and the record says
`not_rehearsed { reason }` naming it, as PostgreSQL does for a scratch that
cannot hold roles.

*Scope.* The scope request of a SQL Server rehearsal names the schemas the base
and the declarations name and **no planned grant**. The resolver replays planned
grants into the scratch so the declarations bind under them; the rehearsal's
scratch stands for the target as it is and the plan's own statements make the
change, so replaying them first would run them twice and would refuse a plan
that changes a role's identity (the resolver's authorization cannot project
one: "persistent resolver authorization cannot project role identity changes").

*The key.* The captures the scratch preparation reuses fingerprint what they
read and take an `EnvironmentFingerprintKey`. A rehearsal compares in memory and
seals nothing, and a plan that needs no resolver must not start asking for a
configured key because it is now rehearsed, so it uses
`EnvironmentFingerprintKey::for_one_run()`: random, never written, known to
nothing else. Evidence sealed under it could be checked by no other run, so no
caller may seal under it; the resolver and apply still take only a configured
key.

*Cost (measured).* A Docker scratch is up for its first query in 4.8 s (image
local); a two-table base builds in 0.7 s. The supplied layout is the
acquisition's own choice (`Provisioning`), recorded as for the resolver.

*Not done.* The cross-check of the rehearsal's end state against the
reconstruction's capture stays deferred (maintainer decision 4 on #2379).

<a id="dec-2471-1"></a>

**DEC-2471.1. The resolver leaves a test container to its journal while its record exists.**
A pending test record precedes `docker run` and has neither the returned id nor
the volumes yet (DEC-1165.7). A resolver sweep that removes the container first
can lose a volume it could not remove: the later test recovery finds no labelled
container and reads the pending run as never created. The resolver therefore
checks for that run's record before judging or removing a test container. An
existing record defers cleanup to test recovery, which persists the id and
volumes before removal and fails rather than forgetting unconfirmed cleanup.
The resolver reads existence only; record serialization, locks and removal stay
in `test_scratch`.

The runtime-only `pbps.test.journal` label identifies the creating client's
canonical journal directory, encoded without losing non-UTF-8 path bytes,
together with its boot identity and the directory's device and inode. The
resolver's current `HOME` or `XDG_STATE_HOME` may name another registry, and a
shared container daemon does not imply a shared client filesystem. Only an
absent record in the identified directory permits the ordinary keeper/grace
sweep. That preserves recovery of a residual-window container created after
test recovery deleted its empty pending record. An existing entry is kept even
if its contents are unreadable or invalid; an inaccessible, missing, redirected
or replaced directory, a different boot, or an unreadable location is unknown
and kept with the ordinary recovery warning. A test-labelled container without
the location label is also unknown and kept; there is no legacy fallback to the
current client's registry. A later test, re-pin or `test --cleanup` still removes
recorded dead runs through journal-aware recovery; a location that remains
unknown requires the reported manual cleanup. Ordinary resolver containers keep
their existing sweep. This adds no field or version to any persisted format;
the new label is not added to the versioned run record's labels mapping.
A residual-window container whose record was already deleted and which no
resolver swept before a reboot is kept as unprovable after it and needs manual
`docker rm`.

<a id="dec-2715-1"></a>

**DEC-2715.1. The owned PostgreSQL capture re-reads, inside a time bound, when
the catalog changed under it; the apply's bracket never does.** The owned
capture is a read-only snapshot, a render, a commit and a fresh witness read
(`read::owned`, DEC-612.1, DEC-882.1). The witness covers every row of
`pg_roles` (its full public value) and the same complete role, membership and
setting sets the capture seals (`scope.rs`, "complete snapshot sets"), so any
session's role DDL on the server inside the 1 to 2.6 s window between the first
read and the closing witness read is `Failure::Changed`, mapped to a read
failure. Another plan's rehearsal does exactly that (`two_plans_at_once_map_the_same_role_to_roles_that_do_not_collide`
failed under the gate, #2715). `owned` is now a loop over `owned_once` (the
former body): a `Changed` attempt is followed by another after 200 ms, at most
five attempts and about ten seconds, and the accepted read is, as before, one
whose render snapshot equals its fresh witness, so what is sealed is a state
the catalog was in at the close. A change that persists is read consistently
by the next attempt and sealed; the apply's recheck (DEC-616.1) still compares
the target with that seal, so a role changed after the accepted read still
refuses the apply. A catalog that never settles ends as
`CaptureError::Unsettled`, "the catalog kept changing across 5 reads over 10 s;
another session is changing roles or objects on this server; retry when it is
quiet", a read failure like `Changed` (`catalog_read_failed`), not an answer
(SPEC 9.8). `qualify` runs once per attempt, so it is `FnMut`.

**Only `Changed` is retried.** `EnvironmentChanged` (the session's own
settings moved), `Incomplete`, `Read` and the `held` subset check are not a
concurrent change of this server's catalog and return at once. The capture in
the caller's transaction (`in_callers_transaction`, the apply's bracket) is
never retried: a change there is the apply-time change DEC-616.1 and SPEC 7.6
exist to refuse, and a savepoint cannot take a new snapshot. Nothing in
`pbps-mssql` changes: its `Changed` is a single-capture contradiction, not a
cluster-wide witness.

**Why the bound is time and not a count.** Measured on PG 18.6 with the
test's own role DDL (server `log_statement=ddl`): a plan issues two bursts, the
first of about 60 ms and 8 statements starting 0.6 to 0.9 s before its first
capture window, then 2.5 to 3.0 s of quiet, then two `CREATE ROLE` 150 to
310 ms apart after both of its captures have closed; a plan that lags by about
a second puts a burst inside the other's window. One attempt takes 1 to 2.5 s
(the render is about 90% of it), so a pause budget of 400 ms across three
attempts is shorter than one window.

| condition (the test, 5 to 10 runs each) | pass | `Changed` |
|---|---|---|
| no retry, realistic churn | 2 of 5 | 2 |
| no retry, tight `CREATE ROLE x; DROP ROLE x` loop | 0 of 5 | 4 |
| 3 attempts, 100/300 ms, realistic | 9 of 10 | 1 |
| 3 attempts, tight | 1 of 10 | 9 |
| 5 s deadline, realistic | 10 of 10 | 0 |
| 5 s deadline, tight | 4 of 10 | 4 |

Idle, the two plans run in lockstep and 15 of 15 runs pass. Realistic churn is
finite (two bursts of at most 0.3 s, 2.5 s or more apart), so a time bound
longer than the longest quiet gap absorbs it; the tight loop is not a shape a
real server has and keeps refusing, now with a message that says why.

**Why not narrow the witness to the roles the capture names.** The capture does
not read "the roles its rows name": `scope::prepare` seals every row of
`pg_roles`, `pg_auth_members`, `pg_db_role_setting`, `pg_parameter_acl` and
`pg_database` as inputs (`scope.rs`, lines 236 to 247), and the apply's recheck
compares that complete set (DEC-616.1). A witness narrower than the sealed set
would let a sealed role change between the render and the witness with no
refusal, removing the DEC-612.1 and DEC-882.1 closing check for those rows;
narrowing the sealed set too is a new rule version (`postgres-catalog-inputs`
v3 to v4) and an evidence-version bump, and it would change what the apply
refuses (an unrelated role change would stop refusing), which is a SPEC 7.6
decision and not a capture detail. The nine role-freshness cases of
`role_tests.rs` assert refusal for roles nothing selected, on purpose. No demand
exists for it, so it is not opened.

Pinned by the unit test `only_a_changed_read_earns_another_attempt_and_only_inside_both_bounds`
and, on 16 and 18, by `a_catalog_that_settles_is_sealed_settled_and_one_that_never_does_is_refused_by_name`
(churn on the first attempt only settles and the settled state is read; a
depended-on role changed on the first attempt is read with its new value while a
recheck against the older seal still differs; churn on every attempt is
`Unsettled` after exactly five attempts naming the bound; `Incomplete`, `Read`
and `Version` return after one attempt; the apply's bracket refuses a change
after one attempt). The nine single-attempt freshness cases call `owned_once`.

Formats: none. No sealed bytes, plan, state, schema set or evidence change; the
rule stays `postgres-catalog-inputs-v3`.

<a id="dec-2762-1"></a>

**DEC-2762.1. The owned SQL Server scratch starts once more after a startup core
dump, and only then.** This extends the rule of [DEC-958.1](process.md#dec-958-1)
from the dedicated-server fixture to the scratch pbps starts for a run:
`Container::start_ready`, which `with_started` (a connected plan's resolver and
`--dev docker://`) and `Held::start_owned` (`pbps test`, a held resolver) both
use. DEC-958.1 is not edited.

*Measured cause.* #2762 and #2667 are one failure. SQL Server 2025
(17.0.4075.5) aborts inside its own start-up threads, 1 to 7 s after `docker
start` and before any connection, when the host's CPUs are saturated. The
container ran with no memory, pids or ulimit setting of ours, so nothing in a
run can cause it. Same image, same plain `docker run`, own containers: 0 of 30
sequential starts crashed on an idle host, 2 of 30 under 32 busy loops on 32
cores, and 4 of 6 when six started together under that load. Both signatures
seen in the gates reproduced: the `lsass` stack with `Reason: 0x2` (10/26 to
11/03 events and the first six parallel starts) and `ASSERT:
Expression=(IsStarted())` in `scheduler.cpp` (the pid-11 events). `Last errno:
11` in the header is noise: a healthy start returns EAGAIN 59 times from
non-blocking `flock`. It is not inotify (that failure is `inotify_init`, errno
24), not memory (`OOMKilled` is false and the journal shows no pressure), not
concurrent container starts, and not the host's aio, thread or pid limits.

*The rule.* A second container is started only when all three hold, as in
DEC-958.1: the engine is SQL Server; the container has exited, which the
runtime reported (a container it no longer knows proves nothing); and its log
names a `core.sqlservr` dump. The first container is removed and its removal
confirmed before the second is named, so the two never coexist; an
unconfirmed removal is the run's cleanup error and no second start happens.
The retry happens once: a second crash fails the run with both reports.
PostgreSQL, a running server that never answers, an exit with no dump, a
vanished container and a failed `docker logs` fail as before.

*The first crash stays on record.* One `note:` line with the first start's
report is printed on stderr when the crash is seen, before the container, and
its log with it, is removed; so a removal that fails, a second start that fails
and a cancelled retry all leave it reported. A retry that fails also carries the
first report in the error (`test.infrastructure`, `resolver` acquisition).
A failed `docker logs` is an unreadable log, not evidence of a crash, even when
it printed a dump's name before it failed. A journaled owner is told through `Owner::restarted`
after the removal is confirmed and puts its record back to `Pending` without
the crashed container's id and volumes, so the record never names a container
that is gone and the next `before_create` writes it as it did the first time.

*The report reaches the crash.* The readiness failure used `docker logs
--tail 20`, which for a core dump holds only the collector's `find` lines, so
#2762's finding never showed the fatal error. It now keeps the first 40 and the
last 20 lines of the log, with a count of those omitted: the header, reason,
stack and `Last errno` come first, the dump collector's end last. The password
is redacted from both as before.

*Not done.* Nothing makes the engine start reliably under load, and no host
setting is changed. Serialising CPU-heavy builds against live suites lowers the
rate and is a scheduling policy, not part of this rule. A crash after the server
answered, or on a long-running container, is a different failure and is not
retried.

Pinned by `startup.rs` unit tests (the retry once and not twice, each refusal
case, both reports carried, the unconfirmed removal) and by
`restarted_returns_the_journal_to_pending`; the crash itself is forced on
demand only by CPU saturation, so the acceptance evidence is the 30-start
old-path/new-path comparison recorded on the PR. Formats: none. No sealed
bytes, plan, state, schema set or evidence change.

<a id="dec-2777-1"></a>

**DEC-2777.1. The engine absorbs the refusal of `client_connection_check_interval`
as unsupported, in a block it decides; the client tolerates nothing (#2777,
#2491 W2).** The keeper session (DEC-2410.3) sent its four settings in one
batch. On Windows, PostgreSQL rejects any nonzero `client_connection_check_interval`
(SQLSTATE `22023`, "invalid value for parameter", because the operating system
cannot report that the peer closed), so the batch failed and no resolver scratch
could be opened on any Windows PostgreSQL: 22 of the 23 flow cases of the W2
measurement failed with that one error on 18.6 and 16.15 (run 42610643076).

**Decision (the maintainer bundled the fix into the Windows slice, 2026-11-09;
the maintainer's coordinator approved the engine-side form, 2026-11-10).** One
procedure, shared by the first application and by the restoration after
`RESET ALL` / `DISCARD ALL`, sends two strings in this order: the three
`tcp_keepalives_*` settings, mandatory, alone; then the check interval, alone, as
a PL/pgSQL `DO` block whose exception handler catches `invalid_parameter_value`
(SQLSTATE `22023`), looks at the message for the quoted parameter name
`"client_connection_check_interval"` and, finding it, ends quietly; for anything
else it executes `RAISE;`, which raises the original error again with its own code
and message. The client treats every error from either string as the caller's.
The decision about what is "unsupported" is the engine's: the block runs on the
engine that refuses or accepts the setting, and nothing consults the operating
system's name, so the procedure follows the engine if a later release supports
the interval on Windows or stops supporting it elsewhere. The sentence is matched
by the quoted name and the code, never by its English words: a server whose
messages are translated keeps the name.

**Why a block and not a client-side tolerance (measured twice).**
- The first form swallowed the refusal on the client. 6 of the 23 cases still
  failed (run 42629932339): the restoration runs inside the fill's `BEGIN`, and a
  refused statement inside a transaction block leaves the block aborted
  (`25P02: current transaction is aborted`). That is the shape docs/PITFALLS.md
  calls "a recovery path that the engine's own transaction rules delete": a
  recovery on the client that continues with the same transaction.
- The second form wrapped the setting in `SAVEPOINT` in a multi-statement string.
  It failed in 22 of 23 cases (run 42809308795): PostgreSQL refuses `SAVEPOINT`
  outside a transaction block, and the implicit block of a multi-statement simple
  query does not count (measured on 18.6 and 16.15). Branching on the
  session's transaction status was not an option either: the driver the seam wraps
  does not expose ReadyForQuery, and a probe would cost a round trip.
- A `DO` block's exception handler is a subtransaction the engine opens itself,
  in or out of a transaction block, so a refusal never aborts the block it ran in
  and never reaches the client. One round trip, no failed statement and no log
  line on an accepting engine.

**Why two strings.** A failing statement of a multi-statement simple query rolls
the whole batch back, so the mandatory keepalives cannot share a batch with the
setting that may be refused.

**The PL/pgSQL dependency, and what it looks like when it fails.** The block needs
the language, which every database has and `PUBLIC` may use unless an operator
revoked `USAGE`. Where it is unavailable or revoked the keeper fails with the
engine's own error, which names the cause (`42501: permission denied for language
plpgsql`; an absent language is `42704`), carried into the run's refusal "the
scratch session's keepalive settings: ...". It is never absorbed: the handler is
inside the block, so an error that stops the block from running is not its to
catch. Nothing else in the resolver depended on PL/pgSQL before this; an
operator who revoked it must grant `USAGE ON LANGUAGE plpgsql` to the scratch
account. The live test revokes it from `PUBLIC` in a database of its own and
checks the code and the language name.

**Consequence, stated once.** Where the interval is refused, a client killed
inside a long statement is noticed when the statement ends instead of within
10 s; an idle session or a vanished host is still noticed by the keepalives. The
run reads as alive until then, which only keeps its resources, as for any wait.
SPEC 9.3.2 says it in one sentence. On an engine that accepts the interval the
behaviour is unchanged: the setting is in effect, in or out of a transaction block.

Pinned by unit tests of `resolver::scratch` (the order of the two strings; a
scripted engine whose errors, whatever they say, are the caller's from either string; the
template `guarded_set` yielding exactly the text the keeper sends) and four live
tests against a real engine, with `lc_messages` standing in for the unsupported
parameter (a locale the server lacks is refused with the same code and message
shape): the interval and the keepalives in effect in and out of a block after the
restoration; the named parameter's refusal absorbed in and out of a block without
aborting it, also when the sentence is translated; another parameter, the code
without the name, the name under another code (`42501`) and an unrelated error
(`22012`) raised again with their own code, in and out of a block; the revoked
language refusing by name. Revert witness: with the exception handler removed from the
text, the absorption test fails; restored from a file copy and the four pass.
The real-engine proof of the interval itself is the Windows CI of the PR
(`resolver-pg-windows`). Formats: none. No sealed bytes, plan, state or evidence
change.

<a id="dec-1920-1"></a>

**DEC-1920.1. A rehearsal that does not pass names the files `plan` wrote
before it as unverified; it does not withhold them (#1920).** When `plan --dev`
(or a configured `dev:`) is refused or cannot run (`rehearsal.unavailable`), or
runs and does not converge (`rehearsal.does-not-converge`), and `--sql` or
`--out` was written in the same run, the command says by name that each such
file exists and did **not** pass the rehearsal. In human output that is one
`warning:` line per file after the refusal text, on the stream the text uses
(stderr); in JSON it is one `rehearsal.output-unverified` warning per file,
located at the file, in the same envelope after the refusal or the
non-convergence findings. One helper (`dev::output_unverified`) builds the
wording for both outcomes and both formats, and the path is shown through the
escaping for raw text. Exit codes, the order of the gates and every existing
message are unchanged; a run with neither flag, a converging rehearsal and a
run that skips the rehearsal (`--no-dev`, `--check`) say nothing of the kind.

**Why the files are not withheld.** `plan` produces its outputs with no engine
in the room, and they must be identical whether or not a dev database is
available (SPEC §9.3); the comment above the rehearsal in `cmd_plan` says the
same. Withholding `--sql` or `--out` on a refusal would make the outputs depend
on `--dev`.

**Rejected.** Writing the files only after a rehearsal passes, and deleting or
truncating a file already written when it fails: both make the outputs depend on
an optional engine, and the second destroys a file the person may have just
produced on purpose. A bare note that "the rehearsal failed" without the file
names was also rejected, because it leaves a reader of the files' directory with
no way to tell which of them was checked.

Pinned by the offline refusal tests (both files, one file, neither flag, a run
that skips the rehearsal) and the live SQL Server tests (a non-converging
computed column, with and without `--sql`; a converging run). Formats: none.
No sealed bytes, plan, state or evidence change.

<a id="dec-2798-5"></a>

**DEC-2798.5. An engine states what its resolver supports once, at its
dialect; the resolved-apply recheck is an object-safe trait, and an engine
without one is refused by name (#2798, route step 3).** The resolver asked
"which engine?" in about thirty places by comparing a `Driver`, and a third
engine would have added an arm to each. `PlanningDialect` now names
`type Resolver: ResolverEngine<Dialect = Self>` and `const NAME`, chosen in the
engine's own `impl`. Every caller already holds the concrete dialect (the
command code is expanded once per engine by `with_plan_dialect!`), so no
driver-keyed table is added: a second selection would need a test that the two
agree, and none is needed when there is one.

**The contract.** `resolver::contract` holds `Support`, one value per engine:
`planning`, `rehearsal`, `preview` and `apply`, each an `Option<&'static …>`.
Absence is the answer, not a flag beside a placeholder, and the facts are handed
out only by the admission function that can refuse (`planning`, `rehearsal`,
`preview`, `apply`), so nothing holds a fact it did not admit. An engine with no
resolver writes `type Resolver = NoResolver<Self>`; `Support` has no default, so
a new operation is a compile error in every engine rather than a silent "no".
The refusals are `{engine} does not support resolver-backed planning`,
`… connected rehearsal`, `… target-less dev rehearsal`, and `{engine} cannot
recheck this plan's resolver evidence`. The first three are unanswerable (the
rehearsal one names `rehearse: false` and `--no-rehearse` as the way out; it is
refused, never skipped, because an unsupported rehearsal is not a passed one).

**Why the recheck is a trait object and the lifecycle will not be.**
`ApplyRecheck` takes the serialized evidence and returns strings and manifests
that the neutral guard compares with the sealed ones; it holds no brand and no
sealed state, and its callers are generic over `ApplySession`, a different
trait, so a typed contract would force a `PlanningDialect` bound onto about ten
apply functions. The scratch lifecycle is the opposite: its states are
engine-branded, adjacent steps hand them to each other, and the sealed capture
is consumed exactly once, so they are typed through `PlanningDialect::Resolver`
as associated types, where a mixed pair does not compile instead of reaching a
runtime arm. Evidence-bearing state is never erased behind `dyn Any`.

**Why apply goes first.** `resolver::apply` needs only the engine crates' calls
and the scope reads, has the smallest surface and is the most security-sensitive
file, so it moves before the scope and authorization state, which would
otherwise need a bridge enum. The bodies moved from it are unchanged: the same
calls in the same order on the apply's own connection, and every engine error
still becomes `Guard::unreadable`, because an unreadable input is not an
unchanged one.

**Absence is a named refusal.** A resolved plan on an engine with no recheck is
refused by `Keyed::check`, after the plan is known to be resolved and before the
key is read or anything connects. It never falls through to an ordinary apply,
which would drop the check the evidence exists for; an ordinary plan returns
`None` before the engine is consulted.

**Changed text.** The target-less dev refusal now reads `{engine} does not
support target-less dev rehearsal`, with the remedy sentence after it and the
finding id `rehearsal.unavailable` unchanged. Nothing serialized changes: no
rule string, domain, evidence field or format number.

Pinned by `resolver::contract_tests` (the engine named in each refusal, the
refusal ahead of the key, the ordinary plan untouched, one cluster domain for
planning and apply), the offline explain and flow tests, and the live apply
tests of both engines. Formats: none.

<a id="dec-2798-6"></a>

**DEC-2798.6. The dialect selects the standard and the acquisition, and the
admission is made by type (#2798, route step 3).** The scratch state itself
follows in the next change. DEC-2798.5 left the doubt whether boxed steps
implemented for both engines still give a `Send` future where the supervisor
spawns the run. For `endpoint`, `connect_scratch` and `acquire` they do, with no
`unsafe`, no erasure and no fallback: the only compiler complaint was a private
state type in a public interface, answered by widening the two adapters'
`Scratch` to `pub` inside their private modules, fields private and no
constructor added. The shape that makes it compile is two lifetimes on
`acquire`: what the call borrows (`'b`) ends with the call, what the scratch
keeps (`'a`) lives as long as it does.

**What moved.** `ResolverEngine` now carries `Standard`, `standard`,
`endpoint`, `connect_scratch`, `target_identity` and `acquire`, each engine's
arm moved unchanged into its own `contract.rs`; `acquire` makes the engine's
own variant of the scratch. A standard for another engine is a type error, not
a runtime refusal. The supervisor's request is `Request<D>`, and `produce`,
`produce_unsealed`, `with_session`, `Entry::open` and `request` lose their
`driver` parameter, because the dialect type says it. The ordinary plan needs
no engine arm: both were `D::configured(extras, None)`. A rehearsal's scope
request and run-key policy are `Rehearsal` facts (`Projected` or `AsItStands`;
`run_key`), stated once per engine instead of compared.

**Admission by type.** `produce_unsealed` and `with_session` are `pub`, so each
asks the engine first by type (`planning_of`, `rehearsal_of`) and answers
`{engine} does not support …` as an acquire failure before the binding sides,
the key or any connection. `NoResolver<D>`'s `Standard` is plain configuration,
which is why a caller can name one and reach the refusal; every operation that
would start a run refuses by name.

**What stays a union.** The scratch and the states that follow it (`Prepared`,
`Binding`, `Staged`) are still the two-engine unions, read through their
methods. They become associated types when their own group moves. Until then
the union's own methods still match on a mixed pair, as before.

Pinned by `an_engine_without_planning_support_is_refused_before_a_connection_opens`
and its rehearsal twin (the stand-in engine, zero requests, the refusal ahead
of a disagreeing binding and a missing key), the `compile_fail` doctest on
`Standard<D>`, `every_engine_validates_binding_sides_and_key_before_connections`,
and the live scratch tests of both engines. Formats: none. No sealed bytes,
plan, state or evidence change.

<a id="dec-2798-7"></a>

**DEC-2798.7. The scratch state is typed by the engine: a generic associated
`Scratch<'a>` with boxed steps compiles through the supervisor's spawn, so
nothing is erased (#2798, route step 3).** DEC-2798.6 typed the standard and
the acquisition and left the scratch a two-engine union. The remaining doubt
was whether a lifetime-generic associated `Scratch<'a>` with a boxed `release`,
implemented for both engines, still gives a `Send` future where the supervisor
spawns the run. It does, with no `unsafe`, no erasure and no fallback. The
adapters' `Prepared` and `Binding` are widened to `pub` inside their private
modules for the same reason their `Scratch` was: the trait's signatures name
them. Fields stay private and no constructor is added.

**What moved.** `ResolverEngine` now carries `Scratch<'a>` and the steps that
take one: `release`, `prepare_code`, `prepare`, `reconstruction`,
`compare_externals`, `naming` and `rehearsal_roles`, each engine's arm moved
unchanged from the union's methods into its own `contract.rs`. `acquire`
returns the engine's own scratch, and the run is `Run<'a, D>`. The union is
gone, so a scratch of one engine cannot be handed to another engine's step.
`NoResolver<D>`'s scratch is uninhabited: every step after acquisition is
unreachable by type, where DEC-2798.6 could only refuse at acquisition.

**What stays aliased.** `Prepared`, `Binding` and `Staged` are still the
two-engine unions, named in the trait's signatures rather than as associated
types: an associated type that merely aliased them would be opaque to the run's
generic code, which reads them through the unions' methods. They become
associated types when their own group moves, and until then the mixed pairs of
`reconstruction` and `compare_externals` stay explicit named errors in each
engine's impl. A question only one engine can answer (a code vet, a cluster
role name) stays an explicit named error in the other engine's impl.

Pinned by the tests of DEC-2798.6, which this change leaves as they are, and by
the live scratch tests of both engines. Formats: none. No sealed bytes, plan,
state or evidence change.

<a id="dec-2798-8"></a>

**DEC-2798.8. The prepared scratch is typed by the engine and read through an
accessor trait on its own type; the steps that link it to the states still
unions are engine functions with a named refusal for the mixed pair (#2798,
route step 3).** DEC-2798.7 left `Prepared`, `Binding` and `Staged` two-engine
unions and said each becomes an associated type when its group moves. They
cannot move one at a time without a bridge: a step that takes a typed state and
a union state cannot stay a method of the union, which does not know the
engine. This change types `Prepared` and keeps the bridge as small as the code
allows.

**What moved.** `ResolverEngine::Prepared` carries the engine's own prepared
scratch. The run reads it through `PreparedView`, a trait on the state type with
the accessors the union used to match (catalog, differences, sessions, reader,
placements, authorization condition and the three fill questions), so a prepared
scratch of one engine cannot be read as another's and the run's generic code
still writes `prepared.catalog()`. The steps that make or link a staged set or
a binding with it (`staged`, `completed_staged`, `chains`, `compile`,
`capture_desired`) are engine functions that take `Self::Prepared` and still name
the union `Binding`/`Staged`; each impl keeps the arm for the other engine's
binding or staged set as an explicit named error, as `reconstruction` and
`compare_externals` already did. The staged set the run starts from can no longer
be a mixed pair, so `staged` is infallible.

**One interim signature.** `chains` was the only step whose mixed pair was an
`unreachable!`, and a trait function must not keep one, so it returns a result
for now; it is infallible again when the binding is typed in the next change. The
reader of a SQL Server scratch takes its reach before the future starts, because
the prepared scratch holds the deployer's connection and is not `Sync`; the open
itself is unchanged.

**Visibility.** `CompiledCapture` and the adapters' `Closing` are `pub` inside
their private modules because the trait's `capture_desired` returns them. Fields
stay private and no constructor is added; the sealed capture is still made only
by the engine's `capture_desired` and consumed only by `seal_for_plan`.

Pinned by the `compile_fail` doctest beside a compiling one on `Prepared<D>`,
the tests of DEC-2798.6 and DEC-2798.7, and the live scratch tests of both
engines, which no longer destructure a union. Formats: none. No sealed bytes,
plan, state or evidence change.

<a id="dec-2798-9"></a>

**DEC-2798.9. The binding and the staged set are typed by the engine; only the
captures they meet are still unions (#2798, route step 3).** DEC-2798.8 typed the
prepared scratch and kept the binding and the staged set as unions, with the
steps that link them as engine functions that refused the other engine's pair by
name. This change types both, so those mixed pairs are type errors and their
arms are gone.

**What moved.** `ResolverEngine::Binding` and `::Staged` are the engines' own
states (the adapter's binding, boxed as before, and its staged inventory). The
binding is read through `BindingView` on its own type. `dialect` replaces the
guard of the old `Binding::plan`: it builds the planning dialect from the
binding and the extras (PostgreSQL from the generation version the binding
measured, SQL Server from nothing), and the plan is the neutral
`plan_captured` over it, so "the dialect and the capture belong to different
engines" is a type error. `chains` is infallible again, as DEC-2798.8 said it
would be. `capture_opening`, `assess`, `changed_since` and `through_shape_view`
are engine functions.

**What stays a union.** `CompiledCapture` and `CapturedInputs` are evidence the
engine seals and rechecks, and move with their own group. Until then the
engine functions that take one keep an explicit named error for the other
engine's capture, including the pair `changed_since` used to guard with an
`unreachable!`: a staged set met a capture of the other engine as a panic, and
now as `unsupported()`. Both unions are `pub` inside their private module so the
trait can name them; fields stay private and nothing new constructs or erases
one.

Pinned by a `compile_fail` doctest beside a compiling one on `Binding<D>` and on
`Staged<D>`, the tests of DEC-2798.6 to DEC-2798.8, and the live scratch tests
of both engines. Formats: none. No sealed bytes, plan, state or evidence change.

<a id="dec-2798-10"></a>

**DEC-2798.10. The connected rehearsal asks the engine for its base and its
roles, and names no engine itself (#2798, route step 3).** With the states typed
(DEC-2798.8, DEC-2798.9), what was left in `scratch::rehearse` was two decisions
made by comparing the driver: how the base is built on the scratch, and which
roles the plan may name. Both are now engine functions, so the rehearsal is the
same code for every engine and a third engine adds its own two.

**What moved.** `rehearsal_base` takes the prepared scratch to the state the
plan's statements run from: SQL Server compiles the base through the
reconstruction's creation trials (DEC-2379.3); PostgreSQL builds the
reconstruction only when the externals file or the fill staged something to
compare, and refuses a fill that reads managed relations. `rehearsal_roles`
answers the roles the run can have: PostgreSQL by the placement of the scratch
(its own names, the names the cluster lacks, or names of the run's own), SQL
Server by checking that every principal the plan names is declared or built into
every database, and making nothing. Each body moved with its statements, its
connection and its messages unchanged, and the order the rehearsal calls them in
(base, reader, roles) is the order it had.

**What went by typing.** `ResolverEngine::naming` is gone: only PostgreSQL
tells its three placements apart, so `Naming` is the adapter's own again and
SQL Server no longer answers a question it was asked only to refuse. The
principal checks and their tests moved to the SQL Server adapter.

Pinned by a scan of the rehearsal's production source for any driver branch or
engine path, with a planted token it must catch (`structure_tests`), the
principal tests at their new home, and the live rehearsal flows of both engines.
The rehearsal still hands `D::DRIVER` to the connection and to the scope
reads: a value, not a decision, which moves with the scope group. Formats: none.
No sealed bytes, plan, state or evidence change.

<a id="dec-2798-11"></a>

**DEC-2798.11. The two captures are typed by the engine and sealed through a
trait on the capture's own type; nothing is erased (#2798, route step 3).**
DEC-2798.9 left `CompiledCapture` and `CapturedInputs` as two-engine unions with
a named error for the other engine's capture. They are evidence: the first is
the private raw capture the plan's evidence is sealed from, consumed exactly
once; the second is the opening capture the publication recheck captures again.
Erasing either (`dyn Any`, a boxed object, a serialized detour) would put the
mixed-engine runtime error back, so each is an associated type of
`ResolverEngine`: PostgreSQL's `Box<Closing>` and its `CapturedInputs`, SQL
Server's own, and an uninhabited type for an engine without a resolver.

**What moved.** `capture_desired`, `capture_opening`, `assess`, `changed_since`
and the recheck's `recapture` are engine functions over those types, so the
mixed arms of the previous change are gone and `changed_since` is infallible
again, as DEC-2798.9 said it would be. `captured_bindings`, which decides
whether an engine brings schema-bound callees to order the plan by (SQL Server
does, PostgreSQL has no such guess to replace), is an engine function too.
`planning_records` and `seal_for_plan` are `Sealable`, implemented on each
engine's own capture: `seal_for_plan` still takes the capture by value, so it is
sealed at most once, and SQL Server's records and error are converted where the
union converted them. The run's outcome and the recheck's state (`Sealing`,
`Opening`, `ProducerOutcome`, and the public `Unsealed`, `Rechecked` and
`Refused`) carry the dialect, so a recheck still cannot seal another run's
evidence, now also because the captures are of one engine by type.

**What does not move.** The authorization condition stays the SQL Server type
the scope code names: it is consumed by `Authorization::persisted_after`, which
is the scope group's. Sealing order, the key, the connection of every read and
every serialized byte are untouched.

Pinned by a `compile_fail` doctest beside a compiling one on each capture's type
alias, the publication tests of the earlier changes, and the live recheck and
seal tests of both engines. Formats: none. No sealed bytes, plan, state or
evidence change.

<a id="dec-2798-12"></a>

**DEC-2798.12. The dialect names its resolver and nothing else of the engine's
facts; the seal reads what the evidence is keyed under from the engine
(#2798, route step 3).** DEC-2798.11 typed the captures. What the producer still
decided by the driver were values: the rules the evidence is keyed under, what
it claims of the reproduced authorization, which object-grant reader runs. They
are the engine's facts, so each is stated once by the engine and read where it
was compared.

**What moved.** `PlanningDialect` keeps `Resolver`, `DRIVER`, `NAME` and
`configured`. `FILTER_BINDS`, `binding_classes`, `dependent_object`,
`reported_rule` and `reported_build` are `ResolverEngine` items, so an engine
without a resolver answers them by refusing or answering no mapping, and no
caller reads the dialect for them. The `driver` guard of the surface
resolution is gone: the run is the dialect's, so it compared a value with
itself. The seal reads `Planning`: the channels rule, the cluster domain
(already the one apply recomputes) and the authorization-reproduction claim
(`for_postgres_layout` for PostgreSQL, always `Reproduced` for SQL Server), each
byte for byte the string or function the match held. The recheck's object-grant
snapshot and the seal of the grant questions are `retain_grants` and
`seal_grants`: PostgreSQL reads the snapshot on the target after a clean
recheck, on the recheck's own connection, and seals from it at the same place;
SQL Server holds none and seals none. The seal's choice used to follow the
authorization union (`Mssql`); it now follows the engine, which is the same
engine by construction.

**What stays.** `producer.rs` still names the driver where it hands a value to
the scope reads (`Opening.driver`) and the authorization state the scope group
owns (`Authorization`, `History`, the measured `Condition`); those go with that
group. `resolution.rs` and `transitions.rs` name no engine, and a scan of their
production code says so.

Pinned by `each_engine_states_the_facts_its_evidence_is_sealed_under`, the scans
of `resolution.rs` and `transitions.rs` with their planted-token cases, the
publication tests of the earlier changes, and the live recheck and seal tests of
both engines. Formats: none. No sealed bytes, plan, state or evidence change.

<a id="dec-2798-13"></a>

**DEC-2798.13. The target observation is the engine's, and the run-local history
is typed by it (#2798, route step 3).** DEC-2798.12 left the scope group as the
last place the resolver compared a driver to decide what a deployer sees of the
target. The group moves in parts; the first moves what the run reads of the
target and its history, and keeps the authorization the reads return as the
two-engine union until the part that types it.

**What moved.** `scope_schemas`, `read_catalog`, `read_target`,
`read_target_with_history`, `recipe` and `compare_reported` are
`ResolverEngine` functions; each engine's arm moved from `scope.rs` with its
predicate, its connection and its message unchanged (SQL Server still refuses
write-path extras, still resolves the planned principals to the catalog's
spelling within each bracketed read, still reads no history). The reads return
the engine's own `Authorization` variant exactly where the old `match` built it,
so no new path hands out an authorization. The recipe's refusal is the engine's
own text as a string (the caller wrapped the same text in `Error::Scope`).
`History` is an associated type: PostgreSQL's witness, SQL Server's unit (it
keeps none), and uninhabited for an engine without a resolver. Comparing two
histories of one engine is infallible and the old refusal "the target catalog
history changed engine" is not representable, so a path that compared a
PostgreSQL witness with SQL Server's can no longer answer by a catch-all.

**What went with them.** The driver value the run and its recheck carried only
to hand to these reads (`Run.driver`, `Opening.driver`) is deleted, and
`scratch.rs` joins the files whose production code a scan keeps engine-free. An
engine without a resolver answers every read by refusing by name, and its
recipe and comparison likewise.

**What does not move yet.** The `Authorization` union and its methods, the
measured condition, the principals and their reproduction stay in `scope.rs`
and the adapters until the parts that type them.

Pinned by the `compile_fail` doctest beside a compiling one on `History<D>`,
the stand-in engine's refusals, the engines' own authorization-scope test and
the live recheck tests of both engines. Formats: none. No sealed bytes, plan,
state or evidence change.

<a id="dec-2798-14"></a>

**DEC-2798.14. The authorization context and the measured condition are typed
by the engine; apply digests the canonical bytes the engine answers with
(#2798, route step 3).** DEC-2798.13 left the deployer's authorization as the
two-engine union its reads returned. It is the evidence that decides what a
deployer may do, so it is an associated type of `ResolverEngine` and never
erased: PostgreSQL's context, SQL Server's boxed context, and an uninhabited
type for an engine without a resolver. The same holds for the measured
condition: SQL Server's, and uninhabited for PostgreSQL, whose after-state is
the planned grants projected onto the context it read, so it holds none.

**What moved.** The union's methods are engine functions, each arm moved with
its predicate and text unchanged: whether two reads are the same context (the
engine's own canonical bytes compared), the rule it was read under, what it
becomes under the plan's schema grants (`transition`), which planned grants are
unpredictable, which schemas a supplied login must give up, and what the
deployer is meant to see once the grants have run (`project_visibility`, with
`expected_visibility`, which is PostgreSQL's alone). `persisted_after` keeps its
shell in `scope.rs`: the planned grants, the unpredictability refusal, the
digest framing and the changed indices are the same for every engine, and only
the middle step, the context's before and after bytes, is the engine's. SQL
Server still refuses it when the verified reproduction measured no condition,
in the same words; PostgreSQL still projects the planned grants.
The condition is read from the prepared scratch and rechecked on the target
through the engine, so the run holds no SQL Server type.

**The pair that answered "differs".** A comparison of a PostgreSQL context with
a SQL Server one answered `false`, a refusal-direction answer. The pair cannot
be written now, so no path can read it any other way. The adapters' own
let-else arms on the union, and the one `unreachable!` in SQL Server's apply
recheck, are gone for the same reason: the adapter is handed its engine's
context.

**Apply.** The apply recheck is object-safe and cannot carry an associated
context, so `scope_facts` answers the context's canonical bytes with the facts,
and the guard digests them with the shared framing (`authorization_digest`),
which is what the union's `digest` did on the same bytes: a test fixes a
context of each engine and a key and pins the digest of both with and without
object-grant fingerprints, recorded from the union's method before it was
deleted. What apply reads, on which connection, in which order, what it compares
and what it refuses are unchanged.

**What stays.** The run-local principals and their reproduction (`prepare`,
`settle`, the deployer's name) keep their union until the next change, and take
the PostgreSQL context directly now; the arms they had for SQL Server's context
had no caller, because SQL Server's adapter reproduces through its own crate.

Pinned by the digest test, the per-engine tests of the context comparison, the
visibility projection and the refusal without a measurement, a `compile_fail`
doctest beside a compiling one on each of `Authorization<D>` and `Condition<D>`,
and the live recheck and apply tests of both engines. Formats: none. No sealed
bytes, plan, state or evidence change.

<a id="dec-2798-15"></a>

**DEC-2798.15. The run-local principals are each adapter's own type, and the
authorization shell names no engine (#2798, route step 3).** DEC-2798.14 typed
the deployer's authorization and left the principals that stand in for it on
scratch as a two-engine union whose functions took the PostgreSQL context
directly. The principals never leave an adapter (only an adapter holds, builds
or consumes them), so they are not an associated type of the contract: each
adapter's prepared scratch holds its own engine's map, `Prepared.map` is
PostgreSQL's role map or SQL Server's principal map, and the union and its
mixed arms are gone by typing.

**What moved.** PostgreSQL's `generate`, `supplied`, `deployer`, `prepare`,
`enter` and `settle` are functions of its adapter (`postgres/principals.rs`),
with their statements, their order, their connection and their error texts
unchanged; `enter` still issues exactly `SET ROLE "<name>"` with embedded quotes
doubled, and nothing for a session that is already the deployer. SQL Server's
reproduction already ran through its own crate, so the arms `scope.rs` had for
it had no caller and are removed. The reason the engines reproduce a plan's
grants differently (PostgreSQL projects them and verifies against the
projection; SQL Server verifies against the target as read, then runs them as
the reproduced deployer) stays with each engine, on the adapter that does it. The
two cluster rule constants are the engines' own (`CLUSTER` in each contract),
and the last driver value left the rehearsal: the connection takes it from the
dialect where it is opened.

**Acceptance of the group.** `scope.rs`, `producer.rs`, `scratch.rs`,
`scratch/rehearse.rs`, `resolution.rs`, `transitions.rs` and `apply.rs` name no
engine in production code, and a scan of each says so, with planted-token cases.
The one carve-out is the default type parameter of the three public run types
in `producer.rs`.

Pinned by those scans, the cluster-domain test (now against the strings), the
authorization tests of DEC-2798.14, and the live scratch and apply tests of both
engines. Formats: none. No sealed bytes, plan, state or evidence change.

<a id="dec-2798-16"></a>

**DEC-2798.16. The target-less preview and the extension rehearsal are the
engine's operations; `dev` and the preview name no engine (#2798, route step 3).**
The preview's admission was already the contract's (`Support.preview`,
DEC-2798.5): `dev` asks it first and refuses an engine without a preview by name,
before anything is acquired. What remained was the preview's own lifecycle, which
hardcoded SQL Server in four places, and `dev`'s container start, which named the
driver. Both are now the dialect's.

**What moved.** The scratch server's first connection, the preview's scratch,
the acquisition on it and the externals runner are `ResolverEngine` functions
(`preview_connect`, `preview_scratch`, `preview_owner`, `preview_externals`),
SQL Server's bodies moved unchanged from `with_server` with their messages. What
is the same for any engine stays in `with_server`: the provenance, the race
against cancellation, the workload connection dropped before release, the
release and its cleanup verdict. `with_server` asks the admission itself, as its
first statement, as `produce_unsealed` and `with_session` do: it is `pub`, so a
caller that skipped `dev`'s check is refused by name before any connection and
cannot reach SQL Server's connect with another engine's string. An engine
without a preview answers each preview function with the same refusal, as an
explicit named error. `dev` starts the container for `D::DRIVER`.

The connected rehearsal's three extension helpers (what the scratch lacks of the
packages a plan installs, the schemas they are installed into, what each owns
after the plan ran) are `ResolverEngine` functions too. PostgreSQL delegates to
its own; an engine with no extensions answers an empty request with nothing to do
and a non-empty one with `{engine} does not support extension rehearsal`. The one
change from before: a non-empty request that reached SQL Server ran PostgreSQL's
SQL on a SQL Server connection and failed with an engine error; SQL Server's model
carries no extension payload, so nothing could ask, and the question is now
refused by name.

Pinned by `an_engine_without_a_preview_is_refused_before_a_connection_opens`
(the stand-in and PostgreSQL, zero requests), the extension helpers' answers,
scans of `dev.rs`, `preview.rs` and `rehearsal.rs` with planted-token cases, and
the live dev and rehearsal flows of both engines. Formats: none. No sealed bytes,
plan, state or evidence change.

<a id="dec-2950-16"></a>

**DEC-2950.16. The SQLite rehearsal runs the plan on an in-memory copy of the database's pages, and asks what the statements do not (#2950).** The engine half of the rehearsal, item 6 of the epic, second PR; the loop and the comparison stay the command line's `rehearse_in`, so a rehearsal cannot disagree with `plan` about what a difference is. `crates/pbps-sqlite/src/rehearsal.rs`, `Connection::copy_to_memory` in `pbps-db`, `crates/pbps-sqlite/src/drop_requirements.rs`.

- **The scratch is a copy of the pages** (the maintainer's choice among three). The model through the emitter cannot be built in `pbps-sqlite` (its scheduler is in the command-line crate) and loses what the reader reads around, triggers included, so a `DROP COLUMN` beside a trigger would pass and fail at apply. A replay of the stored text is exact but cannot be replayed for a file whose tables use an application collation or function or a virtual-table module (`no such collation sequence`, `no such function`, `no such module`), although the same file takes `ADD`, `RENAME` and `DROP COLUMN` on a connection that lacks them (measured). A page copy is exact for every file this tool can alter, and it holds the rows, so the engine reports `ADD CONSTRAINT CHECK`, `SET NOT NULL`, a unique index and a parent's drop with child rows itself (3.54.1: `constraint failed`, `UNIQUE constraint failed`, `FOREIGN KEY constraint failed`; atomic; a copy of 1.5M rows takes the check in 153 ms). Rows stay in the process that already holds the file open and are never written anywhere. Offline `plan`, which has no database, rehearses on the baseline through the emitter and owes nothing here.
- **The limit is 512 MiB, enforced twice, and the copy never hangs.** The size (`page_count * page_size`) is read first and a larger database is refused before a page is read. **The read and the copy are one snapshot**: the connection holds a read lock from before the size is read until the copy is done (a read transaction it opens and rolls back, or the caller's own), because the bound is counted in pages of the size read first and another connection's `VACUUM` to a larger page size in between would make the same pages many times the bytes; with the lock that `VACUUM` is busy (a test), a write-ahead file cannot change its page size at all, and a copy whose page size is not the one read is refused all the same. A connection answers `PRAGMA page_size` with the size it last read (measured), which is why the size is read after the lock is taken. The copy's own `max_page_count` is the limit in pages (measured: the backup stops with `database or disk is full` at one page past it), so a file that grew between the read and the copy is refused with a sentence that says so and the partial copy is dropped; after a successful copy the bound is lifted, so the plan's own statements are not held to it. The copy takes the source's page size by itself (512 to 65536 measured, and a mutation that sets it first changed no result), and its `max_page_count` counts those pages. Above the limit, and in each other refusal, the message names `--no-rehearse` and says the plan is then recorded as not rehearsed; there is no silent downgrade to a smaller rehearsal.
- **One snapshot, a writer in the middle, bounded retry.** All pages go in one backup step under the one read lock it takes, so a writer waits (delete mode) or commits after the snapshot (WAL) and the copy is never restarted. The library also restarts a copy made page by page when the source changes between steps, so a mutation to page-by-page copying changed no result and no test can tell the two apart; the single step is for the writer, who is not made to wait on a restart loop, and consistency is the library's either way. A test commits two counters in one transaction while the copies are made and every copy holds both equal. Another connection's uncommitted write is not in the copy (measured). A source that is busy, another connection's `EXCLUSIVE` lock or **this connection's own write transaction**, is retried every 10 ms for the wait and then fails with code 5: the library's own `run_to_completion` retries a busy source forever (measured: the first probe run never returned), so it is not used, and the size reads are retried the same way because a committing writer makes even `PRAGMA page_count` busy at this connection's zero wait. The sentence names the write transaction and the way out.
- **The source is not changed**, and a test pins it: its busy wait, `foreign_keys` and `legacy_alter_table`, no transaction left open, the file's bytes and the directory's listing, after a copy and after a refusal.
- **What the copy holds of the ledger** is what the file holds: the state rows, the lock row, the identifier. Nothing reads them: a rehearsal runs the plan's statements and never `record`, `lock` or `release`, and the copy is dropped when it ends. The lock row is a copy, and the sidecar is not copied, so a lock taken on the copy would not be the file's; a test shows the copy creates no file and that dropping it leaves the file's lock held.
- **The resolution pass** (`resolution`, run before the plan and again after it on the copy): each view is selected from (`SELECT * ... LIMIT 0`), each column default is evaluated (`SELECT (<default>)`), a write of each kind is compiled and not run for every table and view that has a trigger (`EXPLAIN INSERT`, `UPDATE` of every column, `DELETE`), and `PRAGMA foreign_key_check` is read table by table. SQLite accepts a view of a missing table or column, a default that calls an unknown function and a foreign key to a missing table at `CREATE` and refuses them at first use (measured); a view passes every statement of the plan that breaks it, passes `integrity_check` and `quick_check`, and is invisible to the reader, which never selects from a view (a failed `pragma_table_xinfo` of one can leave the schema cache unreliable, which a thrown-away copy does not mind). A foreign key to a non-key column is refused by `foreign_key_check` even on empty tables (`foreign key mismatch`). **What fails the same way before the plan ran is not the plan's fault**: a view that calls an application function the library lacks fails identically before and after, and is reported only when it fails in other words after, when it did not fail before, or, for foreign-key rows, in the rows added. Compared by kind, name and the engine's words; counts for rows. A failure of the check itself is a finding and not an error, because it is the thing asked. **Triggers**: the reader reads around them, and a trigger that names a dropped table passes every statement and fails the application's next write; `EXPLAIN` compiles the trigger's program with the statement (measured: `no such table: main.gone`) and writes nothing. A view that takes no insert without a trigger for it fails in the same words before and after, so it is nobody's finding. **Table by table**: a key the engine cannot check fails the whole pragma, so one answer for the database would hide a table the plan broke behind one the file already had. Two such keys in one table still read as one: the engine names the first.
- **The guarded drop's requirement** is `drop_requirements::check`: `SELECT count(*) FROM main."t" WHERE (<predicate>\n) IS NOT TRUE` for each recorded requirement, inside the apply's transaction, counted through the shared `check_count` (a missing, NULL or negative count never means zero). A NULL answer is a violation, as `IS NOT TRUE` makes it on the other engines. One statement is prepared, so a `;` in a predicate is refused by the library and writes nothing (a test drops nothing), and the newline before the closing parenthesis keeps a trailing `--` comment from swallowing it. The predicate is first held to the rule the declarations' expressions are held to (`lexis::is_one_expression`): a comment or quote left open would swallow `IS NOT TRUE` (`0) /*` counted no violation before this rule), and a parenthesis closed early would bind it to something else, so such a predicate is refused and nothing is counted. A predicate the engine cannot evaluate never permits the removal.
- **The spelling question (measured, not fixed).** After `RENAME COLUMN` the engine rewrites every text that named the column with the new name quoted (`CHECK ("c" <> '')`), so a bare rename read back differs from a declaration that says `c <> ''`, and the differ sees it (a test). A plan the differ makes never leaves that: it drops each check, index and view that names the column before the rename and writes it again, as declared, after it (a test pins the order and that the copy then converges), so no spelling difference is sealed and the command line's `classify` needs no SQLite arm for it. A difference left for other reasons would still be reported there.
- **Not a dependency.** The `backup` feature on the workspace's `rusqlite` adds no crate: `Cargo.lock` is unchanged, `cargo metadata --locked` passes, and `cargo tree` shows the feature on the same `rusqlite 0.43.0` and `libsqlite3-sys 0.40.0`. The advisories, licences, bans and sources of `deny.toml` cannot change with an unchanged lock.

Not done here, and left to the wiring: the statement loop and the comparison (`rehearse_in`), the course (rehearse by default with no entry), the record of a library scratch source and its format number (reserved by the maintainer before item 7), and the hook that calls `resolution` around the plan's statements.

Rejected:
- **The model through the emitter as the scratch.** See above.
- **A replay of the stored text.** See above.
- **`run_to_completion` for the copy.** It never returns on a busy source.
- **Counting a view that failed before the plan as the plan's.** A file that uses an application function would be refused by every plan.
- **Matching a finding from before the plan by the name it had then.** A plan that renames a table or a column leaves what already failed failing under the new name (measured: after `ALTER TABLE p RENAME TO p2`, `foreign_key_check` names `p2` for the same orphan rows), and by name alone it would read as new and refuse a plan that broke nothing. Each finding is keyed by what it is about, and one from before is looked for under the names the plan's own renames give (`Renamed::of`).
- **Comparing the engine's sentences.** A finding was the plan's when its words differed from the words before. The words quote names a plan may change (measured: `foreign key mismatch - "c" referencing "p"` becomes `referencing "p2"` after a rename of the parent) and are the engine's to reword, so no translation of them is complete. What failed before the plan and fails after it is not the plan's, whatever the two sentences say (#3016). The cost: a thing already broken that a plan breaks in another way is not charged to the plan; it did not work before either, and `Resolution::failing` of the resolution from before names everything that was already broken, as a note.
- **Reading a question that could not be asked before the plan as one that resolved.** A key check that fails counts no orphan row, and a view whose columns cannot be read has no update to compile; a plan that mends what stood in the way had what was there all along counted for the first time, and a valid plan was refused (three review findings of one shape, #3021). A question has three answers: the pass records `Unknown` for what it could not ask, `new_since` charges a plan only for what was asked before it, and `not_compared` names the rest as a note. The cost: a new break on something that could not be asked before the plan is a note and not a refusal.
- **A silent downgrade above the limit.** A rehearsal that says "converged" about a smaller thing than was asked is the failure this tool exists to prevent.

<a id="dec-3075-1"></a>

**DEC-3075.1. What PostgreSQL keeps on a partition for an ancestor's declared
object belongs to the partition, and binds nothing of its own (#3075; amends
DEC-1274.1 and DEC-614.2).**

**Context.** The closing check admits a record the seal does not hold only
where a change of the plan owns it, and ownership is proved from the
declarations (DEC-614.2). A partition declares none of the copies the engine
keeps on it: its indexes, keys, foreign keys and row triggers copied from its
parent, and its inherited checks. So a resolved plan that attached a partition
under such a parent was refused at apply, while the same plan with no resolver
applied.

Measured on 16.15 and 18.6, alike on both, with an expression index on the
parent so that the resolver settles each plan; "before" is the base commit:

| Plan | Without the resolver | Resolved, before | Resolved, after |
|---|---|---|---|
| attach: bare table, own index taken, own expression index, keys and foreign keys, a referenced parent, a copy's name already held on the target | applies | refused at apply | applies |
| create a partition | applies | refused at apply | applies |
| add a parent's index, or its unique constraint and foreign key | applies | refused at apply | applies |
| drop a parent's index | applies | the closing read fails | applies |
| detach, or drop, a partition | applies | refused at planning | applies |
| add a parent's index whose copy takes a name another copy has | applies | refused at apply | refused at apply |

**Decision.** In PostgreSQL's ownership classification, a record on a declared
partition belongs to that partition's table surface when the engine shows it
stands there for an ancestor's declared object:

- an index, a key, a foreign key or a trigger with the dependency `P` on a
  declared object and `S` on the partition, whether the engine built it or
  took one the table had. Which one it takes is read, never predicted;
- a check the partition inherits (`coninhcount` above zero) under the name of
  one an ancestor declares and the partition does not;
- on a referencing table, the copy of a declared foreign key that stands for one
  partition of the referenced table: an internal dependency on that key, and
  `confrelid` naming the partition.

Their internal and metadata rows follow by the existing rules. No model rule
changes: the copies are then in the inventories of the transitions that touch
the partition, are rereadable or vanishable as its other records are, and a
change of the parent's carries them as references through the dependency that
ties each to the object it copies.

A record the engine keeps as a copy (`P`) is sealed without bindings. Its
expression is its original's, which the original's record holds. Its name is the
engine's to choose, or the one the table's own object had, so a binding kept
under it was looked for under another name: measured, an attach whose copy's
name an unmanaged relation held on the target alone failed its closing read.

Nothing nobody declared is credited: an index with no `P`, a copy of an
undeclared index, and a copy on a table that is no declared partition stay
unqualified. Live on 16 and 18, an index made on the attached table is refused,
before apply by the drift check and during it by the read-back; a statistics
object made there during apply fails the closing read. The closing rule's own
refusal of an unowned record is pinned by the unit tests.

A resolved plan sealed by an earlier build, over a standing copy that binds
something, is refused at its opening check, since the copy no longer carries
bindings: plan it again. No format number moves (DEC-2412.3).

**Open.** A parent's new index whose copy takes the name another of its copies
has on a partition. The engine named the two the other way round on scratch, so
the new copy's dependency and inheritance rows arrive under names no transition
lists, on a partition no change of the plan touches. Refused as before.

Pinned by `partition_copy_tests.rs` (pbps-pg),
`an_attached_tables_copies_are_the_attachs_and_an_unrelated_index_is_not`, and
on 16 and 18 by `support/resolved_attach3075.rs`.

*Amended by [DEC-3079.1](#dec-3079-1): a copy of an index, exclusion, unique
constraint or primary key the plan adds is the plan's on whatever partition it
is and under whatever name, which covers the case under "Open".*

<a id="dec-2950-20"></a>

**DEC-2950.20. A connected SQLite plan is rehearsed in process by default, and the plan records it as its own kind of rehearsal (#2950).** The wiring that DEC-2950.16 left: the course, the hook around the plan's statements, and the record.

- **On by default, with the switches the other engines have.** `plan --db` on a SQLite file copies the database's pages into memory, runs the plan's statements on the copy and compares the result with the declarations, with no resolver entry to select. `--no-rehearse` and an environment's `rehearse: false` turn it off and the plan is sealed as not rehearsed. The other engines rehearse only when a resolver entry is selected, because their scratch is a server someone has to provide; a SQLite scratch costs the user nothing, so asking for it would only leave plans unrehearsed.
- **The session decides the course and runs it.** `PlanSession::rehearsal_course` and `rehearse_connected` default to what the server engines did, moved and not changed: the course from the selected entry, the run on its scratch, the scratch released before the plan goes on. SQLite's session answers both itself. `plan --db` holds no branch on the engine.
- **Refused as on the other engines**: a statement the copy refuses (`rehearsal.statement`), a result that differs from the declarations (`rehearsal.structural`), and an object that resolved before the plan and does not after it (`rehearsal.resolution`). An object already broken before the plan, and one that could not be asked before it, are notes.
- **The record is `Rehearsal::InProcess`**: the library that ran it, and the spelling differences that are the engine's normalization. It is not a `Converged` record with empty fields: that record's entry, image, layout and authorization are what `apply` and `explain` read to say what the scratch was, and an in-process copy has none of them. A record with the library missing is incomplete and the plan is refused.
- **The plan's fingerprint moves and its number does not** (DEC-2412.3). The number DEC-2950.16 expected to be reserved is not taken. `explain` reports it as `converged (in-process scratch)` through the fields its report already has, so nothing under `schemas/` changes.
- **`--resolve-with` and `resolve_with:` are refused on SQLite by name**, also with the rehearsal off: there is no resolver to select, and accepting the flag would say one was used.

Rejected:
- **Rehearsing only when asked.** The plan most likely to break a file, a rename beside a view or a trigger, is the one whose author does not expect to need a rehearsal.
- **A resolver entry of a new kind for the in-process copy.** It would make the user declare and name something that has no settings, to get what is safe to do always.
- **Reusing `Converged` with a scratch kind of "in-process".** Every reader of that record would have to learn that its entry and image may be absent.

<a id="dec-2987-1"></a>

**DEC-2987.1. A kept surface of a plan that moves names is unaffected when the dependencies the engine recorded prove it; everything unproven stays a question.**

DEC-1515.1 answers per plan: one change a name lookup could reach sends every surface the plan does not rebuild to the resolver. It said that narrowing by dependency needs the engine's own reasoning, and that holds for a guess from the text. This entry narrows from what the engine recorded when it created each surface, with the maintainer's agreement on #2987, and only where measurements on PostgreSQL 16 and 18 showed the record to be complete. With no facts every answer is DEC-1515.1's.

A kept surface is `Unaffected` when all of these hold, and `Resolve` otherwise:

- **The plan is of a class the facts describe.** A partition change, a type rebuild, a package arriving, a computed column, a schema's visibility and a relation whose name the engine chooses keep the plan-level answer. The last is an unnamed key's index, an identity column's sequence and a sequence declared without a name: the engine's first choice is not the name it takes when that one is held, so no name can be matched.
- **No recorded edge points at an object the plan touches, a column of one, or a descendant of one.** Edges are read from every object the surface owns (a view's rewrite rule and its output columns, a default, a constraint, an index, a routine), and a descendant is a table that inherits from, is a partition of, or is typed as the touched object.
- **No arriving name is the name of anything the surface has an edge on, nor one the engine's own catalog holds.** A dropped object cannot change a binding it is not the target of; an arriving one can, by being found earlier on the path, and a function can be called in column notation, so a column's name counts.
- **The surface's text mentions no arriving relation or type name.** Three forms bind at creation and record nothing (a cast of an empty array, a type in a JSON `RETURNING` clause, a name read from a string at run time); the first two are words in the text. The scanner is the one the no-resolver path finds its rebuild candidates with.

**Granularity is the relation.** A `MERGE` target records an edge on the table and none on the columns it assigns, and a row-type reference reads every column, so a column change touches its table.

**A body the engine did not bind at creation is unaffected, and reported apart.** A string-bodied or procedural routine has no creation-time binding to move, which is the question the assessment asks. What it finds when it runs is the resolver's documented observation limit, and the assessment's answer carries the reason (`Unparsed`) so a report can count it separately from a proof. Its header (its parameter and return types and its parameter defaults) is bound at creation whatever the body's language, so the facts carry the header's edges and every test applies to them as to a parsed surface's; only the body is left out.

**Absent, empty and unreadable are three answers.** A surface the facts do not cover and one whose read failed stay `Resolve`; a parsed surface with no edges is a fact. An arriving name the catalog was not asked about is not a clear one.

**One classification of changes.** What moves names, what is touched, what arrives and what is excluded are decided in one exhaustive match, so a new kind of change cannot be given one answer and not the others.

Rejected:
- **Narrowing by column.** It is sound for a view's ordinary reads and wrong for the forms above, and telling them apart is parsing SQL.
- **Dropping the text test and trusting the edges alone.** The two forms it catches were measured to rebind with no edge.
- **Sending unparsed bodies to the resolver.** The resolver re-creates a surface and compares what it bound; an unbound body gives it nothing to compare, so the run would cost a scratch and prove nothing.

<a id="dec-2987-2"></a>

**DEC-2987.2. PostgreSQL supplies the facts from one read of its catalog, asked only when a resolver is selected and the plan has a surface they could prove; a failed read costs the narrowing and nothing else.**

DEC-2987.1 decides from facts no engine supplied. This entry is the first engine.

**The differ says what to read.** `needed_facts` runs the classification the assessment runs and returns the kept surfaces that are neither rebuilt nor already answered, and the names that arrive. A plan that moves no name, or is of a class the facts do not describe, returns nothing and no query is sent. The read is of the surfaces asked for, so its cost follows the plan and not the database, except the ancestor ties, which are read whole (a few milliseconds beside twenty thousand relations, measured).

**One snapshot, an empty search path, every catalog name qualified.** The reads share one read-only repeatable-read transaction that is always rolled back, so the edges, the ancestor ties and the name checks describe one moment.

**An edge is read from every object the surface owns.** A view's rewrite rule and its own row (for its output columns), a default's or generated column's expression, a check, an index, a trigger, a routine. A default's edge on its own column, a view's rule on its own view, a routine's on its own language and any surface's on its own schema are how the engine ties an object to its parts, and are left out.

**An edge the facts cannot name makes the whole surface unreadable.** A reference into a temporary schema, into a `pg_` schema other than the engine's own catalog, to a system column, to an operator class, collation, access method or cast that is not the engine's own, to a text-search object, or to anything the read did not expect. The engine's own catalog is left out only because every arriving name is checked against it. A surface the catalog does not hold, or holds twice, is unreadable too, and so is a materialized view until it is measured.

**A routine is parsed when the engine kept its body as a tree.** Otherwise its edges are its header's (argument and result types, parameter defaults), which is what DEC-2987.1 checks for an unparsed body.

**A relation or type brings its array type.** PostgreSQL names it `_` and the name, clipped to the name limit, and takes another name when that one is held. The first choice arrives with the object: it is asked about like any arriving name, and the plan is narrowed only when the catalog shows it free. A rename takes the array type with it (measured), so the renamed name's array type arrives too. An index or a key on a partitioned table, or on a partition, has one copy per partition under a name the engine chooses, made and dropped with it; nothing in the plan names those, so such a change keeps the plan-level answer. A sequence and an index have no array type (measured) and bring none. Two arrivals of one plan that want the same first choice (two long names clipped alike, or an object declared under another's array type name) keep the plan-level answer: one of them takes a name the catalog cannot be asked about, because neither exists yet.

**A failed read is not a failed plan.** The statement is sent on the plan's own connection before its planning transaction. If it fails (a role that cannot read a catalog, a timeout), `plan` prints one note, keeps the plan-level answer of DEC-1515.1 and goes on. Other engines supply no facts and are unchanged.

**The merge gate is a differential test on the engine.** For each case it builds a database, reads the facts, assesses, applies the change, then re-creates every kept surface and compares what it bound (its deparsed text under an empty search path, its column types and its recorded dependencies by identity) with what it bound before. No surface answered unaffected by dependency may differ. It runs on the lowest and highest supported PostgreSQL.

Rejected:
- **Reading every surface's edges once per plan.** Simpler, and the cost would follow the database's size on every plan, including the ones no fact could narrow.
- **Refusing the plan when the read fails.** The facts only ever remove questions; a plan without them is the plan every user had before.
- **Deriving the array type's name in the differ.** The clipping rule and the name are the engine's, so the dialect answers.

<a id="dec-2987-3"></a>

**DEC-2987.3. Engine-named relations are narrowed by reading the catalog for existing ones and predicting the first-choice name for arriving ones; any held or colliding prediction keeps the plan-level answer.**

DEC-2987.2 left relations whose names the engine chooses (an unnamed primary key's backing index, an identity column's sequence, an unnamed owned sequence) at the plan-level answer. Because a real database may already have given an existing one a suffixed name, and an arriving one takes a fallback name whenever its first choice is taken, the differ cannot assume the first choice blindly.

- **An existing engine-named relation is read from the catalog, never guessed.** When a plan drops or alters one, or moves its table across schemas, `needed_facts` names it by its declared owner (`PrimaryKey(table)` or `ColumnSequence(column)`). PostgreSQL reads the backing index name from `pg_constraint.conindid` joined to `pg_class`, and the owned sequence from `pg_depend` (`deptype IN ('a', 'i')`) joined to `pg_class` (`relkind = 'S'`), in the same read-only snapshot as the other facts. Zero rows or more than one row is unreadable and keeps the plan-level answer. When a table moves across schemas, its engine-named relations' actual names are both touched in the old schema and checked as arriving names (including against `pg_catalog`) in the destination schema.
- **An arriving engine-named relation is predicted by the dialect and must be free.** The dialect supplies the first-choice name (`unnamed_primary_key_name`, `identity_sequence_name`, `owned_sequence_name`). That prediction joins the plan's arriving names and is checked free in its schema before the plan runs (`pg_class` and `pg_type` for a sequence; `pg_class` and `pg_constraint` for a constraint-backed index; `pg_type` for an array type). If the catalog reports any candidate held, unreadable, or absent, narrowing is refused for the whole plan.
- **One collision rule covers every predicted name.** Two arrivals of one plan that want the same predicted name (two long names clipped alike, or an engine-named relation and an array type), a predicted name also claimed by an explicit relation or type arrival, a constraint-backed prediction also claimed by an arriving constraint, or a predicted name landed on by an existing engine-named relation moved into the schema all force the engine onto a fallback name that the pre-plan catalog cannot report. One mechanism excludes narrowing for all of them.
- **Sequences and indexes bring no array type.** Only relations with a row type and user types bring an array type (measured on PostgreSQL 16 and 18); an arriving sequence or unnamed primary key adds no array-type candidate.
- **Any implicit relation beyond unnamed primary keys and identity columns stays excluded.** The dialect's `implicit_relation_names` are compared, by name, with the names this mechanism predicts, so a future engine-named kind fails closed until it is wired in. Measured on PostgreSQL 16 and 18: a constraint of another table in the schema takes a key index's first choice; renaming the index renames the constraint and the reverse, so the two names cannot part; a move to another schema keeps a suffixed name.

Rejected:
- **Predicting the engine's fallback suffix loop.** Which arrival takes the first choice and which takes the suffix depends on statement order and existing catalog collisions; duplicating the engine's retry loop in the differ would be order-dependent and fragile.
- **Assuming the first-choice name for existing relations.** A table whose first-choice primary key or sequence name was taken when it was created carries a suffixed catalog name, and a table rename leaves its owned sequence's name behind; guessing the un-suffixed name would miss readers of the real relation.
- **Keeping separate collision checks for array types and engine-named relations.** Both fail for the same reason (two arrivals competing for one unallocated slot), and two checks would miss cross-kind collisions such as an array type and an unnamed primary key wanting the same name.

<a id="dec-2987-4"></a>

**DEC-2987.4. The plan's report gives the three reasons a surface is unaffected apart, and says in one line when a routine's body was not checked.**

DEC-2987.1 made the assessment record why a surface is unaffected. Until now the report summed the three reasons into one count and worded the result as "this plan moves no name", which is false for a plan that moved names and was answered from the catalog.

- **`resolver_assessment` carries two counts beside `unaffected`.** `proven_by_dependency` is a part of the total, and a consumer that reads only `unaffected` reads what it read before. `body_not_checked` is every kept routine whose body the engine did not bind at creation, whatever the answer to its header: a header that stays a question, or that the resolver answers, leaves the body as unchecked as a proven one does. The count comes from the engine's dependency facts, so it is zero where none were read, and a plan that moves no name counts none because it moves nothing such a body could find. The envelope schema's fingerprint moves and no number is taken (DEC-2412.3).
- **The sentence follows what happened.** With no proof by dependency it stays "this plan moves no name a kept binding could reach". With one it says that the dependencies the engine recorded show no kept binding reads what the plan moves, and how many surfaces were proven so.
- **An unchecked body is said where the approver reads, whether or not a resolver ran.** One line, `Not checked:`, with the number of kept routines whose body the engine does not bind at creation. A resolver compares creation-time bindings, so its run does not check those bodies either, and its presence must not read as if it had.
- **It is a line, not a finding.** Nearly every PostgreSQL project has procedural routines; a warning on every plan that moves a name would be noise that teaches the reader to skip warnings. The limit is the engine's and is stated in SPEC §9.3.2.

Rejected:
- **Three top-level counts that replace `unaffected`.** Every reader would have to sum them to get the number the report already had.
- **Listing the routines by name.** The count tells the reader the limit applies; the names are every procedural routine the plan keeps, on every plan, which is the project's own inventory.

<a id="dec-2987-5"></a>

**DEC-2987.5. A connected plan leaves out a candidate rebuild the engine's recorded dependencies prove unnecessary.**

ADR-0013 rebuilds an unchanged module whenever its text mentions a name the plan makes arrive (DECISIONS 422). The mention is all an offline plan has. A connected plan can ask what the module bound when it was created (DEC-2987.1), and a mention that bound nothing an arrival can move, such as an output column or a local variable named like an arriving routine, is then a rebuild for nothing: a view dropped and created again, with its grants and whatever depends on it, for a binding that cannot change.

- **The proof is DEC-2987.1's, unchanged.** A candidate is left out only when the assessment answers it unaffected *by dependency* for the plan made without its rebuild. The differential live test that gates that rule gates this use of it.
- **A routine whose body the engine did not bind stays a candidate.** It is unaffected as a creation-time question, but nothing was recorded for its body, so the mention is still the only signal. So does a module the facts do not cover, every candidate of a plan of a class the facts do not describe, and every candidate when the read fails, which is one note and never an error.
- **Proven against the plan that is sealed.** The facts are read for a plan. The candidates are first proven against the plan with none of them rebuilt, then the plan is made again with the proven ones left out and they are proven against that; one that no longer holds gets its rebuild back. The set only shrinks, so this ends, usually after two reads.
- **With or without a resolver selected.** DEC-1515.1's second case seals the ordinary plan. Narrowing only where no resolver is selected would make selecting one produce a plan with more rebuilds for the same change.
- **Only the dialect's candidates are narrowed.** A rebuild the engine's own dependencies force around a recreated module (DEC-314.1), or an enum rebuild asks for, rests on something other than a name and is made whatever was proven.
- **The exemption travels as a hint** (`Hints::rebinding_proven`), beside the other connected facts, so every plan derived later in the same run keeps it, and an offline plan has none.

Rejected:
- **Dropping the text scan where facts exist.** The scan also covers the forms that bind and leave no dependency row; the proof already keeps a module whose text mentions an arriving relation or type.
- **Proving against the ordinary plan.** There the candidates are already rebuilt, so the assessment has no question to answer about them.

<a id="dec-3079-1"></a>

**DEC-3079.1. What the engine keeps for an index or constraint the plan adds is
the plan's at the closing check, under whatever name the engine gave it (#3079;
amends DEC-1274.1, DEC-3075.1 and DEC-1671.3).**

**Context.** PostgreSQL names a partition's copy from what holds names there when
it makes it. The scratch makes a partition's copies in another order than the
target did, and does not hold what only the target does, so the copy of a
parent's new index, exclusion, unique constraint or primary key can get on
scratch the name that a standing copy, or an undeclared relation, has on the
target. A standing partition's records ride on the parent's change as references
(DEC-1274.1), which covers every name either capture used. The new copy's rows
arrive under names neither used, on a partition no change of the plan names, and
apply refused the plan as it refuses another session's object.

Measured on 16.15 and 18.6, alike on both but for the exclusion, which 16 does
not take on a partitioned table:

- a copy of an index has a `P` dependency on the parent's index, an `S`
  dependency on its partition and a `pg_inherits` row to the parent's index;
  its `pg_index.indrelid` is the partition;
- a copy of an exclusion, a unique constraint or a primary key is a constraint
  and its index, each with its own `P` on the parent's constraint or index; the
  copied index also depends internally on the copied constraint, as a deferrable
  constraint's trigger does;
- an index made on a partition by itself depends on its table and columns only:
  no `P`, `S` or `pg_inherits`;
- a standing copy that is renamed keeps its `P` on the standing parent object.

| Resolved plan on a standing partitioned parent, a new copy's name taken | Before | After |
|---|---|---|
| add an index | refused at apply | applies |
| add an exclusion (18) | refused at apply | applies |
| add a unique constraint | refused at apply | applies |
| add a primary key, named or left to the engine | refused at apply | applies |
| add an index, with an index made during apply on a partition | refused | refused |
| add an index or a key, with a standing copy renamed during apply | refused | refused |

**Decision.** At the closing check a record the seal does not hold is also the
plan's where the adapter proves it is of an engine copy of what the plan adds,
and a declared table is proved to own it, which DEC-3075.1 does for a copy by its
`P` and `S`. PostgreSQL proves it from the catalog the plan left
(`resolver::additions`). What the plan adds to a table is one of four things:

- an index or an exclusion: the records the declarations give its surface;
- a unique constraint or a primary key, whose records are the table's: the
  constraint of its name among them;
- a primary key the declarations leave unnamed: the table's constraint with an
  index of its own that no declared unique constraint names. The engine chose its
  name, so none is guessed.

The `P` rows on those name the copies, and an internal dependency on a copy names
its parts, as a copied key's index. The records admitted are those and the ones
named by them, as attributes, `pg_index`, dependency and inheritance rows are.
One level of `P` suffices, since a partitioned table pbps holds has no
partitioned partition (DEC-1170.1). No name the engine chose is read and no
choice of its is predicted. SQL Server has no such copies. Nothing sealed
changes, and no format number moves (DEC-2412.3).

This replaces DEC-1671.3's counting of an adopting partition's tree as the
addition's. An own the addition adopts is a copy of it, so this admits what
arrives for it, and its records ride on the parent's change as any standing
partition's do. A resolved plan an earlier build sealed with that counting is
refused at admission: plan it again.

**Rejected.**
- **Counting every standing partition's tree as the addition's.** Sealing and
  admission see the plan's changes, which name no standing partition, so each
  would have to be recorded on the change. It also admits any new record such a
  partition owns, a standing copy renamed during apply among them.
- **Listing the copies in the sealed transitions.** Their names are the engine's.
- **Taking an unnamed key to be `<table>_pkey`.** It is not where something else
  holds that name.

**Follow-ups,** outside this decision: a deferrable exclusion added to a standing
partitioned parent is refused at apply for its own constraint trigger (#3126),
and planning fails when a flat table gains an exclusion, a unique constraint and
a column (#3127).

Pinned by `resolver/additions/tests.rs` (pbps-pg),
`an_engine_copy_the_adapter_proves_is_the_plans_only_where_a_table_owns_it`, and
on 16 and 18 by `support/resolved_parent_add3079.rs` and
`support/resolved_adds1671.rs`.

<a id="dec-3127-1"></a>

**DEC-3127.1. An exclusion constraint is one index surface to every reader: the
transitions inventory it, and the trigger a deferrable one is rechecked by goes
with it (#3127; amends DEC-1274.1).**

**Context.** PostgreSQL's ownership classification gives an exclusion's
constraint and index to an index surface of the constraint's name. Two readers
did not follow it. The transitions took an index surface as declared only where
the table declares an *index* of that name, so an added exclusion's own
transition was empty on both sides. Its records then rode on another surface of
the table as references, and the projection refuses an empty transition. It
went unnoticed where the exclusion's transition was itself the first of its
table, which then carried those references. And a constraint's internal trigger
was owned only where the constraint was the table's, as a foreign key's are, so
the trigger of a deferrable exclusion was nobody's.

Measured on 16.15 and 18.6, alike on both, on an ordinary table, with the
resolver settling each plan; "before" is the base commit:

| Resolved plan | Before | After |
|---|---|---|
| add an exclusion, and nothing else on its table | applies | applies |
| add an exclusion, and beside it a column, a unique constraint, a check, another exclusion or an index sorting before it | fails to plan | applies |
| add a deferrable exclusion | refused at apply | applies |
| replace a deferrable exclusion | fails to plan | applies |
| drop a deferrable exclusion | the closing read fails | applies |

**Decision.**

- A transition's index surface is declared where the table declares an index or
  an exclusion constraint of that name.
- An internal trigger of a constraint belongs to the surface that owns the
  constraint: the table's, or an exclusion's index surface. The trigger is the
  one the constraint identifies, tied to it by an internal dependency.

Nothing else is credited: a trigger with another kind of edge to the
constraint, one another constraint identifies and one of an undeclared
constraint stay unqualified. A plan an earlier build sealed keeps the ownership
it sealed for each record it holds, so one that drops a deferrable exclusion
still fails its closing read: plan it again. No format number moves
(DEC-2412.3). The trigger rule names no kind of table, so a partitioned
parent's deferrable exclusion gets its owner the same way; #3126 measures and
pins that shape.

**Rejected.**
- **Letting an empty transition through.** It is how the projection learns that
  an inventory was left out.
- **Giving the trigger to the table surface.** An added exclusion changes no
  table surface, and a record would then be owned apart from the constraint it
  goes with.

Pinned by `an_added_exclusion_beside_a_table_change_keeps_its_own_inventory`
(pbps-cli), `an_exclusions_constraint_trigger_belongs_to_its_index_surface`
(pbps-pg), and on 16 and 18 by `support/resolved_flat_excl3127.rs`.

<a id="dec-3154-1"></a>

**DEC-3154.1. An exclusion constraint that holds an expression is an index
surface: the resolver requires, seals and rebuilds it as it does an index
(#3154).**

**Context.** An exclusion's constraint and backing index belong to an index
surface of the constraint's name (DEC-3127.1), and the assessment gave that
index a verdict. What asked for the surfaces read the table's indexes only, so
the verdict was never read.

Measured on 16.15 and 18.6, alike on both, with `app.f(id)` declared in an
exclusion's key or predicate and in a control index; "before" is the base
commit:

| Resolved plan | The index | The exclusion before |
|---|---|---|
| add `app.f(integer)` beside the declared `app.f(numeric)` | rebuilt, binds the new routine | applies, verifies clean and replans empty, still bound to `app.f(numeric)` |
| the same, rebuilding an index of that table or editing the exclusion's storage parameters | rebuilt | refused after the last statement: its bindings changed |
| drop the `app.f(integer)` it binds | rebuilt | refused at plan: the constraint depends on it and is kept |
| add it while only the target holds `app.f(integer)` | refused at plan | planned, and refused after the last statement |
| rename the table, no routine moving | replaced around the rename | applies, the constraint standing |

**Decision.**

- A table's index surfaces are every index and every exclusion constraint that
  holds an expression key or a predicate the engine binds. One reader of the
  model answers it, and the required surfaces, their coverage and the texts a
  name could reach ask it. The sealed evidence's check requires the surface of
  an exclusion a plan adds, as it does an added index's.
- A rebinding replaces the object under the name: each half is the change of
  whichever its side declares there, so an exclusion's is the drop and add the
  differ states for a replacement (DEC-2448.3), with the same risk classes. It
  needs no retirement record, because the declaration keeps the name.
- A half the differ already states is not stated again: an index or an
  exclusion is dropped once and added once under its table and name. Whole
  changes do not compare equal where the differ spells a dropped exclusion
  after the plan's column renames, or records a rehearsal on an added index or
  exclusion (DEC-1671.1), and the differ's is the one kept. Measured on 16.15
  and 18.6, partitioned exclusions on 18.6 only: a column renamed under an
  exclusion's key beside a change of its definition dropped it twice, the
  second drop after the add, and the apply was rolled back; a parent's
  replaced index or exclusion that takes a partition's own was added twice and
  rejected. The base commit applied both exclusion shapes and rejected the
  index one.
- A rebuild stays on one table, by recorded UID, never by name alone: where a
  name passes from one table to another, a check's, an index's or an
  exclusion's old object goes by its own table's changes, and a table that
  held no object of that name gets the addition and no teardown. Paired by
  spelling, a plan that dropped a table and renamed another onto its name was
  refused on 18.6: as an unsupported cycle for an index or a check on the base
  commit, and for the exclusion too once its expression was bound.
- The same holds for every question the rebuild path asks of a step and a
  surface: whether the step is about this table is answered by UID, never by
  the spelling alone. A step's table is read through the plan's names where the
  step came from: the ordinary plan's at its position, a teardown's opening
  names, a restoration's final ones (DEC-1498.1). `same_table` is false only
  where both UIDs are recorded and differ. `names_object` adds that a step is
  about a surface's object under its opening or its final name only on that
  table, and under the opening name alone where either UID is unknown. It
  decides what a step invalidates, what proves a surface recreated, what is
  already stated, which teardown a rebuild replaces and what a step releases.
  Two kept entries under one name are one question: a dropped table's does not
  answer for the survivor that takes its name. By spelling, measured on 18.6:
  another table's dropped exclusion proved a surviving index recreated, so the
  resolver did not run and the index kept the old routine through apply, verify
  and replan; the same happened to a survivor's check under a dropped table's
  name; and two tables' drops of an exclusion or a check, spelled alike, were
  stated once, so apply found the name taken.
- A rebuild's restoration on a partitioned parent is refused where the same plan
  detaches one of that parent's partitions, to be made in two, and this rule
  passes one beside an attach or a drop: measured on 16.15 and 18.6 (exclusions
  and generated columns on 18.6 only) for an index, exclusion, check and
  generated column, beside a detach the detached copy kept the old binding and
  apply was rolled back, while beside an attach or a drop the plan applied and
  every table bound the new routine.
- A table rename changes what each expression surface of the table binds, so
  it now replaces such an exclusion, as it does an expression index or a check,
  and needs the same approval. The drop runs ahead of the rename under the name
  the table opens with (DEC-1498.1). A drop of an exclusion is otherwise the
  table's change, and no table of that name closes the plan, so the transition
  under it holds the records of the constraint it drops.
- The evidence keeps its shape and no format number moves (DEC-2412.3). A
  resolved plan an earlier build sealed that adds such an exclusion lacks its
  surface and is refused at admission: plan it again. One that only leaves such
  an exclusion standing is still admitted as sealed, with no verdict for it, so
  it too wants planning again. Both measured on 16.15 and 18.6. Admission
  requires the desired observation of each surface a change adds, since an
  earlier build can have named it for the removal alone, as where an index gives
  way to an exclusion of its name, but not a removal's current one, which can be
  recorded under the opening name while the removal is spelled at the final one,
  as where a renamed column's default changes and binds what it did (measured on
  16.15 and 18.6).

This reads the constraint's expressions. Its operator is no part of the
surface: the model names it by symbol and schema (DEC-2448.3), so no search path
picks it.

**Rejected.**
- **Relying on the closing read.** It refused the plans above that also change
  something on the exclusion's table, which then cannot be applied at all, and
  passed the one that changes nothing there, with the wrong binding.
- **A surface kind of its own.** Ownership, transitions and the engine's
  dependency facts already read an exclusion as an index surface; a second kind
  would repeat each of them.

Pinned by `an_exclusion_that_holds_an_expression_is_a_kept_surface`,
`a_rebound_exclusion_is_replaced_between_what_it_lets_go_of_and_what_it_binds`
and `an_exclusions_halves_release_and_provide_its_index_surface` (pbps-diff),
`an_added_exclusion_with_an_expression_requires_its_index_resolution`,
`binding_indexes_count_an_exclusion_that_holds_an_expression`,
`an_addition_is_not_admitted_on_the_observation_of_what_it_replaces` and
`a_removal_spelled_at_the_final_name_is_admitted_with_its_opening_name_observed`
(pbps-model),
`an_exclusions_expression_requires_and_seals_its_binding_verdict` and
`an_exclusion_dropped_ahead_of_its_tables_rename_holds_what_it_drops`
(pbps-cli), and on 16 and 18 by `support/resolved_excl_binding3154.rs`. The
single statement of each half is pinned by
`an_exclusion_over_a_renamed_column_is_dropped_once_when_it_is_rebound` and
`a_rebuilt_addition_that_carries_a_rehearsal_record_is_stated_once`
(pbps-diff), and on the engines by
`a_resolved_exclusion_over_a_renamed_column_is_replaced_once` and
`a_resolved_parent_replacement_that_takes_a_partitions_own_adds_it_once`.
The refusal beside a detach is pinned by
`a_parents_rebinding_beside_a_detach_is_refused`,
`a_parents_rebinding_beside_an_attach_or_a_drop_is_planned`,
`a_rebinding_on_a_parent_with_no_membership_change_is_planned`,
`a_detached_partitions_own_rebinding_is_planned` and
`a_rebound_step_is_refused_under_a_renamed_parent_beside_a_detach_only`
(pbps-diff), and on 18 and 16 by
`a_resolved_rebinding_beside_a_detach_is_refused_on_postgres_18`,
`a_resolved_rebinding_beside_a_detach_is_refused_on_postgres_16`,
`a_resolved_rebinding_beside_an_attach_or_a_drop_applies_on_postgres_18` and
`a_resolved_rebinding_beside_an_attach_or_a_drop_applies_on_postgres_16`.
The table identity is pinned by
`a_dropped_tables_object_is_not_torn_down_on_the_table_that_takes_its_name`,
`a_dropped_tables_binding_does_not_rebuild_the_survivors_own_check` and
`a_name_that_moves_between_kept_tables_is_dropped_and_added_once`
(pbps-diff), and on the engines by
`a_resolved_name_taken_by_another_table_is_added_there_and_not_torn_down`.
The general question is pinned by
`a_teardown_spelled_as_another_tables_drop_is_still_stated`,
`a_rebuild_removes_only_its_own_tables_drop_under_its_name`,
`a_column_retyped_on_the_table_that_took_the_name_rebuilds_nothing`,
`another_tables_drop_does_not_show_a_survivor_recreated`,
`a_dropped_tables_surface_does_not_answer_for_the_survivors`,
`a_retype_is_ordered_after_a_teardown_only_on_the_inputs_own_table` and
`a_reused_name_releases_each_tables_own_bindings` (pbps-diff), and on 16 and 18
by `a_resolved_index_is_rebound_though_another_tables_drop_is_spelled_like_it`,
`a_resolved_rebinding_drops_both_tables_exclusions_spelled_alike` and
`a_resolved_check_is_rebound_when_it_takes_a_dropped_tables_name`.

<a id="dec-3154-2"></a>

**DEC-3154.2. A surface torn down off a module its new binding no longer names
is put back after that module is dropped, where the rest of the order allows
(#3154, #3205).**

**Context.** The evidence ordered a surface's teardown before the removal of
what it was bound to, and its creation after what it binds next. Nothing
ordered the creation after the removal of the routine it had let go of. With one
such surface the order given happened to hold; with two, one was created again
while the routine still stood, its text bound that routine again, and the drop
was refused. Measured on 16.15 and 18.6: two expression indexes, or an index
and an exclusion, on a dropped overload.

**Decision.**

- For each surface whose opening binding names a module the plan removes and
  whose closing binding does not, every step that creates the surface runs after
  that removal. The two bindings are the sealed verdicts of the same surface,
  paired across a rename by recorded identity.
- A surface rewritten in place takes no such edge: one step lets the old module
  go and binds anew, and the drop must follow it.
- The edge is a preference (`Schedule::prefer`'s kind, DEC-2389.4): where it
  would close a cycle, the order without it stands. A plan whose text change
  also states a partition's own default twice creates it once ahead of a
  release that the drop waits for. Measured: that plan applies where the new
  text pins another routine, and an unconditional edge refused it as a cycle.

**Not covered.** A surface the plan creates for the first time has no opening
binding, so it takes no edge: a new expression index naming the routine's name,
planned beside the drop, can still be created ahead of it and the rehearsal
refuses the drop, as on the base commit. A generated column rewritten in place
off a dropped routine is refused the same way on 18.6; 16.15 has no in-place
rewrite and refuses the plan for that.

**Rejected.**
- **An unconditional edge.** It refused the partitioned default above, which
  applies without it.
- **Ordering by the declared text.** The model does not parse expressions, so it
  cannot tell a call that pins a routine from one that would bind the departing
  one.

Pinned by `every_surface_off_a_departing_routine_is_put_back_after_it_is_dropped`
and `a_surface_rewritten_in_place_is_not_put_after_the_drop` (pbps-diff), and on
16 and 18 by
`a_resolved_exclusion_is_rebound_as_an_index_is_when_its_routine_changes` and
`a_resolved_routine_drop_applies_under_a_partitioned_tables_defaults`.

<a id="dec-3165-1"></a>

**DEC-3165.1. The SQLite rehearsal refuses a plan whose statements rewrite a managed view or trigger that the plan does not write (#3165).** SQLite's renames, and for a double-quoted string its column renames and drops, rewrite stored text, and apply's read-back refuses a managed module that moved and that no change names, so such a plan can never apply. Apply compares its own read of the target with its read-back, so the rehearsal compares the target as this plan read it with the scratch after the statements, and refuses the plan as `rehearsal.structural`. "Before" is not the plan's base, which holds the declared text wherever the ledger recorded one: measured, a plan that applies would be refused for a view declared with a closing `;`, with spaces round it or with a final line ending (`a_view_declared_with_a_terminator_and_a_closing_line_ending_applies_and_verifies_clean`). No transaction covers that read and the scratch copy, so a view or trigger that another session changes between them is refused as well, with the remedy to run `plan` again: while the change stands apply would have refused the plan too, and once it is undone the next `plan` succeeds. `crates/pbps-cli/src/engine/plan_session/sqlite.rs`.

Rejected:
- **Matching the spelling-difference lines.** They compare the declared text with the stored one, so they are empty when that comparison fails and can name a difference that was there before the plan.
- **Dropping the view and creating it again around the rename.** Measured: SQLite accepts a view that names a column that is gone, and every rename that reaches a view would ask for `--allow destructive`.
- **A second read of the scratch before the statements.** Its two states come from one copy, so another session's write never shows as a difference, but it is a cost on every plan that leaves a view or trigger alone, and five review rounds went on narrowing it. The plan already holds the value.

<a id="dec-3406-5"></a>

**DEC-3406.5. A resolver name, entry field or rule identifier that only an
earlier development build accepted gets the refusal any unknown one gets
(#3406).** pbps is unreleased, so no configuration or plan written by an
earlier development build exists outside the test suites. Until the first
release a reader reads the current format and refuses anything else by the
name it does not know (#3406). Three refusals existed only to tell such a
user what had replaced a name:

- **The measured profiles' names** (`linux-amd64-v1`, `linux-dedicated-v1`,
  `linux-dedicated-pg16-v1`, #1636). A selection naming one that no entry
  declares is an unknown resolver (`ConfigError::UnknownResolver`), which
  names it and lists the declared ones. A resolver configured under one of
  those names is still selected. `RemovedResolverProfile` and the list of
  removed names are gone.
- **An entry's `profile` field** (#1636) and **its `baseline` field** (the
  externals file's name before #2007). Each is an unknown field: the parse
  error names the key, its position and the fields the entry takes.
  `kind: supplied`, the measured profiles' kind, is an unknown kind the same
  way. `RemovedResolverProfileField`, `RenamedResolverBaseline` and the loose
  second read that found the entry carrying the field (`entry_carrying`) are
  gone.
- **Retired rule identifiers.** Both readers already refuse evidence sealed
  under any identifier but the current one, by name, with the remedy
  (`EvidenceError::Rule`, DEC-2012.1); nothing in production changes. What goes
  is the test-only record of every identifier the rule has had
  (`RULE_HISTORY`) and `refuse_history`, which checked each entry against the
  one before it, including #2047's declared revised fact. That part guarded
  the history only. The part that guards the current rule stays:
  `the_compared_facts_move_with_the_rule_identifier` compares the facts a
  matching pair is compared on with the record of the current identifier
  (`PINNED_RULE`), checks that `REPORTED_RULE` is that identifier and that the
  record names no fact twice, and fails naming what to change when the set
  moves. A bump replaces the record.

None of them reads as absent. The fields were never dropped: the entry types
refuse unknown fields, and without that the field would be ignored and the
entry read as having no externals file. A name no entry declares is an
error, never "no resolver selected".

**Rejected.**
- **Keep the named refusals until the release.** Their only reader is a user
  of an earlier development build, and the ordinary refusal already names the
  key or the name.
- **Keep the history as a record.** A retired identifier is refused like any
  other unknown one, so the history protects no reader, and the DEC entries
  and git keep what each identifier compared.

**Pinned by** `a_measured_profile_name_or_field_is_refused_as_unknown` and
`an_entry_naming_baseline_is_refused_as_an_unknown_field` (`pbps-config`),
and in `pbps-pg` and `pbps-mssql` by
`evidence_sealed_under_another_qualification_rule_is_refused_by_name` and
`the_compared_facts_move_with_the_rule_identifier`.

<a id="dec-3437-1"></a>

**DEC-3437.1. A resolver's scratch is compared with its target by major version
only, and what a stock container cannot match is named, not compared
(#3437).** The maintainer's decision of 2026-12-10, so that a local container
can serve a managed or OS-packaged server.

The rules required equality on facts such a server never shares with a stock
image: the patch level or cumulative update, the glibc or ICU version under
the default collation, the provider's preload list, the host platform. A
least-privileged deployer was refused as well, for not being able to read the
preload settings. The comparisons came from the measured design DEC-1636.1
removed, whose aim was to prove two executables equivalent. The operator
vouches for that now (DEC-1672.1).

**What is compared.**
- **The major**: `server_version_num / 10000`, and the first component of
  `ProductVersion`. The fact is `server_major` or `product_major`, so
  `explain` says what was compared. A different major is refused before
  anything else is read. The measured majors (PostgreSQL 16 to 18, SQL Server
  17) and the refusal of SQL Server's hosted families stay.
- **Everything a container can be configured to match**, which changes what a
  statement means: encoding, collation and locale names, the locale provider,
  ICU rules, extensions, the remaining settings and visibility on PostgreSQL;
  the server and database collations, compatibility level, containment, ANSI
  options, session settings and visibility on SQL Server.
- The domain code vet's check before its first compile follows the major too.

**What is named as a limitation of the evidence.**

| Limitation | When it is recorded |
|---|---|
| `build:server_version` | the build strings differ (DEC-1672.1) |
| `not-compared:preload` | on every comparison: a login outside `pg_read_all_settings` cannot read three of the four preload settings, so whether they differ is unknown |
| `collation:default:actual-version` | the two versions are not known to be equal: different, reported on one side, or unreadable |
| `build:product_version` | version, level, update level or update reference are not known to be equal |
| `host_platform` | the platforms are not known to be the same |

**The actual collation version is optional in every read.** A server may
revoke EXECUTE on `pg_collation_actual_version` or
`pg_database_collation_actual_version` from PUBLIC, and the engine then refuses
every statement naming one, a branch never taken and a statement over no rows
included (measured on 16 and 18). The scope read asks for the version in a
statement of its own and records a failure as unknown. Its caller says whether
a transaction is open: inside one the statement runs under a savepoint, outside
one the server would only refuse the savepoint. The versions are joined to
their collations by identifier, and a user collation's key quotes both parts,
since `"a.b".c` and `a."b.c"` share a dotted name and a sealed inventory with a
repeated key is refused. The capture asks `has_function_privilege` first and records
a version it may not ask for as unreadable, never as the NULL of a provider
without one. For such a login a provider upgrade between plan and apply is not
seen by this field; the recorded version is still compared.

**The preload settings are not replayed either.** They leave the authorization
context with the compared list, which moves it to `pg-auth-v3`. A role default
naming a library the scratch lacks would stop the run's own login from logging
in (measured on 16 and 18), so replaying it would refuse the setups this
decision accepts.

**The identifiers move** to `pg-reported-scope-v3` and
`mssql-reported-scope-v3` (DEC-2012.1). Where an earlier entry names a v2 rule
as the one a reader accepts, it is the v3 rule now. Evidence sealed under v2,
or under `pg-auth-v2`, is refused. The evidence version does not move: facts
and limitations are maps, so no shape changed.

**Accepted risks.**
- A preloaded hook that changes name binding on the target and not on the
  scratch is visible only as the limitation.
- A statement one host platform takes and the other refuses fails in the
  rehearsal or at apply.

**Why not the alternatives.**
- **Keep the old fact names with a major-only meaning.** `explain` would show
  `server_version_num` matching across two numbers that differ.
- **Keep the preload settings in the context through a list of their own.**
  The scratch login would then fail to start on the very setups to be
  accepted.

**Pinned by** `versions_are_compared_by_major_alone`,
`the_preload_settings_are_named_and_not_compared`,
`a_different_actual_collation_version_is_a_named_limitation`,
`an_encoding_or_locale_name_still_refuses_across_a_patch_release`,
`a_login_that_may_not_ask_a_provider_is_not_sent_its_function`,
`two_collations_that_share_a_dotted_name_have_two_keys` and, live,
`a_collation_version_the_login_may_not_ask_for_is_unknown_and_nothing_else_is`,
`two_collations_that_share_a_dotted_name_keep_their_own_versions` and
`an_unframed_read_sends_no_statement_the_server_refuses` (`pbps-pg`);
`a_different_build_of_one_major_is_a_named_limitation`,
`another_or_unreadable_host_platform_is_a_named_limitation` and
`another_or_unmeasured_major_is_refused_before_anything_else_is_compared`
(`pbps-mssql`); `the_vet_goes_on_across_a_patch_release_and_stops_across_a_major`
and, live,
`resolver_accepts_a_scratch_without_the_targets_preloaded_libraries`,
`resolver_plans_for_a_deployer_whose_preload_default_names_a_library_the_scratch_lacks`
and `resolver_plans_for_a_deployer_who_may_not_ask_the_collation_version`
(`pbps-cli`).

<a id="dec-3222-1"></a>

**DEC-3222.1. A surface created beside the drop of an overload of a routine
its closing binding names is created after that drop, whether or not it stood
before; a generated column rebound in place across that drop is left to the
rehearsal (#3222).**

**Context.** DEC-3154.2 put a torn-down surface back after the drop of a module
its opening binding named. A surface the plan creates for the first time has no
opening binding, so it took no edge: a new expression index over `app.f(id)`,
planned beside the drop of `app.f(integer)` and the declared `app.f(numeric)`,
could be created first, bind `app.f(integer)`, and the rehearsal refused the
drop. Measured on 16.15 and 18.6 (`leavenew-index`).

**Decision.**

- For each surface the resolver observed, every step that creates it, or
  rewrites it in place, runs after every step that removes an overload of a
  routine its closing binding names: a routine of the same name that the same
  call could bind instead. That is one in the same schema with another
  signature, or one in another schema where both schemas are on the
  surface's write path, which an unqualified call searches. The #3222 shape
  is `app.f(integer)` dropped and `app.f(numeric)` bound. The cross-schema
  shape, measured on 18.7, has `app, util` on the path and two indexes on
  `f(id)` moving from `app.f(integer)` to `util.f(integer)`: rebuilt after
  the drop they bind `util.f`, and rebuilt before it they bind `app.f` again
  and the drop is refused. The closing binding is the sealed verdict of the
  surface under the name the plan leaves it.
- The write path is the dialect's (`name_reaches`). PostgreSQL's is the
  configured one that the capture scope falls back to (`configured_path`):
  the object's own schema, then the extras. A measured effective path can
  only leave some of them out, so this can only add edges. Every other engine
  reaches its own schema only.
- The edges are built from each closing binding and the steps that create its
  surface, on the table that holds it at the end: a surface the base does not
  hold is already named by its final address, and a new table that takes a
  renamed one's name holds new surfaces. Only an opening address is carried
  forward to the name the plan leaves it, to pair the surface's opening binding
  with its closing one for the exemption below. Carrying a new
  surface's address forward would name the renamed table's surface instead,
  which has no binding, and draw no edge.
- The overload the closing binding names may be one the plan does not manage.
  A managed one is a managed input of the binding; an unmanaged one is only a
  binding target. Each departing routine is looked up under the identity the
  resolver observed it under, and a closing target of that name, other than
  that identity, is an overload of it when a name bound to a target of its
  class could bind a routine instead (`may_bind_instead`). On PostgreSQL that
  is a routine or a type: `t(x)` casts to a type `t` until a routine `t` fits
  it, the candidate relationship capture's scope derives
  (`capture::assess::rivals`), shared rather than copied. Every other engine
  answers for the target's own class. So a surface rebuilt off a managed
  `app.f(integer)` onto an unmanaged `app.f(numeric)` still goes after the
  drop, and so does a new index whose `app.mood(v)` the closing read bound
  to the type `app.mood`: measured on 18.7, created while `app.mood(integer)`
  stands it binds that routine and the drop is refused; created after the
  drop it casts to the type.
- **Edges are conservative.** Where it is unsure whether a call still binds
  a routine, the graph orders as if it might: an extra edge only orders, and
  the rehearsal answers what remains.
- So a routine the plan makes again under its own id, such as in a PostgreSQL
  module edit, departs as a dropped one does. Its definition is never parsed,
  and the rebuilt routine may stop taking the calls it took. Measured on
  16.15 and 18.6: `app.f(integer, integer DEFAULT 0)` rebuilt without its
  default, beside the declared `app.f(numeric)`. Two indexes on `app.f(id)`
  restored before the drop bind the old routine again, and the drop is
  refused; restored after it, they bind `app.f(numeric)`. A rebuild that
  keeps its arity and defaults also orders a creation bound to another
  overload after its drop, since the graph cannot tell the two rebuilds
  apart. A view's rebuild, or the drop of a routine with another name, takes
  no edge.
- The one exemption is a step that lets go of the dropped routine: a rewrite
  whose opening binding names that routine. It either releases the surface,
  and then the binding edges already put it before the drop, or rewrites it in
  place, whose part effect for the surface is `Rewritten`: a generated
  column's new expression, a partition's own default from one expression to
  another, and a module edited in place on an engine that does not rebuild
  modules (SQL Server). Its one statement lets the old binding go and binds
  anew, so it must not be put after the drop. The released steps it exempts
  are exactly those the binding edges put before that drop, so no pair of
  steps is ordered both ways and the guess cannot close a cycle.
- Every other rewrite is put after the drop, as a creation is: one whose
  opening text bound no routine, such as a partition's own default from `0`
  to `app.f(2)`, a generated column from `id + 1` to `app.f(id)`, or the
  installation of a new table's generated column over its placeholder
  (DEC-1503.5). Run before the drop, its new text could bind the routine about
  to go. The graph asks the effect and the opening binding, not a list of
  change kinds.
- The departing routines are collected once per plan, keyed by their name, so
  the edges are bounded by the pairs that match, not by drops times creations.
- A surface torn down off a routine the plan drops, which its opening binding
  names and its closing binding does not, is put back after that drop too, as
  DEC-3154.2 put it. Its text reached the routine, whatever the configured
  path says. The same exemption applies, so a rewrite in place is not put
  after the drop.
- The edge stays a preference (DEC-2389.4), for the reason DEC-3154.2 gives.
- A generated column rebound in place, by one `alter_column_expression` that
  keeps its text, across the drop of a routine its opening binding names, is
  not refused at planning. The binding edges put the rewrite before the drop,
  and the rehearsal answers for the order. Measured on 18.6 (`leave-gen`):
  where the unchanged text binds the routine again, the one `SET EXPRESSION`
  cannot run on either side of the drop. Before it, the drop is refused while
  the column depends on the routine; after it, the column still depends on
  it. The rehearsal then reports the refused `DROP FUNCTION`. On 16 the
  connected run's `generation_support` check refuses the same plan for the
  missing `SET EXPRESSION`, as before.
- The issue asked for that case to be refused at planning, naming the column
  and the routine. That does not hold for the rewrite: a refusal there cannot
  be made sound without touching the target.
  - The opening binding is the one captured when the column was written, so
    it is historical (DEC-612.2). It does not say what the unchanged text
    binds now. An overload added since then makes the same text bind
    elsewhere. #3222 review round 6's case: `app.f(id)` on an integer column
    was captured onto `app.f(numeric)`, and `app.f(integer)` was added
    later, outside this plan. The unchanged text now binds `app.f(integer)`,
    so the rewrite, then the drop of `app.f(numeric)`, applies.
  - Telling the two apart needs a bind on the target with the departing
    routine present, which planning does not do (as for #3375). The
    rehearsal on the scratch does run it, and a wrong refusal of a valid plan
    is worse than a refusal by the rehearsal, which still refuses the plan
    that fails.
- The issue's Case 1, a new surface beside the drop, keeps its edge: it has
  no opening binding, and its closing binding is the sealed verdict of the
  surface the plan makes.
- Two rules of the binding edges let the rehearsal pass where an order
  exists:
  - **The opening binding's edge does not put a generated column's rewrite
    in place before the rename of a column it reads.** That edge puts the
    step that lets go of a surface before every step that changes an input
    its opening binding names. A column's rename counts, since a rebuilt
    surface is torn down before it. But PostgreSQL keeps a generated
    column's dependency on a column across the column's rename, by its
    attribute number, so the one `SET EXPRESSION` need not run first. It
    binds the names in force when it runs, and the closing binding's edges
    order those. Measured on 18.7: renaming the integer `id` to `old_id` and
    the numeric `amount` to `id`, then `SET EXPRESSION AS (app.f(id))`, then
    dropping `app.f(integer)` applies and binds `app.f(numeric)`; run before
    the renames, the rewrite binds the old `id` and the drop is refused.
    `alter_column_expression` exists only on PostgreSQL 17 and later.
  - **A column is matched by its recorded UID wherever the step and the
    binding both record one**, not by its spelling. The column renamed onto
    `id` is another column than the one the opening binding read as `id`.
    Matched by spelling, a retype of it took the opening edge after the
    rewrite and closed a cycle with the closing edge that puts it before.
    Where either side records no UID, such as a column the plan adds, the
    spelling on the step's table still answers.
- The other orders the edges give, as measured:
  - on 17.12 and 18.7, `app.f(id)` on an integer column bound
    `app.f(numeric)`: creating `app.f(integer)`, then
    `SET EXPRESSION AS (app.f(id))`, then dropping `app.f(numeric)` applies
    and binds `app.f(integer)`;
  - on 18.7, `f(g(id))` over `app.f(integer)` and `app.g(numeric)` returning
    integer: creating `app.g(integer)` returning numeric, then the same
    `SET EXPRESSION`, then dropping `app.f(integer)` applies;
  - on 18.7, `app.f(id)` bound `app.f(numeric)` because
    `app.f(integer, integer)` takes two arguments: rebuilding that routine
    with a default on its second argument, then the `SET EXPRESSION`, then
    dropping `app.f(numeric)` applies and binds the rebuilt routine.

  In each, the rewrite run first leaves the drop refused.
- A rewrite that changes its text, such as `app.f(id)` to the pull's
  `app.f((id)::numeric)`, runs before the drop, binds the routine that stays,
  and applies (measured on 18.6).

**Two rules, two indexes.** The graph answers two questions about the removed
modules, and each keeps its own index (#3222 review round 10). The opening
binding's rule (DEC-3154.2) asks by exact identity and covers every kind of
module: a removed view, routine or named module that the opening binding names
and the closing one does not puts the surface's restoration after that drop.
The overload rule above asks by name and covers routines only, subject to the
write path, the class rivalry and the exclusion of the exact target. One index
for both lost the first rule's edge for a departing view. The overload search
groups a surface's calls by name and schema, and by target class for an
unmanaged target, with the exact targets of the group kept to hold the
exclusion, and scans each bucket of departures once per group: the work
follows the groups and the departures, not the number of overloads called. It
reads only the bindings the engine resolved by name (`Dialect::resolved_by_name`,
the predicate capture uses): a function call's recorded result type is no call
of a routine of its name. It is skipped when no routine departs, as when a plan
rebuilds a view and drops none (#3222 review round 11).

**Rejected.**
- **A second edge for new surfaces only, beside DEC-3154.2's.** It would leave a
  surface rebuilt for another reason, whose opening binding did not name the
  module, exposed in the same way, and keep two rules for one hazard.
- **Every module drop the closing binding does not name** (the first version of
  this rule). It put in-place rewrites after the drop they must precede, such
  as a partition default rewritten from one expression to another, which the
  engine then refuses. Its guesses from unrelated drops, such as a view
  rebuild's, could close a cycle whose settling discards the needed edge. And
  it drew drops times creations edges on every connected plan.
- **Exempting every in-place rewrite** (the second version). It asked only
  whether the step's effect was `Rewritten`, so a rewrite from text that never
  bound the routine took no edge either way and could run before the drop,
  binding the routine about to go. And a step that releases the surface while
  making it anew would have taken both the binding edge and the guess.
- **Refusing every in-place rewrite whose binding leaves a dropped module.** It
  would refuse the text-changing rewrite above, which applies.
- **Refusing an unchanged text at planning when the plan changes none of the
  inputs its bindings carry** (the sixth version, `RebindAcrossDrop`). The
  opening binding it relied on is historical, so it refused the valid plan of
  #3222 review round 6, where an overload added before the plan already
  takes the call. Each earlier version narrowed the same refusal: unchanged
  text over any plan (the third), then beside a routine of the departing
  name only (the fourth), then by a list of the inputs that could move the
  binding (the fifth). Each review round found another input: an added
  overload (round 3), a routine under an inner call's name and one in
  another schema on the write path (round 4), a rebuilt routine whose
  callable arity changes and a rename of a read column (round 5). The
  rehearsal answers all of them.
- **Carrying every observation's address forward** (the third version). A new
  surface on a table name another table takes over was looked up under the
  renamed table's address, found no closing binding there, and took no edge.
- **Matching an overload by schema and name** (the fourth version). An
  unqualified call reaches routines of its name in every schema on the write
  path, so a rebuild from `app.f(integer)` onto `util.f(integer)` took no
  edge and was recreated before the drop. Its opening binding was not asked
  either, so the edge DEC-3154.2 drew for that rebuild was lost.
- **Taking every rename of a read column for an invalidation of the
  rewrite's opening binding** (the fifth version). The plan above met a cycle
  of binding edges and was refused at scheduling: the rewrite was put before
  the rename, though only after it does the text bind the routine that
  stays.
- **Leaving out a routine rebuilt under its own id** (up to the seventh
  version). It took the rebuild for no removal, so the indexes of #3222
  review round 7, whose rebuilt routine lost a default, lost DEC-3154.2's
  edge and were restored before the drop.
- **Asking only the managed inputs for the overload** (the third version). An
  overload the plan does not manage is no managed input, so a rebuild onto it
  took no edge, as it did under DEC-3154.2's opening-binding rule.
- **Rebuilding the column, or emitting the scratch's pinned text.** A rebuild
  moves the column, takes its dependents with it and makes the plan destructive.
  The pinned text needs the sealed verdict to carry engine-spelled text, which
  it does not.

**Not covered.** The column could be rebound through the generation
placeholder (DEC-1503.1): `SET EXPRESSION AS (NULL::<type>)` before the drop,
then the declared text after it. Measured on 18.6, that applies and binds the
routine that stays. But it rewrites a stored column twice under an exclusive
lock, it fails on a `NOT NULL` generated column, and a check or index over the
column sees the NULLs in between. Left to a feature issue.

Pinned by
`a_new_surface_is_put_after_the_drop_of_a_routine_its_binding_does_not_name`,
`a_new_surface_bound_to_the_dropped_routine_or_beside_no_drop_takes_no_edge`,
`every_surface_off_a_departing_routine_is_put_back_after_it_is_dropped`,
`a_surface_rewritten_in_place_is_not_put_after_the_drop`,
`a_surface_rewritten_in_place_by_any_step_is_not_put_after_the_drop`,
`a_rewrite_from_text_that_never_bound_the_routine_is_put_after_its_drop`,
`a_step_letting_go_of_the_routine_is_never_also_put_after_its_drop`,
`only_a_removed_overload_of_the_bound_routine_puts_a_creation_after_its_drop`,
`routine_drops_beside_unrelated_creations_take_no_edges`,
`a_generated_column_rebound_in_place_across_its_routines_drop_is_left_to_the_rehearsal`,
`a_rebinding_in_place_beside_no_drop_or_still_bound_to_the_routine_takes_no_guess`,
`a_rebinding_in_place_runs_before_every_drop_its_opening_binding_names`,
`a_rebinding_in_place_beside_an_added_overload_is_planned_after_its_creation`,
`a_new_surface_on_a_table_name_taken_over_is_put_after_the_drop` and
`a_rebuild_onto_an_unmanaged_overload_is_put_after_the_drop`,
`creations_bound_across_write_path_schemas_are_put_after_the_drop`,
`a_rebinding_in_place_across_write_path_schemas_runs_before_the_drop` and
`a_rebinding_in_place_beside_an_added_inner_call_is_left_to_the_edges`,
`a_rebinding_in_place_beside_a_rebuilt_overload_is_left_to_the_edges`,
`a_rebinding_in_place_beside_a_renamed_read_column_is_left_to_the_edges` and
`a_new_cast_of_a_type_named_as_a_departing_routine_is_put_after_its_drop`,
`a_view_rebuilt_off_a_departing_view_is_put_back_after_its_drop` and
`the_search_for_dropped_overloads_does_not_grow_with_the_overloads_called`
(pbps-diff),
`a_name_reaches_its_own_schema_and_the_write_path` and
`a_type_and_a_routine_of_one_name_may_bind_instead_of_each_other` (pbps-pg),
and on 16 and 18 by `support/resolved_new_after_drop3222.rs`. No live test pins the
cross-schema shape: the CLI configures no write-path extras for the resolver
(`resolution.rs`), so a project cannot put `util` on `app`'s path, and a
pulled call is qualified. Nor does one pin the rename shape: the declared path cannot rename
`amount` onto the name `id` frees in the same plan, since a column declared
under `id` again leaves the intent `id` to `old_id` matching no disappeared
column (`UnusedIntent`).

<a id="dec-3515-1"></a>

**DEC-3515.1. The target capture reads every collation the scratch reaches,
whoever made it, and one the target lacks is refused by name (#3515).**

**Context.** A collation's logical identity has three parts: schema, name and
the encoding it is for. The capture retained on the target what scratch reaches
and the engine owns, and recognised that by a two-part name, so it retained no
collation at all. The target therefore read a collation only when something on
it already used one. A resolved plan that newly referred to another, say a
`CHECK` naming `"POSIX"`, sealed a closing manifest whose new record bound an
object the manifest did not hold, and failed as "evidence omits a required
prerequisite ... a bug in pbps". Measured on 16 and 18 with `"POSIX"`,
`ucs_basic` and `"en-x-icu"`, in a `CHECK`, an index predicate and a view.

**Decision.** `capture::scope` retains every `pg_collation` record the first
scratch capture reaches (`required_of_target`), with the engine's own objects.
pbps creates no collation, so each one is the engine's, an extension's or the
externals file's, and the target has to hold it before the plan runs. The rule
is by catalog class, not by surface kind, so it covers any declaration that
reaches one. A collation the target lacks fails the opening capture naming it;
one the externals file made and the target lacks is refused earlier by the
externals comparison (DEC-1673.1), as before.

**Rejected.**

- **Making collations candidate sets too.** `derived` reads two-part names, so
  it adds none, and reading three there would compare each same-named
  `pg_catalog` collation's properties between target and scratch, its recorded
  version among them. That version follows the host's ICU or C library, which a
  stock container cannot be made to match (DEC-3437.1), so plans against such a
  server would be newly refused. It also would not answer this: a collation the
  engine chose for an operator's input is no name lookup.
- **Dropping the encoding from the identity.** Two collations of one name can
  differ only in it, and sealed plans hold the identity.

**Not covered.** A same-named collation that only the target holds, earlier on
a surface's path than the one scratch bound, is not refused when planning.
Measured with `pg_catalog.mine` beside a declared `app.mine` written bare: the
plan succeeds, apply's closing check refuses it and rolls back, and planning
again gives the same plan. It takes a superuser's collation in `pg_catalog`, or
one in a write-path extra, of a name a declaration leaves unqualified.

Pinned by `every_collation_scratch_reaches_is_required_of_the_target`
(pbps-pg) and on 16 and 18 by `support/resolved_collation3515.rs`.

<a id="dec-3206-1"></a>

**DEC-3206.1. A surface the plan creates or rebuilds that binds routines is a
question for a selected resolver: the plan is resolved, so the stray-routine
refusal applies at planning (#3206).**

**Context.** The assessment's questions were the surfaces the target holds and
the plan keeps (DEC-1515.1), and a rebuilt one was an answer, not a question.
A surface the plan brings, or builds again, was no question at all, so a plan
whose only binding surfaces were such ones had none to send to a selected
resolver. It was planned `ordinary`, although the new object binds against the
target's routines when it is created.

Measured on 16.15 and 18.6, alike on both, with a resolver selected and the
target holding `app.f(integer)` beside the declared `app.f(numeric)`; each plan
changes nothing but the one surface, and "before" is the base commit:

| Plan | Before | After |
|---|---|---|
| add an expression index over `app.f(id)` | `ordinary`; applies, verifies clean, binds `app.f(integer)` | refused at plan with the externals message, naming `app.f(pg_catalog.int4)` |
| add an exclusion with an expression key, or a predicate | the same | the same |
| change a standing expression index (drop and add) | the same | the same |
| add a CHECK, or a column default, or a view that calls it | the same | the same |
| add the index beside another change that is a question | refused at plan | refused at plan |
| any of them with no stray overload | `ordinary`, binds `app.f(numeric)` (measured for the index and the exclusion key) | `resolved`, applies and verifies clean, binds `app.f(numeric)` |
| add the CHECK under `--staged`, without the stray overload | accepted | refused: the plan needs the resolver |
| a plain index | `ordinary` | `ordinary` |

**Decision.** The maintainer chose the general rule (2026-12-12), not an
expression index alone:

- With a resolver selected, any surface of the desired schema that the plan
  creates (no base surface becomes it) or rebuilds (a kept surface the plan
  recreates) joins the assessment's questions with `Answer::Rebuild`: the plan
  builds it from its declaration, and what that declaration binds is read
  against the target. A plan with such a question is resolved
  (`Assessment::requires_resolution` holds for every answer but `Unaffected`).
  One list, `Classified::added`, from the pass that finds the kept surfaces;
  there is no rule per kind.
- A surface is what `surfaces` lists: an index or an exclusion that holds an
  expression key or a predicate the engine binds (DEC-3154.1), a CHECK, a
  column default (a literal one too) or generated expression, and a module.
  A plain index, an exclusion over columns, a column with no default and a
  drop are no surface, so a plan made of those stays `ordinary`.
- It does not depend on the plan moving a name, and no fact the engine
  recorded describes an object that does not exist yet, so nothing narrows it.
- The existing refusal does the rest: a resolved plan whose new or rebuilt
  surface could bind a routine the externals file does not list is refused at
  planning. `resolution::named` lists every surface asked, not only the kept
  ones the engine must settle.
- **`Managed::from_schema` lists no exclusion names.** It does not matter
  here: an exclusion's captured bindings are found by its constraint name
  through the index surface (`capture/ownership.rs`), not through `Managed`,
  and the plans above are refused with it. The list only decides whether an
  object an externals file creates holds a managed name. Measured on 16 and
  18: an unmanaged index already holding the name an added index or exclusion
  would take is refused first, as drift of the target, alike for an index, an
  exclusion key and an exclusion predicate, so the missing names change no
  outcome.
- **DEC-2354's fallback follows the same rule** (maintainer, 2026-12-13). A
  CHECK or DEFAULT whose retention across a label rename cannot be proved is
  dropped and added, or altered, so it is a surface the plan builds again:
  with a resolver selected the plan is resolved. It then needs a target
  environment with a fingerprint key (a bare `--db` target is refused), a
  scratch it can reach, and externals for the target routines the expression
  calls. DEC-2354.1's and DEC-2354.4's "an unavailable resolver keeps the
  ordinary plan" holds only offline or with no resolver selected. A proved
  retention builds nothing and stays `ordinary`. Exempting the fallback was
  the alternative: it binds against the target like any rebuild, so it would
  have left the same leak.
- **The message without a resolver is unchanged.** With none selected, an
  arriving overload rebuilds neither an expression index nor an exclusion
  (as #3206 measured it), and the refusal text still offers ADR-0013's
  conservative rebuild. That is a separate decision.

**Consequence.** A project with a resolver selected now runs it for a plan
that only adds a CHECK, a default or a module, which it did not before, on
PostgreSQL and SQL Server alike. That is the cost of the rule, and DEC-1515.1's
coarse choice already accepts it: a wide question costs a run the project
opted into by selecting one. Every gate on a resolver-backed plan now reaches
these plans too:

- `--staged` is refused for one, as for any plan that needs the resolver. No
  index that was built concurrently loses that: an index with an expression
  key or a filter is never built so (DEC-1169.2), and a plain one is no
  surface.
- A plan that also creates, drops or updates an extension is refused with the
  remedy to plan the extension alone first (DEC-2447.6).
- The report's `rebuilt` count includes the surfaces the plan creates.
  `need: not_needed` now means the plan creates and recreates none.

**Rejected.**
- **Index surfaces alone.** The same defect was measured for a check, a
  default and a view, and for a rebuilt index. A rule per kind would leave
  three of them open and need a fourth entry for the next kind.
- **Mark the plan resolved in the CLI when it creates a surface.** The
  assessment is where a plan's questions are decided, and the CLI reads one
  answer from it.

**Pinned by** `a_surface_the_plan_creates_or_rebuilds_asks_the_resolver`
(`pbps-diff`), and live on 16 and 18
`a_surface_the_plan_creates_beside_a_target_only_routine_is_refused_at_plan`,
`a_surface_the_plan_creates_with_no_stray_routine_is_resolved_and_applies`
and `a_plan_that_creates_no_surface_that_binds_stays_ordinary`.

<a id="dec-3206-2"></a>

**DEC-3206.2. A rebuilt default's release and restoration are its whole edit.**

Where the evidence says a default's bindings move, the resolver plan releases
the old value and puts the new one back. A step the ordinary plan holds for
that default which neither half states leaves the plan, for a column's default
and a partition's own alike. A column's in-place edit was already split into
those two steps; a partition's `SetPartitionDefault` was not, so it stayed
ahead of the pair and the saved plan set the new value twice, the second time
from a value the first had replaced. A plan resolved for any reason could hold
that. DEC-3206.1 made every plan that edits a default one.

An edit whose bindings stand gets no pair and stays one step.

**Rejected.** Splitting every in-place partition edit, as a column's is. It
also changes the plans no rebuild touches, and nothing orders their halves.

**Pinned by** `an_edit_split_into_release_and_restore_leaves_the_plan` and
`an_edit_the_resolved_order_does_not_split_stays_a_single_step`
(`pbps-diff`), and live by
`resolver_publishes_in_place_default_edits_without_dropping_their_function`.

<a id="dec-3206-3"></a>

**DEC-3206.3. The assessment asks the differ whether a module is restated
(#3206).**

**Context.** DEC-3206.1 counts every surface the plan creates or rebuilds.
Whether a module's declaration changed was a second comparison, of kind and
definition only. A view whose `schemabinding:`, `indexes:` or `clustered:`
alone changed is restated by the differ and was `Unaffected` to the
assessment, so a selected resolver did not run. The base of #3206 answers it
the same way. Only SQL Server has these options.

**Decision.** The assessment uses `module_delta`'s comparison
(`module_delta_by`). There is no second one.

**Pinned by** `a_module_restated_for_an_option_alone_asks_the_resolver`
(`pbps-diff`), and on SQL Server by
`rehearsal_mssql_resolves_a_schemabinding_only_edit_on_a_server_scratch`.

<a id="dec-3206-4"></a>

**DEC-3206.4. A partition's own default follows its parent's column through a
rename (#3206).**

**Context.** A partition declares no column, so no identity is recorded for its
own default. A rename of the parent's column left the override unmatched.
Measured on 16 with a resolver selected, on a rename that rewrites nothing:
beside a routine only the target holds, planning was refused for a surface the
plan does not create; beside a declared overload the call prefers, the override
was not rebuilt and `apply` refused the changed binding after its last
statement.

**Decision.**

- A partition's own default is identified by the partition and its parent
  column's UID, as `diff_partition_columns` follows it. The one mapping of a
  surface across a plan's renames (`forward`) applies this, so the assessment,
  the coverage check, the rebuild pairing and the order's edges agree.
- A removed override is therefore spelled as its removal is, after the renames,
  as a column's own default is.
- An attach or a detach moves a default between a column of its own and an
  override. The two identities are not compared there.

**Rejected.** Matching the override in the assessment alone. The resolved plan
would still not rebuild it after a rename.

**Pinned by** `a_partitions_own_default_follows_its_parents_renamed_column`,
`an_override_dropped_with_its_column_leaves_the_one_renamed_onto_its_name` and
`a_renamed_column_or_table_carries_what_binds_on_it` (`pbps-diff`), and live on
16 and 18 by
`a_renamed_parent_column_carries_a_partitions_default_in_an_ordinary_plan` and
`a_renamed_parent_column_rebinds_a_partitions_default_to_an_arriving_overload`.

<a id="dec-3206-5"></a>

**DEC-3206.5. A computed column follows its table through a rename, and it is
rebuilt only where the plan restates it (#3206).**

**Context.** A computed column has no identity of its own, and its table no
partition parent, so a table rename left its surface under the old name. The
assessment read the closing surface as new and counted it rebuilt for a plan
that only renames the table. A PostgreSQL generated column is a column with a
UID and was not affected.

Pairing the two surfaces sends a computed column to places that had assumed a
UID or an in-place form, and it has neither:

- Measured on SQL Server 17: across a plain table rename its bindings differ,
  because the identity of each column it reads holds the table's name. Planning
  then failed with `resolver rebuild has no declared identity or definition`.
- A changed expression was not answered `Rebuild`, and where its bindings
  moved, with or without a rename, planning failed the same way.

**Decision.**

- A column surface with no UID follows its table's UID and keeps its local
  name, in the one mapping of a surface across renames (`forward`).
- The resolver plan does not compare the bindings of a computed column across a
  rename of its table. The engine holds it bound by object, and there is no
  in-place form to rebuild it through.
- One the plan adds again is `Answer::Rebuild`, and the resolver plan adds no
  rebuild of its own to it.
- A computed column of a table that is not renamed, whose bindings move while
  the plan does not restate it, is still refused at planning, as before.

**Rejected.** Rewriting the old table name inside each binding before comparing.
The identities are each engine's own, and nothing here could act on a
difference that remained.

**Pinned by**
`a_renamed_table_carries_its_computed_and_generated_columns`,
`a_renamed_tables_trigger_is_created_again_and_counted` and
`a_restated_computed_column_needs_no_rebuild_of_its_own` (`pbps-diff`), and on
SQL Server by
`rehearsal_mssql_carries_a_renamed_tables_computed_column_on_a_server_scratch`.
