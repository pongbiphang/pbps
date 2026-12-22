#!/usr/bin/env python3
"""Time `pbps plan` on generated projects of growing size (#3557).

A benchmark, not a unit test of time: it prints how long `plan` takes at
several sizes of each fixture shape and how the time grows between sizes, so
that a change can be compared with another build and the next quadratic is
seen. It has no threshold and never fails on time; it is not a gate.

Usage:
    python3 scripts/plan-bench.py --pbps target/release/pbps
    python3 scripts/plan-bench.py --pbps PATH --shapes views,tables --sizes 1000,3000
    python3 scripts/plan-bench.py --pbps PATH --json > build-a.json

`--pbps` is a binary that is already built; this script never runs cargo.
Build with `--release`: a debug build is five to twenty times slower.

Each shape is a SQLite project in a temporary directory outside the
repository (removed at exit unless `--keep`), planned offline, so no database
server is needed. The project is made with the CLI's own `init` command, its
declaration files are generated, one `plan` assigns the identities, and the
state it plans from is a git commit (the baseline `plan` reads when it has no
database). Only the later `plan` runs are timed.

Shapes:
    views          one table and N independent views; nothing to change
    chain          one table and N views, each selecting the one before
    tables         N tables of eleven columns; nothing to change
    add-column     N tables, one column added to each
    create-tables  an empty project, N tables declared
    drop-tables    N tables, every one dropped (the intent is recorded)
    delete-rows    N tables in a chain of foreign keys, one declared row removed from each
    pg-functions   a PostgreSQL project, N SQL functions declared (a chain: each calls the one before)
    pg-triggers    a PostgreSQL project, N new tables, each with a trigger calling its own function
    pg-generated   a PostgreSQL project, N new tables, each with a generated column calling its own function

What is timed is one operation, the same for every sample of a row: a `plan`
of the project as committed plus the declared change, **assigning the
identities of that change** (an added table or column has none yet). `plan`
writes those identities into the project, so each sample starts from a copy of
the project made before the first one, and the script checks that `git status`
of the project is the same before every sample. The copy and the check are not
timed.

What the benchmark takes from the machine: the binary it is given, `PATH`, and
the temporary directory (outside the repository; refused otherwise). Nothing
else. Every command it starts, git and pbps alike, gets the environment
`command_env` builds from nothing: `PATH`, a `HOME` and `XDG_CONFIG_HOME` that
are one empty directory inside the temporary root (so git reads no user
configuration, global ignore file, attributes or credential helper, and a
commit cannot land in another checkout through `GIT_DIR` and the like), git's
system configuration off, git's system attributes off, and a fixed locale. Git runs with `-C`, no hook, no
signing and no template. It does not trust that: after the baseline commit the
script checks that `HEAD` holds every file it made, byte for byte (the id git
stored against the id of the bytes on disk, computed with no conversion), and
stops if one is missing or stored differently, so an ignore rule, an attribute
or a filter nobody thought of cannot make a sample plan against the wrong
baseline.

The growth exponent between two sizes is log(t2/t1) / log(n2/n1) of the
medians: 1.0 is linear, 2.0 quadratic. A `plan` that exits with a code the
shape does not expect stops the run with its stderr: timing a failing command
says nothing.
"""

import argparse
import hashlib
import json
import math
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

COLUMNS = 10


def table_text(table, extra=""):
    """A table of eleven columns: `id` and `c0`..`c9`, then `extra` lines."""
    columns = "".join(f"  c{j}: {{type: integer}}\n" for j in range(COLUMNS))
    return (
        f"table: main.{table}\ncolumns:\n  id: {{type: integer, nullable: false}}\n"
        f"{columns}{extra}primary_key: [id]\n"
    )


def view_text(name, source, column):
    return f"view: main.{name}\ndefinition: |-\n  SELECT {column} FROM main.{source}\n"


