# Completing an independent gate failure

DEC-2651.1 permits one targeted attempt for an unregistered failure. Preserve
the failed output. Fetch `origin/master`, identify the defining test source,
and review every module and fixture the check uses. If the PR diff touches any
of them, fix the failure and run a new full gate instead.

Record isolated passes with the driver from the PR, pointing it at clean
worktrees for `origin/master` and the PR head. Use the same environment as the
gate. Run cargo/test commands through the project's memory guard. These proofs
execute only the named live test, or the whole named Python/Cargo check, and record the
commit, tree, input digest and validated result. Keep outputs outside both
worktrees.

**Use one target directory per proved tree** (DEC-3106.1). In a shared one,
Cargo can read the other tree's build as fresh and run its binary, even when the
crates differ. `proof` records the canonical directories `cargo metadata`
reports for the proved worktree, its target and build directories, and
`--rerun-unregistered` refuses a `master` pass and a head pass of different trees
that name a directory in common, through a symlink too. This applies to whole
Python and Cargo checks as well.

- Set `CARGO_TARGET_DIR` for each tree, as below, to a directory no other tree
  has built into. Unset, each worktree's own `target` serves, if it does not
  lead to a shared directory.
- A `build.build-dir` setting must separate the trees too, for example with
  `{workspace-path-hash}`. `CARGO_BUILD_BUILD_DIR` is part of the inputs digest,
  so its text must match the gate's.
- Only the two proofs are compared. A directory that the gate or a discarded
  proof built **another** tree into is not detected, and a new proof in it is
  not independent. After a refusal, record both proofs again in clean ones.

For isolated live tests, `proof` supplies the three scratch/dev image defaults
from the clean worktree's runner scripts only to the child, refuses an unreadable
or unrecognized default, and keeps explicit caller overrides in the input digest.

A test that needs the owned SQL Server resolver fixtures (`PBPS_TEST_DB`,
`PBPS_TEST_MSSQL_SCRATCH_DB`, `PBPS_TEST_RESOLVER_MSSQL_IMAGE`) takes
`--resolver-mssql-fixtures` on both proofs (DEC-3088.1). Do not start the
fixtures yourself and **do not export those variables**: they would enter the
proof's input digest, and the resume would refuse it. With the flag, `proof`
sources the proved tree's `scripts/resolver-mssql-fixtures.sh`, as a SQL Server
shard does, and only the test sees what it exports. It starts two SQL Servers
and removes both when the proof ends, including a failed or interrupted one. It
refuses a container that already has one of its names. Every name carries the
proof's process id, `pbps-proof<pid>-s0-mssql` and
`pbps-proof<pid>-s0-mssql-scratch` by default, and a caller's `PBPS_LIVE_PREFIX`
or `PBPS_TEST_MSSQL_NAME` gets it too, so two proofs never share a server. The
default ports are 26330 and 26332, which are also a default gate's first shard
ports; a second proof on them fails to start and removes only its own. While those are taken, set
`PBPS_LIVE_PREFIX`, `PBPS_TEST_PORT` and `PBPS_TEST_MSSQL_SCRATCH_PORT`; none of
these changes the digest. The flag does not start the Express fixture or any
PostgreSQL fixture.

```sh
CARGO_TARGET_DIR=/targets/head \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/pr \
  --resolver-mssql-fixtures --output /evidence/head.json --name module::property \
  test --profile live-test -p pbps-cli --lib -- --ignored
```

For example:

```sh
CARGO_TARGET_DIR=/targets/master \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/master \
  --output /evidence/master.json --name module::property \
  test -p pbps-cli --test flow -- --ignored
CARGO_TARGET_DIR=/targets/head \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/pr \
  --output /evidence/head.json --name module::property \
  test -p pbps-cli --test flow -- --ignored
```

For a Python check replace `--name ... test ...` with
`--python scripts/live_test_runners_test.py`. Python checks are always whole
scripts. To record a resumable non-live Python gate, use
`python3 scripts/live-shards.py --suite python --output /gate/python`; this
derives its checks from CI's lint/quick jobs. A local full-gate wrapper can use
this command in place of its Python loop. It does not run the other gate steps.

