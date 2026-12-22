#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_dir"

profile="${1:-catalog}"

case "$profile" in
    catalog|purchases|hot-stock) ;;
    *)
        printf 'Usage: bash load/run.sh [catalog|purchases|hot-stock]\n' >&2
        exit 1
        ;;
esac

if [[ -n "$(git status --porcelain)" ]]; then
    printf 'Commit changes before benchmarking: worktree must be clean.\n' >&2
    exit 1
fi

run_id="$(date -u +%Y%m%dT%H%M%SZ)-$$"
run_dir="$repo_dir/backend/load/results/$run_id"
mkdir -p "$run_dir"

export DATABASE_URL="postgres://flashsale:flashsale@127.0.0.1:5434/flashsale_loadtest"
export JWT_SECRET="load-test-secret-only-not-for-real-users"
export HOST="127.0.0.1"
export PORT="3001"
export RUST_LOG="info"
export TOKIO_WORKER_THREADS="4"

docker compose up -d --wait postgres

sqlx database create
sqlx migrate run --source backend/migrations

psql -X "$DATABASE_URL" \
    -v ON_ERROR_STOP=1 \
    -f backend/load/seed.sql \
    > "$run_dir/seed.log"

if [[ "$profile" != "catalog" ]]; then
    psql -X "$DATABASE_URL" -v ON_ERROR_STOP=1 \
        -f backend/load/purchase_seed.sql >> "$run_dir/seed.log"
fi

cargo build --release --locked \
    --manifest-path backend/Cargo.toml \
    --target-dir backend/target

binary="$repo_dir/backend/target/release/backend"
pg_image_id="$(docker inspect --format '{{.Image}}' flashsale-postgres)"

{
    date -u
    git rev-parse HEAD
    uname -a
    sysctl hw.model machdep.cpu.brand_string hw.ncpu hw.memsize
    rustc -Vv
    cargo --version
    sqlx --version
    k6 version
    python3 --version

    printf 'profile=%s\n' "$profile"
    printf 'build=release\n'
    printf 'TOKIO_WORKER_THREADS=%s\n' "$TOKIO_WORKER_THREADS"
    printf 'RUST_LOG=%s\n' "$RUST_LOG"
    printf 'database=flashsale_loadtest\n'
    printf 'SQLx min_connections=0; acquire_timeout=30s (defaults)\n'
    rg -n 'max_connections' backend/src/main.rs

    docker info --format \
        'Docker version={{.ServerVersion}} CPUs={{.NCPU}} MemoryBytes={{.MemTotal}}'

    docker inspect --format \
        'Postgres image={{.Image}} NanoCpus={{.HostConfig.NanoCpus}} MemoryBytes={{.HostConfig.Memory}}' \
        flashsale-postgres

    docker image inspect "$pg_image_id" --format \
        'Image OS={{.Os}} Architecture={{.Architecture}} Digests={{json .RepoDigests}}'

    psql -X "$DATABASE_URL" -At -c "
        SELECT current_database(), pg_database_size(current_database());
        SELECT name, setting, unit
        FROM pg_settings
        WHERE name IN (
            'server_version', 'max_connections',
            'shared_buffers', 'work_mem', 'effective_cache_size'
        )
        ORDER BY name;
    "

    shasum -a 256 "$binary" backend/Cargo.lock backend/load/*.sql backend/load/*.js backend/load/*.sh backend/load/*.py
} > "$run_dir/environment.txt"

backend_pid=""

stop_backend() {
    local phase="${1:-cleanup}"
    local status=0

    if [[ -z "$backend_pid" ]]; then
        return 0
    fi

    if kill -0 "$backend_pid" 2>/dev/null; then
        kill -TERM "$backend_pid" 2>/dev/null || true
    fi

    wait "$backend_pid" || status=$?
    backend_pid=""
    printf '%s\n' "$status" > "$run_dir/$phase-server.exit-code"
    return "$status"
}

cleanup() {
    stop_backend cleanup || true
}

trap cleanup EXIT

"$binary" > "$run_dir/server.log" 2>&1 &
backend_pid=$!

started=false

for attempt in {1..100}; do
    if rg -q '"message":"listening"' "$run_dir/server.log"; then
        started=true
        break
    fi

    if ! kill -0 "$backend_pid" 2>/dev/null; then
        printf 'Backend exited. See %s/server.log\n' "$run_dir" >&2
        exit 1
    fi

    sleep 0.1
done

if [[ "$started" != true ]]; then
    printf 'Backend startup timeout. See %s/server.log\n' "$run_dir" >&2
    exit 1
fi

curl --fail --silent --show-error --max-time 3 \
    "http://127.0.0.1:$PORT/ready" > "$run_dir/ready.json"

run_phase() {
    local phase="$1"
    local rate="${2:-10}"
    local duration="${3:-60s}"
    local script="backend/load/catalog.js"
    local base_url="http://127.0.0.1:$PORT"
    local tokens_file="$run_dir/$phase-tokens.json"
    local status=0
    local db_status=0

    if [[ "$profile" != "catalog" ]]; then
        script="backend/load/orders.js"
        bash backend/load/prepare_buyers.sh "$base_url" > "$tokens_file"
    fi

    printf 'Running %s: profile=%s\n' "$phase" "$profile"

    k6 run \
        -e "BASE_URL=$base_url" \
        -e "PROFILE=$profile" \
        -e "RUN_ID=$run_id-$phase" \
        -e "TOKENS_FILE=$tokens_file" \
        -e "RATE=$rate" \
        -e "DURATION=$duration" \
        -e "SUMMARY_PATH=$run_dir/$phase.json" \
        "$script" > "$run_dir/$phase.log" 2>&1 || status=$?

    printf '%s\n' "$status" > "$run_dir/$phase.exit-code"

    # Drain final requests before observing their committed database state.
    if [[ "$phase" == "measure" || "$status" -ne 0 ]]; then
        stop_backend "$phase" || true
    fi

    psql -X -qAt "$DATABASE_URL" \
        -v ON_ERROR_STOP=1 -v "profile=$profile" \
        -f backend/load/verify_orders.sql \
        > "$run_dir/$phase-db.json" \
        2> "$run_dir/$phase-db.log" || db_status=$?

    printf '%s\n' "$db_status" > "$run_dir/$phase-db.exit-code"

    python3 backend/load/report.py "$run_dir" "$phase" \
        > "$run_dir/$phase-report.log" 2>&1
}

case "$profile" in
    catalog)
        run_phase warmup 20 30s
        run_phase measure 50 120s
        ;;
    purchases)
        run_phase warmup 5 10s
        psql -X "$DATABASE_URL" -v ON_ERROR_STOP=1 \
            -f backend/load/seed.sql > "$run_dir/seed-measure.log"
        psql -X "$DATABASE_URL" -v ON_ERROR_STOP=1 \
            -f backend/load/purchase_seed.sql >> "$run_dir/seed-measure.log"
        run_phase measure 10 60s
        ;;
    hot-stock)
        run_phase measure
        ;;
esac

printf 'Results: %s\n' "$run_dir"
