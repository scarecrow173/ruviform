"""No Windows telemetry: an artificial event schema only tests redaction and binding."""
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from unittest import TestCase, main
from unittest.mock import patch

api = runpy.run_path(str(Path(__file__).with_name("inspect-native-etw.py")))


class Inventory(TestCase):
    def test_provider_metadata_not_a_glitch_oracle(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            etl = root / "sample.etl"
            etl.write_bytes(b"not a real ETL")
            rows = [
                {"run_id": "abc", "schema": "rf1242-native-v1", "abi": "vst3", "host_pid": 41, "qpc_hz": 123},
                {
                    "run_id": "abc",
                    "kind": "arm",
                    "arm": "closed",
                    "start_qpc": 11,
                    "end_qpc": 23,
                    "audio": {
                        "session_guid": "1ab23456-0000-0000-0000-123456789ab1",
                        "host_pid": 41,
                        "qpc_hz": 123,
                        "endpoint_hash": "hash",
                    },
                },
            ]
            rows.append({
                "kind": "end", "run_id": "abc",
                "control": {
                    **rows[1]["audio"],
                    "session_guid": "1ab23456-0000-0000-0000-123456789ab2",
                    "start_qpc": 24, "load_start_qpc": 25,
                    "load_end_qpc": 28, "end_qpc": 30,
                },
            })
            (root / "run.jsonl").write_text("".join(json.dumps(row) + "\n" for row in rows))

            def fake_export(cmd, **kwargs):
                self.assertIn("-rts", cmd)
                self.assertNotIn("-summary", cmd)
                Path(cmd[-1]).write_text(
                    '<Events xmlns="urn:sample"><Event><System><Provider Guid="provider"/>'
                    '<TimeCreated SystemTime="123456"/><EventID>9</EventID><Version>3</Version><Execution ProcessID="99"/>'
                    '</System><EventData><Data Name="Control">{1ab23456-0000-0000-0000-123456789ab1}</Data>'
                    '<Data Name="EventsLost">1</Data><Data Name="Detail">PRIVATE</Data>'
                    '</EventData></Event></Events>'
                )

            with patch("subprocess.run", side_effect=fake_export):
                self.assertEqual(api["probe"](root, etl), 2)
                with self.assertRaises(FileExistsError):
                    api["probe"](root, etl)
            data = (root / "etw-inventory.json").read_text()
            self.assertNotIn("PRIVATE", data)
            report = json.loads(data)
            event = report["providers"][0]
            self.assertEqual(event["guid_matches"][0]["raw_time_bounds"], ["123456", "123456"])
            self.assertEqual(report["sessions"]["1AB23456-0000-0000-0000-123456789AB2"]["load_end_qpc"], 28)
            self.assertEqual(event["provider_id"], "provider")
            self.assertEqual(event["version"], "3")
            self.assertEqual(event["guid_matches"][0]["arm"], "closed")
            self.assertEqual(event["guid_matches"][0]["writer_pid"], "99")
            self.assertEqual(report["sessions"]["1AB23456-0000-0000-0000-123456789AB1"]["host_pid"], 41)
            self.assertEqual(report["possible_trace_metadata"][0][-1], 1)
            self.assertIsNone(report["lost_events"])
            self.assertIsNone(report["device_xruns"])
            self.assertEqual(report["verdict"], "NotRun")
            self.assertFalse((root / "etw.jsonl").exists())

    def test_missing_or_unbound_trace_does_not_generate_inventory(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifest = root / "run.jsonl"
            manifest.write_text('{"schema":"rf1242-native-v1","abi":"vst3","run_id":"a"}\n')
            with self.assertRaisesRegex(ValueError, "no WASAPI"):
                api["session_rows"](manifest)
            with manifest.open("a") as rows:
                rows.write('{"run_id":"b","kind":"arm"}\n')
            with self.assertRaisesRegex(ValueError, "mixed runs"):
                api["session_rows"](manifest)
            events = root / "events.xml"
            events.write_text("<Events/>")
            with self.assertRaisesRegex(ValueError, "readable event"):
                api["inventory"](events, {})
            self.assertFalse((root / "etw-inventory.json").exists())


if __name__ == "__main__":
    main()
