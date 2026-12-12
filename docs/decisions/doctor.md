# `doctor`

Which permissions `doctor` asks for, and on which securables. Part of the
[decision record](../DECISIONS.md), which says how to add an entry here.

<a id="decision-38"></a>

38. **`doctor` reimplements nothing and writes nothing.** It calls
    `validate_findings`, the same function `validate` runs — a readiness command
    that disagreed with `validate` would be worse than one that never looked.
    Permissions are *asked for* (`sys.fn_my_permissions`, `HAS_PERMS_BY_NAME`),
    never tried, and named one by one with what each is for **and at the
    securable where it is needed**: the four `CREATE`s at the database (they
    cannot be granted lower), `ALTER` / `VIEW DEFINITION` and the probes'
    `SELECT` per **managed** schema, and `INSERT` / `DELETE` plus the ledger's
    own `SELECT` on the ledger and lock *objects* (falling back to their schema
    only until those tables exist), plus `ALTER` on the ledger's schema **while
    the ledger does not yet exist** — `CREATE TABLE` at the database does not by
    itself let an account create a table in a schema. `SELECT` is listed twice on purpose: the
    probes read managed tables and the ledger read is two tables in `dbo`, and
    one entry made the wrong demand in both directions. The ledger's schema is
    **not** forced into the managed set — a project managing only `app` never
    touches a `dbo` table. Asking at database scope alone reports gaps a
    least-privilege account does not have, and the remedy it then invites is
    exactly the "make it db_owner" this list exists to avoid. A securable that
    does not exist yet is left unasked — that is every first deployment, and the
    create-time `ALTER` is required per ledger table still missing, not once for
    the pair. `REFERENCES` is on the list because a foreign key is authorized on
    the *referenced* table and `ALTER` does not imply it — and when that table is
    **outside the managed schemas**, `REFERENCES` and the probe's `SELECT` are
    asked on the object itself (`Needed::Referenced`), because nothing asked
    about the managed schemas can see it. That query deliberately omits the
    `OBJECT_ID` existence filter the ledger's uses: metadata visibility cannot
    tell absent from invisible, and here dropping the object would under-report
    instead of falling back. **`CONTROL` is
    deliberately absent**: a cross-schema rename needs it (`ALTER SCHEMA ...
    TRANSFER`), but `doctor` sees no plan, so demanding it would require
    near-ownership of every managed schema always — the claim is narrowed to
    "most changes" instead, and the real check belongs in the plan-aware
    pre-flight. A declared schema the database **lacks** is a readiness *error*
    (pbps never emits `CREATE SCHEMA`), which is a different question from
    leaving it unasked for permissions. `CONTROL` on the database is also **not
    a shortcut past the list**: the inputs are `HAS_PERMS_BY_NAME` answers,
    which already account for inheritance, so an owner comes back clean without
    one — while a `DENY` at a narrower securable beats an inherited `CONTROL`,
    still leaves `CONTROL` listed in `sys.fn_my_permissions`, and really does
    make the DDL fail. Returning early on that one signal called such an
    account ready.

<a id="decision-62"></a>

62. **`doctor` asks for the role permissions only of a project that declares a
    role.** *Widened by 68: "declares" became "has", and the securables
    include what the roles hold live.* `CREATE ROLE`, `ALTER ANY ROLE` and `CONTROL` on every granted
    securable are security-shaped, and the list refuses over-demand everywhere
    else — but an account short of them fails on the first `GRANT` of a
    project that does declare roles, after `doctor` said ready. So `REQUIRED`
    gained its first entries that depend on the declarations: `Needed::RoleAdmin`
    is switched off by `Held::roles_declared`, and `Needed::Granted` is asked
    per object and per schema the roles are granted on, the way foreign-key
    targets outside the managed schemas already are. `CONTROL` is what is
    asked for, because `HAS_PERMS_BY_NAME` cannot ask "held with grant option".

<a id="decision-69"></a>

69. **`doctor` asks about what the managed roles hold live, not only what the
    declarations grant.** A revision that removes a role's last grant, or the
    role, plans a `REVOKE` or a `DROP ROLE` whose securable the declarations
    no longer name — so `grant_targets` was `None` and `doctor` said ready to
    an apply that then failed on the `REVOKE`. The managed roles (declared, in
    the ids file, or held by the environment's recorded state — never the
    tombstones, which are permanent and would keep the requirements on for
    a drop applied years ago) are asked about, and the connected check
    reads their grants from the **recorded state** first
    — that is what the next plan revokes against, and the ledger is readable
    by any account that can deploy — and from `sys.database_permissions`
    second, for grants adopted by hand. The catalog alone was tried first and
    measured useless: metadata visibility hides a securable from an account
    with no permission on it, which is exactly the account `doctor` is
    checking, so the live query saw nothing precisely where the gap was.

<a id="decision-134"></a>

134. **A permission on a schema is probed before the plan runs.** `validate`
    accepts a schema target it cannot see inside — an external schema has no
    declared objects — and this tool never creates a schema, so a grant on
    one the database does not have is a statement the engine refuses. Under
    `apply --staged` every change before it has committed by then, including
    the `CREATE ROLE`. The probe counts one for a schema `SCHEMA_ID` cannot
    find, which lets the engine decide what one name is, here as everywhere
    else. A `REVOKE` names its securable the same way and is probed the same
    way. An *object* target needs no probe: it is declared, so it exists or
    this plan creates it.

<a id="decision-289"></a>

289. **`doctor` asks about ownership on this engine, because no privilege
    authorizes DDL.** Measured on 18.6, as a role holding
    `GRANT ALL PRIVILEGES ON own.t`:

    ```text
    has_table_privilege('own.t', 'SELECT,INSERT,UPDATE,DELETE,REFERENCES,TRIGGER')  ->  t
    ALTER TABLE own.t ADD COLUMN c int   ->  42501: must be owner of table t
    CREATE INDEX ix_t ON own.t (v)       ->  42501: must be owner of table t
    DROP TABLE own.t                     ->  42501: must be owner of table t
    ```

    Every privilege the engine has to give, held, and not one statement a plan
    is made of could run. The SQL Server list ported across would have asked
    `has_table_privilege` about a vocabulary that is real here, got `true` for
    all of it, and reported an environment ready that cannot alter a single
    table — the under-demand `pbps_mssql::doctor::Needed` exists to remove,
    arriving through the front door. The question is
    `pg_has_role(current_user, relowner, 'USAGE')`, which is the one the engine
    asks itself, and the remedy is `ALTER TABLE ... OWNER TO` or
    `GRANT <owner> TO <deployer>` rather than a `GRANT` on the table.

    The scopes are this engine's for the same reason: a schema takes `USAGE` and
    `CREATE` and nothing else, there is no database-scoped `CREATE TABLE`, and
    `CREATE` on the database is deliberately not demanded — the emitter never
    writes `CREATE SCHEMA`, so an absent managed schema is reported as absent
    (as on the other engine) rather than covered by a grant that also permits
    creating any schema at all.

<a id="decision-294"></a>

294. **`doctor` asks for `USAGE` on a schema wherever objects in it are used,
    not only where they are created.** `Needed::LedgerCreation` asked for
    `CREATE` on the ledger's schema while the ledger did not exist, and
    `Needed::Ledger` asked for the DML on the two tables once it did — and
    between them nobody asked whether the role could enter the schema at all.

    Measured on 18.6, with `USAGE` on `public` revoked from a role holding
    `SELECT`, `INSERT` and `DELETE` on both tables: `has_table_privilege`
    answers **`t`** — the question is asked by oid and never resolves the name —
    while every statement naming the ledger is `42501: permission denied for
    schema public`. This is 289's shape a second time, and from the same
    direction: a privilege question with a true answer, about something the
    engine decides elsewhere.

    Swept for, as CLAUDE.md asks, and found again one securable out: a foreign
    key into `shared.parent` needs `USAGE` on `shared`, and nothing asked about
    the *managed* schemas can see that. `Needed::ReferencedSchema` is that
    entry. The same sweep found the plain omission beside it — `Needed::
    Referenced` asked for `REFERENCES` and not for the `SELECT` the probe for
    that key performs, which the SQL Server list has carried since it was
    written.

<a id="decision-428"></a>

428. **PostgreSQL doctor distinguishes data privileges from grant authority.**
    Ownership permits DDL and carries grant options, but an owner can revoke
    its own INSERT and still own the table. The shared doctor demand therefore
    carries the data columns and exact grant targets with their permissions;
    PostgreSQL checks effective DML privileges separately from each required
    `WITH GRANT OPTION`. Column grants cover INSERT and UPDATE when every
    emitted column is covered. Ensure, empty exact, and key-only declarations
    ask only for the writes they can produce, plus SELECT for readback.
    SQL Server retains its existing object-level CONTROL demand.

    Declared and recorded grants, and current ACLs of managed roles, all supply
    grant demands: removing a declaration still requires authority to REVOKE.
    Schema, relation, and routine namespaces remain distinct, and signatures
    distinguish routine overloads. Queries use catalog OIDs and bound names so
    an inaccessible schema is reported instead of making name resolution fail.
    Absent securables have no privilege gap; their absence has a separate remedy.
    The live doctor tests pin revoked owner DML, column grants, an empty exact
    block, same-named view/routine overloads, inherited grant options, and catalog
    grants absent from declarations. The CLI regression pins the complete
    declaration-to-JSON path and the named remedies (issues #304 and #317).

<a id="decision-439"></a>

439. **`doctor`'s object-scope permission questions are resolved against the
    environment's own recorded name, not the declared one.** `managed_schemas`,
    `referenced_tables`, `grant_targets` and `data_tables`
    (`crates/pbps-cli/src/doctor.rs`) build every object name `doctor` asks
    about from the declarations. Until `apply` reaches a given environment, a
    table this plan renames still carries its *old* name there, and SQL
    Server keeps a `GRANT` or a `DENY` with the object through `sp_rename`
    (measured on the pinned image, matching `deploy.rs`'s own reliance on
    that fact) — keyed by `object_id`, not by name. Asking `HAS_PERMS_BY_NAME`
    under the declared name therefore found nothing there: `Needed::DataInsert`
    /`DataUpdate`/`DataDelete` and `Needed::Granted` silently fell back to the
    schema, reporting a gap a careful DBA's object-level grant did not have,
    and missing an object-level `DENY` that really blocked the deployment
    (#133).

    The fix resolves per uid, not per file. The **project's ids file** is the
    identity of the *declared* world and says nothing about how far any one
    environment has got — two environments routinely sit at different
    points — so it is the wrong side to resolve *against*. The
    **environment's own recorded `StateSnapshot::ids`**, read from the same
    `state::latest` call `pbps_mssql::doctor::permissions` already makes for
    the role question, is the right one: declared name -> uid comes from the
    project's ids file, uid -> this environment's current name comes from its
    own recorded ids. `IdsFile::resolved_in` (`pbps-model`) does the lookup
    and is shared with `deploy.rs`'s own resume-time name resolution
    (formerly a private `live_name`), which already depended on exactly the
    same two-map shape.

    Three cases fall through to the name asked with, deliberately, rather
    than reading as "holds nothing": no uid for the declared name (an object
    added since the last `plan` — nothing has been applied for it anywhere),
    a uid the project has but the environment's recorded ids does not (this
    environment has never had the object), and an unreadable ledger (already
    a gap of its own, reported by the ledger permission rows; the empty
    `IdsFile` this falls back to has no uid for anything, so it takes the
    same path as "never had it" rather than this resolution inventing a
    distinction it cannot tell apart). `referenced` is left unresolved: those
    tables lie outside the managed schemas, and pbps never renames an object
    it does not manage. This PR is scoped to `pbps-mssql`, the dialect the
    issue measured; the same shape may recur in `pbps-pg`'s doctor, which is
    tracked separately rather than fixed here unmeasured.

    A live test grants `INSERT` on a table's current name alone (nothing
    wider) against declarations naming its rename destination with the
    project's ids file already pointing there, and requires the account read
    ready rather than gapped; the converse grants the whole schema with a
    `DENY` on the current name and requires the gap land on that object, the
    `DENY` really refusing the statement, and the refusal surviving the
    `sp_rename` itself. A unit test on `IdsFile::resolved_in` pins the
    resolution preferring the environment's recorded name over the declared
    one and falling back to the declared name when it cannot resolve, for
    each of the three reasons above.

<a id="decision-440"></a>