class Fixture:
    """What a shape writes before and after its baseline commit.

    `base` files are written, identified by one `plan` and committed. `changed`
    files are then written over them, `removed` files deleted, and `intent`
    (arguments of `pbps intent`) recorded, so the timed `plan` has the
    declared change to find.
    """

    def __init__(self, base, changed=None, removed=(), intent=(), dialect="sqlite"):
        self.dialect = dialect
        self.base = base
        self.changed = changed or {}
        self.removed = list(removed)
        self.intent = list(intent)


def views(n):
    base = {"main.t.yml": table_text("t")}
    for k in range(n):
        base[f"main.v{k}.view.yml"] = view_text(f"v{k}", "t", f"c{k % COLUMNS}")
    return Fixture(base)


def chain(n):
    base = {"main.t.yml": table_text("t")}
    for k in range(n):
        source = "t" if k == 0 else f"v{k - 1}"
        base[f"main.v{k}.view.yml"] = view_text(f"v{k}", source, "c0")
    return Fixture(base)


def tables(n):
    return Fixture({f"main.t{i}.yml": table_text(f"t{i}") for i in range(n)})


def add_column(n):
    base = tables(n).base
    changed = {f"main.t{i}.yml": table_text(f"t{i}", "  x: {type: integer}\n") for i in range(n)}
    return Fixture(base, changed=changed)


def create_tables(n):
    return Fixture({}, changed=tables(n).base)


def drop_tables(n):
    intent = ["intent"]
    for i in range(n):
        intent += ["--drop-table", f"main.t{i}", "benchmark"]
    return Fixture(tables(n).base, removed=list(tables(n).base), intent=intent)


def delete_rows(n):
    """N tables, each referencing the next, each declaring two rows, then one.

    The names stay unspelled to one width (`t0`..`t1199`): how they sort was
    what made the cost of ordering the rows jump between 1,000 and 1,200 tables
    (#3611).
    """

    def text(i, rows):
        extra = ""
        if i + 1 < n:
            extra += f"foreign_keys:\n  fk_{i}:\n    columns: [c0]\n    references: main.t{i + 1}(id)\n"
        # A row references the row of the same key in the next table, so the
        # rows left after the delete still reference rows that exist.
        body = "".join(f"    {k}: {{c0: {k}}}\n" for k in rows)
        return table_text(f"t{i}", extra + f"data:\n  mode: exact\n  rows:\n{body}")

    return Fixture(
        {f"main.t{i}.yml": text(i, (1, 2)) for i in range(n)},
        changed={f"main.t{i}.yml": text(i, (2,)) for i in range(n)},
    )


PG_TRIGGER_FUNCTION = (
    "function: app.{name}()\ndefinition: |-\n"
    "  () RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$\n"
)


def pg_table(i, generated=None):
    column = ""
    if generated:
        column = f'  g: {{type: integer, generated: {{expression: "{generated}", stored: true}}}}\n'
    return (
        f"table: app.t{i}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  c0: {{type: integer}}\n"
        f"{column}primary_key: [id]\n"
    )


def pg_function(i, body):
    return f"function: app.f{i}()\ndefinition: |-\n  () RETURNS integer LANGUAGE sql AS $$ {body} $$\n"


def pg_functions(n):
    files = {
        f"app.f{i}.function.yml": pg_function(i, "SELECT 0" if i == 0 else f"SELECT app.f{i - 1}() + 1")
        for i in range(n)
    }
    return Fixture({}, changed=files, dialect="postgres")


def pg_triggers(n):
    files = {}
    for i in range(n):
        files[f"app.t{i}.yml"] = pg_table(i)
        files[f"app.trf{i}.function.yml"] = PG_TRIGGER_FUNCTION.format(name=f"trf{i}")
        files[f"app.tr{i}.trigger.yml"] = (
            f"trigger: app.tr{i}\non: app.t{i}\ndefinition: |-\n"
            f"  BEFORE INSERT ON app.t{i} FOR EACH ROW EXECUTE FUNCTION app.trf{i}()\n"
        )
    return Fixture({}, changed=files, dialect="postgres")


def pg_generated(n):
    files = {}
    for i in range(n):
        files[f"app.t{i}.yml"] = pg_table(i, generated=f"app.f{i}()")
        files[f"app.f{i}.function.yml"] = pg_function(i, f"SELECT {i}")
    return Fixture({}, changed=files, dialect="postgres")


