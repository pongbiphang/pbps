#!/usr/bin/env bash
# Runs the live PostgreSQL tests (SPEC §11.5) against a throwaway container.
#
# The counterpart of `live-tests.sh`, and separate from it on purpose: the two
# suites answer questions about two engines, and a developer changing one
# dialect should not have to start the other engine to run its tests.
#
# The containers are left running afterwards so re-runs are instant; remove them
# with: docker rm -f "${PBPS_TEST_PG_NAME:-pbps-test-pg}" \
#   "${PBPS_TEST_PG_OLD_NAME:-pbps-test-pg16}" \
#   "${PBPS_TEST_PG_SCRATCH_NAME:-pbps-test-pg-scratch}"
set -euo pipefail

if [[ -n ${PBPS_LIVE_SHARD:-} && ${PBPS_LIVE_ACTIVE:-} != 1 ]]; then
    exec python3 scripts/live-shards.py shard pg "$@"
fi

source scripts/live-test-status.sh

NAME=${PBPS_TEST_PG_NAME:-pbps-test-pg}
# Overridable for the same reason as the SQL Server one: a developer machine
# often already has PostgreSQL on 5432, and "the tests will not start" is a bad
# way to find that out.
PORT=${PBPS_TEST_PG_PORT:-54320}
PASSWORD='Pbps!Test12345'
DB=pbps_test
# Pinned by digest, and the same one CI uses: PostgreSQL 18.6, Debian
# 18.6-1.pgdg13+2. A floating tag would let the engine under test change
# between two runs of the same commit, which is the one thing a suite that
# exists to answer "what does the engine actually do" cannot afford.
#
# Existing fixtures must match the pin and endpoint before client tests run.
# A stale fixture is refused; its owner decides when to replace it.
IMAGE=postgres@sha256:4ef4dbc939d61acea57712655ddb4b4ab27419c913f94cca0cd57cb3ea3c2280

# A second server, older than PostgreSQL 17, and it earns its cost: the
# `maintain` permission arrived in 17, so "this engine refuses the word" and
# "this engine takes it" are two different servers and no single one can show
# both (ADR-0010 §6, amendment). Measured on this digest: PostgreSQL 16.15
# (Debian 16.15-1.pgdg13+2), `server_version_num` 160015, where
# `GRANT MAINTAIN ON t TO r` is `unrecognized privilege type "maintain"` and
# the owner's default relation ACL is `arwdDxt` — no `m`.
#
# Bump it only to another release **below 17**; a bump past that would make the
# test that asserts the refusal pass for no reason.
OLD_NAME=${PBPS_TEST_PG_OLD_NAME:-pbps-test-pg16}
OLD_PORT=${PBPS_TEST_PG_OLD_PORT:-54321}
OLD_IMAGE=postgres@sha256:485935f94cc7165afa896978809c37b592dc07f0a37d2c8f645f12412d0212c8

start() {
    local name=$1 port=$2 image=$3
    local containers
    containers=$(docker ps -a --format '{{.Names}}')
    if ! grep -Fxq -- "$name" <<< "$containers"; then
        docker run -d --name "$name" \
            -e "POSTGRES_PASSWORD=$PASSWORD" -e "POSTGRES_DB=$DB" \
            -p "$port:5432" "$image" >/dev/null
    fi
}

# A second PostgreSQL 18 cluster, the resolver's scratch on another cluster
# (DEC-1672.1): same digest, so the builds compare equal.
SCRATCH_NAME=${PBPS_TEST_PG_SCRATCH_NAME:-pbps-test-pg-scratch}
SCRATCH_PORT=${PBPS_TEST_PG_SCRATCH_PORT:-54322}

start "$NAME" "$PORT" "$IMAGE"
start "$OLD_NAME" "$OLD_PORT" "$OLD_IMAGE"
start "$SCRATCH_NAME" "$SCRATCH_PORT" "$IMAGE"

echo "waiting for PostgreSQL..."
for name in "$NAME" "$OLD_NAME" "$SCRATCH_NAME"; do
    ready=false
    for _ in $(seq 1 60); do
        # The initialization server accepts sockets but not our clients' TCP
        # connections. Only the final server can admit the live suite (#1471).
        if docker exec "$name" pg_isready -h 127.0.0.1 -U postgres -d "$DB" >/dev/null 2>&1; then
            ready=true
            break
        fi
        sleep 2
    done
    if [[ $ready != true ]]; then
        echo "PostgreSQL fixture $name did not become TCP-ready" >&2
        docker logs "$name" >&2
        exit 1
    fi
done

# pg_partman for `partitions: external` (#1533), as ci.yml installs it: the
# cases create the extension in a database of their own.
# Both at once, each waited on so either failing stops the run.
# Through scripts/install-pg-partman.sh, never `apt-get install`: apt would
# upgrade the pinned server underneath its running process (#2835).
partman_pids=()
for fixture in "$NAME:18" "$OLD_NAME:16"; do
    docker exec -i "${fixture%%:*}" sh -s -- "postgresql-${fixture##*:}-partman" < scripts/install-pg-partman.sh >/dev/null &
    partman_pids+=($!)
done
for pid in "${partman_pids[@]}"; do wait "$pid"; done