440. **`pbps_pg::doctor`'s `Needed::Referenced` falls back to the *declared*
    columns a key names, not the target's whole catalog.** 294 asked
    PostgreSQL for `REFERENCES` and `SELECT` on the whole of a foreign key's
    referenced table, outside the managed schemas. PostgreSQL grants both of
    those **per column**, and a key needs them only on the columns it names.
    Measured on 18.6, with `GRANT SELECT (id), REFERENCES (id) ON
    shared.parent` and nothing wider:

    ```text
    has_table_privilege ('shared.parent',      'REFERENCES') -> f    has_table_privilege(..., 'SELECT') -> f
    has_column_privilege('shared.parent','id', 'REFERENCES') -> t    has_column_privilege(...,  'SELECT') -> t
    CREATE TABLE app.child (id integer PRIMARY KEY, pid integer REFERENCES shared.parent(id))  -> CREATE TABLE
    ```

    So a role granted exactly what the key uses deployed, and `doctor`
    reported two gaps against it and exited 2 — the over-demand `Needed`
    exists to remove, one securable further out, and in the direction that
    pushes an operator towards a wider grant on somebody else's table (issue
    #215).

    The fallback asks after the *declared* columns — `references_columns` on
    each foreign key, unioned per target across every key that points there
    (`pbps-cli::doctor::referenced_targets`) — not the catalog's full column
    list. `pbps_mssql::doctor::Columns::Declared` is the same choice for
    `Needed::DataUpdate`, and for the same reason: `doctor` never sees a plan,
    so the catalog's list would include columns the key never names, and an
    account granted exactly the key's own columns would still see a gap
    against a column no statement will ever touch. The one case this fallback
    does not reach is `Needed::ManagedTable`'s `SELECT` on a table this
    project *does* manage: `doctor` has no declared column list for it either
    — the pre-flight probes it is asked for run against a *plan*, which
    `doctor` never sees — so covering it would mean reading the catalog's
    whole column list the way `pbps_mssql::doctor::Columns::Catalog` does for
    its own `Needed::Referenced`, and that plumbing is not built here. Left as
    a known gap rather than invented unmeasured (tracked in #215's own
    discussion, step 9, #84).

    A column the fallback asks about is looked up by **attribute number**, not
    by name: `has_column_privilege(oid, name, priv)` raises `column "x" of
    relation "y" does not exist` for a name the table does not actually carry,
    and a referenced table's declared columns are not validated against
    reality the way a managed table's are. Joined through `pg_attribute` and
    called as `has_column_privilege(oid, attnum, priv)` instead (measured on
    18.6): a `LEFT JOIN` miss leaves the attribute `NULL`, and the attnum
    overload answers `NULL` rather than raising for `NULL` in either
    argument — read as "not held", the same rule this module already applies
    to every other NULL the server returns, rather than failing the whole
    readiness read over one stale reference.

    The rescue is "every named column, or the object-scope gap stands": each
    column a key names must confirm the permission before the object-scope
    report is dropped, so a grant covering only part of a composite key still
    reports the gap. Unit tests pin a `TableRights` holding no table privilege
    but covering every named column at no gap, and one column short of that
    at the gap standing; a live test reproduces the measurement above as the
    least-privilege role itself, asserts `doctor` reports nothing, and then
    creates the key as that role — the check and the engine pinned to the
    same answer.

<a id="decision-466"></a>

466. **SQL Server foreign-key readiness uses the declared target-column union
     (issue #195).** The shared doctor request already carries this union for
     PostgreSQL (440). SQL Server now consumes the same map rather than asking
     `sys.columns` for every column of each external target. `REFERENCES` covers
     the emitted key and `SELECT` its preflight probe; neither names an
     unrelated target column. Targets within managed schemas retain their
     existing classification, and managed-table, ledger, role and row-DML
     permission demands retain their respective column policies.

     An object-level grant remains sufficient. Otherwise each named column
     must answer 1 for the requested permission: 0 or NULL is a gap, and an
     empty subset supplies no column-level evidence. Target and column names
     remain bound values. The statement packer counts one parameter per named
     column as well as the target's two name parts, so unions across many keys
     remain within the existing RPC budget without dropping a target.

     Measured on SQL Server, a least-privilege account granted only the two
     referenced columns can execute both emitted foreign keys and their
     preflight probes while an unrelated column remains unreadable. Revoking
     one required REFERENCES or SELECT grant produces the corresponding gap
     and makes the real statement fail. Live cases also cover unknown and
     hostile column names, absent targets and empty subsets. The CLI regression
     checks both members of the union and repeated references to one column;
     the packing test covers a union too wide for one statement.

<a id="decision-467"></a>

467. **SQL Server doctor asks managed probe reads on each table (issue #194).**
     Measured on SQL Server 17.0.4075.5, complete column-level `SELECT` grants
     answer zero at both schema and object scope while the probe's column
     reads succeed. The schema question therefore overstates the required
     grant. The opposite scope mismatch matters too: an object-level `DENY`
     defeats a schema grant and the read fails despite a positive schema
     answer. Readiness now uses the existing object-or-all-catalog-columns
     permission question for the managed tables already carried by `Ask`.

     The shared input and PostgreSQL behavior do not change. SQL Server uses
     the supplied table names and resolves them against the environment's
     recorded identities before querying; recorded tables awaiting removal
     are also asked about under their existing names. A new declaration reusing
     a departing table's name retains its own creation-schema fallback, so it
     cannot inherit the old identity's object grant. Existing tables use their
     object answer even when a schema grant would give a different answer.
     Absent tables use the schema's answer, deduplicated per securable; absent
     schemas remain separately diagnosed. No catalog table outside the managed
     declarations or recorded state is added merely for sharing a schema.

     `doctor` sees declarations, not a plan. This checks every catalog column
     of a managed table, as the existing object-scope reader does, rather than
     inventing a plan-specific subset. Foreign-key targets retain the declared-column union
     from decision 466. The CLI live regression checks complete and
     incomplete column grants, object grants and denials, the absent-table
     schema fallback, and actual permitted/refused reads under the deployment
     login. Unit cases preserve distinct rename/reuse demands and recorded
     tables without turning an absent schema into an invented grant target.

<a id="decision-483"></a>

483. **Doctor distinguishes grant options from adopted ACL revocation authority.**
     The PostgreSQL diagnostic retains each catalog ACL's original grantor
     (#329). An unrelated grant option authorizes a new GRANT but cannot revoke
     that ACL. Measured on PostgreSQL 18 and 16, even the owner/superuser's
     REVOKE leaves an independent grantor's entry intact. An inherited original
     grantor works when no competing direct option selects the deploying role.

     Each possible removed privilege needs the same original grantor selected
     by the connected role. Owner/superuser selection, direct grant options and
     a unique effective inherited grantor are recognized. Competing inherited
     choices are reported with the original grantor named and explicit role
     selection advised: PostgreSQL does not promise which inherited path wins.
     Multiple original grantors on one grantee/target remain a gap because one
     emitted REVOKE cannot combine their authority. This is a read-only readiness
     diagnosis (SPEC 14.1), not a grantor addition to the declaration or plan.

     Adopted object ACLs use the differ's managed boundary: declared and ids-file
     tables, declared modules and the environment's recorded identities (#332).
     Exact routine signatures stay separate from relations; schema ACLs remain
     declarable outside that object scope. Declared/recorded explicit grants
     still demand their own authority. An absent external schema grant target
     joins the existing schema-absence diagnosis before any privilege gap (#333).

     Routine lookups and adopted signatures use introspection's canonical
     settings (#330). The existing transaction/savepoint scope restores the
     caller's search path on success and error. A visible user-defined type
     therefore cannot hide its routine's grant demand by losing qualification.
     Live controls assert ACL effects, overload and scope negatives, recorded
     targets and schema-presence transitions; CLI JSON retains the quoted
     CREATE SCHEMA remedy.

<a id="decision-484"></a>

484. **Doctor resolves data permissions by identity and predicts new-table ACLs.**
     The connected demand keeps INSERT's union of explicitly supplied cells
     separate from UPDATE and full data readback (#331). A missing cell uses
     its default or NULL without demanding INSERT on that column. Explicit
     NULL is still a supplied cell; mixed rows demand the union. Ensure/exact
     and key-only statement rules remain unchanged.

     PostgreSQL receives the same project ids already supplied to SQL Server.
     Table and column uids resolve against this environment's recorded mapping
     before permission queries (#334, #335, #382). An unrelated object at the
     declared destination cannot supply the old identity's ACL. A new identity
     reusing a recorded name cannot borrow the departing object's rights.
     Diagnostics name the current securable so a grant can be applied before
     the rename. The same table resolution covers managed ownership/SELECT,
     explicit object grants and adopted ACL scope; recorded grant demands
     already name current objects and are retained unchanged.

     Missing recorded objects report unknown authority rather than falling
     through to new-table defaults. Unreadable recorded identities propagate
     an error; no ledger and an empty ledger retain their existing diagnoses.
     No identity intent is inferred, and neither saved formats nor execution
     rules change. This remains SPEC 14.1's read-only readiness report.

     Truly new data tables use the current deployment role's global default
     table ACL, or PostgreSQL's built-in ACL when no global entry exists, plus
     that role's schema-specific additions (#336). A membership's own default
     ACL does not apply to objects this role creates; ACL grants to inherited
     roles and PUBLIC still supply effective ordinary rights. Ownership keeps
     grant options but does not restore self-revoked ordinary DML privileges.
     PostgreSQL 18 and 16 measurements and emitted INSERT controls pin the
     revoked-global, additive-schema, inherited-recipient and PUBLIC cases.

     Separate live regressions pin each issue, including same-name decoys,
     missing recorded objects and names freed for new identities. CLI JSON
     tests mint pending table/column ids through plan and verify both covered
     column grants and a revoked UPDATE. Managed-table catalog-wide SELECT
     coverage (#392) remains a separate demand from declared data readback.

<a id="decision-505"></a>

505. **`doctor` asks for the delete count's policy-catalog read, at the
     database and on each securable an effective metadata `DENY` sits on;
     `VIEW SECURITY DEFINITION` is not what decides it (issues #522, #524).**
     468 made SQL Server's shared preflight/execution count prove the row-level
     security policy catalog readable *before* it discovers referencing keys,
     because a parent-only deployer can see neither the foreign key nor the
     filtered child its `DELETE` would still cascade into. `doctor` asked
     `VIEW DEFINITION` only on the **managed** schemas (SPEC §9.5,
     `Needed::Managed`), and a security policy can live in a schema the project
     neither manages nor declares. So an account holding everything `doctor`
     listed passed readiness and met `Cannot count referencing rows: inspecting
     row-level security policies requires database VIEW DEFINITION.` at its
     first `mode: exact` delete. The count fails safely — this was a readiness
     diagnostic gap, not an accepted destructive plan — which is exactly what
     the command exists to remove.

     **Two requirements for one proof**, because the two halves are missing in
     two different places and a `GRANT` fixes only the first.
     `Needed::DeleteCatalog` is the database-wide `VIEW DEFINITION` the count
     asks for outright. `Needed::DeleteCatalogDenied` is the count's own second
     check: an **effective** object or schema metadata `DENY` reaching this
     principal directly or through a role. A database grant loses to one (460),
     so reporting the database permission alone would send an operator to grant
     something they already hold. Each is reported on the securable that
     carries it, which is both the truth and the remedy.

     **Demanded only of a declaration that removes a row**, for the reason
     `Needed::RoleAdmin` gives: database-wide `VIEW DEFINITION` is a broad ask,
     whether the project needs it is visible in the declarations `doctor`
     already reads, and `ensure` never emits a `DELETE`. The
     `sys.database_permissions` scan behind the second half is asked under the
     same condition, so a project that removes no rows is neither asked nor
     told. The live test holds both declarations against the same account and
     the same server to pin the difference.

     **A denied securable often cannot be named, and an invented name is worse
     than none.** Measured on SQL Server 2022 (16.0.4295.3) and 2025
     (17.0.4075.5) alike: an object carrying an effective `DENY VIEW
     DEFINITION` answers NULL to both `OBJECT_SCHEMA_NAME` and `OBJECT_NAME` —
     the denial being reported is itself what removes the metadata visibility —
     and a `SELECT` grant on its schema does not bring the name back. A denied
     *schema* is still named. `Gap::securable` offers its output as the thing a
     statement names, so the unnameable case travels as
     `Securable::Unreadable { class, id }` and prints
     `OBJECT::<unnameable: id 1221579390>`: deliberately not bracket-quoted,
     because it is not a name, and one query away from the name for whoever
     holds the `DENY`. `introspect::Securable::Unreadable` records the same
     finding for `pull`; absent, empty and unreadable are three different
     things.

     `sys.database_permissions.class` is a `tinyint`, and the driver hands that
     back as a `u8`: reading it as an `i32` fails outright. The widening happens
     in the engine, where the column is named. Only the live test could find
     that — the unit tests build `Held` by hand.

     **`VIEW SECURITY DEFINITION` was the premise of #524 and the engine does
     not support it.** A review read the permission's name and concluded that
     an effective denial of it could leave database `VIEW DEFINITION` granted
     while hiding a policy, so that the count would accept a filtered zero. Run
     on both engines above, with an enabled FILTER policy in a separate schema,
     child `SELECT` and database `VIEW DEFINITION`:

     | Deployment permissions | db `VIEW DEFINITION` | db `VIEW SECURITY DEFINITION` | visible FK / predicate | probe and guard |
     | --- | --- | --- | --- | --- |
     | baseline | 1 | 1 | 1 / 1 | both refuse the active policy |
     | direct database `DENY` | 1 | 0 | 1 / 1 | both refuse the active policy |
     | role-inherited database `DENY` | 1 | 0 | 1 / 1 | both refuse the active policy |

     With the policy disabled and the child detached, all three count a real
     zero and the guarded delete runs. Refusing on the denial alone would reject
     those three — a valid plan refused, the one direction this count may not
     fail in. `sys.fn_builtin_permissions(DEFAULT)` reports the permission at
     **DATABASE** scope only, covered by `VIEW DEFINITION`, and denying it on
     the policy object or its schema is syntax error 102. So there is no
     production change for #524: the fixture is asserted permanently instead,
     the scope list and the 102 included, so that an engine which grows the
     scope fails that test rather than passing it silently.

     **No permanent SQL Server 2022 container in CI.** The two engines answered
     every cell of that table identically, and both were measured here. The
     `pbps-test-pg16` precedent exists because the two PostgreSQL servers
     *differ* — pinning a second engine is worth its cost when it disagrees,
     not merely when it is older.

<a id="decision-509"></a>

509. **A foreign key's target is somebody else's table when the declarations do
     not hold it, whatever schema it sits in.**

     `doctor`'s foreign-key question used to classify a target by the *managed
     schemas*: a target inside one was left out, because the managed `SELECT`
     was asked at schema scope and covered it, and asking again would have
     reported one gap at two securables. Both dialects have since narrowed that
     read to the tables — `Needed::ManagedTable` on SQL Server, `SELECT` on each
     managed table on PostgreSQL — and an undeclared parent inside a managed
     schema fell out of both lists.

     Classified by **declared table membership** instead (issues #510, #315).
     The two issues are one change to one function, `pbps-cli`'s
     `referenced_targets`, and could not be made separately. Measured on both
     pinned engines: the DDL half stays covered on SQL Server by `REFERENCES ON
     SCHEMA::app` and is covered by nothing on PostgreSQL, where a schema grant
     is only `USAGE` and `CREATE` — while nothing covers the `SELECT` the
     foreign key's own pre-flight probe makes. The login passed `doctor` with no
     gaps and its probe failed, with error 229 and with `42501`.

     Asking a target inside a managed schema at object scope does not report the
     covered half twice. `HAS_PERMS_BY_NAME` accounts for inheritance, so a
     `REFERENCES` grant on the schema answers 1 for a table under it; PostgreSQL
     has no schema-scoped `REFERENCES` to inherit from, so the object-scope
     question is the only one there is. A target the declarations *do* hold
     stays out either way: it is a managed table, asked about as one.

<a id="decision-510"></a>

510. **`doctor` asks for the read that closes an apply, over the columns the
     declaration names.**

     `SELECT` on a managed table is asked over the *catalog's* columns, which is
     the right list for the pre-flight probes and the wrong one for the row
     read-back: `apply` reads the managed rows back before it records and
     commits, and `rows::query` projects the key and the writable cells the
     **declaration** names. The two lists differ in exactly the case that
     matters — a plan that adds a column reads it back in the same run that
     creates it.

     So a `SELECT` requirement of its own, on each table that declares rows
     (issue #516). Measured on 17.0.4075.5 with `app.t(code, label)` and a
     declaration adding `extra`: a login granted `SELECT` on `code` and `label`
     answers 1 on each, 0 on `extra` — a column the catalog does not hold yet
     answers 0 rather than NULL — runs the `ALTER` itself, and then cannot read
     what it added (error 230). An object-level grantee answers 1 at object
     scope, which the question takes before it reaches any column, and its read
     runs. The remedy the report prints is therefore the grant that actually
     covers a column added later, which is the same reasoning `Columns::Declared`
     already carried for `UPDATE`.

     Asked as a second statement rather than by widening the DML question's
     column list: the read covers the key and the `UPDATE` must not: demanding
     `UPDATE` on a primary key would refuse every column-level grant a careful
     DBA would write. One column list per object is all one statement can bind.

<a id="decision-512"></a>

512. **A table moving between schemas is asked about at two securables, because
     the move drops the permissions on it.**

     Current-name resolution asks about the object this environment still has
     (439), which is right for every statement that runs *before* the change and
     silent about the ones after it. For a move between schemas that silence is
     wrong: `ALTER SCHEMA <dest> TRANSFER <source>.<name>` **drops every
     permission on the object it moves**. Measured on 17.0.4075.5 — a login
     holding `SELECT` on `app.old_name` and `ALTER` on both schemas ran the
     transfer, `HAS_PERMS_BY_NAME` answered 1 before it and 0 after, and the next
     read failed with error 229.

     So the destination is demanded as well (issue #517). The destination object
     does not exist yet, so the only securable a grant for it can sit on is the
     destination *schema*, and `GRANT SELECT ON SCHEMA::dest` was measured to
     carry the post-transfer read. The source answer is kept too: the probes read
     the table where it is now. An ordinary rename is unaffected — its schema
     does not change, so the second question is not asked.

     **Demanded of the tables that are really read there, and of no others.**
     The first cut asked it of every managed table that moves, and that refused
     a deployment which would have run: the probes' `SELECT` is spent *before*
     the transfer — `preflight` runs before `execute_statements` — and the only
     read that happens afterwards is the row read-back, which `apply_under_lock`
     scopes to the plan's data tables. A moving table with no `data:` block is
     therefore never read at its destination, and asking for it there was the
     over-demand this list exists to avoid, arrived at while fixing an
     under-demand. The question lives in the data path alone.

     **Every demand the table carries, not only the read.** The transfer drops
     *all* of the object's permissions, so a report that asked the destination
     for `SELECT` alone would print a remedy that makes `doctor` go green on an
     environment where the first row still fails — a misleading all-clear, which
     is worse than the silence it replaced. Measured on 17.0.4075.5: a login
     holding `SELECT, INSERT, UPDATE, DELETE` on `app.old_name` and `SELECT` on
     `SCHEMA::dest` ran the transfer, read the table at its new name, and was
     refused its `INSERT` with error 229 — `HAS_PERMS_BY_NAME` answering 1 for
     the destination's `SELECT` and 0 for its `INSERT`. So the data
     requirements ask at the destination too, and `SELECT` is named there twice,
     by the probes and by the read-back, which is the "one permission, two
     reasons" shape the ledger's own `SELECT` already has.

     What this does **not** demand is the `CONTROL` on the source object that the
     transfer statement itself wants on top of `ALTER` on the destination. That
     over-demand is a separate question (#352), and this entry deliberately
     leaves it where it was.

<a id="decision-513"></a>

513. **A key the declarations no longer name carries no demand, because the plan
     drops it before anything reads it.**

     The delete-count child that moves between schemas is demanded at its
     destination (511, 512), and the discovery that finds it reads the catalog —
     which still holds the key the next apply is about to take away. A managed
     child that both moves and drops its key into the parent was therefore asked
     for a `SELECT` on the destination schema that nothing would ever spend:
     `DropForeignKey` is `order_key` 2 against `DeleteRow`'s 12, the guard
     (`preflight::still_referenced`) discovers its children from the catalog
     *inside* the delete's transaction, and by then the constraint is gone. The
     probe that runs before the statements does still see it, and leaves it out
     for itself (128) — but the probe reads the child at its *source* name, from
     before the transfer, so the destination is nobody's demand.

     `doctor` never looks at a plan (417), and does not have to here: a key the
     catalog holds that the declarations do not name is a `DropForeignKey` the
     next apply will write, and the declarations are already in hand. So the
     declared keys travel with the rest of the ask (`Ask::declared_keys`), and
     the destination is demanded only for a child whose declaration still names
     a key into a table this project can delete a row from.

     **This narrows one case and not its neighbour**, deliberately. A child the
     plan drops outright (`DropTable`, `order_key` 6) is also left out of the
     guard's read, and `doctor` still demands the count's `SELECT` on it — but
     that child is *undeclared* by construction, since a dropped table is one the
     declarations no longer hold, and nothing in a declarations-only reading
     distinguishes it from somebody else's table that will still be there. The
     demand is on an object that exists, at the securable it exists on, which is
     an over-demand this reading cannot see; the destination demand was one it
     could.

<a id="dec-384-1"></a>

**DEC-384.1. SQL Server `doctor` asks the database's collation which names are
one securable, instead of folding them in Rust (#384, #673).** Three
comparisons decided it in Rust:

- `resolve_for_query`'s claim check folded with `to_lowercase`. That covers
  case only, so on an accent-, width- or kana-insensitive database a reused
  `app.cafe` beside a recorded `app.café` passed as a different table, and was
  asked about under the departing identity's object.
- The foreign-key targets the CLI reports as undeclared were compared exactly.
- The delete count's catalog children were checked against the managed names
  exactly.

The last two asked a managed table a second time under another spelling.

All three now go through `catalog::matching_table_names`, which compares under
`DATABASE_DEFAULT` (DECISIONS 119, 142; `CATALOG_DEFAULT` since DEC-1243.1), in
`pbps-mssql::doctor`. That is where
the engine is known. The CLI's `referenced_targets` stays exact, because it
reads the declarations offline and serves PostgreSQL, where the exact
comparison is right. On a case-sensitive database the engine keeps the
spellings apart, and so do these checks. The cost is up to five round trips
per environment, each skipped when its lists are empty.

<a id="dec-352-1"></a>

**DEC-352.1. On SQL Server, a recorded table that the project now declares in
another schema does not keep its source schema managed in `doctor` (#352).**
A recorded table stays managed until its drop is recorded. That is what makes
`doctor` ask about the schema of a table that the declarations no longer name,
and a drop needs `ALTER` there. A table that the ids file has moved to another
schema is not being dropped, though. Its identity survives, and the plan
moves it with `ALTER SCHEMA dest TRANSFER`. Measured on SQL Server 2025, that
statement runs for an account that holds `CONTROL` on the table and `ALTER` on
the destination and nothing on the source schema. Keeping the source schema
in the managed set demanded the whole managed permission list there, and the
move never uses it.

The move is recognised from identities only. The recorded ids name the
table's uid, and the project ids place that uid in a different schema. A
table renamed within its schema, a table the project no longer declares, and a
recorded table whose uid the recorded ids do not name all keep the source
schema managed. Without a recognised move the answer errs towards asking.

SPEC §9.5 still leaves the transfer's own `CONTROL` demand unmodelled; this
entry removes an over-demand and adds none. PostgreSQL's `doctor` takes its
managed schemas from the declarations alone, so it has no such retention to
narrow.

<a id="dec-356-1"></a>

**DEC-356.1. On SQL Server, `doctor` keeps the schema of every recorded table
and every recorded module managed until that object's drop is recorded (#99,
#355, #356).** SPEC §9.5 asks `doctor` whether the account can run what the
next plan runs, and the next plan is computed against the recorded state. A
table or a view, procedure or function that the ledger records and the
declarations no longer name is a pending `DROP`, and that `DROP` needs `ALTER`
on its schema. If the object was the last one the declarations had in that
schema, the declarations alone no longer name the schema. Without this rule
`doctor` stopped asking about it and reported ready, and the account then
failed the drop at apply. The rule is the same as DECISIONS 69's for managed
roles: what the recorded state holds is what the next plan acts on.

*Where it stops.*
- A recorded drop removes the object from the recorded state, so a schema
  kept only by it leaves the managed set with the next entry. A tombstone is
  permanent history, and it never keeps a schema managed.
- A recorded table that the project ids place in another schema is a move,
  not a drop, and it does not keep its source schema managed (DEC-352.1). A
  module has no uid, so it has no such exception.

The live regressions are `recorded_last_table_keeps_its_schema_in_the_readiness_check`
(a table, and the tombstone negative) and
`a_recorded_module_keeps_its_schema_in_the_readiness_check_until_its_drop` (a
view, a procedure and a function, each with the completed-drop negative).

<a id="dec-392-1"></a>

**DEC-392.1. On PostgreSQL, a managed table's `SELECT` gap is dropped only when
every column the catalog has answers `has_column_privilege` (#392; extends
DECISIONS 440).** The gap arises only for an owner who revoked its own
object-level `SELECT`, and that owner can grant it back column by column.
Measured on 18.6: after `REVOKE SELECT ON app.t` and `GRANT SELECT (id, label,
n) ON app.t` by the owner, `has_table_privilege` answers `false` and every
column answers `true`. The probe shapes (`count(*)`, a `WHERE n IS NULL`
count, a `GROUP BY` duplicate count, `SELECT *`) all run as that owner, and
one column short, the probe that reads the missing column is `permission
denied`.

DECISIONS 440 rescues a referenced target over the columns a declared key
names. A managed table has no such list, because the columns a probe reads
depend on a plan that `doctor` never sees. So every column is asked, which is
`pbps_mssql::doctor`'s `Columns::Catalog` rescue. It can only turn a false gap
into "ready": an object-level grant answers every column anyway, a table one
column short keeps its gap, and a table whose column read returned nothing
keeps it too.

<a id="dec-416-1"></a>

**DEC-416.1. `doctor` asks for the right to migrate the ledger's timeline
columns only while an existing ledger still lacks them: `ALTER` on SQL Server,
ownership on PostgreSQL (#416; applies DECISIONS 435).** DECISIONS 435 added
five projected columns to `__pbps_state` and made the migration conditional,
so that it costs nothing once done:
- On SQL Server, `IF COL_LENGTH(...) IS NULL` evaluates its guard before the
  `ALTER` it would need.
- On PostgreSQL, a world-readable catalog probe runs first, because `ALTER
  TABLE ... ADD COLUMN IF NOT EXISTS` is refused by ownership even when every
  column exists.

A migrated ledger therefore needs only `SELECT`, `INSERT` and `DELETE` from
the account that writes it.

SPEC §9.5 asks `doctor` for the right the next command will use, at the
securable it will use it on, without writing. `Needed::LedgerMigration`
applies both rules together. It is asked only when the ledger table exists
and the same read-only shape probe that `migrate_timeline_columns` uses says
the columns are missing. It is asked on the table itself, as `ALTER` on SQL
Server and ownership on PostgreSQL. Before the ledger exists, the creation
requirement covers the new table instead. Once the columns exist, nothing is
asked, because demanding the right for ever would be an over-demand that
names a right no command will use again.

The live regressions are `doctor_requires_alter_only_until_the_existing_ledger_is_migrated`
(SQL Server) and `doctor_requires_ownership_only_until_the_existing_ledger_is_migrated`
(PostgreSQL). Each shows the gap on an unmigrated ledger and its absence once
the ledger is migrated.

<a id="dec-565-1"></a>

**DEC-565.1. Among inherited grantor candidates, a unique nearest one is the
grantor a `REVOKE` selects.** DECISIONS 483 treated every competition between
inherited candidates as ambiguous. That is right within one depth and too
conservative across depths. PostgreSQL's `select_best_grantor` walks the
current role's inheritable memberships breadth first, with the database
owner's implicit `pg_database_owner`, and takes the first role that holds the
option.

Measured on 18 and 16: a deployer inheriting the table owner directly, and a
grant-option holder through one more role, revoked the owner's entry, while
doctor and the catalog read reported a gap. `revocable_by_current_role` now
computes each candidate's least depth and accepts a candidate only when it is
alone at the least depth.

What stays as it was:

- The owner, superuser and direct-option branches still come first.
- Candidates sharing the least depth are still ambiguous, because the walk's
  order within one depth is the catalog's (DECISIONS 483).
- A candidate the walk gives no depth declines the whole selection rather
  than being left out, since dropping a nearer competitor would make a farther
  role look nearest.
- A membership granted `WITH INHERIT FALSE` is no path at all.
- The walk keeps one row per role and depth, so a graph of repeated diamonds
  costs roles times depth rather than one row per path. It has no fixed depth
  cap: it is bounded by the number of roles, which no acyclic membership path
  can exceed.
- The walk runs once per statement, as a `WITH RECURSIVE` member the query
  declares, and each ACL row only looks its candidates up. Inside each row's
  expression, the planner charged the walk once per ACL row; the estimate
  crossed `jit_above_cost`, and every catalog read paid about 450 ms of JIT
  compilation on 18, which slowed the live CI shards several times over.

The live regression is `the_nearest_inherited_grantor_decides_an_adopted_revoke`.
It asks doctor and the catalog read, then checks each case with an actual
`REVOKE` and an ACL readback: owner nearer, holder nearer, a tie, and a
non-inheritable owner.

<a id="dec-678-1"></a>

**DEC-678.1. Which declared keys survive the deletes is the differ's answer,
asked in memory.** DECISIONS 513 demands a moved delete-count child's
destination only while its declaration still names a key into a removable
parent. That narrows by *target*, not by key. A key into the same parent whose
definition changed (its columns, its action or its name) is a `DropForeignKey`
(`order_key` 2) and an `AddForeignKey` (13) either side of the `DeleteRow`
(12). The delete guard therefore finds no child through it, and the demand was
a `GRANT` nothing would spend (#678).

Telling the two apart needs the differ's own comparison, made after it
resolves renames through the uids. A comparison by spelling reads every
renamed table or column as a dropped key, which is the permissive mistake.
Re-deriving that resolution inside `doctor` would contradict DECISIONS 38,
which says `doctor` reimplements nothing, and it would drift from the planner.
So `doctor` runs `pbps_diff::diff` in memory, per environment: the recorded
snapshot (overlaid with what was declared, as a connected plan does) against
the declarations and the project's ids. A declared key leaves the keys handed
on only when the change set *adds* it **and** its own definition changed:
either no key of that name was recorded on the table, or the recorded one,
spelled through the uids as the declarations spell it, differs in its columns,
target or actions.

The second condition is what keeps this on the safe side. Connected planning
normalizes the declarations against the target before it diffs, for example
by taking out a declared default collation, and this diff does not. A
normalization mismatch rebuilds a column and re-adds an unchanged key around
it, and dropping that key would withhold a demand the delete guard needs.
Normalization never changes a key's columns, target or actions, so it cannot
pass the second test. Anything the uids cannot map counts as unchanged.

Nothing is planned for use and no plan file is read. The change set is
consulted for its foreign-key additions only. In each of the following cases
every declared key is kept, which is DECISIONS 513's safe over-demand:
- the declarations do not load;
- a `renamed_from` is still pending, one the checked-in ids have not absorbed
  and the next `plan` would resolve before it diffs;
- the environment has recorded no state;
- the ledger cannot be read;
- the differ refuses. Two unit tests cover this.
`only_keys_the_plan_does_not_re_add_survive_the_deletes` covers an unchanged
key, a referencing column renamed through its uid, and a changed referencing
column; only the last one leaves the surviving set.
`a_key_re_added_around_a_rebuilt_column_still_survives` covers a key the diff
re-adds only because a declared collation rebuilds its column, and that key
stays.

*Amended by [DEC-1511.1](#dec-1511-1): the declarations are normalized against
the database's default collation before the diff, and every addition counts.
The second condition is gone, and so is the over-demand it kept. The
collation test above is now
`a_key_re_added_only_for_the_default_collation_keeps_its_demand`.*

<a id="dec-1511-1"></a>

**DEC-1511.1. `doctor` diffs the declarations as `plan --db` compares them, and
every foreign-key addition in that diff leaves the surviving set.** DEC-678.1
dropped a key from the surviving set only when its own definition changed,
because its diff skipped the connected planner's normalization: a declared
default collation rebuilt the column and re-added an unchanged key that the real
plan leaves alone. That guard also kept the keys the real plan *does* rebuild
around a genuine change, such as a retyped or recollated referencing column or a
rebuilt referenced key. The key is dropped before the deletes and added after
them, yet `doctor` still demanded `SELECT` on the moved child's destination
(#1511).

The guard was standing in for a missing step, so the step is restored instead.
`doctor` reads the target's default collation as `plan --db` does. Both now
call one function, `deploy::declarations_as_compared`, as the `--dev`
rehearsal does too, so the three diffs cannot normalize differently. The
change set is then taken at its word. A collation read that fails keeps every
declared key: an unread default is not "no default", and DECISIONS 513's
over-demand is the safe side.

Where the two diffs still differ, they differ only on a drifted target. There,
`doctor` reads the recorded state and the planner reads the live one, and
`plan --db` refuses the drift.

Pinned by:
- `a_key_re_added_only_for_the_default_collation_keeps_its_demand` and
  `a_key_rebuilt_around_a_retyped_column_loses_its_demand`
  (`crates/pbps-cli/src/doctor.rs`);
- `doctor_demands_a_moved_childs_destination_only_while_its_key_survives`
  (`crates/pbps-cli/tests/flow.rs`). This test runs on a database whose
  default collation is not the server's, and reads the real plan's script to
  check that `doctor` agrees with it.

<a id="dec-822-1"></a>

**DEC-822.1. A refused lock read is remedied with the one statement for the
gap a fresh session can see, or with a recheck when it sees none.** SPEC §14.1
promises a copy-pastable remedy for every `doctor` failure. The read-failure
remedies were prose that neither `psql` nor `sqlcmd` can run. Written as
statements instead, they would have asked for every grant at once, including
`SELECT` on a lock table that a never-initialized database does not have
(#821, #822). The failed read cannot say which grant is missing: a refused
lookup does not say whether the table exists. So after the lock read fails,
`doctor` asks the catalog, and names only what the catalog shows.

- **A fresh session with the same connection string.** The failed read's own
  recovery is deliberately quiet (`rewind_quietly`), so its session is not
  proof of a usable one. The same identity means the catalog answers for the
  role that deploys. Any failure to ask, the connection included, answers
  `Unexplained`, which names no grant.
- **PostgreSQL asks about the schema first, and the table only when the schema
  is usable.** Without `USAGE` the lookup is refused before the table is found
  or missed, so the schema's grant is the next fix. The table's `SELECT` is
  named only when `pg_class` shows the table in that schema. `pg_namespace`
  and `pg_class` are readable without the schema's `USAGE` (measured on
  18.6).
- **SQL Server cannot tell an invisible table from an absent one.** Measured
  on 2025 RTM: with no permission on `dbo.__pbps_lock`, `OBJECT_ID` is NULL
  for it, as for a missing table, and `HAS_PERMS_BY_NAME` answers 0 for both.
  An invisible table therefore gets `GRANT VIEW DEFINITION ON
  OBJECT::dbo.__pbps_lock`. That object grant makes the table visible and
  nothing else; the database-wide grant would also show every other schema's
  objects and module definitions, which DECISIONS 505 keeps hidden (measured:
  another schema's procedure definition stays `NULL` under the object grant
  and appears under the database one). Once the table is visible, the next
  `doctor` names its `SELECT`. A `DENY` through a role overrides that grant,
  and the message says so. The name is looked up untyped first: a visible
  object of another kind there, such as a view, reads `NULL` from the
  table-typed lookup too, and no grant can make it the lock table, so it is
  unexplained.
- **One statement in the remedy, the explanation in the message.** The
  principal is the whole quoted placeholder (`"<database role>"` or
  `"<database user>"`). The message says to replace it, quotes included, with
  the name quoted as an identifier. pbps does not escape a name it does not
  know.
- **`permission.unknown` names no statement.** Which of its reads failed is not
  carried that far, so the advice moves to the message, and the remedy is
  `pbps doctor` against the same target.

Rejected: classifying the failure from its SQLSTATE or error text, which
cannot say whether the table exists. Also rejected: a single conditional
batch, whose quoting and no-write behaviour would need measuring for an
arbitrary principal.

Pinned by:
- `a_failed_read_is_remedied_in_the_connected_engines_words` and
  `a_lock_question_that_cannot_be_asked_names_no_grant`
  (`crates/pbps-cli/src`);
- `doctor_tells_a_role_that_cannot_read_the_lock_what_to_grant_in_postgres_terms`
  and `doctor_repairs_schema_access_before_an_absent_lock_table`
  (`crates/pbps-cli/tests/flow_pg.rs`);
- `doctor_mssql_lock_recovery_executes_the_emitted_statement`
  (`crates/pbps-cli/tests/flow.rs`).

Each live test runs the emitted statement with only the placeholder replaced,
and the principal's name holds a quote character.

<a id="dec-1644-1"></a>

**DEC-1644.1. SQL Server reads what depends on what through the per-object
dependency functions under the managed-schema grant; only the hidden-referrer
proof, and the rename impact report on SQL Server 2008 to 2012, read
`sys.sql_expression_dependencies`, so `doctor` advises its two grants instead
of requiring them (#1644; amends SPEC §7.4 and §9.5).**

**Context.** SPEC §9.5 asks for `VIEW DEFINITION` on each managed schema,
never on the database, and #1359 added `SELECT` on
`sys.sql_expression_dependencies` to the required list. But that view returns
**no row at all**, silently, to a login without database `VIEW DEFINITION`:
schema-scoped `VIEW DEFINITION`, or owning the schema, still reads it empty.
So for exactly the account §9.5 describes, the pull's omission closure, the
rename impact report and its `SCHEMABINDING` refusal all read "nothing
depends on anything".

**Measured**, identically on SQL Server 2017, 2019, 2022 and 2025, with a
login holding `VIEW DEFINITION` and `SELECT` on `SCHEMA::dbo` only:

| Read | Rows |
|---|---|
| `sys.sql_expression_dependencies` | none, no error |
| `sys.dm_sql_referenced_entities`, one `CROSS APPLY` over `sys.objects` | every edge between visible objects: the view's own edges as `sa`, less the referrer in a schema it cannot see |
| the same over a module whose column was renamed or dropped | Msg 207 and 2020, the read fails |
| the same inside `BEGIN TRY … END TRY BEGIN CATCH THROW; END CATCH` | every row, the stale module's table edge included, no error sent; also under `XACT_ABORT ON` inside a transaction, which stays committable |

As `sa`, the only edges of the view the functions over modules and default
and check constraints do not return are a table's own, from its computed
columns, which none of the readers below consumes.
`public` holds `SELECT` on both functions in `master`; `CONTROL` is not
needed. *Amended by [DEC-1704.1](#dec-1704-1): a `DENY` in `master` takes it
away, so `doctor` requires it.* A stale module's row has
`is_all_columns_found = 0`. A referrer in a
schema the login cannot see is dropped silently, with no row.

**Decision.**
- `catalog`'s module dependencies (the pull's omission closure and its
  default- and check-constraint checks) and the rename impact report ask the functions,
  inside `TRY`, with a `CATCH` that raises the error again: a read that fails
  is never one that found nothing. It raises with `RAISERROR`, not `THROW`,
  which SQL Server 2008 cannot parse, and the pull still reads a server that
  old.
- A column rename reports a referrer by its own rows: one that reads the column
  by id, reads every column (`is_select_all`), or could not bind all its
  columns (`is_all_columns_found = 0`). The view kept column rows only for a
  schema-bound referrer, and a row of `0` for every one, so every
  `SCHEMABINDING` module reading the table refused the rename of a column it
  never reads — which SQL Server performs (15336 only for a column the module
  reads).
- Both reads keep only a row naming no database, or this one by a three-part
  name. The functions keep another database's `referenced_id` for a reference
  into it, where the view has `NULL`, and ids repeat across databases: the
  first table of two fresh databases measured with one id on 17.0. Read as
  local, such a row bound a view over the other database's table to a local
  ledger table, and the pull left the view out.
- On SQL Server 2008 to 2012, `sys.dm_sql_referencing_entities` wants
  `CONTROL` on the referenced table (Microsoft's documented permission for
  those versions; no image older than 2017 runs here to measure it), which
  §9.5 does not ask. There the rename impact report reads the view behind the
  guard below, with the rule the view allows: every referrer that is not
  schema-bound, as before #1644, and a schema-bound one only for a column it
  names. Azure SQL, whose banner says 12.x, reads the functions. The pull's
  module dependencies ask `sys.dm_sql_referenced_entities`, which wants
  `VIEW DEFINITION` on the referencing module in every version, and are the
  same everywhere.
- The hidden-referrer proof of DEC-1462.1, and `expression_edges`, which runs
  only behind it, keep the view: only the view keeps the edge of a referrer
  the login cannot see. Both start at one guard,
  `catalog::require_dependency_catalog`, which refuses by name a login without
  database `VIEW DEFINITION`.
- `doctor` moves the view's `SELECT` out of the required list and advises it
  beside database `VIEW DEFINITION`, each with what it allows, as a
  `permission.advised` warning. The account stays ready.

**Why not require database `VIEW DEFINITION`.** It is the database-wide grant
§9.5 exists to avoid, asked of every account for the one kind of plan that
alters or drops a function or a computed column. DECISIONS 460 and 505 ask for
it only where it decides something; this does the same.

**Why not the functions without `TRY`.** One module broken by an earlier
rename anywhere in the database would stop every pull, plan and verify.
Databases carry such modules.

**What it does not see.** A referrer in a schema the login cannot see is not
in the report, as it was not before. For a plan it could block, the proof
refuses; for a report, it is the report of what this login can see.

Pinned by:
- `a_schema_scoped_account_reads_what_depends_on_what`,
  `a_reference_into_another_database_is_not_a_local_edge` and
  `a_schema_scoped_grant_satisfies_the_readiness_check`
  (`crates/pbps-mssql/tests/live.rs`);
- `only_servers_before_2014_read_a_renames_referrers_from_the_view`
  (`crates/pbps-mssql/src/impact.rs`);
- `a_hidden_referrer_refuses_the_plan_rather_than_reading_as_no_edge` and
  `doctor_asks_for_the_dml_a_declared_data_block_needs`
  (`crates/pbps-cli/tests/flow.rs`);
- `the_dependency_view_and_database_view_definition_are_advice_not_gaps`
  (`crates/pbps-mssql/src/doctor.rs`).

<a id="dec-1704-1"></a>

**DEC-1704.1. `doctor` requires `SELECT` on each per-object dependency function
the server's reads ask, asked of that function from the managed database, and
names the gap at the function (#1704; amends DEC-1644.1).** DEC-1644.1 moved the reads of `pull`,
`plan --db` and `verify` onto `sys.dm_sql_referenced_entities` and
`sys.dm_sql_referencing_entities`, and asked nothing of them because `public`
holds `SELECT` on both in `master`. A `DENY` there takes it away, and the
login `doctor` called ready then fails those reads with Msg 229.

**Measured** on 17.0, with a login holding `SELECT` and `VIEW DEFINITION` on
`SCHEMA::dbo` and a view in the managed database:

| In `master` | `HAS_PERMS_BY_NAME(N'sys.<function>', 'OBJECT', 'SELECT')` from the managed database | The read |
|---|---|---|
| nothing beyond `public`'s grant | 1 | rows |
| `DENY SELECT` to the login's user | 0 | Msg 229 |
| `DENY SELECT` to `public`, the login with no user in `master` | 0 | Msg 229 |

`GRANT` or `DENY` on either function in any database but `master` is Msg 4629.

**Decision.**
- Each function is its own entry in `REQUIRED`, `SELECT` with
  `Needed::DependencyFunction`, asked by `HAS_PERMS_BY_NAME` from the managed
  database and reported at `OBJECT::[sys].[<function>]`, each with the
  commands that read it. The probe sees the `DENY` whichever principal carries
  it, so no failure-time diagnosis is needed.
- Only where the server's reads ask it (`doctor::dependency_functions_read`).
  `dm_sql_referenced_entities` everywhere: the pull's module dependencies.
  `dm_sql_referencing_entities` only where `impact::DependencyRead::for_server`
  chooses the functions; on SQL Server 2008 to 2012 the rename impact report
  reads the view (DEC-1644.1), so a `DENY` on it there stops nothing and is no
  gap. `doctor` never sees a plan, so where the function is read it is asked
  of every project: a rename is an ordinary change, and `public` holds the
  grant until someone denies it.
- The reason names `master`, the only place the grant can change, and says it
  is missing only where a `DENY` there takes it away: the remedy is to remove
  that `DENY`, not to grant in the managed database.

**Why not advice, like the view.** The view's `SELECT` decides one kind of
plan, which is refused by name without it. These decide every pull, plan and
verify, which fail without them.

*Amended by [DEC-1717.1](#dec-1717-1): only the referenced-entities function
decides those; the referencing one is read only by an apply that renames, and
is advice.*

Pinned by:
- `a_denied_dependency_function_is_a_readiness_gap`
  (`crates/pbps-mssql/tests/live.rs`);
- `a_denied_dependency_function_is_named_at_that_function` and
  `only_the_functions_a_servers_reads_ask_are_required`
  (`crates/pbps-mssql/src/doctor.rs`).

<a id="dec-1717-1"></a>

**DEC-1717.1. `SELECT` on `sys.dm_sql_referencing_entities` is advice in
`doctor`, and an apply that renames refuses by name, before its first
statement, a login denied it (#1717; amends DEC-1704.1).** Only the rename
impact report reads that function, and only `apply`'s pre-flight runs the
report; `pull`, `plan --db` and `verify` read the referenced-entities
function alone. Required, it called an account not ready for every project,
including one that never renames.

**Measured** on 17.0: under a `DENY SELECT` on the function in `master`, the
report's read fails inside its `TRY`, and the `CATCH` re-raises it with
`RAISERROR`, so the error arrives as code 50000 with Msg 229's text. Nothing
in it says why pbps asked or where the `DENY` lives, and its code does not say
it was a permission.

**Decision.**
- `ADVISED` holds the referencing function's `SELECT`, with its reason: an
  apply that renames is refused without it. The referenced function stays in
  `REQUIRED`.
- Before the functions' read, `impact::rename_impact_reading` asks
  `HAS_PERMS_BY_NAME` of the functions that target's read asks, which sees a
  `DENY` in `master` to the login's user or to `public` (DEC-1704.1), and
  refuses with `DbError::Refused` naming each one denied, the `DENY` in
  `master` and the remedy. A table's or module's read asks only the
  referencing function; a column's asks both. Checking both for every target
  refused a table rename whose read never asks the denied one. It runs in the pre-flight before the first statement, as the report
  itself does.
- On SQL Server 2008 to 2012 the report reads the view (DEC-1644.1), so
  neither the check nor the advice asks the referencing function there.

**Why not match the engine's error.** Its code is the re-raise's 50000, not
229, and matching the text would read a server-supplied sentence. Asking
first answers the question directly.

Pinned by:
- `a_denied_dependency_function_is_a_readiness_gap`
  (`crates/pbps-mssql/tests/live.rs`);
- `a_rename_under_a_denied_referrer_function_is_refused_by_name`
  (`crates/pbps-cli/tests/flow.rs`);
- `a_denied_dependency_function_is_named_at_that_function` and
  `only_the_functions_a_servers_reads_ask_are_required`
  (`crates/pbps-mssql/src/doctor.rs`).

<a id="dec-1789-2"></a>

**DEC-1789.2. `doctor` warns that a RANGE series is running out, measured from the
newest partition that holds a row, and that a DEFAULT holds rows of a partition the
declarations give and the database lacks; the plan says neither (#1789).**
DEC-1789.1 wrote the generator that keeps a series ahead. Whether it is ahead is a
question about a live database, and the maintainer settled where it is asked
(2026-10-12): in `doctor`, against occupancy, with the horizon in `pbps.yml`.

- **Why `doctor` and not `plan --db`.** A plan reads no data (SPEC 7.2), and its
  checksum pins what it was shown. A finding that depends on which rows exist today
  has no place in either. `doctor` already reads the live database to say whether
  deploying is ready, its output is not checksummed, and a warning there changes no
  plan. SPEC 7.2 stays true as written.
- **The runway.** The catalog's frontier, the highest finite upper end among a
  parent's range partitions, against the lower end of **the newest range partition
  that holds a row**. The newest is found by `SELECT EXISTS` through the parent over
  one partition's range, newest first, stopping at the first yes. Measured on 16.15
  and 18.6, a range predicate on constants prunes the read to that one partition: the
  plan names it alone, and `pg_locks` shows `ACCESS SHARE` on the parent and on it,
  nothing else. A series with a long empty tail costs one empty read per partition,
  and a table with rows in its newest partition costs one.
- **Occupancy, not a clock.** It works for an integer key, which has no date to
  compare to, and asks the same of the same database on every day it is run, which a
  check run from CI needs. It measures what matters: a table loaded from an archive
  has all the runway it needs however long ago its series stopped, and one whose rows
  reach this month has none left when its series ends this month. The partition the
  newest rows are in counts toward the runway, since a series that ends where it ends
  has no room for the next period.
- **Nothing to say.** A table with no row in any range partition has nothing to be
  ahead of, and a series with a `MAXVALUE` partition has nothing to run out of. A
  parent whose newest rows are in a partition with no lower end (`MINVALUE`) is
  measured from that partition's upper end instead: its lower end is nowhere to
  measure from, and the upper end is where its rows could be closest to the frontier.
- **The horizon.** `partition_runway:` in `pbps.yml`, a single setting for the
  project. A plain number is a count of partitions, for every key type: a number alone
  cannot say whether it counts key values or partitions, and a count means the same
  on a `date` key and on a `bigint`. A date or time key may instead be given a width
  in `--every`'s grammar (`2month`), read by the generator's own parser
  (`parse_step_as`), so the two cannot disagree on what a month is. It is counted on
  the calendar from the lower end of the newest partition that holds a row, as the
  generator counts its steps, with a day the target month lacks becoming its last day,
  as the engine adds an interval. Absent, it is twice the newest partition's width. A
  width of time on a number is not guessed at: that parent gets an `…-unknown` finding
  saying to write a count. A width whose target would lie past year 9999, the last
  year a bound can be written in (DEC-1789.1), gets the same finding saying the
  horizon reaches past the supported calendar (#1924): there is no point for the series
  to fall short of, and no remedy that reaches one. The year is checked before the
  value is built, so no date past 9999 is computed or printed, and it holds for the
  default of twice the newest width as for a configured one. An integer key has the
  same edge at the top of its type (#2020): the default horizon, the one horizon an
  integer key is asked for as a point (a width of time is refused, and a count is no
  point), gets the same finding when its target is above the largest value of the
  `smallint`, `integer` or `bigint` the key is, in the words of the generator's own
  refusal (#1905): no larger value fits. A target exactly at the largest value is
  asked as usual, since a series can end there. There is no edge at the bottom: a
  partition's lower end is below its upper end, so the target is above rows that
  are no lower than the type's minimum. A count of partitions is never a point on
  the key's axis, so it has no calendar or type to leave, however large. **Either edge
  is `…-unknown` only for a series that ends (#2036).** The declarations are asked
  before the target is, and a declared partition with no upper end reaches any target,
  one past the axis included: a live series that ends, with such a partition declared
  and no plan applied here, gets `doctor.partition-runway` with the `pbps plan` remedy,
  whose reach says the series should run past the edge (year 9999, or the largest value
  of the type) and names no target, since there is none. A live series that already has
  the partition reports nothing, as for any horizon. Declarations that stay finite leave
  the finding `…-unknown` as before, and so does a width of time on a number, which is
  the setting being wrong and not a series being short.
- **The DEFAULT's rows.** `EXISTS` of a row in the DEFAULT inside the range of any
  declared partition the database does not have. A range the database has cannot have
  a row there, so only the declared ranges it lacks are asked about, compared by their
  bounds so that a rename does not matter. It is one statement over all of them, so the
  DEFAULT is read once however many ranges are declared. When it answers yes, one
  more read says which declared partitions hold rows, so the remedy names a partition
  that does; if that read cannot be had, the finding stands and names those it might
  be, and the remedy leaves the partition a `"<partition>"` placeholder rather than
  name one of them, since the first candidate may hold no row and the command records
  intent for the partition it is given. **A row outside every declared range is not a finding.** Whether the series is
  long enough is the runway's question, and a DEFAULT is allowed to hold what no
  partition is meant to take.
- **Privileges are the parent's.** Both questions read through the parent and filter
  the DEFAULT by `tableoid`, over the leaves of its partition tree, since a row's
  `tableoid` is the leaf's. Measured with a login holding `SELECT` on the parent alone:
  the pruned read of a range and the read of the DEFAULT's rows both answer, and
  `pg_partition_tree` answers for a DEFAULT the login may not read. A login without it
  gets `permission denied for table`, which is an `…-unknown` finding.
- **It reads rows' existence and writes nothing.** `SELECT EXISTS` returns a flag, and
  every read is `READ ONLY`, in the canonical session (DEC-1170.1) pinned to UTC
  rather than the target's zone (DEC-1916.1), so a `timestamptz` bound prints in
  UTC. Each question is a transaction of its own, because an error
  aborts a transaction and the next question would say only that. Each runs under a
  `lock_timeout` of 5 s, so a parent a rebuild holds `ACCESS EXCLUSIVE` is not waited
  for, and a `statement_timeout` of 30 s, since the DEFAULT is read whole when it holds
  nothing of the range asked.
- **Findings.** All warnings, and none counts toward `ready` or an unanswerable
  environment: a series about to run out stops no deployment.
  - `doctor.partition-runway` names the frontier, where the newest rows are, what the
    horizon asks the series to reach, and where rows past it go (the DEFAULT, or
    nowhere: the engine refuses them). Its remedy is `pbps partitions extend` with the
    newest partition's width as `--every` where the generator can spell it. When the
    declarations already reach the horizon, what is missing is a plan applied here, and
    the remedy is `pbps plan`.
  - `doctor.partition-default-rows` names the DEFAULT and the declared partitions
    whose rows it holds. Its remedy is `pbps move-rows`, since creating the partition
    moves them (DEC-1547.1) only as far as a human allowed (DEC-1788.1).
  - `doctor.partition-runway-unknown` and `doctor.partition-default-rows-unknown`
    carry a question that could not be answered, with the reason: a denied `SELECT`, a
    lock or statement timeout, a bound this reader does not know, a horizon it cannot
    read. The recorded identities being unreadable is one finding for the environment.
    Absent, empty and unreadable are three different things: a parent the database
    does not have, a table with no rows and a read that failed are a skipped parent,
    no finding and a finding.
- **Where it does not apply, nothing is said.** A parent of several key columns (no
  single frontier), a key the generator does not step (`text`, `numeric`, an
  expression), a LIST or HASH parent, a parent declared `partitions: external` (its
  partitions are another tool's), and every table on SQL Server, which has no RANGE
  partitions. A declared parent is found in the database through the recorded
  identities, as the permission question finds it, so a pending rename is followed.
- **Rejected.**
  - **`now()`.** It makes the answer depend on when it is asked and needs a date key;
    occupancy needs neither.
  - **A plan finding.** It would put a data read in a plan (SPEC 7.2).
  - **A setting per table.** The maintainer chose one key in `pbps.yml`. A table that
    needs another horizon is a case for a design of its own.
  - **An error severity.** Exit 2 on a series with three months left would teach
    people to pipe `doctor` through `|| true`.

Pinned by the arithmetic tests in `partition_runway.rs`, the query tests in
`doctor/partitions.rs`, the finding tests in `doctor.rs`,
`config_schema_and_loader_agree_on_partition_runway` and
`partition_runway_is_a_count_or_a_width_and_absent_by_default`, and the live
`doctor_warns_when_a_partition_series_is_about_to_run_out` and
`doctor_does_not_queue_behind_a_locked_partitioned_table` on 18 and 16.

<a id="dec-1806-1"></a>

**DEC-1806.1. A proven-absent declared SQL Server grant target asks for
CONTROL on its creation schema.** Asking for object CONTROL before the object
exists reports a false readiness failure even for sa and a non-sysadmin
db_owner. Measured on SQL Server 17.0.4075.5: both can create a table or view
and grant SELECT on it; schema CONTROL also authorizes those grants. CREATE
TABLE/VIEW plus ALTER and VIEW DEFINITION on the schema allows creation but
the grants fail with 15151. The new object's explicit owner is NULL and its
effective owner is the schema owner, not the creator. Silencing the check as
PostgreSQL does (428) would therefore miss a real SQL Server refusal.

After identity resolution, the target must be unconfirmed, declared as a table
or module, and absent from recorded tables, modules and role grant targets.
Membership uses the database collation. Failed recorded-state reads cannot
establish an unrecorded target. OBJECT_ID, without a table-only type filter,
must be NULL: an existing unrecorded view, procedure or function still has
object authority and may have an object DENY. Schema VIEW DEFINITION
must be held, and effective object metadata denials must not hide this target;
an unreadable denied object blocks the proof. The denial read is shared with
the delete-count proof without adding delete diagnostics to grant-only
projects. Existing, hidden, recorded, undeclared and unresolvable targets keep
the object demand. A missing creation schema remains an absent-schema finding.

`GrantedAt` carries either object rights or creation-schema rights, so a target
cannot have both answers. Missing schema CONTROL is deduplicated across future
targets and explicit schema grants. This is the securable-level CONTROL policy
of 62 applied before creation, not a general demand for CONTROL on every managed
schema: SPEC §9.5's cross-schema-transfer limitation remains. Narrower authority
through grant options is outside this change, as it is for existing targets.

Pinned by the unit test
`future_grants_share_one_schema_gap_without_hiding_existing_or_unresolved_targets`,
the SQL Server live `future_grants_tests` module, and the CLI reproduction
`doctor_accepts_future_table_and_view_grants_before_a_db_owner_bootstrap`.

<a id="dec-1925-1"></a>

**DEC-1925.1. `doctor` does not read a partitioned parent's occupancy as an
account that row-level security filters: the runway and the DEFAULT's rows are
each `…-unknown`, never "no row" (#1925).** Both questions (DEC-1789.2) are an
`EXISTS` through the parent, and row-level security filters a `SELECT`: a policy
that hides the newest rows makes the series look longer than it is, and one that
hides them all makes it look empty. Either reads as good news from a read that
could not see. This is the shape PITFALLS records as "a filtered count read as a
count of what is there", in a `doctor` warning and not a delete's guard.

- **`row_security_active(parent)`, not `relrowsecurity`.** The switch is on for
  the owner too, who bypasses it, so asking the switch would call a complete
  read unreadable (DECISIONS 329, 333). **Measured on 16.15 and 18.6**, one
  parent per case, the same `count(*)` through it: the owner reads `f` and sees
  every row; a login with `SELECT` and no `BYPASSRLS` reads `t` and sees none
  (a policy of `false`, or none at all); a `BYPASSRLS` role and a superuser read
  `f`; the owner of a `FORCE ROW LEVEL SECURITY` table reads `t` and sees none.
  With `row_security = off`, a table a policy applies to reads `t` and the
  `SELECT` itself fails, so an account that turned it off is no case of
  "not filtered".
- **The parent alone, not its partitions.** **Measured on 16.15 and 18.6**, a
  policy on one partition does not filter a read through the partitioned parent
  (`row_security_active` is `t` for that partition and the parent's count is
  complete), as DECISIONS 346 found for a delete's count. Both questions read
  through the parent, so the parent is the relation that is asked. Asking every
  partition would call a complete read unreadable, and refuse a valid check.
- **At the read, not at the lookup.** The answer is carried in `Found`, and
  `held`, through which every `EXISTS` goes, refuses when it is set. A parent
  the question does not apply to, one with no DEFAULT, a declared range the
  database has already, a series with no upper end: none of these reads a row,
  and none is turned into a finding by the account's policy. NULL from the
  function (the parent dropped under the read) is a failure to answer, not
  "not active".
- **The reason says what to do.** "row-level security is active for this account,
  so occupancy cannot be read", and that the check be run as a role the policies
  do not apply to; the remedy stays the re-run `doctor` has for every
  `…-unknown`.

Pinned by the unit test
`a_parent_row_level_security_filters_is_refused_before_any_row_is_read` and the
live `doctor_does_not_read_partition_occupancy_through_row_level_security` on 18
and 16: six parents, read as a superuser, a login that owns none of them, their
owner and a `BYPASSRLS` role.

<a id="dec-1817-1"></a>

**DEC-1817.1. `doctor`, `status` and `explain` call an environment
`unreachable` only when connecting failed.** After DEC-1804.1 gave `verify` the
step-tagged IDs, the same three-command catch-all remained: an `Err` from the
ledger read, after the connection had succeeded, set the public state to
`unreachable`. A damaged or newer snapshot and a denied `SELECT` on the ledger
are not a network fault, and the remedy for one sends the operator to the wrong
place.

The decision is `ReadStep` in `engine.rs`, read by all three commands:
`Connect` names `unreachable`, and every read of a server that had already
answered, whatever its error, names `unreadable`. The state is `unreadable`
because its finding, `state.unreadable`, is the ID `verify` and `state list`
already give a ledger that cannot be read; no new ID is added. `doctor` and
`status` map it as they map their other states, and `explain` reports it in
`target.state` beside the plan, which it still renders. Exit codes keep their
meaning: `doctor` exits 1 as it does for `unreachable`, `status` and `explain`
exit 0.

The boundary is the step, as in DEC-1804.1, not a parse of engine text:
malformed and future-version snapshots and a denied read are one state, and
the cause stays in the detail. The typed cause and its remedy remain #1405.
Absent and empty ledgers stay `uninitialized` in all three commands.
`doctor`'s unreadable lock stays `lock-unknown`, and `status` keeps its
`lock_unknown` field; `explain` has neither, so a lock it could not read is
`unreadable` there, with the cause in the detail. Rejected: three per-command
spellings, which is how the defect was copied three times.

Not changed: `status` still records a failed catalog read of a reachable
server as `unreachable` through `record_unreachable`, which several tests pin
and which keeps the ledger facts already on the row. That is a catalog read,
not the ledger, and is left to #1405.

<a id="dec-3216-1"></a>

**DEC-3216.1. `status` calls a catalog it could not read `catalog-unreadable`, never `unreachable`.**
DEC-1817.1 left one case behind: after the ledger was read, `status` read the
managed catalog and the declared rows, and an `Err` from either set the state
`unreachable` through `record_unreachable`. The server had answered and its
ledger had been read, so the remedy for `unreachable` (look at the network, the
address, the credentials) sent the operator to the wrong place, the same
mislabel one step later.

The decision is a third `ReadStep`, `Catalog`, whose state is
`catalog-unreadable`. `Connect` is still the only step that names `unreachable`.
Its finding is `environment.unreadable`, the ID `verify` already gives a managed
catalog or row read that failed (DEC-1804.1); no new ID is added. The read error
is the detail, as it was. Exit codes keep their meaning: `status` exits 0.

Why a state of its own and not `unreadable` with a step-specific detail:

- `unreadable` is the ledger's state, `state.unreadable`, and its remedy is
  `pbps state list`. A catalog the login cannot read has a different remedy
  (grant the read on the catalog or the declared tables), and `verify` already
  splits the two IDs (`state.unreadable`, `environment.unreadable`) for the same
  reason. One state would give `status` a vocabulary `verify` does not have.
- A `catalog-unreadable` row has read its ledger, so it keeps the ledger's facts
  (last entry, a failed deployment, a staged checkpoint). An `unreadable` row
  whose ledger entry could not be fetched has none. The uncomparable record below
  is also `unreadable`, yet it keeps the facts read before the comparison. So a
  consumer reads `last_entry` itself rather than infer its absence from `state`.

`record_unread` keeps what is already on the row, as `record_unreachable` did
(DECISIONS 192). Its old guard `previous_state != "unreachable"` stopped a row
that already said the failure from recording it again beside itself. It now
compares with the state being recorded. No path can reach it with a row already
in a read-failure state, since a failed connection, ledger or `introspect`
returns first, so the guard is defensive and the new state is the one it names.

The comparison of the recorded rows with the live ones can also fail
(two recorded spellings of one row). Nothing was unreadable on the server: the
recorded state cannot be used, so that failure takes the ledger's step and the
`unreadable` state, not the catalog's. It was `unreachable` before.

The boundary is the step, as in DEC-1804.1, not a parse of engine text. Swept and
unchanged: `doctor` and `explain` read no catalog into a state (`doctor`'s
catalog checks have findings of their own, `permission.unknown` and
`resolver.discovery-unknown`; `explain` reads the lock and the ledger, both the
`Ledger` step), and `state list`, `state show`, `state diff` and `state export`
name `unreachable` only for the connection. This replaces the last paragraph of
DEC-1817.1, which left the catalog case to #1405; the typed cause and its remedy
remain #1405.

Measured on the engines (the grants a login lacks while its ledger read
succeeds): PostgreSQL 16 and 18, `permission denied for table product` for a
declared table's rows, and `REVOKE SELECT ON pg_catalog.pg_class FROM PUBLIC`
for `permission denied for table pg_class`; SQL Server, no `SELECT` on the
declared table, and `DENY SELECT ON OBJECT::sys.sql_modules` for
`The SELECT permission was denied on the object 'sql_modules'`.

Pinned by the unit tests
`a_catalog_that_cannot_be_read_is_neither_unreachable_nor_an_unreadable_ledger`
and
`a_failed_row_read_is_the_catalogs_step_and_an_uncomparable_record_the_ledgers`,
and by the live `catalog_read_failures_are_not_unreachable_environments` on
PostgreSQL 16 and 18 and SQL Server, with the refused-connection control
`connection_failures_stay_unreachable_environments`.

<a id="dec-3443-1"></a>

**DEC-3443.1. `doctor` splits in two: a plan-free core, and `doctor --plan
<file>`, which asks the rights the plan's statements spend (#3443; amends
decisions 38 and 294).** Decision 38 promised that `doctor` reimplements
nothing. It then predicted, from the declarations and the recorded state, every
right an apply might spend, ran the differ in memory to stop over-demanding
(DEC-678.1), and copied the connected planner's normalization (DEC-1511.1). Its
predictions were wrong in both directions: #678, #1511, #1717 and #1806
over-demanded, and decision 62's account was declared ready and then failed at
its first `GRANT`.

The core answers what every apply needs and no plan decides: the connection
and its state (DEC-1817.1); dialect, edition and capabilities; `validate`; the
ledger and the lock, their shape and access, the create-time right while
either is absent, and the timeline migration (DEC-416.1, DEC-822.1); the catalog
reads `plan --db` itself makes (DEC-1644.1, DEC-1704.1); the partition runway
(DEC-1789.2, DEC-1925.1); keys and input paths. Its plan-free prediction stays
until the part of #3443 that removes it; this entry adds the other half.

`doctor --plan <file>` needs `--env` or `--db` and refuses `--paths-only`. It
reads a saved plan through the checks `apply` makes (`saved_plan::decode`, then
`admit` with the file's own checksum, since nothing runs here), lowers it as
`apply` does, and connects as the target. It asks, in apply order, for each
statement's demand (DEC-3443.2), for the core's ledger and lock rights through
the core's own question, and for `SELECT` on each table whose rows
`SavedPlan.data` reads back (decision 510), with `USAGE` on its schema, since
the read names the table. A demand on a securable a rename
earlier in the plan moved is asked under the name the database has now. It is
not part of `plan --db`: the apply login is often not the planning login, and
`plan --db` keeps its round trips.

Findings are grouped by right and securable: one `permission.missing` each,
naming the first change that spends it and how many more do. A change is
named by its whole range of statements ("statements 3–4 of 10"): its arm
states what the change spends, not which of its statements spends it. A
securable the database does not hold is `securable.absent`, not a gap in
rights; so is the ledger's schema, which every apply needs, and an extension
version the target does not offer. A right
the statement survives without is `permission.advised`, a warning: `ANALYZE`
warns and skips a table its role does not own. A right an earlier creation in
the plan meets is not asked and is listed as a `permission.held-by-creation`
note. These are findings of a plain report, not a new `data` shape, so the
published envelope schema does not move. A plan it cannot read or admit, an
unreachable target, or an engine with no answer yet (SQL Server and SQLite in
this part) exits 1. A gap or an absent securable exits 2; all held exits 0.

The questions are batched, so their round trips do not follow the statement
count: one question finds every schema, relation, type, routine, extension
and text search object by kind and name, and the database for an extension
install, and asks each demand of it (a missing row reads as absent, never as
not held); one per table a statement reads the referrers of finds every
foreign key to it or to a table above it, as `delete_reaches` does; grant authority reuses the plan-free
question per granted object (decision 428), and a revoke's original grantor
is one catalog question per role the plan revokes from (decision 483). The
catalog question binds six parameters per demand and is split at 1,000
demands, far inside the protocol's 65,535. It runs on the empty search path
every connection pins (DEC-1564.1), where `format_type` spells a routine's
argument types as the plan saved them. Rejected: one round trip per statement, and readiness
inside `plan --db`.

Two limits are kept, each stated where the finding is read:

- **The read-back asks the whole table.** `SavedPlan.data` carries each
  table's key scope and no column list, so the read-back demand is `SELECT`
  on the table, held by the table privilege or by every live column's. A
  login that holds `SELECT` only on the declared columns is over-asked: the
  finding names a remedy wider than the apply needs. Carrying the read
  columns in the plan would move its format version.
- **What a pre-flight probe reads that `EXPLAIN` cannot see is a note.**
  See the probe rule below.

**The probe rule.** A pre-flight probe is checked by `EXPLAIN` of `apply`'s
own probe list, never by a condition copied into the demand arms. Review
round 1 found the copied probe reads drifting from what the probes read (a
unique index, a numbering conversion, the read-back), and three more gaps of
the same class turned up while verifying; the maintainer chose to stop
copying. One function, `deploy::preflight_probes`, makes the list `apply`
runs and `doctor --plan` explains: the vetting, the requirement columns, the
judging of the table expressions and the skip while one is unjudged, then
the dialect's probes. `apply` runs each and counts, unchanged; `doctor --plan`
explains each, in the same read-only probe transaction, over the state the
ledger last recorded. `EXPLAIN` checks the privileges a query needs as
running it does, and reads no row (DEC-3443.2).

- **`EXPLAIN` of a probe's own text checks nothing on PostgreSQL.** The
  row-security guard (DEC-1172.3) wraps nearly every row probe as `CASE WHEN
  row_security_active(...) THEN NULL ELSE ... query_to_xml('<the read>')`, so
  that no policy function runs before the guard admits it, and `EXPLAIN`
  plans the guard, never the text. Measured on 16 and 18, as an owner that
  revoked its own `SELECT`: `EXPLAIN` of the wrapped probe succeeds, `EXPLAIN`
  of the read and the wrapped probe run both fail with `42501`. So the probe
  carries what to explain (`pbps_dialect::Explain`), set where the guard is
  made: the read itself, or the guard and the read it hides.
- **The guard is asked first, behind a fence, in the read's transaction.**
  It reads the catalog only. With row security in force the probe is a
  `preflight.unchecked` note, as `apply` gets NULL and leaves it unchecked;
  only otherwise is the read explained. Explaining the read unasked plans it
  under the policy, and planning runs an immutable policy function:
  measured, a policy function that raises fails `EXPLAIN` with `P0001`. The
  guard and the `EXPLAIN` share one read-only transaction that first sets
  `row_security = off` (`Explain::Guarded.fence`), so a policy enabled by
  another session after the guard is asked runs nothing either. Measured on
  16 and 18 as a login with `SELECT`: with it off, `EXPLAIN` of a read a
  policy would filter fails `42501` ("query would be affected by row-level
  security policy") in the rewriter, before planning, where the same
  `EXPLAIN` with it on fails `P0001`; `row_security_active` still answers
  true behind it; a table without a policy is explained as before, `42501`
  for a missing grant. The refusal is `42501` too, so such a read reads as
  a missing right, never as a clean answer.
- **A routine only the review admits is not evaluated.** `apply` admits the
  routines the plan pinned and checks the pins against the database before
  each probe (`Approved::check`); `doctor --plan` checks no pin, so its
  admission defers (`RoutineAdmission::deferring`), as `plan`'s does: a
  probe list that would rely on the review is a `preflight.unchecked` note,
  and no `EXPLAIN` plans such a routine. Checking the pins here instead
  would need the target and the managed state `apply` carries; deferring
  is one call and evaluates nothing unapproved.
- **A read the catalog assembles at run time is not checked.** A probe whose
  read still calls `query_to_xml` runs SQL text it builds when it runs, this
  engine's only way to run generated SQL inside one `SELECT` (DECISIONS 325):
  the delete's count of its referrers, the DEFAULT and range probes of a
  partition, a key's count under a collation. It is a `preflight.unchecked`
  note. It is found by that call, after every probe is built, with no list of
  builders, read as SQL tokens: the call spelled inside a quoted name, a
  value or a comment is none, so a unique index on a column named
  `x query_to_xml( y` is still checked. The call is written by nine pieces
  that sixteen probe builders combine, some only when a collation is asked,
  so a mark carried by each builder could fall out of step with its text. Where a statement makes the same read, the read stays that
  statement's demand (DEC-3443.2).
- A `42501` is `permission.missing`, naming the probe by its description,
  without the server's text (DECISIONS 455). Any other failure is a
  `preflight.unchecked` note, as `apply` leaves such a probe unchecked, and so
  is every probe `apply` skips. `doctor --plan` does not judge the data: with
  the right held it is clean though `apply`'s count may still refuse.

<a id="dec-3443-2"></a>

**DEC-3443.2. Each engine states a change's demand beside its emitter, in one
match over `Change` that no wildcard may shorten (#3443).** A demand kept in
`doctor` had to be remembered for each new change kind on each engine, and
review is what found it missing. Now `pbps_pg::emit::demands` matches every
family and every variant by name. A kind added without an arm fails to build
(E0004). The module starts with `#![forbid(clippy::wildcard_enum_match_arm)]`:
the workspace lint is only `warn` and can be allowed locally, which `forbid`
refuses, and a source test pins the attribute, the absence of
`Change::<Family>(_)` arms, `_ =>`, `matches!` and `if let Change`, and one arm
per variant counted against the variants `pbps-model/src/change.rs` declares.

A demand is the engine's own word on an engine-free securable
(`pbps_db::doctor::Demand`): a privilege, ownership (PostgreSQL authorizes DDL
by ownership, decision 289), the right to drop (the object's or its schema's
owner), grant authority, a revoke's original grantor, or the right to run an
extension version's script, for an install or an update.
Each arm also states the securables its change brings into being and the
renames it makes, a numbering source put on a column its sequence among
them. A later ownership demand on a created securable is met without a
question, since its creator owns it. Grant authority on it is still asked,
marked created: creation gives the grant option but not a privilege the
server lacks, so `MAINTAIN` before PostgreSQL 17 is missing there as the
plan-free check says for a future target, and anything else is held. Asked of
an existing column's sequence, a column that owns none is absent, as the
emitted `GRANT` fails on it. A `serial-sequences` revoke asks the original
grantor's authority over each `USAGE` entry on the table's owned sequences,
the ones the emitted `REVOKE` visits: on a partition, its root's, found
through `pg_partition_root` as the emitter finds them. Every privilege spent
on what the plan creates is still asked, marked created, and answered against
the deployer's default ACL (decision 484): creation gives ownership, and
ownership gives `ALTER`, `COMMENT`, `GRANT` and `DROP`, never a privilege.
Measured on 16 and 18 under a default ACL that leaves the owner out (granted
to another role, since an empty one sets nothing): the owner is refused
`USAGE` on its new type in a column, `USAGE` on its new sequence, `SELECT` on
its new table, and `CREATE FUNCTION` itself, whose validator checks `EXECUTE`
on the routine it has just made; `ALTER`, `COMMENT`, `GRANT` and `DROP` stay
its own. So is a privilege on what the same change creates, as the move
beside a DEFAULT inserts into its new partition. The default ACL is merged
as the engine merges it (`aclmerge`): an empty global entry adds nothing, so
the schema's entry stands alone or, with none, the engine default. A read a statement
makes is stated in its arm; a read only a pre-flight probe makes is not,
since `doctor --plan` explains the probes themselves (DEC-3443.1). The reads
that stay demands are the statements' own: the delete's guard counting its
referrers (`still_referenced`), the move out of a DEFAULT allowed to take rows
reading what references them, the numbering block reading the column, and a
conversion reading the old source's counter. A dropped foreign key is reported
so a later statement does not read through it (decision 513).
Statement-level reads come from the typed statement fields (`drop_guard`).

Every demand shape was run on PostgreSQL 16 and 18 as a narrow login, once
with each part withheld and once with all of them, by
`demands3443::each_demand_shape_is_necessary_and_sufficient_on_16_and_18` in
`pbps-pg`'s live tests; the demands follow what was measured:

- `ALTER TABLE`, `COMMENT ON`, `ALTER TYPE ... ADD VALUE`, `ATTACH` and
  a `DETACH PARTITION` that renames the clones it leaves (both tables; a
  plain one needs the parent's owner alone, and `USAGE` on the partition's
  schema to name it), `DROP TRIGGER ... ON` and a retype that
  rebuilds its indexes: ownership, and `USAGE` on the schema.
- `DROP TABLE`, `DROP TYPE`, `DROP FUNCTION`: the object's or the schema's
  owner.
- `CREATE TABLE`, and `SET SCHEMA` at its destination: `CREATE` on the
  schema.
- A declared type in a column: `USAGE` on the type. A foreign key:
  `REFERENCES` on the parent's columns.
- A copy of a rebuild: `SELECT` on the source columns its recipe reads and
  `INSERT` on the target columns it lists, as `copy_table_rows` writes them;
  a column the rebuild drops is neither, and a copy that reads no column
  reads any one (`SELECT` on any one column allows it). A row delete:
  `DELETE`; its guard locks the row `FOR UPDATE` first, `UPDATE` on any one
  column, the key or not (measured with the emitted block as a non-owner:
  `SELECT` and `DELETE` alone are refused "permission denied for table");
  and `SELECT` on each referencing child's key columns, as the apply login.
  `ANALYZE`: runs either way, so its ownership is advice.
- A row insert, update or delete reads the key and every recorded cell it
  compares, before or after the write: `SELECT` on exactly those columns,
  `row_reads`, by the predicate the emitter writes them with (`compares`: a
  typed value, or a default that is a constant). Measured with the emitted
  delete on 16 and 18: `SELECT` on the key alone is refused where its
  `WHERE` holds another recorded cell.
- An insert calls `nextval` on the sequence each DEFAULT of a column it
  leaves out depends on: `USAGE` or `UPDATE` (`NEXTVAL`; measured on 16 and
  18: `SELECT` is refused, and an identity needs neither, its sequence being
  the engine's to call). `Securable::Numbered` is answered from the catalog's
  dependencies of `pg_attrdef`, so a partition's DEFAULT gives its root's
  sequence (DEC-2202.1); named by OID, it needs no `USAGE` on that sequence's
  schema (measured). The columns the insert supplies are
  `data_triggers::row_write`'s, the one list the emitter stamps its
  statement with and apply's guard judges DEFAULTs by. A `serial` column the
  plan creates gives a sequence the catalog does not hold yet: an insert
  leaving it out asks that sequence as created (`Demands::serials`).
- "Any one column" is `Securable::AnyColumn`, asked with
  `has_any_column_privilege`: held on the table or on one of its columns.
- `LOCK TABLE` checks a table privilege, never a column's, even for the
  table's owner, measured on 16 and 18 for every mode as a non-owner and as
  an owner that revoked its own: `ACCESS SHARE` any of `SELECT`, `INSERT`,
  `UPDATE`, `DELETE` or `TRUNCATE`; `ROW SHARE` and `ROW EXCLUSIVE` any of
  `INSERT`, `UPDATE`, `DELETE` or `TRUNCATE`; every stronger mode any of
  `UPDATE`, `DELETE` or `TRUNCATE`. A lock that recurses to partitions or
  inheritance children checks only the table it names. `crate::lock::Mode`
  holds each mode's SQL and right, asked as one privilege word that
  `has_table_privilege` and the default ACL read as "any of". `MAINTAIN`,
  which also allows every mode from PostgreSQL 17, is not asked: an owner
  holding only it is over-asked.
- Every lock apply takes is asked on exactly the tables it locks, which the
  site computes once for both: the emitter's `numbering_locks` and
  `detach_renames` (`ACCESS EXCLUSIVE`) and a move out of a DEFAULT
  (`SHARE`); and the guards the driver runs around a statement, read from the
  same statement fields it reads them from: a drop requirement's
  `drop_requirements::lock_targets` (`ACCESS EXCLUSIVE` on the parent it
  detaches from and the table); the data-trigger guard's `guarded_write`
  (`ROW EXCLUSIVE` on the written table, and on every relation its closure
  reaches, `Securable::Reached`, found by the guard's own walk with nothing
  locked or judged, `reached_relations`, each with `USAGE` on its schema, all
  asked in one catalog query by the OIDs the walk found);
  a rehearsed statement's `adoption::hold_locks`; a rebuild copy's
  `rebuild::window_lock`; and a retained expression's `retained::held_lock`
  (`ACCESS SHARE`, before the first statement). A foreign key the plan drops
  before the write is still followed: over-asked. A write's table and the
  columns it names are folded back through the plan's renames by
  `RowWrite::renamed`, the translation apply's guard spells a planned write
  with, so an update's `ON UPDATE CASCADE` is followed from the updated
  column's old name.
- A `GRANT` or `REVOKE`: ownership or the privilege with grant option, and
  `USAGE` on the target's schema whether or not the plan creates the target
  (measured: a login with `CREATE` and no `USAGE` creates a table and is
  then refused the `GRANT` on it, "permission denied for schema"). It comes
  from the one rule of decision 294 that every qualified name takes, not
  from the grant's own question; a grant on a schema names none. A
  `serial-sequences` grant or revoke also names each sequence the emitter
  finds on the table's partition root, in its own schema: `USAGE` there,
  answered from the catalog (measured: a `GRANT` on a sequence in a schema
  the login may not use is refused).
- Creating an object needs `CREATE` on its schema and not `USAGE`; naming
  it again does (measured on 16 and 18: a configuration is created and its
  first `ADD MAPPING` refused, "permission denied for schema", and so is a
  `COMMENT` on a table just created). So decision 294's rule takes what a
  change creates where a later statement of the same change names it: the
  emitter writes every name qualified and quoted, and a second statement
  holding that spelling names it. A mapping names each dictionary too, in
  whatever schema it is: `USAGE` there, from `search::mapping_steps`, as
  the emitter writes them.
- A drop that detaches its table first asks the parent's owner and the
  drop's right: `DETACH PARTITION` needs the parent's owner alone (measured
  on 16 and 18: a login owning the parent and neither the partition nor its
  schema detaches it), and the schema's owner may drop.
- A `GRANT` or `REVOKE` earlier in the plan changes what is held for its
  grantee. The walk records each one's securable and grantee, and a demand
  on that securable spent after it carries the grantees (`regranted`); the
  engine answers it `Unverified` where the account inherits the privileges
  of one of them (`pg_has_role(..., 'USAGE')`), held or missing alike, which
  `doctor --plan` reports as a note and counts as a check it could not make.
  Bare membership is not enough: a membership granted `INHERIT FALSE`
  (PostgreSQL 16 and later), or held by a `NOINHERIT` login before 16, passes
  nothing of the group to the login, so a grant to that group changes neither
  what the login holds nor what apply spends as it (round 9, measured on 16
  and 18); the ownership and default-ACL questions already ask `USAGE`. Not
  tracking the effective rights is the smaller route: it needs no model of
  grants through roles, and a plan that changes the rights it spends later is
  rare. A table found when the question is asked (referrers, a closure) is
  not matched. The grantees are bound as one JSON array: a role's name may
  hold the comma a list would be split on.
- A missing right carries a remedy, as SPEC §14.1 promises every doctor
  failure (rounds 10–11): either a **statement** or an **instruction**, never
  a guess at a statement. The engine writes it where the answer is made
  (`Remedy`, `pbps-pg/src/doctor/remedy.rs`), while the right and the
  securable are still structured; the CLI only renders it. Round 10 parsed the
  answer's display text back into a statement, and each of its findings was
  one case of that: a name shown with its backslash doubled, a `GRANT` on an
  object the plan has not created, an "UPDATE, DELETE or TRUNCATE" list
  printed as one privilege, an `ALTER EXTENSION ... OWNER TO` that PostgreSQL
  does not have, an install that had already been resolved to another right.
  - A statement is written only from the raw names, quoted by the dialect
    (a control character by its code point, so it stays one line), in a form
    a live test runs on 16 and 18 (`remedies3443`): `GRANT <word> ON TABLE`,
    its column form, `GRANT USAGE|CREATE ON SCHEMA`, the `WITH GRANT OPTION`
    forms of both, and `ALTER TABLE|SCHEMA ... OWNER TO`. A privilege list
    is repaired by its first word, taken from the structured list.
  - Everything else is an instruction naming what to do and who can: a type,
    routine, search object or extension owner (no `ALTER EXTENSION ... OWNER
    TO` exists; the others are not measured), the authority to give a new
    object to its owner or to revoke another's entry, an install (a trusted
    version needs `CREATE` on the database, an untrusted one a superuser), a
    privilege on a sequence, a derived securable or an "any one column"
    demand, and every right an answer reached through the account's own
    default privileges (`ALTER DEFAULT PRIVILEGES`, since the object does not
    exist to be granted on).
  - Names in an instruction are shown through `Escaped`, as in every message.
  - The account is the quoted placeholder the lock's remedy prints, filled in
    by the operator, who runs the statement as a role allowed to. The gaps of
    every apply (the ledger and the lock) use the same writer. The plan-free
    `doctor`'s `permission.missing` has no remedy yet; sharing this path with
    it is a follow-up.
- A numbering source put on a column (an identity or an owned sequence, by
  `AlterColumnNumbering` or with `AddColumn`): ownership and `CREATE` on the
  table's schema, which the sequence goes into, an identity's too; and
  `SELECT` on the column, which the block reads to continue past its values.
  One retuned in place, or given up, needs neither. Every sequence such a
  change touches is one of three, and each demand names which
  (DEC-3443.2): the sequence before the change (`Securable::Replaced`,
  found through `pg_depend` as `pg_get_serial_sequence` finds it); the one the
  change creates (`Securable::Grant` of the column, asked of the default ACL,
  since the catalog does not hold it yet); and the one it removes with its
  DEFAULT.
  - A conversion between two sources counting the same way reads the old
    one's counter: `SELECT` on `Replaced`. A walk answers it as created only
    where an earlier change of the plan created that sequence.
  - The block moves the new sequence past the column's values with `setval`,
    even of an empty table: `UPDATE` on it, of the default ACL (measured on 16
    and 18: `USAGE` and `SELECT` alone are refused).
  - A `serial` added with `AddColumn` is a DEFAULT of `nextval`: a table with
    rows evaluates it for each of them (`USAGE` or `UPDATE` on the new
    sequence), and an empty one evaluates nothing (measured on 16 and 18).
    Nothing in the change says which it is, and doctor does not count rows, so
    the right is asked either way. Limit: a login without it is over-asked for
    an empty table.
  - A `serial`'s sequence is given to the table's owner before it is linked to
    the column (`give_to_table_owner`, the only `OWNER TO` a plan's
    statements write). `Right::GiveToOwner` on the table asks what PostgreSQL
    checks: `SET` on the owning role (membership alone before 16, from the
    engine's source and not measured here) and that role's `CREATE` on the
    schema, which owning a table in it does not give. Measured on 16 and 18:
    a login that only inherits the role passes the table's ownership check and
    is refused, as is a role without `CREATE`. A table the plan creates is the
    login's own, so the demand is met by its creation.
  - The walk carries, per column, the DEFAULTs the plan removes or replaces
    (`Demands::defaults_gone`: a conversion away from a `serial` or a default,
    `AlterColumnDefault`, `DropColumn`) and the `serial` sequences it has
    created and kept. `Securable::Numbered`, answered from the pre-plan
    catalog, treats a gone column as supplied, folded back through the plan's
    renames; a removed `serial` leaves the list of created sequences. A
    DEFAULT a plan sets that calls `nextval` of its own text is not followed.
- A partition made beside a DEFAULT: `SELECT` on the parent, which `LIKE`
  reads; `SELECT` and `DELETE` on the DEFAULT, whose rows of the range are
  counted `FOR UPDATE` (`UPDATE` on any one column) and moved with
  `DELETE ... RETURNING`; and
  `INSERT` into the new partition, answered from the default ACL. Allowed to
  move rows, it reads the key columns of every table referencing the DEFAULT
  or a table above it.
- `EXPLAIN`, the probe rule's check: it needs what running needs, and reads
  no row. The foreign key probe's read needs `SELECT` on the parent's columns,
  a row count any one column, a unique index's count its key columns, where
  another column held does not do; a conversion that fails on a stored row
  (22P02) fails run and not explained (`explain_reads_no_row`).
- The read-back of declared rows: `SELECT` on the table and `USAGE` on its
  schema.
- `ALTER EXTENSION ... UPDATE`: ownership, and the install rule for the target
  version, measured on 16 and 18 by `extension_provider`'s
  `the_connected_role_may_update_what_it_owns_and_nothing_else` and
  `the_privilege_rule_is_what_the_engine_does_for_each_kind_of_control_file`:
  a superuser, a version whose control file asks for no superuser, or a
  trusted one with the database's `CREATE`. An install asks the same rule.

**Measured corrections.** Four demands differ from what was expected, each
measured on 16 and 18 by
`demands3443::each_demand_shape_is_necessary_and_sufficient_on_16_and_18`:

- `CREATE INDEX`, and the index of `ADD UNIQUE`, a primary key or an
  exclusion constraint, needs ownership *and* `CREATE` on the table's schema:
  `DefineIndex` checks `CREATE` there again even for the table's owner. A
  retype that rebuilds existing indexes does not.
- A trusted `CREATE EXTENSION` needs `CREATE` on the database only: its
  script runs as the bootstrap superuser, so `CREATE` on the target schema is
  not checked. An untrusted one needs a superuser.
- An identity put on a column needs `CREATE` on the table's schema, as an
  owned sequence does: the engine makes the identity's sequence there and
  checks it (`ADD GENERATED ... AS IDENTITY`, in `ALTER COLUMN` and in
  `ADD COLUMN`).
- `CREATE TRIGGER` needs `TRIGGER` on the table and `EXECUTE` on its
  function, both measured, but only `TRIGGER` is demanded. The function is
  named only inside the definition, which this tool does not parse (ADR-0009
  §1), and PUBLIC holds `EXECUTE` on a new function by default. A function
  whose `EXECUTE` was revoked from PUBLIC fails the apply with no finding.

**Measurement gaps.** `ALTER EXTENSION ... SET SCHEMA` is not measured: a
login owns only an extension it installed itself, so the fixture cannot hand
it one; its demand (ownership, and `CREATE` at the destination) follows the
engine's documentation. A role change has an empty arm and spends nothing
here: the PostgreSQL emitter refuses every role change as a by-hand step
(ADR-0010 §3), so no `CREATEROLE` or `ADMIN` demand is stated or measured.

Rejected: a required parameter on `Statement::new`, since probes
and ledger writes are not statements of a change; and a trait method alone,
since a body that ignores a new variant still compiles.

<a id="dec-3443-3"></a>

**DEC-3443.3. A rename asks `CREATE` on its schema for exactly the kinds the
engine asks it for (#3443).** PostgreSQL's `AlterObjectRename_internal` and
`RenameRelation` check `CREATE` on the object's namespace, even for its owner
and even within one schema; `ALTER TYPE ... RENAME` and the renames of a
column, a constraint, an enum value, a trigger and a policy check ownership
alone. `moved` asked for `CREATE` only when a rename changed schema, so a
same-schema rename of a table or a text search object passed `doctor --plan`
and was refused by `apply`. Measured on 16.15 and 18.6, identical, as an
owner holding `USAGE` and no `CREATE`, over the statement the emitter writes
(`demands3443` holds the cases that run; the table is the whole sweep):

| Rename | Without `CREATE` | Asked now |
|---|---|---|
| table, partition, partitioned table | refused | `CREATE` on the schema it ends in (`RenameTable`, always) |
| text search configuration, dictionary | refused | `CREATE` (`RenameSearch`; it never leaves its schema, DEC-2728.5) |
| sequence | refused | `CREATE`, where a retune names the owned sequence afresh (`sequence_renamed`) |
| index | refused | `CREATE`, where a detach renames an index clone (`detach_renames_index`) |
| view, materialized view, function, procedure, aggregate, collation, statistics | refused | no change renames them |
| type (enum, domain, composite), enum swap | accepted | none (a move to another schema still asks, `moved`) |
| column, table constraint, enum value, trigger, policy | accepted | none |
| schema | refused: `CREATE` on the database | not planned |

A constraint clone's rename in a detach asks none: `ALTER TABLE ... RENAME
CONSTRAINT` is among the accepted. A new rename arm states its schema right
by this table.

<a id="dec-3443-4"></a>

**DEC-3443.4. `USAGE` is asked on the schema a rename moves into, where a
statement names an object there (#3443).** A move that also renames is two
statements: `ALTER TABLE old.t SET SCHEMA new`, then `ALTER TABLE new.t RENAME
TO u`. The first names the schema bare, and `CREATE` on it is all the engine
asks (measured on 16.15 and 18.6: a table moved alone with `CREATE` and no
`USAGE` succeeds). The second names the table qualified by the new schema, and
fails without `USAGE` there (measured: an owner with `CREATE` and no `USAGE`
is refused, and passes with it). The same holds for a type moved and renamed.
`with_schema_usage` derived `USAGE` only from the securables a change names,
which are the old schema's. It now also asks it for the schema of each rename's
target when any emitted statement holds that schema as `"schema".`, the
spelling the emitter gives every qualified name. A rename within one schema,
an enum rebuild's swap (both names in the type's schema) and a detach's or a
retune's renames add nothing, since those schemas are already named. A test
walks the emitted statements of the moves, the swap, a detach, a retune and a
search rename, and requires `USAGE` on every schema they name an object in.

<a id="dec-3443-5"></a>

**DEC-3443.5. A rename the statement skips where the name is already right
asks nothing, found in the catalog as the statement finds it (#3443).** A
detach renames an index clone `IF c <> new name`, and a retune renames an owned
sequence `IF parse_ident(seq) <> ARRAY[schema, new name]`; both rename checks
need `CREATE` (DEC-3443.3), but only when they run. The demand now carries
`Demand::renaming`, the object and the name the statement gives it. `doctor
--plan` resolves the clone as the emitter's SQL does, by the parent's index
on the partition, and the sequence by `pg_get_serial_sequence`, in the catalog
as it is before the plan, and asks nothing where the name is already the
new one (measured on 16 and 18: a detach whose clone is already named applies
without `CREATE`). Where the object cannot be found once (the plan creates it,
or the column is gone) a missing `CREATE` is reported as not known, never as
missing. The partition, its parent and the column are followed back through the
plan's renames as every demand is; the clone and the sequence themselves are
not renamed by any other change, so no earlier step moves them. A rename of a
clone by an earlier change of the plan would be #3489's class, a change whose
effect on a later demand is not tracked.

A rename the statement skips is a demand that does not exist: the
PostgreSQL answer returns nothing for it, so it adds no spender and no group
member and appears in no finding. Where the catalog cannot say whether the
rename runs, a missing right is `Holding::Unread`, which the report words as
"whether the rename that spends it runs could not be read from the catalog",
not as the inherited-role reason of `Holding::Unverified`. The owned sequence
is found by OID (`grants::OWNED_SEQUENCE`, shared with the grant question and
the catalog question of a column's own sequence), as `pg_get_serial_sequence`
resolves a qualified name and raises without `USAGE` on its schema, which
would discard every answer of the plan (DEC-3443.1).

What the two guarded sites add, and which of it is guarded. A detach that
renames anything locks the parent (unguarded: the batch takes the lock before
any `IF`), and asks `USAGE` on the partition's schema and ownership of the
parent (unguarded: the detach itself). Per index clone renamed `IF c <> new
name` it asks ownership of the partition and `CREATE` on its schema, both
guarded by that rename. A constraint clone's rename asks ownership of the
partition, unguarded, since the clone is not resolved here. A retune that
renames the owned sequence asks `CREATE` on the table's schema, guarded; its
other demands are the retune's own.

Other conditional statements the emitters write were swept. The refusals
(`IF ... THEN RAISE`: a serial's absence, a row back after a delete, a count of
rows, a sequence's bounds, a copy's `max_rows`, a data trigger's guards) run no
privileged statement. A primary key dropped `IF pk IS NOT NULL` asks table
ownership; the plan drops a key its baseline holds, so the branch that
drops it is the one taken, and the demand stays unconditional. A constraint clone
renamed `IF c <> new name` needs ownership of the table alone.

<a id="dec-3443-6"></a>

**DEC-3443.6. A loosened NOT NULL asks the partitions its cleanup names, and a destination's USAGE is read from the change (#3443).**
On PostgreSQL 18 a parent with external partitions that drops a column's
`NOT NULL`, or retypes it nullable, appends one `ALTER TABLE <partition> ALTER
COLUMN ... DROP NOT NULL` for each partition that kept its own
(`clear_external_partitions`). The plan lists none of them, so the demand is
`Securable::Children(parent, column)`, which the PostgreSQL answer resolves as
the cleanup does (direct children by `pg_inherits` holding `attnotnull` on the
column): ownership of each and `USAGE` on its schema, measured on 16 and 18 (the
statement fails without either). No child found asks nothing, as the statement
then runs on nothing. A child a plan itself attaches before the cleanup is not
known when the plan is checked; external partitions are by definition not the
plan's.

Swept: every other statement the emitters write that names a table other than
the change's own securable. Index and constraint clones of a detach (DEC-3443.5),
the owned sequence of a retune and a `serial` (DEC-3443.2), referencing tables
(`Referrers`), the tables a data trigger's foreign-key actions write (`Reached`)
and the parent a drop or a detach names are asked. A parent's `ALTER TABLE` that
recurses into its partitions (`ADD COLUMN`, `ALTER TYPE`, `SET DEFAULT`, `ADD
CHECK`, `RENAME COLUMN`, nullability) needs ownership of every partition too
(measured on 16 and 18), and no demand asks it: it names no table, so it is not
this shape, and it is left for a decision of its own.

The destination of a move that also renames is asked `USAGE` because the
change moves and renames, not because the emitted text holds the destination's
quoted spelling: a schema named `old"dst` holds `"dst".` inside its own.
A move alone is bare and asks `CREATE` only (DEC-3443.4).

Rename lookups by table are kept apart for relation renames and column renames:
a demand consults a table's column renames only if it names columns
(`Securable::names_columns`), so a table with many column renames costs a
table-only demand nothing.