# name -> (generator, default sizes). The sizes keep a default run to a few
# minutes on a build whose `plan` is near linear, and to a bounded time on one
# that is not: the three shapes with a change to find cost the most per
# object, so they start lower. The PostgreSQL shapes are sized on the build
# after DEC-3557.5: `pg-generated` is still quadratic there (the pair scan the
# entry leaves alone), so it stops at 800.
SHAPES = {
    "views": (views, (1000, 3000, 9000)),
    "chain": (chain, (1000, 3000, 9000)),
    "tables": (tables, (1000, 3000, 9000)),
    "add-column": (add_column, (400, 800, 1600)),
    "create-tables": (create_tables, (400, 800, 1600)),
    "drop-tables": (drop_tables, (400, 800, 1600)),
    "delete-rows": (delete_rows, (400, 800, 1600)),
    "pg-functions": (pg_functions, (1000, 3000, 9000)),
    "pg-triggers": (pg_triggers, (400, 800, 1600)),
    "pg-generated": (pg_generated, (200, 400, 800)),
}


def exponent(n1, t1, n2, t2):
    """The growth exponent between two sizes, or None where it is undefined."""
    if min(n1, n2, t1, t2) <= 0 or n1 == n2:
        return None
    return math.log(t2 / t1) / math.log(n2 / n1)


def exponents(sizes, medians):
    """The exponent of each size against the one before it; None for the first."""
    out = [None]
    for i in range(1, len(sizes)):
        out.append(exponent(sizes[i - 1], medians[i - 1], sizes[i], medians[i]))
    return out


class BenchError(Exception):
    pass


def command_env(home, path=None):
    """The environment of every command this script runs, git and pbps alike.

    Built from nothing, so that no variable of the caller's (`GIT_*`, `PBPS_*`,
    a locale, a config path) can reach a command: `PATH`, and `HOME` and
    `XDG_CONFIG_HOME` both the empty directory `home`, which is where git looks
    for the user's configuration and global ignore file.
    """
    return {
        "PATH": os.environ.get("PATH", os.defpath) if path is None else path,
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_ATTR_NOSYSTEM": "1",
        "LC_ALL": "C",
    }


def run(args, cwd, env, expect=(0,), what=""):
    """Run a command with `env`; a code outside `expect` stops the benchmark.

    The one place this script starts a process, so every command gets an
    environment `command_env` built (`plan_bench_test.py` scans for a second).
    """
    started = time.perf_counter()
    done = subprocess.run(args, cwd=cwd, capture_output=True, text=True, env=env)
    wall = time.perf_counter() - started
    run.last_output = done.stdout
    if done.returncode not in expect:
        raise BenchError(
            f"{what or ' '.join(map(str, args[:4]))} exited {done.returncode}, "
            f"expected {' or '.join(map(str, expect))}:\n{done.stderr.strip()}"
        )
    return wall


def git(project, *args):
    """Git on `project` and nothing else, with no hook, signing or identity of the caller's."""
    return [
        "git", "-C", str(project), "-c", "user.name=bench", "-c", "user.email=bench@example.invalid",
        "-c", "commit.gpgsign=false", "-c", "core.hooksPath=" + os.devnull, "-c", "init.defaultBranch=main",
        *args,
    ]


def status(project, env):
    """`git status` of the project, untracked files listed one by one."""
    run(git(project, "status", "--porcelain", "-uall"), project, env, what="git status")
    return run.last_output


def blob_id(data):
    """The id git gives a file's bytes: SHA-1 of `blob <size> NUL <bytes>`, no conversion."""
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def blobs_of(project):
    """Every file under the project but git's own: relative POSIX path -> id of its bytes.

    A symlink is its target's text, as git stores it.
    """
    def unlistable(error):
        raise BenchError(f"cannot list {error.filename}: {error.strerror}")

    found = {}
    for directory, names, files in os.walk(project, onerror=unlistable):
        names[:] = [name for name in names if not (name == ".git" and directory == str(project))]
        for name in files:
            path = Path(directory, name)
            try:
                data = os.readlink(path).encode() if path.is_symlink() else path.read_bytes()
            except OSError as error:
                raise BenchError(f"cannot read {path}: {error.strerror}") from error
            found[path.relative_to(project).as_posix()] = blob_id(data)
    return found


