"""Offline checks with synthetic data; these are not benchmark results."""

import json
import tempfile
import unittest
from pathlib import Path

from report import build_report


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name)
        self.summary = {
            "profile": {"name": "hot-stock"},
            "result": {
                "state": {"testRunDurationMs": 1000},
                "metrics": {},
            },
        }
        self.metrics = self.summary["result"]["metrics"]
        for name, count in (
            ("http_reqs", 20), ("orders_created", 5),
            ("orders_sold_out", 15), ("unexpected_errors", 0),
        ):
            self.metrics[name] = {"values": {"count": count}}
        self.metrics["http_req_failed"] = {"values": {"passes": 0, "fails": 20}}
        self.metrics["checks"] = {"values": {"passes": 20, "fails": 0}}
        for name in (
            "http_req_duration", "purchase_success_duration", "purchase_rejection_duration"
        ):
            self.metrics[name] = {"values": {"med": 2, "p(95)": 4, "p(99)": 5}}
        self.database = {
            "profile": "hot-stock", "stock_rows": 10000,
            "orders": 5, "items": 5, "purchased_units": 5,
            "partial_orders": 0, "negative_stock_rows": 0,
            "stock_mismatches": 0, "invalid_items": 0, "hot_remaining": 0,
        }
        (self.path / "environment.txt").write_text("a" * 40 + "\nprofile=hot-stock\n")
        for suffix in (".exit-code", "-db.exit-code", "-server.exit-code"):
            (self.path / f"measure{suffix}").write_text("0\n")

    def report(self):
        (self.path / "measure.json").write_text(json.dumps(self.summary))
        (self.path / "measure-db.json").write_text(json.dumps(self.database))
        return build_report(self.path)

    def test_business_rejections_are_separate_from_unexpected_errors(self):
        report = self.report()
        self.assertTrue(report["ok"])
        self.assertEqual(report["expected_business_rejections"], 15)
        self.assertEqual(report["unexpected_errors"], 0)
        self.assertEqual(report["throughput_rps"], 20)
        self.assertEqual(report["successful_throughput_rps"], 5)
        self.assertEqual(report["latency"]["successful"]["samples"], 5)

    def test_lost_confirmation_does_not_imply_broken_database_invariants(self):
        self.metrics["orders_created"]["values"]["count"] = 4
        self.metrics["unexpected_errors"]["values"]["count"] = 1
        self.metrics["http_req_failed"]["values"]["passes"] = 1
        (self.path / "measure.exit-code").write_text("99\n")
        report = self.report()
        self.assertFalse(report["ok"])
        self.assertTrue(report["database_invariants_ok"])
        self.assertEqual(report["orders_minus_confirmed_purchases"], 1)
        self.assertEqual(report["unexpected_http_errors"], 1)

    def test_stock_mismatch_fails_otherwise_successful_run(self):
        self.database["stock_mismatches"] = 1
        report = self.report()
        self.assertFalse(report["ok"])
        self.assertFalse(report["database_invariants_ok"])

    def test_missing_summary_still_records_database_snapshot(self):
        (self.path / "measure-db.json").write_text(json.dumps(self.database))
        report = build_report(self.path)
        self.assertFalse(report["ok"])
        self.assertEqual(report["profile"], "hot-stock")
        self.assertEqual(report["database"]["orders"], 5)
        self.assertIsNone(report["latency"]["all"])
        self.assertTrue(report["problems"])

    def test_missing_database_snapshot_is_not_success(self):
        self.report()
        (self.path / "measure-db.json").unlink()
        report = build_report(self.path)
        self.assertFalse(report["ok"])
        self.assertIsNone(report["database"])

    def test_missing_stock_rows_fail_even_without_negative_quantities(self):
        self.database["stock_rows"] = 9999
        report = self.report()
        self.assertFalse(report["ok"])
        self.assertFalse(report["database_invariants_ok"])


if __name__ == "__main__":
    unittest.main()
