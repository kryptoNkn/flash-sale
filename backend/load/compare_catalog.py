import hashlib
import json
import os
import re
import statistics
import subprocess
from datetime import datetime, timezone
from pathlib import Path

repo_dir = Path(__file__).resolve().parents[2]
database_url = (
    "postgres://flashsale:flashsale@127.0.0.1:5434/flashsale_loadtest"
)
index_name = "products_catalog_cover_trial"
as_of = "2026-12-22T00:00:00Z"

guard = """
DO $$
BEGIN
    IF current_database() <> 'flashsale_loadtest' THEN
        RAISE EXCEPTION 'Requires flashsale_loadtest';
    END IF;
END;
$$;
"""

settings = """
SET statement_timeout = '30s';
SET lock_timeout = '2s';
SET timezone = 'UTC';
SET plan_cache_mode = 'force_custom_plan';
"""


def command(arguments, **kwargs):
    return subprocess.run(
        arguments,
        cwd=repo_dir,
        text=True,
        check=True,
        **kwargs,
    )


def sql(statement, csv_mode=False):
    arguments = [
        "psql", "-X", "-q",
        "-v", "ON_ERROR_STOP=1",
        "-d", database_url,
    ]
    arguments += ["--csv", "-t"] if csv_mode else ["-A", "-t"]

    result = subprocess.run(
        arguments,
        cwd=repo_dir,
        input=settings + guard + statement,
        capture_output=True,
        text=True,
    )

    if result.returncode:
        raise RuntimeError(result.stderr.strip())

    return result.stdout.strip()


def reset_data(candidate):
    seed = (repo_dir / "backend/load/seed.sql").read_text()

    output = sql(
        f"DROP INDEX IF EXISTS public.{index_name};\n" + seed
    )

    if candidate:
        sql(f"""
            CREATE INDEX {index_name}
            ON public.products (sale_id)
            INCLUDE (id, created_at, title, stock);
        """)

    sql("""
        VACUUM (ANALYZE) public.products;
        VACUUM (ANALYZE) public.sales;
    """)

    return output


def walk(node):
    yield node
    for child in node.get("Plans", []):
        yield from walk(child)


