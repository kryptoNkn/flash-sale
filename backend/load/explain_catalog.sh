#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_dir"

if [[ -n "$(git status --porcelain)" ]]; then
    printf 'Commit changes before collecting a reproducible plan.\n' >&2
    exit 1
fi

export DATABASE_URL="postgres://flashsale:flashsale@127.0.0.1:5434/flashsale_loadtest"

as_of="2026-12-22T00:00:00Z"
run_id="$(date -u +%Y%m%dT%H%M%SZ)-explain-catalog-$$"
run_dir="$repo_dir/backend/load/results/$run_id"

mkdir -p "$run_dir"

docker compose up -d --wait postgres

sqlx database create
sqlx migrate run --source backend/migrations

psql -X "$DATABASE_URL" \
    -v ON_ERROR_STOP=1 \
    -f backend/load/seed.sql \
    > "$run_dir/seed.log"

{
    date -u
    git rev-parse HEAD
    uname -a
    sysctl hw.model machdep.cpu.brand_string hw.ncpu hw.memsize
    sqlx --version

    printf 'query=GET /catalog?limit=50\n'
    printf 'as_of=%s\n' "$as_of"
    printf 'plan_cache_mode_for_explain=force_custom_plan\n'
    printf 'repetitions=5; warmup=1 query before each plan\n'

    docker info --format \
        'Docker version={{.ServerVersion}} CPUs={{.NCPU}} MemoryBytes={{.MemTotal}}'

    docker inspect --format \
        'Postgres image={{.Image}} NanoCpus={{.HostConfig.NanoCpus}} MemoryBytes={{.HostConfig.Memory}}' \
        flashsale-postgres

    psql -X "$DATABASE_URL" \
        -v ON_ERROR_STOP=1 \
        -v "as_of=$as_of" <<'SQL'
SELECT version();

SELECT
    (SELECT count(*) FROM sales) AS sales,
    (SELECT count(*) FROM products) AS products,
    (
        SELECT count(*)
        FROM products p
        JOIN sales s ON s.id = p.sale_id
        WHERE s.starts_at <= :'as_of'::timestamptz
          AND :'as_of'::timestamptz < s.ends_at
    ) AS active_products;

SELECT name, setting, unit
FROM pg_settings
WHERE name IN (
    'block_size',
    'shared_buffers',
    'work_mem',
    'effective_cache_size',
    'random_page_cost',
    'seq_page_cost',
    'default_statistics_target',
    'max_parallel_workers_per_gather',
    'jit',
    'track_io_timing'
)
ORDER BY name;

SELECT tablename, indexname, indexdef
FROM pg_indexes
WHERE schemaname = 'public'
  AND tablename IN ('sales', 'products')
ORDER BY tablename, indexname;
SQL

    shasum -a 256 \
        backend/src/catalog.rs \
        backend/load/seed.sql \
        backend/load/explain_catalog.sql \
        backend/migrations/*.sql
} > "$run_dir/environment.txt"

for repetition in {1..5}; do
    psql -X "$DATABASE_URL" \
        -v ON_ERROR_STOP=1 \
        -v "as_of=$as_of" \
        -f backend/load/explain_catalog.sql \
        > "$run_dir/plan-$repetition.txt" \
        2> "$run_dir/plan-$repetition.stderr"
done

printf 'Plans saved to %s\n' "$run_dir"