python3 scripts/check-live-fixture.py --cell pg18 --container "$NAME" --port "$PORT"
python3 scripts/check-live-fixture.py --cell pg16 --container "$OLD_NAME" --port "$OLD_PORT"
python3 scripts/check-live-fixture.py --cell pg18 --container "$SCRATCH_NAME" --port "$SCRATCH_PORT"

# Test-only speed (#2864, DEC-2864.1): no durability is asked of a fixture
# whose data is disposable. Through scripts/live-pg-nondurable.sh, as ci.yml
# applies it to its service containers, which accept no server arguments. Every
# fixture gets it, the supplied scratch included, and a setting that did not
# take effect stops the run. Only after each fixture's pinned identity was
# checked: `ALTER SYSTEM` persists, and a container that merely has a fixture's
# name must not be left without durability. The scratch containers the product itself starts
# are untouched: that is shipped behaviour, not test set-up.
for name in "$NAME" "$OLD_NAME" "$SCRATCH_NAME"; do
    docker exec -i "$name" sh -s < scripts/live-pg-nondurable.sh
done

# A SQL-only extension with real forward/reverse updates for the catalog-history
# witness. Install only after each fixture's pinned identity was checked.
history_fixture="$(dirname -- "${BASH_SOURCE[0]}")/fixtures/pg-history695"
for fixture in "$NAME:18" "$OLD_NAME:16" "$SCRATCH_NAME:18"; do
    docker cp "$history_fixture/." "${fixture%:*}:/usr/share/postgresql/${fixture##*:}/extension/" >/dev/null
done

# A libpq keyword string rather than a URL: both are accepted, and this one
# does not need the password percent-encoded.
export PBPS_TEST_PG_DB="host=localhost port=$PORT user=postgres password=$PASSWORD dbname=$DB sslmode=disable"
export PBPS_TEST_PG_OLD_DB="host=localhost port=$OLD_PORT user=postgres password=$PASSWORD dbname=$DB sslmode=disable"
export PBPS_TEST_PG_SCRATCH_DB="host=localhost port=$SCRATCH_PORT user=postgres password=$PASSWORD dbname=$DB sslmode=disable"
# The script-output regression uses this server's psql, including its lexer.
export PBPS_TEST_PG_CONTAINER="$NAME"
# The grammar-upgrade regression carries a database from the old server to
# this one with the old server's own `pg_dump` (issue #571).
export PBPS_TEST_PG_OLD_CONTAINER="$OLD_NAME"
# The images a Docker scratch starts from (#1674), for every run that starts
# one: the resolver's own tests and the CLI's real runs.
export PBPS_TEST_PG_SCRATCH_IMAGE=${PBPS_TEST_PG_SCRATCH_IMAGE:-$IMAGE}
export PBPS_TEST_PG_OLD_SCRATCH_IMAGE=${PBPS_TEST_PG_OLD_SCRATCH_IMAGE:-$OLD_IMAGE}

# `live-shards.py proof --fixtures` ends here (DEC-3105.1): the fixtures are up
# and admitted and their variables exported, so the one command it names runs in
# place of the suite. An argument, not a variable: nothing a caller exports can
# turn a gate run into this.
if [[ ${1:-} == --proof-command ]]; then
    shift
    exec "$@"
fi

# One of these tests waits out `pbps_db::CONNECT_TIMEOUT` on purpose — a
# firewall that drops rather than refuses is a category of its own, and thirty
# seconds is what proves the wait is bounded. It is why this suite takes half a
# minute for six tests.
cargo test -p pbps-pg --test live -- --ignored "$@"
cargo test -p pbps-pg --test type_slots -- --ignored "$@"
# Capture internals are private engine components. Their two-session live
# regressions live in the library test target and must run here and in CI.
cargo test --profile live-test -p pbps-pg --lib -- --ignored --test-threads=1 "$@"
# The seam's own error conversion (issue #167): a real server error must
# render its own sentence, not tokio_postgres's literal `db error`. `pbps-db`
# has no other live suite of its own, so this is the one place its `From`
# impls are ever run against a real server.
cargo test -p pbps-db --test live_pg -- --ignored "$@"
if [[ -z ${PBPS_LIVE_SHARD:-} ]]; then
    python3 scripts/live-transport.py pg
elif [[ ${PBPS_LIVE_SHARD%%/*} == 0 ]]; then
    PBPS_LIVE_PINNED=1 python3 scripts/live-transport.py pg
fi
# And the CLI's own PostgreSQL-dependent test, which lives in the bin target
# rather than in `tests/`: `deploy::preflight` and `deploy::run_probes` are
# private, and the thing under test is that the second pins the session before
# it asks anything (DECISIONS 415). Run here rather than left to
# `cargo test --workspace`, which does not pass `--ignored`.
cargo test -p pbps-cli --bin pbps -- --ignored --test-threads=1 --skip engine::mssql_live_tests --skip plan_test::session::mssql_tests --skip test_scratch::tests::live_mssql "$@"
# The resolver end to end (#1672), with no root: the three servers above are
# its targets and scratch servers, and a Docker scratch (#1674) starts from
# their images, already here.
cargo test --profile live-test -p pbps-cli --lib -- --ignored --test-threads=1 resolver::server::scratch::live_tests "$@"
# The CLI end to end on this engine, serially: each test creates and drops a
# database of its own, and two of those racing is a race the engine can lose.
cargo test -p pbps-cli --test flow_pg -- --ignored --test-threads=1 "$@"

exit "$live_test_status"