def main():
    status = command(
        ["git", "status", "--porcelain"],
        capture_output=True,
    ).stdout

    if status.strip():
        raise SystemExit("Commit changes before comparison")

    source = (repo_dir / "backend/src/catalog.rs").read_text()
    queries = re.findall(
        r'query_as::<_,\s*CatalogItem>\(\s*r#"(.*?)"#',
        source,
        re.S,
    )

    if len(queries) != 1:
        raise SystemExit("Cannot identify the catalog SQL; update extractor")

    query = queries[0].strip().rstrip(";")
    prepare = f"PREPARE q(bigint, timestamptz) AS {query};\n"
    execute = f"EXECUTE q(50, '{as_of}'::timestamptz)"

    insert = """
        INSERT INTO products (
            id, sale_id, seller_id, title, stock, created_at
        )
        SELECT
            (
                '90000000-0000-0000-0000-' ||
                lpad(n::text, 12, '0')
            )::uuid,
            '20000000-0000-0000-0000-000000000001'::uuid,
            '10000000-0000-0000-0000-000000000001'::uuid,
            'Write product ' || n,
            100,
            '2026-01-01T00:00:00Z'::timestamptz
        FROM generate_series(1, 1000) AS g(n)
        RETURNING id
    """

    update = """
        UPDATE products
        SET title = title || ' edited'
        WHERE id BETWEEN
            '30000000-0000-0000-0000-000000000001'::uuid
            AND '30000000-0000-0000-0000-000000001000'::uuid
        RETURNING id
    """

    env = os.environ.copy()
    env["DATABASE_URL"] = database_url

    command(["docker", "compose", "up", "-d", "--wait", "postgres"])
    command(["sqlx", "database", "create"], env=env)
    command(
        ["sqlx", "migrate", "run", "--source", "backend/migrations"],
        env=env,
    )

    if sql(
        f"SELECT to_regclass('public.{index_name}') IS NOT NULL;"
    ) == "t":
        raise SystemExit("Trial index already exists; inspect it first")

    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    output_dir = repo_dir / f"backend/load/results/{stamp}-catalog-ab-{os.getpid()}"
    output_dir.mkdir(parents=True)

    metadata = {
        "commit": command(
            ["git", "rev-parse", "HEAD"], capture_output=True
        ).stdout.strip(),
        "host": command(["uname", "-a"], capture_output=True).stdout.strip(),
        "hardware": command(
            ["sysctl", "hw.model", "hw.ncpu", "hw.memsize"],
            capture_output=True,
        ).stdout.strip(),
        "postgres": sql("SELECT version();"),
        "as_of": as_of,
        "limit": 50,
        "repetitions": 5,
        "write_batch_rows": 1000,
        "read_warmups": 2,
        "query": query,
        "settings": json.loads(sql("""
            SELECT json_object_agg(
                name, json_build_object('value', setting, 'unit', unit)
            )
            FROM pg_settings
            WHERE name IN (
                'work_mem', 'shared_buffers', 'random_page_cost',
                'effective_cache_size', 'plan_cache_mode',
                'synchronous_commit', 'full_page_writes',
                'wal_compression', 'checkpoint_timeout'
            );
        """)),
        "source_sha256": {
            name: hashlib.sha256((repo_dir / name).read_bytes()).hexdigest()
            for name in (
                "backend/src/catalog.rs",
                "backend/load/seed.sql",
                "backend/load/compare_catalog.py",
            )
        },
    }

    (output_dir / "environment.json").write_text(
        json.dumps(metadata, indent=2) + "\n"
    )

    samples = []
    reference_rows = None

    try:
        for repetition in range(1, 6):
            variants = (
                ("baseline", "candidate")
                if repetition % 2
                else ("candidate", "baseline")
            )

            for operation in ("read", "insert", "update"):
                for variant in variants:
                    label = f"{repetition}-{operation}-{variant}"
                    print(label, flush=True)

                    seed_log = reset_data(variant == "candidate")
                    (output_dir / f"{label}-seed.log").write_text(seed_log)

                    sizes = json.loads(sql(f"""
                        SELECT json_build_object(
                            'candidate_index_bytes',
                            coalesce(pg_relation_size(
                                to_regclass('public.{index_name}')
                            ), 0),
                            'total_index_bytes', pg_indexes_size('products')
                        );
                    """))

                    if operation == "read":
                        rows = sql(
                            "BEGIN READ ONLY;\n" + prepare
                            + execute + ";\nROLLBACK;",
                            csv_mode=True,
                        )

                        if reference_rows is None:
                            reference_rows = rows
                            (output_dir / "result.csv").write_text(rows + "\n")

                        if rows != reference_rows:
                            raise RuntimeError("Catalog results differ")

                        statement = (
                            "BEGIN READ ONLY;\n" + prepare
                            + "\\o /dev/null\n" + execute + ";\n\\o\n"
                            + "EXPLAIN (ANALYZE, BUFFERS, WAL, SETTINGS, FORMAT JSON)\n"
                            + execute + ";\nROLLBACK;"
                        )
                    else:
                        workload = insert if operation == "insert" else update
                        statement = (
                            "BEGIN;\n"
                            "EXPLAIN (ANALYZE, BUFFERS, WAL, SETTINGS, "
                            "TIMING OFF, FORMAT JSON)\n"
                            + workload + ";\nROLLBACK;"
                        )

                    plan = json.loads(sql(statement))[0]
                    root = plan["Plan"]

                    expected_rows = 50 if operation == "read" else 1000
                    if root["Actual Rows"] != expected_rows:
                        raise RuntimeError("Unexpected workload row count")

                    (output_dir / f"{label}-plan.json").write_text(
                        json.dumps(plan, indent=2) + "\n"
                    )

                    samples.append({
                        "repetition": repetition,
                        "operation": operation,
                        "variant": variant,
                        "execution_ms": plan["Execution Time"],
                        "shared_hits": root.get("Shared Hit Blocks", 0),
                        "shared_reads": root.get("Shared Read Blocks", 0),
                        "wal_bytes": root.get("WAL Bytes", 0),
                        "wal_records": root.get("WAL Records", 0),
                        "wal_fpi": root.get("WAL FPI", 0),
                        "indexes_used": sorted({
                            node["Index Name"] for node in walk(root)
                            if "Index Name" in node
                        }),
                        **sizes,
                    })

                    (output_dir / "samples.json").write_text(
                        json.dumps(samples, indent=2) + "\n"
                    )
    finally:
        # Удаляем экспериментальный индекс и восстанавливаем исходные данные.
        reset_data(False)

    summary = {}

    for operation in ("read", "insert", "update"):
        variants = {}

        for variant in ("baseline", "candidate"):
            group = [
                row for row in samples
                if row["operation"] == operation and row["variant"] == variant
            ]
            times = [row["execution_ms"] for row in group]

            variants[variant] = {
                "median_ms": statistics.median(times),
                "min_ms": min(times),
                "max_ms": max(times),
                "median_wal_bytes": statistics.median(
                    row["wal_bytes"] for row in group
                ),
                "candidate_index_bytes": statistics.median(
                    row["candidate_index_bytes"] for row in group
                ),
                "total_index_bytes": statistics.median(
                    row["total_index_bytes"] for row in group
                ),
            }

        before = variants["baseline"]
        after = variants["candidate"]

        summary[operation] = {
            **variants,
            "execution_delta_percent": (
                (after["median_ms"] / before["median_ms"] - 1) * 100
                if before["median_ms"] > 0 else None
            ),
            "wal_delta_bytes": (
                after["median_wal_bytes"] - before["median_wal_bytes"]
            ),
        }

    (output_dir / "summary.json").write_text(
        json.dumps(summary, indent=2) + "\n"
    )
    print(json.dumps(summary, indent=2))
    print(f"Results: {output_dir}")


if __name__ == "__main__":
    main()