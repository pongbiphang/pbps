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

**`proof` builds each tree into a directory of its own** (DEC-3106.1,
DEC-3164.1). In a shared one, Cargo can read the other tree's build as fresh and
run its binary, even when the crates differ. `proof` asks Cargo, under your
environment, where it builds the proved worktree, and builds into
`<target directory>/pbps-proof/<tree>` instead, with `CARGO_TARGET_DIR` set for
its child and nothing else: a build directory follows the target (Cargo 1.91 and
later). `<tree>` is the git tree id of the proved worktree. The proof records the
canonical directories Cargo reports for that child, through a symlink too. This
applies to whole Python and Cargo checks as well.

**`proof` refuses a build directory of your own**, before any child runs: a
`CARGO_BUILD_BUILD_DIR` in the environment (also with a Cargo before 1.91, which
ignores it), or a `build.build-dir` in any Cargo configuration file that puts the
build directory somewhere other than the target. Remove the setting; the message
names it. Cargo reads a build directory as a template, so no spelling of the
per-tree path is safe to give it, and the maintainer chose to refuse the class
(DEC-3164.1). CI and the local gates configure none.

Remove it **before the gate** you want to resume. The inputs digest includes
`CARGO_BUILD_BUILD_DIR`, and `--rerun-unregistered` requires each proof's
digest to equal the gate's. A proof recorded with the variable unset therefore
cannot resume a gate that ran with it set. If the failed gate's receipts pin the
variable, start a fresh gate without it.

`--rerun-unregistered` refuses a proof of which any recorded directory has no
`pbps-proof/<its own tree>` component, so a proof from before this rule, or one
recorded into a directory another tree may have built into, is refused: record it
again with the current `live-shards.py proof`. It also still refuses a `master`
pass and a head pass of different trees that name a directory in common.

- Your `CARGO_TARGET_DIR`, or the `target` of the worktree when unset, is the
  base, not the directory. Both proofs may be given the same one: each tree gets
  its own below it.
- The cost is a cold build the first time a tree is proved under a base, which
  the shared sccache softens. Later proofs of the same tree under the same base
  reuse that directory and its build. The `pbps-proof/` directories stay where
  they are: remove them when the evidence is no longer needed.
- The guarantee is separation from *other trees*, not from earlier runs of the
  same tree. No other tree's build, including the gate's or a discarded proof's
  of another tree, can be in a proof's directory. An earlier proof of the same
  tree can be, and is the same binary. For a cold rebuild, remove
  `pbps-proof/<tree>` or give a fresh base. Do not point the build at a
  directory by hand (`--target-dir`, `--config` and `--manifest-path` are
  refused).

For isolated live tests, `proof` supplies the three scratch/dev image defaults
from the clean worktree's runner scripts only to the child, refuses an unreadable
or unrecognized default, and keeps explicit caller overrides in the input digest.

A live test takes `--fixtures <set>` on both proofs (DEC-3088.1, DEC-3105.1).
Do not start the fixtures yourself and **do not export their connection
variables** (`PBPS_TEST_DB`, `PBPS_TEST_PG_DB` and the rest): they would enter
the proof's input digest, and the resume would refuse it. With the option,
`proof` runs the proved tree's own set-up, the same one a gate shard runs, and
only the test sees what it exports. Pick the set by what the test needs:

| `--fixtures` | Set-up from the proved tree | Servers | Default ports | What the test gets, beside the image defaults |
|---|---|---|---|---|
| `pg` | `scripts/live-tests-pg.sh` | PostgreSQL 18, 16 and scratch | 27320, 27321, 27322 | `PBPS_TEST_PG_DB`, `PBPS_TEST_PG_OLD_DB`, `PBPS_TEST_PG_SCRATCH_DB`, `PBPS_TEST_PG_CONTAINER`, `PBPS_TEST_PG_OLD_CONTAINER` |
| `mssql` | `scripts/live-tests.sh`, as a shard other than zero | SQL Server primary and scratch | 26330, 26332 | `PBPS_TEST_DB`, `PBPS_TEST_MSSQL_SCRATCH_DB`, `PBPS_TEST_RESOLVER_MSSQL_IMAGE` |
| `mssql-express` | `scripts/live-tests.sh`, as shard zero | primary, Express and scratch | 26330, 26331, 26332 | the `mssql` variables and `PBPS_TEST_EXPRESS_DB` |
| `resolver-mssql` | `scripts/resolver-mssql-fixtures.sh` alone, as CI's `resolver-mssql` job does | SQL Server primary and scratch | 26330, 26332 | the `mssql` variables |

- A test the driver lists as needing Express (`EXPRESS_TESTS`) is refused
  without `mssql-express`. The driver has no such list for the other sets: a
  test that lacks its connection fails, so the proof records `FAILED`.
- The two runners take `--proof-command <command>` as their first argument:
  they start and admit their fixtures, then run that command instead of the
  suite. A tree whose runner lacks the entry is refused before anything starts;
  rebase it, or fetch an `origin/master` that has it.
- `proof` removes its servers when it ends, including after a failed or
  interrupted run or start. It refuses a container that already has one of its
  names.
- Every name carries the proof's process id, `pbps-proof<pid>-s0-<kind>` by
  default (`pg`, `pg16`, `pg-scratch`, `mssql`, `mssql-express`; the SQL Server
  scratch is `...-s0-mssql-scratch`). A caller's `PBPS_LIVE_PREFIX` or fixture
  name variable gets it too, so two proofs never share a server.
- The default ports are also a default gate's first shard ports; a second user
  of them fails to start and removes only its own. While they are taken, set the
  suite's port variables (`PBPS_TEST_PG_PORT`, `PBPS_TEST_PG_OLD_PORT`,
  `PBPS_TEST_PG_SCRATCH_PORT`, or `PBPS_TEST_PORT`,
  `PBPS_TEST_EXPRESS_PORT`, `PBPS_TEST_MSSQL_SCRATCH_PORT`), outside the host's
  ephemeral range. Names, ports and `PBPS_LIVE_PREFIX` do not change the digest.
- One set per proof, and only for an exact Rust test: `--python` and
  `--cargo-check` refuse the option.

```sh
CARGO_TARGET_DIR=/targets/head \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/pr \
  --fixtures pg --output /evidence/head.json --name module::property \
  test -p pbps-pg --test live -- --ignored
CARGO_TARGET_DIR=/targets/head \
python3 /path/to/pr/scripts/live-shards.py proof --worktree /path/to/pr \
  --fixtures mssql-express --output /evidence/express.json --name module::property \
  test -p pbps-mssql --test live -- --ignored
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
version 3 file `proof` writes; an older one, or one without `cargo_directories`,
is refused. `paths` contains
tracked repository paths, including the defining file and every external
module/fixture it uses; directory paths cover their descendants. Scope paths must be literal,
repo-relative POSIX spellings from the tracked tree: no root `.`, dot or parent
components, absolute paths, empty strings, trailing `/` or glob characters.
Duplicate JSON fields are refused. The driver
also protects a Rust file's same-named module directory (`mod.rs` protects its
parent directory) and the shared gate and build inputs (`SHARED_INPUTS` in
`scripts/gate_rerun.py`), everything a live run reads under `scripts/`
(`RUNNER_INPUTS`) among them. For an individual live test,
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
and resumption; `proof` gives each proved tree its own target directory. A different expiry day requires fresh evidence.
