# ADR-0021: The engine judges a pre-flight data probe on a rolled-back copy

Status: Accepted design; implementation in progress (#3442). PostgreSQL only.

Every measurement below was taken on PostgreSQL 16.15 and 18.6. Where one
number is given, both agreed; where the two differ, both are given.

## Context

Before the first statement of an apply, PostgreSQL's pre-flight counts the
stored rows a change will fail on (SPEC §7.5). To do so it predicts, in SQL
written by hand, what the engine will do with each value: how a cast rounds,
what overflows, where `NaN` sorts, what an earlier step of the plan leaves in a
column. Each place where the prediction and the engine disagreed became an entry
in `decisions/types-and-probes.md`: 387 to 393, 406, 410 to 415, 449, 476, 480
and 516 among them. Disagreements went both ways: some refused valid plans,
others passed rows the engine then refused.

They are not finished either. Decision 476's probe refuses a foreign key between
two collations of which one is nondeterministic. PostgreSQL 18 refuses that key
(42P21). PostgreSQL 16 accepts it and enforces it, so on 16 the probe stops a
valid plan (#3565).

The probe still has to exist. Without it, `ALTER COLUMN … TYPE` takes
`ACCESS EXCLUSIVE` and rewrites the table before it meets the bad row. Its value
is the answer **before the first lock**.

## Decision

The engine is asked the same question, about the same values, in a transaction
that is always rolled back, before the plan's own transaction opens.

1. **Build the shape.** One statement creates an empty temporary table. A column
   the change leaves alone is read off the stored table, which keeps its type,
   length and collation; one it adds or retypes is `NULL` cast to its new type:

   ```sql
   CREATE TEMP TABLE <shape> AS
   SELECT <column>, CAST(NULL AS <new type>) AS <column>, …
   FROM ONLY <table> WITH NO DATA
   ```

2. **Pour the rows under `READ ONLY`.** `INSERT INTO <shape> SELECT <columns>
   FROM ONLY <table>`, with a conversion's expression in the place of its column,
   and once for each partition of a partitioned table. The engine converts each
   value as it would in the plan's `ALTER`, and refuses the first one it cannot.
3. **Count over what was poured.** A check, a `NOT NULL`, a unique key and a
   foreign key's orphans are counted by the statements `count_probes` already
   holds (DEC-2988.2), with the copy in the place of the hand-written
   projection.

Where no earlier step changes the columns a question reads, or the rows that hold
them, nothing is copied: the same count runs over the stored table itself, as it
does today for that case. Only a conversion, or a question asked after such a
step, pours.

### Why the shape comes first

The plan attached to the issue copied the rows first and then ran the `ALTER` on
the copy. DDL needs a `READ WRITE` transaction (25006 otherwise), and decision
537 holds every probe to `READ ONLY` because a rollback does not undo
`nextval`. Measured: adding `CHECK (nextval('s') > 0)` to a copy of 100 rows and
rolling back left the sequence at 100.

With the shape first, no row exists while the transaction is `READ WRITE`, and
the rows arrive under `READ ONLY`. The same check is then refused with 25006 and
the sequence is unmoved. A function that writes to a table is refused the same
way.

`SET TRANSACTION READ ONLY` inside a savepoint ends with the savepoint, on
release and on rollback. So a plan's steps replay in order: one savepoint builds
the next shape and pours into it.

### Nothing runs while the shape is built

`CREATE TABLE … AS … WITH NO DATA` defines the table and evaluates nothing, not
even a function called in its `SELECT`. Changing an empty table by the plan's own
`ALTER` is not as quiet. DDL evaluates an expression that has only constants in
it, with no row present, and a function that is declared `IMMUTABLE` and calls
`nextval` moved the sequence:

| On an empty table | Sequence |
|---|---|
| `ALTER … TYPE … USING f(1)` | moved |
| `ADD COLUMN … DEFAULT f(1)` | moved |
| `CREATE TABLE` with a generated column over `f(1)` | moved |
| `ADD COLUMN` of a domain whose default or check calls `f(1)` | moved |
| `CREATE TABLE AS … WITH NO DATA` with any of these types or calls | unmoved |
| `SET DEFAULT f(1)`, `ADD CHECK … NOT VALID`, `CREATE DOMAIN` | unmoved |

So the plan's `ALTER` is never run on a shape. The shape states the resulting
types, written as the emitter writes them, and every expression of the plan waits
for the pour, where the same calls are refused with 25006:

- a conversion's expression, and a generated column's, go in the pour's `SELECT`;
- an added column's default is put on the shape by `SET DEFAULT`, and the pour
  leaves the column out. A domain's own default travels with its type;
- a check is counted over the poured rows.

A `CHECK` goes on a shape only as `NOT VALID`, to ask the engine which columns it
reads (`pg_constraint.conkey`). That is done in a transaction of its own and rolled
back before any pour: `NOT VALID` still holds for new rows, so a check left on
the shape stops the pour at the first violation instead of leaving it to be
counted. Asking the engine also ends decision 410's coarse rule, which gives up
every check on a table of which any column is retyped.

A key goes on an empty shape only to ask whether the engine allows it at all, and
only over plain columns. Both ends are shapes of the key's columns alone, the plan's
own `ADD FOREIGN KEY` runs on them in a rolled-back transaction that is not
read-only, and only 42804 and 42P21 refuse. It is a pour with no source, so it is
asked at apply and reads "asked at apply" at `plan --db` (DEC-3442.14).

### `INSERT` converts as `ALTER` does

Both are assignments, so they agree where a cast does not (decision 387). 35
pairs of a value and a target type were converted both ways, by `ALTER` on a full
table and by a pour into an empty shape. The stored value or the SQLSTATE was the
same for every pair, on both engines. They cover:

- overflow and rounding of `numeric`, integers and floats, at the edge and past
  it (22003);
- `NaN` and the infinities, each where the target keeps it and where it does not
  (22003, and 0A000 for `NaN` into an integer);
- strings and bit strings that are too long (22001, 22026), and trailing spaces
  that fit once trimmed;
- a domain's check (23514) and an enum label the new type lacks (22P02);
- array elements, which no probe checks today;
- a pair with no assignment cast, which both refuse (42804).

A cast to a domain over `varchar(4)` is explicit and cuts the value. It cannot
stand in for the pour.

## What an earlier step of the plan does to the copy

This replaces `rows_after`, the projection that decisions 151 and 175 describe.
The shared walk of DEC-1775.1 still says which steps come before the question.
A step counts only if it reaches a copied column or the rows that hold it.

| Earlier step | On the copy |
|---|---|
| Column retyped, with or without a recorded conversion | A shape with the new type, and a pour into it from the one before |
| Column added | A shape that has it. The pour leaves it out, so the engine fills in its default; a generated column is computed in the pour. A column the plan numbers is left out of the copy (below) |
| Column dropped | Not poured |
| Column or table renamed, table moved | The name map |
| Default changed | Nothing: a later write carries the default it uses (below) |
| Nullability changed | Nothing: the rows are the same |
| Rows written by `data:` | A plain `INSERT`, `UPDATE` or `DELETE` by key on the copy, under `READ ONLY` (below) |
| Table created | A shape with its columns, then the plan's rows |
| Enum or domain rebuilt | The new type is created in `pg_temp`, then as for a retype |
| Constraint, index, policy, grant, comment, module | Nothing: the rows are the same |
| A partition attached or detached | The pour reads the tables that the tree holds at that step, as `reach_partitions` answers now |
| Any other kind | The question is **unchecked**, and named |

The list is an exhaustive `match` on `Change`, so that a new kind has to choose.

**Declared rows.** The emitter's own row statement is not run on the copy. It is a
block that holds the whole row to what the plan recorded, and the copy holds only
the key and the columns a question reads. The copy gets a plain `INSERT`,
`UPDATE` or `DELETE` by key over those columns, with each value written by the
emitter's `cell_sql`, on the plan's write path, which is left before the counts
(DEC-3442.12). The recorded state is still checked by the plan's own statement.

- A column the row leaves to its default, or sets to `DEFAULT`, gets the
  constant literal inline, in the statement. `CREATE TABLE AS` keeps no
  defaults, and only a literal can be repeated (DEC-3442.5), so nothing is set
  on the shape. Measured on a plan that inserts a row without `n`, whose default
  is 7, and then makes `n` unique: without the value the copy showed no
  duplicate, with it the one that the plan meets.
- Deletes alone copy nothing. The keys they remove are left out of the stored
  read.
- A copy that is written is poured whole, in one batch, under the bound below.
- Where an `UPDATE` or a `DELETE` finds its row by key, the copy is indexed on
  the key column before the rows arrive, or each would read the whole copy. The
  index is DDL on the shape, and an event trigger on `CREATE INDEX` leaves the
  question unchecked. It is not in the size estimate below.
- A write the copy refuses leaves the question unchecked. The plan's own
  statement is what refuses it.

Triggers of the stored table do not fire on the copy. They are not modelled
today either.

Apply's writes also change rows the copy's statements do not (DEC-3442.13). A
question is unchecked, however it is counted:

- after a write that reaches a table with a trigger, whatever the trigger is:
  every later question, on any table;
- on a table an `ON UPDATE CASCADE`, `SET NULL` or `SET DEFAULT` of a planned
  update reaches, through further keys, a stored generated column of an updated
  table included;
- on a relation of a partition tree of which the plan writes another.

A partition tree is one node throughout. The count of what still references a
deleted row is such a question, over the tables that reference it; the delete's
own guard still refuses a referenced row.

### What the copy cannot know

A copy answers a later question only if it holds the value that the plan's own
statement will store. For some columns it cannot, and a question that reads one
of them is unchecked. Today's pre-flight does not answer these either:

- **A column numbered by the plan:** an added identity column, or a default that
  calls `nextval`. Each batch would start again: 2,000 rows in two batches ended
  at 904 and 1,096. Nor is the order of the numbers promised. Such a column is
  left out of the copy.
- **A column filled by a default that is not a constant literal** (DEC-3442.5),
  such as `now()` or `random()`, **or by a recorded conversion that the catalog
  does not certify `IMMUTABLE`,** or a recorded
  conversion that calls such a function. It gives another value when the plan
  runs. Whether a conversion fails is still asked.
- **A generated column, after the plan wrote rows to the table.** It is plain on
  the copy, and the write does not compute it again. The stored table holds the
  old value too, so this is so whether or not a copy is made.
- **The whole row or a system column,** read by a check after an earlier step.
  The copy holds a few columns under its own `tableoid`. The engine names both in
  `conkey`: 0 for the whole row, a negative number for a system column.
- **What an earlier step replaces, reached without a column.** A rebuilt type a
  check names and a renamed label it reaches through a named type (DEC-3442.8).
- **A check whose answer may depend on more than the row,** after a retype: a
  user routine, what the engine does not hold to be immutable, or a domain's
  checks. Without a retype or a reused name it is counted over the stored rows
  (DEC-3442.10).
- **An expression the count would bind otherwise.** It is bound on the plan's
  write path and again on the empty path the count runs on; where the two trees
  differ, it is unchecked (DEC-3442.9).

Without an earlier step none of this applies: the question reads the stored
table.

## Coverage

| Question | Who answers | Entries whose rule goes |
|---|---|---|
| A value that does not convert | The pour | 387 to 390, 406, 411, 412 |
| A domain check, or a domain's narrower base | The pour | the base predicates of `preflight/type_value.rs` |
| An enum label a rebuild removes, or a host bit `inet -> cidr` clears | A count, which the pour cannot improve on (DEC-3442.2) | none |
| A type pair or a key the engine does not allow at all | The pour before its first row, or the key on an empty shape | 476 |
| `CHECK`, `NOT NULL`, unique, primary key, unique index, orphans | `count_probes`, over the stored table or the copy | 410, 413, 414, 449, 480, 516, DEC-2394.1 |

Two rules stay written by hand, both inside the shared count: a unique key lets
`NULL`s repeat (391), and an orphan is compared under the parent's collation
(393).

These probes stay as they are:

- **Partition ranges, `DEFAULT` partitions, attach and detach.** The question is
  about the real tree. A copy would have to copy the tree.
- **The count beside a delete of declared rows** (DEC-3439.1). It asks what the
  rest of the database holds, not whether a value converts.
- **Decisions 299 and 493.** They are SQL Server's.
- **What is not a probe.** The risk class of a type change stays static (438,
  DEC-419.1), and so do the cost estimates (399 to 405, 409, 479). The session
  pins of 415 hold for the copy's transaction as for every probe.

## Cost

Ten million rows, a 1,663 MB table, default settings, the median of three runs,
no violation in the data. Time in milliseconds, 16.15 / 18.6:

| Question | Today | Real constraint on the shape | Pour, then count |
|---|---:|---:|---:|
| `numeric(12,4)` to `numeric(8,2)` | 487 / 435 | – | 2,340 / 2,138 (pour only) |
| `CHECK`, after a retype | not asked (410) | 2,431 / 2,226 | 3,430 / 3,212 |
| Unique, after a retype | 3,221 / 2,929 | 26,222 / 25,440 | 4,760 / 4,938 |
| Foreign key, after a retype | 424 / 368 | 23,466 / 23,879 | 2,289 / 2,080 |
| The three, from one pour | – | – | 8,339 / 8,659 |

The middle column was measured without the retype, which favours it.

The `ALTER TABLE` itself took 7,283 / 7,047 ms, under `ACCESS EXCLUSIVE`.

- **A conversion costs about five times today's count**, and a third of the
  statement it protects. It takes `ACCESS SHARE` on the table and its index,
  and no other lock outside the copy.
- **A unique key or a foreign key is counted, not built.** On a shape that
  already has them, the engine fills the index and fires the foreign key's
  trigger row by row. Building the index after the pour is better (10,706 /
  10,230 ms) and still more than twice the count.
- **Everything else costs what it costs today**, because nothing is copied.

### Space

The copy of one `numeric` column was 413 MB; of three columns, 575 MB.
`temp_file_limit` does not bound a temporary table.

A question that each row answers for itself needs no whole copy. The pour can go
in batches of pages (`WHERE ctid >= … AND ctid < …`), each in a savepoint that
is rolled back, which drops the copy with its file:

| Conversion of ten million rows | Time | Largest copy |
|---|---:|---:|
| One pour | 2,300 / 2,139 | 413 MB |
| Batches of 65,536 pages | 2,457 / 2,235 | 130 MB |
| Batches of 2,048 pages | 2,479 / 2,254 | 4 MB |

The batches share one `REPEATABLE READ` snapshot, and the last is open-ended, so
that no row is missed between them. Each savepoint is released after its
rollback. Left open, they nest, and past 64 the session's list of
subtransactions overflows, which can slow the visibility checks of other sessions;
released, 200 batches left none.

So conversions, checks and `NOT NULL` go in batches and **need no size bound**.
So does the referencing side of an orphan count. A copy is poured whole, and gets
the bound, where rows are compared with each other:

- a unique key, which has to see every row at once;
- the referenced key of an orphan count, when an earlier step changes it. Each
  batch of children is looked up in all the parents; with both sides in batches,
  925 valid children were counted as orphans. Where no step changes the
  referenced key, the stored table is read and nothing is copied;
- a question asked after the plan wrote `data:` rows to the table. Those tables
  are usually small, and in batches a write by key would have to run in each.

The bound:

- `max_preflight_copy_mb` in `pbps.yml`, 1,024 by default.
- It is compared with the sum over the tables that are poured. A partitioned
  table has no storage of its own (`pg_table_size` is 0), so its partitions are
  added up, as they stand at that step.
- The size on disk (`pg_table_size`) comes first. It needs no statistics, and
  tables under the bound are always asked.
- Over it, the estimate is `reltuples × (28 + Σ avg_width)` of the copied
  columns. It gave 496 MB for the 575 MB copy.
- Over the bound by that estimate, or where one of the tables has no statistics,
  the question is unchecked. The message gives the estimate and names the
  setting.
- It is a bound on an estimate, not on the disk: an expression that makes its
  value longer can pass it.

## What is reported

- **A refused conversion** gives the change, the column and the SQLSTATE. It
  gives no count, because the engine stops at the first value. The engine's
  message is never shown: it quotes the value (decision 455).
- **Each conversion has a pour of its own,** with only the columns it needs. For
  an overflow (22003) or a string that is too long (22001) the engine names no
  column, so two conversions in one pour could not be told apart.
- **A question that reads a column whose conversion was refused is not asked.**
  The refusal already stops the apply, and the message names the conversion.
- **Every other class** keeps its count.
- SPEC §7.5's "reporting the real number" changes to say so, in the PR that
  changes the behaviour.
- **Which failures refuse.** Only those the plan's own statement would meet too:
  classes 22 and 23, 0A000 and 42804 from the pour, and 42804 and 42P21 from a
  key put on an empty shape. Every other failure is unchecked, never a pass: no
  space (53100), no right (42501), a write that `READ ONLY` stopped (25006), a
  name the copy does not hold (42703, 42P01), a timeout. A lost connection stops
  the apply, as now.

## What runs, and as whom

- Casts, domain checks and input functions run as the deployer, on the same
  values the plan's statement will give them. The copy runs after the same
  admission as today's probes (`conversions::vet`, `table_sites`) and is skipped
  exactly where those skip them. A check's binding over the types earlier steps
  leave can differ from the one `table_sites` judged, so it is judged again
  where its read set is asked (DEC-3442.7).
- `CREATE TEMP TABLE` and the other DDL on a shape fire the database's event
  triggers, in the `READ WRITE` part. One that calls `nextval` keeps its number
  after the rollback. The plan's own DDL fires the same triggers; a refused apply now fires
  them too, and a pour in batches fires them once for each batch. This is the one
  kind of user code that runs outside `READ ONLY`.
- The role needs `TEMPORARY` on the database, which `PUBLIC` has by default.
  Without it the engine answers 42501 and the conversion is unchecked.
- Row security: the pour would silently copy only the visible rows. Today's rule
  stays: where `row_security_active` says the session is filtered, the question
  is unchecked.
- **`plan --db` makes no copy.** It stays read-only. It runs apply's data probes
  only for a type rebuild that asks something of its rows (DEC-3442.6), and what
  needs a copy is named there as left to apply.
- **Staged plans and `CONCURRENTLY`:** the copy runs once, before the first
  stage, and answers for every stage. A row written between two stages is the
  engine's to refuse, as today.

## Other users

- **#3424** builds its stand-ins from the same shape builder. It needs only step
  1, without rows.
- **SQL Server** has the same class of code (`conversion_probe` and its own
  `rows_after`). It is out of scope. `SELECT … INTO #t` has different locking
  and different rules for what survives a rollback, so it needs its own
  measurements and its own issue.

## Alternatives rejected

- **No probe; let the statement roll back.** The failure then comes after the
  lock and the rewrite.
- **Copy the rows, then `ALTER` the copy.** Breaks decision 537 (above), writes
  the rows twice, and was slower: 3,304 / 2,872 ms.
- **Run the plan's `ALTER` on the empty copy.** It evaluates constant expressions
  and domain defaults outside `READ ONLY` (above).
- **Build every constraint on the shape.** Five to eleven times the cost of the
  count for a unique key and a foreign key, and no number.
- **One size bound for every question.** The largest tables would lose a check
  they have today, and they are the ones where a failed rewrite holds its lock
  longest.
- **A cast in a `SELECT`, with no copy.** It is explicit: it cuts a string that
  the `ALTER` refuses (decision 387).

## Implementation

| PR | Content |
|---|---|
| 2 | The shape builder, the pour in batches, the refusal mapping; column conversions and domain rebuilds (enum labels stay a count, DEC-3442.2) |
| 3 | The replay of earlier steps; `CHECK`, `NOT NULL` and unique over the copy, with the bound |
| 4 | Orphans, and the key check on empty shapes; `rows_after`, its helpers and `cannot_become` go |

The functions that go are about 750 lines without their comments, and the arms
that call them shrink. `AsStored` stays in part, because the partition and
delete probes read it.

A class that a PR does not reach keeps its present probe until its own PR, so
none is silent in between.

## Acceptance tests

Live on 16 and 18:

1. Each value pinned today for 387 to 390, 406, 411, 412 and DEC-419.1, and an
   array's elements, get the same answer from the pour as from the plan's
   `ALTER`.
2. A value whose old predicate wrongly refused it is accepted, and a value it
   wrongly passed is refused before the first lock.
3. A foreign key between a deterministic and a nondeterministic collation is
   refused on 18 and applied on 16.
4. While a pour runs, `pg_locks` shows nothing stronger than `ACCESS SHARE` on
   the target. After it, no temporary relation is left.
5. A sequence that a check, a default, a generated column or a conversion reaches
   is unmoved, also through a function falsely declared `IMMUTABLE` and called
   with constants, and through a domain's own default and check.
6. A conversion followed by a check, a unique key and a foreign key on the same
   column is judged on the converted value, which 410 does not ask today.
7. A bad row in the last batch is found. A child in one batch whose parent was
   converted from another page is no orphan.
8. A conversion that needs its `USING` is accepted where its values convert, and
   refused where one does not.
9. A unique key over the bound is unchecked and says so; a conversion on the same
   table is still judged. The same for a partitioned table whose partitions
   together pass the bound.
10. A declared row that leaves a column to an existing default, followed by a
    unique key on that column, is counted with the default's value.
11. Each case of "What the copy cannot know" is unchecked by name: an added
    identity under a check that only the second batch would break, a `now()`
    default, a check over the whole row and one over `tableoid`.
12. A role without `TEMPORARY`, and a session that row security filters, give
    "unchecked" and never a pass.