The ordinary Cargo step is **one whole check**, `quick/cargo-test`
(DEC-2698.1, leon's option A on 2026-11-06). `--suite cargo` derives the
workspace/all-target command from CI's quick job, adds the local full gate's
`--no-fail-fast`, and uses CI's `INSTA_UPDATE=no` / `INSTA_FORCE_PASS=0` policy.
One attempt reruns that entire step, including its successful tests. It does
not create per-test receipts. An isolated proof must also run the whole step:

```sh
CARGO_TARGET_DIR=/targets/master \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/master \
  --cargo-check --output /evidence/master.json
CARGO_TARGET_DIR=/targets/head \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/pr \
  --cargo-check --output /evidence/head.json
```

Use `"cargo": ["cargo-check", "test", "--workspace", "--all-targets", "--no-fail-fast"]`
and `"test": "quick/cargo-test"` in the evidence below. `source` is a defining
Rust source of the failure, and `paths` / `scope_review` must cover **every**
observed failure's module, helpers and fixtures. Unknown or PR-related causes
cannot be vouched independent. The source is a tracked Rust file; the check
identifier is not an individual Rust function name.

The local `~/bin-pbps/gate-sharded.sh` includes this check with the live
driver, replacing its former bare unit-test command. Repeated suite options
combine the receipts in one run; the Cargo step executes before live load:

```sh
python3 scripts/live-shards.py --suite all --suite cargo --output /gate/checks
python3 scripts/live-shards.py --suite all --suite cargo --resume /gate/checks \
  --rerun-unregistered /evidence/names.json --output /gate/completed
```

Valid live receipts carry over while the whole failed Cargo check runs once.
`--suite all` alone still means the two live engines. The non-sharded local
gate uses `--suite cargo` for its unit step. Other full-gate steps retain their
own obligations; a Cargo receipt alone is not a full-gate pass. These wrappers
use the new path only on heads containing it. Existing bare `unit.log` files
cannot be converted retrospectively into whole-check receipts.

Open or join an issue for every failed name. Record the proofs and complete
scope review in the PR, then write a JSON evidence file:

```json
{
  "version": 1,
  "pr": "https://github.com/pongbiphang/pbps/pull/123#issuecomment-456",
  "names": [{
    "cargo": ["test", "-p", "pbps-cli", "--test", "flow", "--"],
    "test": "module::property",
    "source": "crates/pbps-cli/tests/support/module.rs",
    "paths": ["crates/pbps-cli/tests/support/module.rs", "crates/pbps-cli/tests/fixtures/example"],
    "scope_review": "The defining module and all external helper modules and fixtures were reviewed and listed.",
    "issue": 789,
    "master_pass": "master.json",
    "head_pass": "head.json"
  }]
}
```

Proof paths are relative to the evidence file or absolute. A proof is the
version 2 file `proof` writes; an older one, or one without `cargo_directories`,
is refused. `paths` contains
tracked repository paths, including the defining file and every external
module/fixture it uses; directory paths cover their descendants. Scope paths must be literal,
repo-relative POSIX spellings from the tracked tree: no root `.`, dot or parent
components, absolute paths, empty strings, trailing `/` or glob characters.
Duplicate JSON fields are refused. The driver
also protects a Rust file's same-named module directory (`mod.rs` protects its
parent directory) and shared gate/build inputs, the resolver fixtures script
among them. For an individual live test,
it checks the defining Rust function exists. Macro-generated names with no verifiable defining function
are conservatively refused. The operator remains responsible for reviewing
the complete external dependency scope; a file list alone cannot establish
independence. For a whole Cargo check, all observed failure scopes require
this review; a successful isolated single test is insufficient evidence.

For Python use `"cargo": ["python", "scripts/check.py"]`,
`"test": "scripts/check.py"`, and `"source": "scripts/check.py"`.
List its implementation modules, child runners and fixtures in `paths` too.

```sh
python3 scripts/live-shards.py --suite pg --resume /gate/failed \
  --rerun-unregistered /evidence/names.json --output /gate/completed
```

Use `--suite python` for Python receipts. The suite selection must match the
failed output. Evidence must name exactly the unregistered failed checks;
registered failures use the existing register path. Successful names are
carried and missing obligations still run. Retain both summaries, the head
tree, evidence and attempt history in the PR. A failed or interrupted targeted
attempt blocks another attempt, including a resume of the original output.
The allowance is stored under the common Git directory's
`pbps-targeted-reruns/<tree>/`; preserve it across worktrees and gate attempts.
Follow up with an ordinary register PR so recurring failures stay visible.
Python and Cargo register entries use the same whole-check `cargo`/`test` selector as
the evidence file, with the ordinary issue and expiry fields.

Resume inputs also pin Python startup flags, the executable/search path,
Cargo/Rust/Python/Node and Git configuration environment, locale, temporary-directory
settings (`TMPDIR`, `TMP`, `TEMP`), and the UTC
expiry day. Build jobs and the target directory are scheduling/storage settings, outside the digest. Keep the digested context identical for isolated proofs
and resumption, with one target directory per proved tree; a different expiry day requires fresh evidence.
