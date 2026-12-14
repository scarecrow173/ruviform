"""Inventory the actual WPR .etl for an RF #1242 run, not a glitch-count oracle.

From a Windows machine with a locally captured audio trace:
    python tools/dock/inspect-native-etw.py OUTPUT_DIR audio.etl
The XML dump stays in a private temporary directory, not in the repository.
tracerpt -rts must be separate from -summary:
https://learn.microsoft.com/windows-server/administration/windows-commands/tracerpt
"""
import argparse
from collections import Counter, defaultdict
from hashlib import file_digest
import json
from pathlib import Path
from uuid import UUID
import subprocess
import sys
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET


def sha256(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def session_rows(manifest):
    with manifest.open(encoding="utf-8") as rows:
        header = json.loads(next(rows))
        if header["schema"] != "rf1242-native-v1" or header["abi"] != "vst3":
            raise ValueError("unexpected run manifest")
        sessions = {}
        for line in rows:
            row = json.loads(line)
            if row["run_id"] != header["run_id"]:
                raise ValueError("mixed runs")
            if row["kind"] == "arm":
                audio = row["audio"]
                arm = row["arm"]
                times = row
            elif row["kind"] == "end" and row.get("control") is not None:
                audio = row["control"]
                arm = "cpu-load-control"
                times = audio
            else:
                continue
            guid = UUID(audio["session_guid"])
            key = str(guid).upper()
            if key in sessions or not guid.int or any(s["arm"] == arm for s in sessions.values()):
                raise ValueError("missing or reused WASAPI session")
            if audio["host_pid"] != header["host_pid"] or audio["qpc_hz"] != header["qpc_hz"]:
                raise ValueError("foreign WASAPI host or clock")
            sessions[key] = {
                "arm": arm,
                "host_pid": audio["host_pid"],
                "start_qpc": times["start_qpc"],
                "end_qpc": times["end_qpc"],
                "qpc_hz": audio["qpc_hz"],
                "endpoint_hash": audio["endpoint_hash"],
            }
            if arm == "cpu-load-control":
                sessions[key]["load_start_qpc"] = audio["load_start_qpc"]
                sessions[key]["load_end_qpc"] = audio["load_end_qpc"]
        if not sessions:
            raise ValueError("no WASAPI session to inspect")
    return header["run_id"], sessions


def inventory(xml, sessions):
    """Observe schema and exact GUID occurrences. No string-name based xrun inference."""
    tables = defaultdict(Counter)
    matches = defaultdict(Counter)
    ranges = {}
    metadata = set()
    # Keep raw payloads, paths, process names and unrelated window contents out
    # of the report. An event writer PID need not be the WASAPI client PID.
    it = ET.iterparse(xml, events=("start", "end"))
    _, root = next(it)
    for event, node in it:
        if event != "end" or node.tag.split("}")[-1] != "Event":
            continue
        system = node.find("{*}System")
        if system is not None:
            provider = system.find("{*}Provider")
            process = system.find("{*}Execution")
            pid = process.get("ProcessID") if process is not None else None
            key = (
                provider.get("Guid") if provider is not None else None,
                system.findtext("{*}EventID"),
                system.findtext("{*}Version"),
            )
            stamp = system.find("{*}TimeCreated")
            raw_time = stamp.get("SystemTime") if stamp is not None else None
            fields = []
            for field in node.findall("{*}EventData/{*}Data"):
                name = field.get("Name", "")
                fields.append(name)
                value = (field.text or "").strip().strip("{}").upper()
                if value and value in sessions:
                    identity = (name, sessions[value]["arm"], pid)
                    matches[key][identity] += 1
                    # Preserve only the first/last exact GUID matches in event order;
                    # -rts does not prove that these strings are host QPC units.
                    window = ranges.setdefault((key, identity), [raw_time, None])
                    window[1] = raw_time
                if name in ("EventsLost", "BuffersLost", "PerfFreq", "ClockType") and value.isdecimal():
                    # Do not assume every similarly named payload is authoritative.
                    metadata.add((*key, name, int(value)))
            tables[key][tuple(fields)] += 1
        node.clear()
        root.clear()
    if not tables:
        raise ValueError("tracerpt did not expose a readable event schema")
    return {
        "providers": [
            {
                "provider_id": key[0],
                "event_id": key[1],
                "version": key[2],
                "schemas": [{"fields": list(fields), "n": n} for fields, n in values.items()],
                "guid_matches": [
                    {
                        "field": name, "arm": arm, "writer_pid": pid, "n": n,
                        "raw_time_bounds": ranges[(key, (name, arm, pid))],
                    }
                    for (name, arm, pid), n in matches[key].items()
                ],
            }
            for key, values in tables.items()
        ],
        "possible_trace_metadata": sorted(metadata, key=str),
    }


def probe(directory, etl):
    run_id, sessions = session_rows(directory / "run.jsonl")
    out = directory / "etw-inventory.json"
    if out.exists():
        raise FileExistsError(out)
    trace = etl.resolve(strict=True)
    if not trace.is_file() or trace.suffix.lower() != ".etl":
        raise ValueError("expected a saved .etl file")
    digest = sha256(trace)
    with TemporaryDirectory(prefix="rf1242-") as scratch:
        xml = Path(scratch) / "events.xml"
        subprocess.run(
            ["tracerpt.exe", str(trace), "-of", "XML", "-rts", "-o", str(xml)],
            cwd=scratch,
            check=True,
        )
        evidence = inventory(xml, sessions)
    if sha256(trace) != digest:
        raise ValueError("ETL changed during export")
    with out.open("x", encoding="utf-8") as dest:
        json.dump(
            {
                "schema": "rf1242-etw-inventory-v1",
                "run_id": run_id,
                "sessions": sessions,
                "etl_sha256": digest,
                **evidence,
                "lost_events": None,
                "device_xruns": None,
                "underruns": None,
                "verdict": "NotRun",
                "reason": "Provider mapping, loss counters, QPC linkage and load control need confirmation.",
            },
            dest,
            indent=2,
        )
    print("Inventory only; no glitch count or Dock acceptance:", out)
    return 2


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("trace", type=Path)
    args = parser.parse_args()
    try:
        sys.exit(probe(args.directory, args.trace))
    except (OSError, ValueError, TypeError, AttributeError, KeyError, ET.ParseError, subprocess.CalledProcessError, StopIteration) as error:
        sys.exit(f"Cannot inspect WPR trace: {error}")
