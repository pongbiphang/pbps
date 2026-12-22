# Ignored-test execution ownership

An ignored test can compile forever without being selected by a fixture.
`scripts/ignored-test-rules.json` assigns target/module namespaces to execution
owners. The additive migration keeps `scripts/ignored-test-owners.json` as exact
legacy fallback and as the owner/fixture/platform definitions (DEC-2562.1).
The Linux quick job and Windows job check the inventory after their ordinary
workspace tests. The checker requires Python 3.11 or newer and the project Rust
toolchain on `PATH`. Run the same checks locally:

```bash
python3 scripts/ignored_test_inventory_test.py
python3 scripts/ignored_test_inventory.py
```

The checker asks Cargo for test artifacts using `--no-run --message-format=json`,
then invokes each test executable only with `--list`. It does not start an
engine, a privileged helper or an ignored test. Explicit custom test harnesses
are refused before their executables are invoked; they need a safe listing
adapter. Cargo determines modules,
`#[path]`, macros and conditional compilation; there is no second Rust module
loader guessing which source functions become tests. A fresh checkout may need
to compile the workspace; a checkout that just ran its tests reuses those builds.

## What an owner means

Ordinary live targets are checked against their actual CI Cargo selectors,
including target identity, exact/substring filtering and `--skip`. Cargo's
optional TESTNAME before `--` joins the libtest filters after it: any matching
filter selects a case. `--exact` applies to both positive filters and `--skip`: a
case is excluded only when a skip matches its complete name in exact mode, or
a substring otherwise. Package, target and profile option values are not test
names. Unsupported Cargo options, multiple TESTNAME arguments and ambiguous
target selectors are refused rather than silently discarded. A step's `if:`
counts as executing only when it is a literal truth value or a conjunction of
`matrix.<axis> == '<value>'` that asks one value of each axis it names, and
that value is on the axis. A `strategy` must be a block whose `matrix` lists
each axis on its own line as `name: [a, b]`. A one-line flow or expression
matrix is refused, because no variant it yields can be read. Axis values must be tokens YAML reads only as
strings: a letter first, no dot, and not a boolean or null word. A quoted
value could hold a comma. A boolean, null or number keeps its type, so the
string comparison never holds. Both are refused. GitHub compares strings
without regard to case; the audit compares them exactly, which can only make
it refuse more. Without
`include`/`exclude`, which are refused, every combination of the axes runs. A
suite split across matrix variants is therefore owned only while the
variants' filters together select each case (DEC-1370.1). Dedicated
Python fixtures have explicit selector data plus scheduling witnesses in the
CI job and relevant Python functions. A nested Rust helper names its compiled
parent and the command construction/launch in that parent's call chain. Rust
witness files must also appear in that test artifact's compiler dep-info; a
leftover file outside the compiled module tree supplies no scheduling evidence.
Parents must themselves lead to an active CI entry. A root-only or PID-1
helper never gains an owner merely because it appears in a library binary.

Python owners use one literal grammar and one source-wide syntactic policy
(DEC-1413.1). The checker parses each owner source once; it never imports or
executes a fixture. Registry data expressions and selected call arguments name
the protected selector constants. Each constant has exactly one plain assignment
at module level. Values use literals, lists/tuples, `+`, and one synchronous
unfiltered list-comprehension generator over literal data. Subscriptions and
opaque calls are outside this grammar. The launch prefix comprehension, server
list, singleton `TEST` and target's named constants all use these same rules.
There are no per-file profiles or helper-skeleton proofs.

A protected name cannot bind elsewhere: assignment/deletion/augmentation,
`global`/`nonlocal`, import alias, definition or argument, exception target,
pattern capture and type parameter fields are all checked. Mutable list
selectors may be read only as the direct iterable of a `for` or comprehension.
Qualified attribute, from-import and class-pattern keyword attribute reads
follow the same restriction. Their aliases, argument passing, container storage,
subscripting and mutation receivers
are therefore refused without tracing Python effects. String and
immutable tuple constants retain ordinary reads. This is a source form, not a
scope or annotation execution interpreter: an otherwise harmless protected
binding in an uncalled body is still outside the form. Ordinary `global ENGINE`
and `global DOCKER_SOCKET` remain allowed.

