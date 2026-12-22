"""Summarize one k6 phase and its database snapshot (standard library only)."""

import json
import re
import sys
from pathlib import Path


def build_report(run_dir, phase="measure"):
    problems = []

    def read_json(name):
        try:
            data = json.loads((run_dir / name).read_text())
            if not isinstance(data, dict):
                raise ValueError("expected a JSON object")
            return data
        except (OSError, ValueError) as error:
            problems.append(f"Cannot read {name}: {error}")
            return None

    def exit_code(suffix):
        path = run_dir / f"{phase}{suffix}"
        if not path.exists():
            return None
        try:
            return int(path.read_text().strip())
        except (OSError, ValueError):
            problems.append(f"Invalid exit code: {path.name}")
            return None

    source = read_json(f"{phase}.json") or {}
    try:
        environment = (run_dir / "environment.txt").read_text()
    except OSError:
        environment = ""
    environment_profile = next(
        (line.removeprefix("profile=") for line in environment.splitlines()
         if line.startswith("profile=")),
        "catalog",
    )
    result = source.get("result", {})
    metrics = result.get("metrics", {})
    profile = source.get("profile", {}).get("name", environment_profile)

    def values(name):
        return metrics.get(name, {}).get("values", {})

    def count(name):
        return int(values(name).get("count", 0))

    def latency(name, samples):
        data = values(name)
        if not samples or not all(key in data for key in ("med", "p(95)", "p(99)")):
            return None
        return {
            "samples": samples,
            "p50_ms": data["med"],
            "p95_ms": data["p(95)"],
            "p99_ms": data["p(99)"],
        }

    total = count("http_reqs")
    unexpected = count("unexpected_errors")
    rejected = count("orders_sold_out")
    created = count("orders_created")
    succeeded = total - unexpected if profile == "catalog" else created
    duration = result.get("state", {}).get("testRunDurationMs", 0) / 1000

    required = {"http_reqs", "http_req_failed", "http_req_duration", "checks", "unexpected_errors"}
    if profile != "catalog":
        required |= {"orders_created", "orders_sold_out"}
    metrics_complete = required.issubset(metrics)
    if not metrics_complete:
        problems.append("Missing metrics: " + ", ".join(sorted(required - metrics.keys())))

    codes = {
        "k6": exit_code(".exit-code"),
        "database": exit_code("-db.exit-code"),
        "server": exit_code("-server.exit-code"),
    }
    database = read_json(f"{phase}-db.json")
    invariant_fields = (
        "partial_orders", "negative_stock_rows", "stock_mismatches", "invalid_items"
    )
    invariants = (
        database is not None
        and database.get("profile") == profile
        and database.get("stock_rows") == 10000
        and all(database.get(name) == 0 for name in invariant_fields)
    )
    ack_delta = (
        database["orders"] - created
        if database is not None and "orders" in database else None
    )

    commit = next(
        (line for line in environment.splitlines() if re.fullmatch(r"[0-9a-f]{40}", line)),
        None,
    )

    failed_checks = int(values("checks").get("fails", 0))
    # Rate "passes" counts true samples: for http_req_failed, those are failures.
    http_errors = int(values("http_req_failed").get("passes", 0))
    dropped = count("dropped_iterations")
    success_metric = (
        "catalog_success_duration" if profile == "catalog" else "purchase_success_duration"
    )
    report = {
        "profile": profile,
        "phase": phase,
        "commit": commit,
        "finite_burst": profile == "hot-stock",
        "duration_seconds": duration,
        "requests": total,
        "throughput_rps": total / duration if duration > 0 else None,
        "successful_operations": succeeded,
        "successful_throughput_rps": succeeded / duration if duration > 0 else None,
        "expected_business_rejections": rejected,
        "unexpected_errors": unexpected,
        "unexpected_http_errors": http_errors,
        "failed_checks": failed_checks,
        "dropped_iterations": dropped,
        "unclassified_requests": total - succeeded - rejected - unexpected,
        "metrics_complete": metrics_complete,
        "latency": {
            "all": latency("http_req_duration", total),
            "successful": latency(success_metric, succeeded),
            "business_rejections": latency("purchase_rejection_duration", rejected),
        },
        "database": database,
        "database_invariants_ok": invariants,
        "orders_minus_confirmed_purchases": ack_delta,
        "exit_codes": codes,
        "problems": problems,
    }
    report["ok"] = bool(
        profile in ("catalog", "purchases", "hot-stock")
        and total > 0 and duration > 0 and commit
        and metrics_complete and not problems
        and codes["k6"] == 0 and codes["database"] == 0
        and (codes["server"] == 0 or (phase == "warmup" and codes["server"] is None))
        and unexpected == 0 and http_errors == 0 and failed_checks == 0
        and dropped == 0 and report["unclassified_requests"] == 0
        and invariants and ack_delta == 0
        and all(report["latency"][name] is not None for name, n in (
            ("all", total), ("successful", succeeded), ("business_rejections", rejected)
        ) if n > 0)
    )
    return report


def main():
    run_dir = Path(sys.argv[1])
    phase = sys.argv[2] if len(sys.argv) > 2 else "measure"
    report = build_report(run_dir, phase)
    text = json.dumps(report, indent=2, ensure_ascii=False)
    (run_dir / f"{phase}-report.json").write_text(text + "\n")
    print(text)
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
