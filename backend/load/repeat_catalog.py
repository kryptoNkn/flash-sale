import json
import subprocess
import sys
from pathlib import Path

repo_dir = Path(__file__).resolve().parents[2]
results_dir = repo_dir / "backend/load/results"

def load(path):
    return json.loads(path.read_text())

def conditions(directory):
    lines = (directory / "environment.txt").read_text().splitlines()

    prefixes = (
        "Darwin ", "hw.", "machdep.", "rustc ", "cargo ",
        "sqlx-cli ", "k6 ", "Docker version=", "Postgres image=",
        "TOKIO_WORKER_THREADS=", "RUST_LOG=",
        "SQLx min_connections=",
        "max_connections|", "shared_buffers|", "work_mem|",
        "effective_cache_size|", "server_version|",
    )

    selected = sorted(
        line.strip()
        for line in lines
        if line.strip().startswith(prefixes)
    )

    hashes = {}
    for suffix in (
        "backend/target/release/backend",
        "backend/Cargo.lock",
        "backend/load/catalog.js",
        "backend/load/seed.sql",
    ):
        for line in lines:
            parts = line.split(maxsplit=1)
            if len(parts) == 2 and parts[1].strip().endswith(suffix):
                hashes[suffix] = parts[0]
                break

        if suffix not in hashes:
            raise SystemExit(f"Missing fingerprint: {suffix}")

    return {"environment": selected, "hashes": hashes}


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Pass the baseline result directory")

    baseline_dir = Path(sys.argv[1]).resolve()
    before = load(baseline_dir / "measure-report.json")

    if before["profile"] != "catalog" or not before["ok"]:
        raise SystemExit("Baseline must be a successful catalog run")

    unchanged = subprocess.run(
        [
            "git", "diff", "--quiet", before["commit"], "HEAD", "--",
            "backend/src", "backend/migrations",
            "backend/Cargo.toml", "backend/Cargo.lock",
            "backend/load/catalog.js", "backend/load/seed.sql",
            "backend/load/run.sh",
        ],
        cwd=repo_dir,
    )

    if unchanged.returncode != 0:
        raise SystemExit(
            "Application or workload changed; review comparability first"
        )

    existing = set(results_dir.glob("*/measure-report.json"))

    subprocess.run(
        ["bash", "backend/load/run.sh", "catalog"],
        cwd=repo_dir,
        check=True,
    )

    added = set(results_dir.glob("*/measure-report.json")) - existing
    if len(added) != 1:
        raise SystemExit("Cannot identify the new result")

    after_path = added.pop()
    after_dir = after_path.parent
    after = load(after_path)

    before_config = load(baseline_dir / "measure.json")["profile"]
    after_config = load(after_dir / "measure.json")["profile"]

    same_conditions = conditions(baseline_dir) == conditions(after_dir)
    same_protocol = before_config == after_config
    same_database = before["database"] == after["database"]

    def metrics(report):
        return {
            "throughput_rps": report["throughput_rps"],
            **{
                key: value
                for key, value in report["latency"]["all"].items()
                if key != "samples"
            },
            "unexpected_errors": report["unexpected_errors"],
            "business_rejections": report["expected_business_rejections"],
            "dropped_iterations": report["dropped_iterations"],
        }

    old_metrics = metrics(before)
    new_metrics = metrics(after)

    comparison = {
        "kind": "baseline_repeat",
        "before_directory": str(baseline_dir),
        "after_directory": str(after_dir),
        "before_commit": before["commit"],
        "after_commit": after["commit"],
        "same_protocol": same_protocol,
        "same_recorded_conditions": same_conditions,
        "same_database_state": same_database,
        "before": old_metrics,
        "after": new_metrics,
        "delta": {
            key: new_metrics[key] - old_metrics[key]
            for key in old_metrics
        },
        "ok": (
            before["ok"] and after["ok"]
            and same_protocol and same_conditions and same_database
        ),
    }

    text = json.dumps(comparison, indent=2, ensure_ascii=False)
    (after_dir / "comparison.json").write_text(text + "\n")
    print(text)

    if not comparison["ok"]:
        raise SystemExit("Runs require review; see comparison.json")


if __name__ == "__main__":
    main()