The whole module is scanned for reflective AST spellings (`globals`, `locals`,
`vars`, `eval`, `exec`, `compile`, `__import__`, `__builtins__`, `__dict__`,
`__globals__`, `f_globals` and `f_locals`), reflection-module imports
(`builtins`, `importlib`, `inspect`, `gc`), qualified `sys.modules`/`sys._getframe`
access through syntactic import aliases, wildcard imports and bindings of
`__name__`. Identifier references in import and pattern string fields are
checked too; ordinary strings containing those words are data. The check does not attempt
runtime alias resolution. `ctypes`, imported repository helpers and intentional
indirect source edits remain a maintainer trust boundary; this lint is not a
sandbox or proof of arbitrary Python behavior. Unrelated operations such as
`~0`, set literals and ordinary annotations are not interpreted or forbidden.

A data/call selector runner has a unique undecorated module-level `main` and ends
with exactly `if __name__ == "__main__": main()` or
`if __name__ == "__main__": raise SystemExit(main())`. `main` need not read the
selector directly: existing named-function witnesses check the helper invocation
route. Witness-only scripts without selector data retain direct module execution;
this includes the sockets runner. No file-specific entry exception is configured.
Function witnesses retain runtime branches and exclude inactive literal branches,
nested definitions, lazy type-alias statements, annotation text, comments and
stringified calls. Annotation-only statements supply no evidence; annotated
assignment values still do. This portable source contract applies even to eager
annotations on older Python versions and to explicit annotation forcing: require
an independent supported call instead (DEC-1233.1).
Lazy alias text supplies neither invocation tokens, command literals nor selected
case calls, in function or module scopes. Explicit alias forcing may run Python
code, but is not inferred as a direct-call witness; an independent supported call
can still qualify. Source-form rules inspect the unchanged original AST, including
alias values, names and type parameters (DEC-1413.1). Tokens preserve statement
boundaries, so `run` followed by a separate `()` cannot manufacture `run()`;
multiline, nested, continued and partial call fragments remain supported.

Rust witnesses retain their comment/string-aware lexer inside an unambiguous
named function. Cargo's compiled test list supplies cfg and module reachability.
Python, shell and Rust witnesses do not prove every runtime precondition. Missing
invocations, disabled CI steps, mismatched platforms and ambiguous source scopes
cannot establish ownership. Unsupported Python form diagnostics identify the
file, line and construct rather than producing an empty successful selection.

The namespace/effects evaluator and its class, continuation and pristine-prefix
proofs are retired. DEC-1413.1 supersedes DEC-1299.1, DEC-1383.1, DEC-1389.1 and
the evaluator policy of DEC-1300.1. Historical decisions remain as provenance.
Regression dispositions identify the exact program and actual Python result:
a safe program may now qualify, or be refused for a named form restriction.
Each operational policy rule has a permanent full-owner test that first observes
its runtime control, refuses it, removes only that rule and observes admission,
then restores refusal. A refusal by another guard does not count as that rule's
counterfactual. Literal node decoding has no execution fallback.

Historical program compatibility is explicit (DEC-1428.1). A corpus row may
declare `python.minimum` (inclusive), `python.before` (exclusive), and a required
reason. Untagged programs retain the documented Python 3.11 minimum. Type-alias
statements require 3.12; the preserved named-expression annotation programs
compile before 3.14. Original source, adapter, runtime outcome, provenance and
owner disposition remain intact in both historical tables.

Every row still runs in an actual child interpreter. Eligible rows must match
their original runtime outcome and complete owner disposition. Ineligible rows
must produce `SyntaxError`, not an arbitrary execution error. Below a syntax
minimum the owner must report invalid Python; above the annotation boundary the
AST remains parseable, so its original owner disposition is still checked.
Completed runtime and owner checks produce per-case receipts; independent
eligibility and coverage assertions reject dropped rows or broad skips.

Run `scripts/ignored_test_inventory_test.py` with actual CPython 3.11, 3.12 and
3.14 when changing these boundaries; CI runs its configured Python version.
The integrated suite includes both historical consumers and closed-form
controls. Generic type-parameter bindings retain their original source as an
unsupported-syntax control on 3.11 and a binding-rule removal control on 3.12+.
Independently removing each version boundary must restore its actual-interpreter
failure, and skipping tagged but eligible rows must fail the execution ledger.
Syntax eligibility does not establish annotation execution semantics. Separate
module-annotation controls (DEC-1262.1) retain the original bare
`__annotations__` access: it mutates the selector before 3.14 and raises
`NameError` on 3.14+. Access through the running module's `__annotations__`
attribute must actually empty the selector on both versions. Both complete
owners are refused on every interpreter at the protected list read in the
annotation; disabling only `list_reads` must admit them. The version branch
applies only to the original runtime oracle, never the static refusal or the
portable successful mutation control. Run the integrated suite on actual
3.12 and 3.14 interpreters when changing these controls.