def committed_blobs(project, env, root):
    """Path -> blob id of everything in `HEAD`."""
    run(git(project, "ls-tree", "-r", "-z", "HEAD"), root, env, what="git ls-tree")
    found = {}
    for entry in filter(None, run.last_output.split("\0")):
        meta, path = entry.split("\t", 1)
        found[path] = meta.split()[2]
    return found


def check_baseline(project, env, root, wanted):
    """`HEAD` holds every file in `wanted`, byte for byte: a stop otherwise.

    Compares what git stored with the id of the bytes on disk, so an ignore
    rule, a filter, an attribute or a sparse checkout from any source shows as
    a missing or a differently stored file.
    """
    run(git(project, "rev-parse", "--show-object-format"), root, env, what="git object format")
    if run.last_output.strip() != "sha1":
        raise BenchError(f"the object format is {run.last_output.strip()}, not sha1: its ids are not computed here")
    stored = committed_blobs(project, env, root)
    missing = sorted(path for path in wanted if path not in stored)
    differing = sorted(path for path in wanted if path in stored and stored[path] != wanted[path])
    # Both directions: the walk is not trusted to be complete either.
    unseen = sorted(path for path in stored if path not in wanted)
    for paths, what in (
        (missing, "does not hold {n} of the project's files"),
        (differing, "stores differently from their bytes {n} of the project's files"),
        (unseen, "holds {n} files the walk of the project did not see"),
    ):
        if paths:
            shown = ", ".join(paths[:5]) + (f" and {len(paths) - 5} more" if len(paths) > 5 else "")
            raise BenchError(f"the baseline commit {what.format(n=len(paths))}: {shown}")


def build(pbps, root, fixture, env):
    """Make the project at `root/proj` ready to be planned; return its path."""
    project = Path(root) / "proj"
    cli = [str(pbps), "--project", str(project)]
    run(cli + ["init", "--dialect", fixture.dialect, "--env", "local"], root, env, what="init")
    schema = project / "schema"
    for name, text in fixture.base.items():
        (schema / name).write_text(text)
    run(cli + ["plan"], root, env, what="the identifying plan")
    wanted = blobs_of(project)
    run(git(project, "init", "-q", "--template="), root, env, what="git init")
    for step in (["add", "-A"], ["commit", "-q", "-m", "baseline"]):
        run(git(project, *step), root, env, what="git " + step[0])
    # The baseline is what git committed, not what we meant it to commit.
    check_baseline(project, env, root, wanted)
    for name, text in fixture.changed.items():
        (schema / name).write_text(text)
    for name in fixture.removed:
        (schema / name).unlink()
    if fixture.intent:
        run(cli + fixture.intent, root, env, what="intent")
    return project


def restore(pristine, project):
    """Put the project back as it was before the first sample (not timed)."""
    shutil.rmtree(project)
    shutil.copytree(pristine, project, symlinks=True)


def measure(pbps, shape, n, runs, keep=False):
    """The walls of `runs` timed `plan`s of `shape` at size `n`."""
    root = tempfile.mkdtemp(prefix=f"plan-bench-{shape}-{n}-")
    try:
        home = Path(root) / "home"
        home.mkdir()
        env = command_env(home)
        project = build(pbps, root, SHAPES[shape][0](n), env)
        cli = [str(pbps), "--project", str(project), "plan"]
        # `plan` writes the identities it assigns into the project: every
        # sample starts from this copy, made before the first, so that all of
        # them assign the same identities (and `--runs 1` is the same workload
        # as the median of three).
        pristine = Path(root) / "pristine"
        shutil.copytree(project, pristine, symlinks=True)
        expected = status(project, env)
        walls = []
        for _ in range(runs):
            restore(pristine, project)
            if status(project, env) != expected:
                raise BenchError(f"the project of {shape} {n} differs from its first sample before a run")
            walls.append(run(cli, root, env, what=f"plan ({shape}, {n})"))
        return walls
    finally:
        if keep:
            print(f"kept {root}", file=sys.stderr)
        else:
            try:
                shutil.rmtree(root)
            except OSError as error:
                # A leftover is reported, not hidden; it never replaces the run's own error.
                print(f"warning: could not remove {root}: {error.strerror}", file=sys.stderr)


