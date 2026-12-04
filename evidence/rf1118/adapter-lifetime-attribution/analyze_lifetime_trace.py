#!/usr/bin/env python3
"""Correlate Ruviform.VirtualAudio.Lifecycle events from tracerpt XML.

The script intentionally uses only the Python standard library so it can be
run on a downloaded probe artifact without provisioning a Python environment.
It writes a compact JSON summary and, optionally, a JSONL event stream for
manual inspection. Pointer values are correlation tokens within one boot/run,
not persistent identities.
"""

from __future__ import annotations

import argparse
import json
import xml.etree.ElementTree as ET
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any

LIFECYCLE_PROVIDER = "{9E87B254-645E-4368-A17C-2BB2DFDBF19A}".lower()
HOT_EVENTS = {"WaveStreamSetState"}


def local_name(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def children(elem: ET.Element, name: str) -> list[ET.Element]:
    return [child for child in elem if local_name(child.tag) == name]


def first_child(elem: ET.Element, name: str) -> ET.Element | None:
    for child in elem:
        if local_name(child.tag) == name:
            return child
    return None


def parse_number(value: Any) -> Any:
    if not isinstance(value, str):
        return value
    text = value.strip()
    if not text:
        return value
    try:
        if text.lower().startswith("0x"):
            return int(text, 16)
        if text.lstrip("-").isdigit():
            return int(text, 10)
    except ValueError:
        return value
    return value


def pointer_key(value: Any) -> str:
    number = parse_number(value)
    if isinstance(number, int):
        return f"0x{number:x}"
    if value is None:
        return ""
    return str(value)


def parse_event(elem: ET.Element) -> dict[str, Any] | None:
    system = first_child(elem, "System")
    if system is None:
        return None
    provider = first_child(system, "Provider")
    provider_guid = (provider.get("Guid") or provider.get("guid") or "").lower() if provider is not None else ""
    if provider_guid != LIFECYCLE_PROVIDER:
        return None

    time_created = first_child(system, "TimeCreated")
    execution = first_child(system, "Execution")
    rendering = first_child(elem, "RenderingInfo")
    task_elem = first_child(rendering, "Task") if rendering is not None else None

    fields: dict[str, Any] = {}
    event_data = first_child(elem, "EventData")
    if event_data is not None:
        for data in event_data.iter():
            if local_name(data.tag) != "Data":
                continue
            name = data.get("Name") or data.get("name")
            if name:
                fields[name] = parse_number((data.text or "").strip())

    event_name = fields.get("Event") or ((task_elem.text or "").strip() if task_elem is not None else "")
    return {
        "utc": time_created.get("SystemTime") if time_created is not None else None,
        "event": event_name,
        "process_id": parse_number(execution.get("ProcessID")) if execution is not None else None,
        "thread_id": parse_number(execution.get("ThreadID")) if execution is not None else None,
        "fields": fields,
    }


def important_event(event: dict[str, Any]) -> bool:
    return event["event"] not in HOT_EVENTS


def summarize(events: list[dict[str, Any]]) -> dict[str, Any]:
    counts = Counter(event["event"] for event in events)
    adapters: dict[str, dict[str, Any]] = defaultdict(lambda: {
        "event_counts": Counter(),
        "add_return_addresses": Counter(),
        "release_return_addresses": Counter(),
        "qi_interfaces": Counter(),
        "trace_refs_min": None,
        "trace_refs_max": None,
        "trace_refs_final": None,
        "fdos": Counter(),
        "miniports": Counter(),
        "streams": Counter(),
    })
    fdo_events: dict[str, Counter] = defaultdict(Counter)
    irp_events: dict[str, Counter] = defaultdict(Counter)
    key_timeline: list[dict[str, Any]] = []

    for index, event in enumerate(events):
        name = event["event"]
        fields = event["fields"]
        adapter = pointer_key(fields.get("Adapter"))
        fdo = pointer_key(fields.get("Fdo"))
        irp = pointer_key(fields.get("Irp"))
        if fdo:
            fdo_events[fdo][name] += 1
        if irp:
            irp_events[irp][name] += 1

        if important_event(event):
            key_timeline.append({
                "index": index,
                "utc": event["utc"],
                "event": name,
                "thread_id": event["thread_id"],
                "qpc": fields.get("Qpc"),
                "fdo": fdo or None,
                "irp": irp or None,
                "adapter": adapter or None,
                "status": fields.get("Status"),
                "refs_returned": fields.get("RefsReturned"),
                "trace_refs": fields.get("TraceRefs"),
                "return_address": pointer_key(fields.get("ReturnAddress")) or None,
                "miniport": pointer_key(fields.get("Miniport")) or None,
                "stream": pointer_key(fields.get("Stream")) or None,
                "pin": fields.get("Pin"),
                "capture": fields.get("Capture"),
                "instance_id": fields.get("InstanceId"),
                "subdevice": fields.get("Subdevice"),
                "interface_kind": fields.get("InterfaceKind"),
                "previous_instances": fields.get("PreviousInstances"),
                "remaining_instances": fields.get("RemainingInstances"),
            })

        if not adapter or adapter in {"0x0", "0"}:
            continue
        info = adapters[adapter]
        info["event_counts"][name] += 1
        if fdo:
            info["fdos"][fdo] += 1
        miniport = pointer_key(fields.get("Miniport"))
        stream = pointer_key(fields.get("Stream"))
        if miniport and miniport not in {"0x0", "0"}:
            info["miniports"][miniport] += 1
        if stream and stream not in {"0x0", "0"}:
            info["streams"][stream] += 1
        if name == "AdapterAddRef":
            info["add_return_addresses"][pointer_key(fields.get("ReturnAddress"))] += 1
        elif name == "AdapterRelease":
            info["release_return_addresses"][pointer_key(fields.get("ReturnAddress"))] += 1
        elif name == "AdapterQueryInterface":
            info["qi_interfaces"][str(fields.get("InterfaceKind"))] += 1
        trace_refs = fields.get("TraceRefs")
        if isinstance(trace_refs, int):
            info["trace_refs_min"] = trace_refs if info["trace_refs_min"] is None else min(info["trace_refs_min"], trace_refs)
            info["trace_refs_max"] = trace_refs if info["trace_refs_max"] is None else max(info["trace_refs_max"], trace_refs)
            info["trace_refs_final"] = trace_refs

    adapter_summary = {}
    for adapter, info in sorted(adapters.items()):
        adapter_summary[adapter] = {
            "event_counts": dict(sorted(info["event_counts"].items())),
            "add_return_addresses": dict(info["add_return_addresses"].most_common()),
            "release_return_addresses": dict(info["release_return_addresses"].most_common()),
            "qi_interfaces": dict(sorted(info["qi_interfaces"].items())),
            "trace_refs_min": info["trace_refs_min"],
            "trace_refs_max": info["trace_refs_max"],
            "trace_refs_final": info["trace_refs_final"],
            "fdos": dict(info["fdos"].most_common()),
            "miniports": dict(info["miniports"].most_common()),
            "streams": dict(info["streams"].most_common()),
        }

    return {
        "schema_version": "rf1118-adapter-lifetime-summary/v1",
        "provider": LIFECYCLE_PROVIDER,
        "event_count": len(events),
        "event_counts": dict(sorted(counts.items())),
        "adapters": adapter_summary,
        "fdo_event_counts": {key: dict(value) for key, value in sorted(fdo_events.items())},
        "irp_event_counts": {key: dict(value) for key, value in sorted(irp_events.items())},
        "key_timeline": key_timeline,
        "hot_events_omitted_from_timeline": sorted(HOT_EVENTS),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("xml", type=Path)
    parser.add_argument("--summary", type=Path, required=True)
    parser.add_argument("--jsonl", type=Path)
    args = parser.parse_args()

    events: list[dict[str, Any]] = []
    for _unused, elem in ET.iterparse(args.xml, events=("end",)):
        if local_name(elem.tag) != "Event":
            continue
        parsed = parse_event(elem)
        if parsed is not None:
            events.append(parsed)
        elem.clear()

    summary = summarize(events)
    args.summary.parent.mkdir(parents=True, exist_ok=True)
    args.summary.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if args.jsonl is not None:
        args.jsonl.parent.mkdir(parents=True, exist_ok=True)
        with args.jsonl.open("w", encoding="utf-8") as output:
            for index, event in enumerate(events):
                output.write(json.dumps({"index": index, **event}, ensure_ascii=False) + "\n")

    print(f"events={len(events)} summary={args.summary}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