## Maintaining the inventory

- A newly ignored case discovered on its owner's platform in a covered
  target/module needs no registry edit. Otherwise add a rule in
  `scripts/ignored-test-rules.json`: `target` is the
  existing `[crate, kind, name]` tuple, `prefix` is a module path ending in `::`,
  and `owner` is an existing execution-owner key. An empty prefix covers a whole
  target only when its ownership is uniform. Prefixes are literal namespaces,
  not case-name patterns. Every case must match at most one rule, including when
  overlapping rules name the same owner; there is no longest-prefix priority.
- Legacy exact entries remain valid, and agreement is required when a rule also
  covers one. Existing ignore/platform conditions stay authoritative. Mixed root
  cases and unsplittable mixed modules retain their legacy fallback during this
  additive migration; existing tests need not move. Put new cases that need a
  distinct owner in an owned module. Python-driven and nested-child owners keep
  exact entries and their existing selector/witness proofs.
- A rule-only case must be discovered on its owner's job platform. A namespace
  cannot prove that a case discovered elsewhere also compiles there. On another
  platform, retain an exact legacy entry with the right owner, whose existence
  is checked on `validate_on`, or use a rule for an owner that runs locally. A
  case compiled on one platform only (a `cfg(windows)` module) under a broad
  rule of another platform's owner takes the exact entry of its owner: where
  the case is compiled, an owner that runs on the discovering platform; where it
  is not (the registry names it, this platform cannot see it), an owner of
  another platform (#2491). Two owners on one platform, a compiled case whose
  exact owner runs elsewhere, and an uncompiled case whose exact owner runs on
  the discovering platform still disagree.
  Rule-only and legacy cases use the same existence/ignore-condition checks and
  selector audit. Cleanup must retain entries needed for cross-platform existence
  evidence. Rules do not replace fixture scheduling evidence. A rule matching no
  known case fails on its owner's discovery platform, where cfg availability is
  authoritative.
  Other-platform absence does not prove a dead rule. The checker reports migration
  equivalence and coverage counts; the migration test compares every legacy owner
  with the rule-plus-fallback assignment. Later cleanup may remove covered exact
  entries independently. Current PRs may still append exact entries unchanged.
- The Linux run also predicts the win32 run's refusal of such a case
  (`predicted on win32:`, same message). From source it decides whether the
  Windows build compiles each rule-only `#[ignore]` test it discovers and still
  lists it as ignored. For the function and every enclosing `mod` (inline or
  file) it reads the outer attributes and the leading inner attributes
  (`#![...]` at the start of a function body, an inline module or a module file)
  together, expands `cfg_attr` once and recursively (several attributes, nested
  `cfg_attr`) into the attributes that apply on Windows, and answers from that
  list: `cfg` (evaluated for `windows`, `unix`, `target_os` and the other target
  predicates of the Windows runner), `ignore` (with or without a reason), `#[path]`
  and whether the function is still a test there (`#[cfg_attr(unix, test)]` is
  not one on Windows, so it is never listed). `#[cfg_attr(unix, ignore)]` runs the test ordinarily on Windows, so
  it is not refused. Anything it cannot classify (a feature predicate, an
  attribute it cannot read, a conditional `#[path]` whose predicate is
  undecidable, a test generated by a macro) counts as compiled and ignored, so
  the prediction fails closed. It finds module files by rustc's rules (a file
  `foo.rs` owns `foo/`, an inline module pushes its name or its own `#[path]`).
  A Linux-owned test the Windows build compiles needs an exact legacy entry with
  an owner that runs on win32, or a `cfg` that keeps it out of that build
  (`#[cfg(unix)]` on the test or its module is the usual form). Windows-only
  tests and Windows-only owners stay with the real win32 run, which remains the
  authority.
- Register a new owner if no existing invocation can execute a case; do not assign
  a case to a convenient but unrelated fixture.
