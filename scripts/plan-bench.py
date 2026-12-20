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

The growth exponent between two sizes is log(t2/t1) / log(n2/n1) of the
medians: 1.0 is linear, 2.0 quadratic. A `plan` that exits with a code the
shape does not expect stops the run with its stderr: timing a failing command
says nothing.
"""

import argparse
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

    def __init__(self, base, changed=None, removed=(), intent=()):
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


# name -> (generator, default sizes). The sizes keep a default run to a few
# minutes on a build whose `plan` is near linear, and to a bounded time on one
# that is not: the three shapes with a change to find cost the most per
# object, so they start lower.
SHAPES = {
    "views": (views, (1000, 3000, 9000)),
    "chain": (chain, (1000, 3000, 9000)),
    "tables": (tables, (1000, 3000, 9000)),
    "add-column": (add_column, (400, 800, 1600)),
    "create-tables": (create_tables, (400, 800, 1600)),
    "drop-tables": (drop_tables, (400, 800, 1600)),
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


def run(args, cwd, expect=(0,), what=""):
    """Run a command; a code outside `expect` stops the benchmark."""
    started = time.perf_counter()
    done = subprocess.run(args, cwd=cwd, capture_output=True, text=True)
    wall = time.perf_counter() - started
    if done.returncode not in expect:
        raise BenchError(
            f"{what or ' '.join(map(str, args[:4]))} exited {done.returncode}, "
            f"expected {' or '.join(map(str, expect))}:\n{done.stderr.strip()}"
        )
    return wall


GIT = ["git", "-c", "user.name=bench", "-c", "user.email=bench@example.invalid", "-c", "commit.gpgsign=false"]


def build(pbps, root, fixture):
    """Make the project at `root/proj` ready to be planned; return its path."""
    project = Path(root) / "proj"
    cli = [str(pbps), "--project", str(project)]
    run(cli + ["init", "--dialect", "sqlite", "--env", "local"], root, what="init")
    schema = project / "schema"
    for name, text in fixture.base.items():
        (schema / name).write_text(text)
    run(cli + ["plan"], root, what="the identifying plan")
    for step in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "baseline"]):
        run(GIT + step, project, what="git " + step[0])
    for name, text in fixture.changed.items():
        (schema / name).write_text(text)
    for name in fixture.removed:
        (schema / name).unlink()
    if fixture.intent:
        run(cli + fixture.intent, root, what="intent")
    return project


def measure(pbps, shape, n, runs, keep=False):
    """The walls of `runs` timed `plan`s of `shape` at size `n`."""
    root = tempfile.mkdtemp(prefix=f"plan-bench-{shape}-{n}-")
    try:
        project = build(pbps, root, SHAPES[shape][0](n))
        cli = [str(pbps), "--project", str(project), "plan"]
        return [run(cli, root, what=f"plan ({shape}, {n})") for _ in range(runs)]
    finally:
        if keep:
            print(f"kept {root}", file=sys.stderr)
        else:
            shutil.rmtree(root, ignore_errors=True)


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


def main(argv=None):
    args = parser().parse_args(argv)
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
