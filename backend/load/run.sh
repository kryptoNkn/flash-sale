#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_dir"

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

    shasum -a 256 "$binary" backend/Cargo.lock backend/load/seed.sql
} > "$run_dir/environment.txt"

backend_pid=""

cleanup() {
    if [[ -n "$backend_pid" ]] &&
       kill -0 "$backend_pid" 2>/dev/null; then
        kill -TERM "$backend_pid" 2>/dev/null || true
        wait "$backend_pid" || true
    fi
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
    local rate="$2"
    local duration="$3"
    local status=0

    printf 'Running %s: %s requests/s for %s\n' \
        "$phase" "$rate" "$duration"

    k6 run \
        -e "BASE_URL=http://127.0.0.1:$PORT" \
        -e "RATE=$rate" \
        -e "DURATION=$duration" \
        -e "SUMMARY_PATH=$run_dir/$phase.json" \
        backend/load/catalog.js \
        > "$run_dir/$phase.log" 2>&1 || status=$?

    printf '%s\n' "$status" > "$run_dir/$phase.exit-code"
    return "$status"
}

run_phase warmup 20 30s
run_phase measure 50 120s

printf 'Results: %s\n' "$run_dir"