- `validate_on` is the platform where the owner compiles and executes the case.
  On that platform a removed name or target fails. On every checked platform,
  newly discovered ignored cases must be registered, and present cases must
  agree with `ignored_on`. This allows Linux-only native helpers to be absent
  on Windows while detecting newly added Windows-only ignored cases there.
- The two APFS-inapplicable filename cases are ignored on macOS and owned by
  ordinary Linux tests. Their platform condition is explicit rather than an
  exemption from the inventory. No macOS CI runner is implied.
- Preserve the owner path when refactoring a fixture. Update its selector and
  scoped witnesses together, and verify a removed invocation is rejected.
  Exact selector names that no longer identify compiled cases also fail.
- An added helper must identify a reachable compiled parent and the necessary
  private fixture. Never replace explicit helper selection with a blanket
  `cargo test -- --ignored` against the workspace or CLI library.

The ordinary quick job explicitly runs the owned Linux rename-churn measurement.
It previously had only a manual-run note. Its assertions remain unchanged; the
checker also rejects removal of that scheduling command.


## Merge-group result ownership

The [ci-before-merge ruleset](https://github.com/pongbiphang/pbps/rules/22340053)
uses `HEADGREEN`. Required checks decide admission on the combined group head;
entries below it can merge with that green head without each level's own run
being green (DEC-2700.1). Current-head PR checks and review requirements still
apply before queue admission; read the ruleset for configurable queue limits.

For an ejection, record the failing group ref/SHA, its queue level and entry,
whether that entry was ours, and whether the failed tree included our head.
A later entry's tree can include our changes. Read that level's failing job and
attribute its cause before applying [the ejection rules](../AGENTS.md#ci-and-the-merge-queue)
to our PR.

## PostgreSQL fixture durability

The live PostgreSQL fixtures run with `fsync`, `synchronous_commit` and
`full_page_writes` off (#2864, DEC-2864.1). Their data is disposable, and the
`flow_pg` cases wait mostly on commits: 70 of them took 16% less wall time
(1,083 s and 1,049 s against 1,249 s and 1,296 s, alternating).

`scripts/live-pg-nondurable.sh` sets them with `ALTER SYSTEM` and a reload,
reads the three values back, and exits non-zero when one did not take effect.
`scripts/live-tests-pg.sh` pipes it into each of its three servers (PostgreSQL
18, 16 and the supplied scratch) once `check-live-fixture.py` has admitted
them, so a container that only has a fixture's name is never changed, and the `live-pg` job in
`ci.yml` does the same to its three service containers before any test; a
service container takes no server arguments, so one mechanism serves both. The
product's own scratch containers (`--dev docker://`, the resolver's Docker
scratch) are shipped behaviour and keep their defaults. The `viewer`,
`compatibility`, `live-transport` and release qualification fixtures are
unchanged: each runs one case or a handful of statements, so there is nothing
to gain.

A fixture killed uncleanly can be unrecoverable with `fsync` off. No suite
restarts or crashes a shared fixture; remove one with `docker rm -f -v` and let
the runner start a new one.

## Shipped viewer browser acceptance

`tests/ui-browser` is a separate, locked Playwright/Chromium suite, not an
ignored Rust target. Its single CI owner is `live-pg/flow-rest`, after that
variant's existing serial database work. Node setup, the actual CLI build,
browser installation and execution are all conditional on that variant.
`ci-gate` already waits for the whole `live-pg` matrix. The ordinary Node DOM
and CLI HTTP tests remain in the workspace suite.

On Linux with Node 24, npm, Git, the Rust toolchain and a disposable PostgreSQL
server whose test account may create databases:

```bash
export CARGO_TARGET_DIR=/tmp/pbps-build
cargo build --locked -p pbps-cli --bin pbps
export PBPS_TEST_UI_BIN="$CARGO_TARGET_DIR/debug/pbps"
export PBPS_TEST_UI_PG_URL='postgresql://TEST_USER:TEST_PASSWORD@127.0.0.1:54320/pbps_test?sslmode=disable'
python3 scripts/ui-browser.py
```

Replace the fixture credentials, and use only a server intended for tests.
The runner requires both variables, installs the lockfile in an external
unique temporary directory and downloads the matching Chromium revision to
an external cache. `PLAYWRIGHT_BROWSERS_PATH` can select another external
cache. `--install-deps` also installs Chromium OS dependencies and may require
sudo; CI uses it on its disposable runner. No package installation, build,
report, browser profile or cache belongs in the repository. The installed
product does not use Node or Playwright. This command is an additional required
local check for browser changes; the existing full PostgreSQL and SQL Server
scripts are still required and are not replaced by it.

The fixture creates a random, owned database without deleting a pre-existing
name, commits ordinary declarations/identities, generates a real preview plan,
and bootstraps a ledger through the actual CLI. The viewer is the explicitly
selected binary and uses its printed loopback/token URL. Tests assert known
fixture facts as well as real report values: authentication and its negative
cases, preview limitations and checksum, bootstrap history and controlled
managed drift, late success/error delivery across navigation, typed and
transport error recovery, effective docs CSS and empty iframe sandbox,
escaped hostile text, keyboard focus/labels and narrow controls. Delivery
gates hold completed real replies so the synchronous server can answer the
next read. Browser acceptance sends no compose/deployment write request.

All application-context traffic must use the exact viewer origin; unexpected
network attempts, WebSockets, dialogs, page errors and ordinary CSP violations
fail. This observes application traffic, not unrelated browser/OS background
traffic. Viewer/CLI process groups, browser contexts and the owned database
are closed on success and failure. Setup/teardown errors and zero/skipped
execution cannot qualify the suite. Retries are disabled.

Only bounded, redacted text diagnostics are emitted; trace/HAR/video and
screenshots are disabled because they can capture token URLs or credentials.
The runner reports Node, actual Chromium and PostgreSQL versions and named
case results. `--grep` is for focused causal controls, not the normal CI gate.
`PBPS_BROWSER_CSP_CONTROL=remove-docs-style` is a runner-only negative control:
it removes only the documentation style hash from the fetched shell CSP while
keeping genuine document content. The same computed-style assertion must
then fail. Source counterfactuals require rebuilding the selected binary after
each change: remove each generation guard independently, break a used DOM
selector, remove the sandbox or token header, or substitute unsafe insertion.
Restore the source, rebuild and pass the same selected case before accepting
the evidence. A build/setup failure is not a causal browser failure.

## Standalone release artifacts

`release-linux` and `release-windows` build `pbps-cli --bin pbps` with
`--locked --release` for `x86_64-unknown-linux-musl` and
`x86_64-pc-windows-msvc`. Windows explicitly enables the static CRT. The Linux
ELF must have neither an interpreter nor a dynamic `NEEDED` entry; MSVC import
inspection refuses redistributable C++ runtimes and database/TLS client DLLs.
The required gate waits for both jobs. A compiler target alone is not runtime
qualification.

`release-linux` runs in full on every run. `release-windows` runs on the merge
group, the nightly `master` run and dispatched runs, never on a pull request
(DEC-1835.1). Its first step, `scripts/ci_release_scope.py`, decides whether
the rest runs (DEC-1834.1). A merge group runs it in full only when the change
touches an input of the qualification:
- the workspace or any crate `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`
  or `.cargo/config`;
- `crates/pbps-db`, the only crate that builds a driver or TLS configuration;
- the release scripts or `ci.yml`.

Otherwise the job reports success without building, and says why in its step
summary. The nightly and dispatched runs always run it in full. That backstop
reports a regression from a change outside that set at most a day after it
merged. A diff that cannot be read, or an event without a defined scope, runs
in full.

`scripts/qualify-release.py` accepts an already-built binary. It hashes that
file, copies it into a generated staging directory and verifies its hash again
inside a native consumer container. Only that staging directory is mounted:
the product checkout, Cargo cache and producer toolchain are absent. The Linux
consumer adds Git to a pinned Alpine image; the Windows consumer copies Git
into a pinned Server Core image. Git is the existing provenance prerequisite,
not a database driver. Neither recipe installs ODBC, database clients or Rust.
Windows system DLLs and the base operating system remain available. The
fixture-side administration tools never enter the consumer.

Each engine executes twelve named cases in order: identity, offline preview,
trusted bootstrap, wrong-name refusal, unrelated-root refusal, restored trust,
connected saved plan, wrong-checksum refusal, unchanged schema and ledger after
that refusal, approved apply, convergence and the two-entry ledger. Refusals
must identify a TLS handshake/certificate error or the checksum as appropriate; a missing executable,
unreachable server or unrelated CLI error does not count. Both engine case
lists must be complete before the evidence file is written. Evidence records
the artifact and lockfile hashes, compiler, consumer image identity, actual
engine versions and completed cases. A changed artifact cannot inherit an old
consumer result.

On Linux each pinned engine image is fetched before its container is created,
by its own `docker pull` with three attempts and a deadline of its own; an
image the host already holds is not asked for again. A command's deadline
therefore measures the command, and a registry fault fails the run by the
image's name (#3616). The CI job retries the consumer image's
build the same number of times, since it fetches its base image and Git.

Linux prerequisites are Docker, OpenSSL, Git, Python 3.12+, Rust's musl target
and a musl C compiler. Build outputs and temporary files belong outside the
checkout. For example, after building the locked release binary:

```sh
mkdir -p "$TMPDIR/release-consumer"
cp scripts/release-consumer.Dockerfile "$TMPDIR/release-consumer/Dockerfile"
docker build -t pbps-release-consumer "$TMPDIR/release-consumer"
python3 scripts/qualify-release.py \
  --binary "$CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/pbps" \
  --consumer-image pbps-release-consumer \
  --evidence "$TMPDIR/release-evidence.json"
```

Windows qualification requires a disposable administrator runner with native
Windows PowerShell 5.1 (Desktop), PostgreSQL tools (`PGBIN`), OpenSSL,
MSVC inspection tools and a Windows Docker
daemon capable of process-isolated Server Core 2025 containers. It does not
assume WSL2 or a Linux Docker backend. `release-windows-fixture.ps1` is restricted
to disposable GitHub Windows runners. It installs a unique SQL Server Express
2022 instance from SHA-256-pinned, signature-checked Microsoft media, creates
an owned PostgreSQL cluster and publishes only their two ports to the Windows
container NAT subnet. Each owned Windows consumer gets an explicit hosts entry
for that NAT gateway and must resolve it before running product commands; the
Windows daemon does not implement `--add-host`. Both use a disposable certificate. No client trust root
is installed in the host trust store: the consumers select their PEM roots
explicitly. The server's certificate/private key uses the personal store. The fixture uses
Desktop's CAPI private-key interface to grant the SQL service read access to
the persisted key container; a CNG wrapper does not expose that container.
Fixture JSON is UTF-8 without a BOM for the Python consumer.
Cleanup removes the recorded certificates, instance, cluster and firewall rules.
The always-run cleanup reads an ownership record even after setup failure.

These are ordinary CLI TLS flows. They do not extend frozen peer-verification
profiles, enable resolver/compose operations on Windows, qualify macOS, or
replace the separate server-version/edition matrix. A missing native fixture
fails the job; cross-compilation and Wine cannot stand in for its execution.

## TLS root loading on macOS

`scripts/live-transport.py` runs unchanged on macOS with a Linux container
runtime, because only the client loads the trust roots. Both drivers load them
through the locked `rustls-native-certs`. It reads `SSL_CERT_FILE` and
`SSL_CERT_DIR` when either is set, and the platform store (Keychain on macOS)
otherwise. The fixture overrides both in every case but
`platform_roots_alone_refuse_a_private_ca`. That case removes both. Cargo on
Linux sets them again, to the system bundle (measured as `/usr/lib/ssl/cert.pem` in a
Debian `rust` image), which is that platform's own store, so the case refuses only a
value naming the fixture's roots. The disposable CA must then be refused for
its certificate: a dead server, a failed
login or an empty root store would be refused too, and prove nothing (#626).
The fixture never writes to Keychain.

Measured on 2026-12-04 (macOS 15.1.1, Apple Silicon client; OrbStack, the
engines as `linux/amd64` images under Rosetta). Both engines passed all five
cases. With the two overrides left in place, the platform-roots case failed
on both: the private CA was accepted. Re-measured on 2026-12-10, once the
case admits cargo's own values: both engines passed again, and with the
fixture's CA left in `SSL_CERT_FILE` the case refused to run. A public server, reached through the
same loader and `rustls` build, connected with the platform roots alone (156
of them). With `SSL_CERT_FILE` naming a private CA, it was refused as
`UnknownIssuer`. This qualifies the client on that host only. No macOS runner
is in CI, and none is implied.