def results(pbps, shapes, sizes_for, runs, keep=False):
    out = []
    for shape in shapes:
        sizes = sizes_for(shape)
        medians, rows = [], []
        for n in sizes:
            walls = measure(pbps, shape, n, runs, keep)
            medians.append(statistics.median(walls))
            rows.append({"shape": shape, "n": n, "walls": walls, "median": medians[-1]})
            print(f"{shape} {n}: {medians[-1]:.2f} s", file=sys.stderr, flush=True)
        for row, e in zip(rows, exponents(sizes, medians)):
            row["exponent"] = e
        out.extend(rows)
    return out


def table(rows):
    lines = [f"{'shape':<14}{'N':>7}  {'walls (s)':<28}{'median':>9}{'exponent':>10}"]
    for row in rows:
        walls = ", ".join(f"{w:.2f}" for w in row["walls"])
        e = "" if row["exponent"] is None else f"{row['exponent']:.2f}"
        lines.append(f"{row['shape']:<14}{row['n']:>7}  {walls:<28}{row['median']:>9.2f}{e:>10}")
    return "\n".join(lines)


def parse_sizes(text):
    try:
        sizes = [int(part) for part in text.split(",")]
    except ValueError:
        raise argparse.ArgumentTypeError(f"sizes are whole numbers separated by commas: {text!r}")
    if not sizes or any(n < 1 for n in sizes):
        raise argparse.ArgumentTypeError(f"every size is at least 1: {text!r}")
    return sizes


def parse_shapes(text):
    names = text.split(",")
    unknown = [name for name in names if name not in SHAPES]
    if unknown:
        raise argparse.ArgumentTypeError(
            f"unknown shape {', '.join(unknown)}; the shapes are {', '.join(SHAPES)}"
        )
    return names


def parser():
    p = argparse.ArgumentParser(description="Time `pbps plan` on generated projects.")
    p.add_argument("--pbps", required=True, help="a built pbps binary (this script never runs cargo)")
    p.add_argument("--shapes", type=parse_shapes, default=list(SHAPES), help="comma-separated; default all")
    p.add_argument("--sizes", type=parse_sizes, help="comma-separated, for every shape; default per shape")
    p.add_argument("--runs", type=int, default=3, help="timed plans per size (default 3)")
    p.add_argument("--json", action="store_true", help="print JSON instead of the table")
    p.add_argument("--keep", action="store_true", help="keep the temporary projects")
    return p


REPOSITORY = Path(__file__).resolve().parent.parent


def main(argv=None):
    args = parser().parse_args(argv)
    temporary = Path(tempfile.gettempdir()).resolve()
    if temporary == REPOSITORY or REPOSITORY in temporary.parents:
        print(f"error: the temporary directory {temporary} is inside the repository", file=sys.stderr)
        return 2
    if args.runs < 1:
        print("error: --runs is at least 1", file=sys.stderr)
        return 2
    pbps = Path(args.pbps)
    if not (pbps.is_file() and os.access(pbps, os.X_OK)):
        print(f"error: {pbps} is not an executable file", file=sys.stderr)
        return 2
    try:
        rows = results(
            pbps.resolve(),
            args.shapes,
            lambda shape: args.sizes or SHAPES[shape][1],
            args.runs,
            args.keep,
        )
    except BenchError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps({"pbps": str(pbps), "runs": args.runs, "results": rows}, indent=2))
    else:
        print(table(rows))
    return 0


if __name__ == "__main__":
    sys.exit(main())
