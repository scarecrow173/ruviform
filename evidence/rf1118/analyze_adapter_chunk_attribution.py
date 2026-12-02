"""rf#1118 adapter chunk attribution artifact analyzer.

Run from the repository root after downloading the three GitHub Actions artifacts:

    python evidence/rf1118/analyze_adapter_chunk_attribution.py \
      --cpal-artifact .tmp-rf1118-artifacts/run46988650530/virtual-audio-driver-probe-windows-2025-attempt-1 \
      --baseline-stage .tmp-rf1118-artifacts/run46712402863/virtual-audio-driver-probe-windows-2025-attempt-1/stage-os-endpoint-wiring-windows-2025.txt \
      --roundtrip-stage .tmp-rf1118-artifacts/run45952355037/virtual-audio-driver-probe-windows-2025-attempt-1/stage-os-endpoint-wiring-windows-2025.txt \
      --out evidence/rf1118/adapter-chunk-attribution

The script uses only the Python standard library. It writes machine-readable JSON
and Markdown tables; it does not modify the downloaded artifacts.
"""

from __future__ import annotations

import argparse
import json
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any

RUN_PROVENANCE = {
    "46988650530": {
        "artifact_id": 15663388268,
        "artifact_digest": "sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016",
        "head_sha": "00df0933ac1c60b84d361c015a4fe043965a3d37",
    },
    "46712402863": {
        "artifact_id": 15521628871,
        "artifact_digest": "sha256:eeb2ee6c0b1bf9090984c63487f64985786cfad04654178022f6810da9dc622e",
        "head_sha": "6f77f3df55caae62a4175ba47562dfe613411e7c",
    },
    "45952355037": {
        "artifact_id": 15177014850,
        "artifact_digest": "sha256:2043f3653ba95c76e6af4c28a8ab7acb38d61f745bb2256cc23df0ecbfc44931",
        "head_sha": "d2b7397494880c4bbfae14dac0b85278de456408",
    },
}

EVENT_RE = re.compile(
    r"(?P<kind>render_timestamp_event|roundtrip_output_timestamp_event): .*?"
    r"index=(?P<index>\d+) .*?"
    r"frames=(?P<frames>\d+) .*?"
    r"supply_frame_cursor=(?P<cursor>\d+) .*?"
    r"callback_ns=(?P<callback>-?\d+) .*?"
    r"interval_ns=(?P<interval>none|-?\d+) .*?"
    r"regression_backstep_ns=(?P<backstep>none|-?\d+) .*?"
    r"host_interval_ns=(?P<host_interval>none|\d+)"
)


@dataclass(frozen=True)
class StageEvent:
    index: int
    frames: int
    cursor: int
    callback_ns: int
    host_interval_ns: int | None
    regression_backstep_ns: int | None


def read_json(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def load_cpal_outputs(path: Path) -> list[dict[str, Any]]:
    events = []
    with path.open(encoding="utf-8") as file:
        for line in file:
            event = json.loads(line)
            if event.get("kind") == "output_callback":
                events.append(event)
    return events


def adapter_regressions(events: list[dict[str, Any]]) -> list[dict[str, Any]]:
    regressions = []
    for previous, current in zip(events, events[1:], strict=False):
        delta = current["callback_ns"] - previous["callback_ns"]
        if delta < 0:
            regressions.append(
                {
                    "index": current["callback_index"],
                    "delta_ns": delta,
                    "previous_index": previous["callback_index"],
                }
            )
    return regressions


def process_for_cursor(processes: list[dict[str, Any]], cursor: int) -> dict[str, Any] | None:
    for process in processes:
        if process["frames_written_before"] <= cursor < process["frames_written_after"]:
            return process
    return None


def cpal_case_rows(cpal_root: Path, case: str) -> dict[str, Any]:
    probe_root = cpal_root / "cpal-wasapi-probe-windows-2025"
    summary = read_json(probe_root / f"cpal-wasapi-summary-{case}.json")
    processes = load_cpal_outputs(probe_root / f"cpal-wasapi-events-{case}.jsonl")
    adapter = summary["adapter_log"]["events"]
    regressions = adapter_regressions(adapter)

    selected_ordinals = {1, 2}
    focus_regressions = []
    for regression in regressions:
        index = regression["index"]
        neighborhood = adapter[max(0, index - 3) : min(len(adapter), index + 1)]
        ordinals = {
            process["process_ordinal"]
            for event in neighborhood
            if (process := process_for_cursor(processes, event["supply_frame_cursor"])) is not None
        }
        selected_ordinals.update(ordinals)
        focus_regressions.append({**regression, "cpal_process_ordinals": sorted(ordinals)})

    rows = []
    for process in processes:
        if process["process_ordinal"] not in selected_ordinals:
            continue
        before = process["frames_written_before"]
        after = process["frames_written_after"]
        for event in adapter:
            cursor = event["supply_frame_cursor"]
            end = cursor + event["frames"]
            if end <= before or cursor >= after:
                continue
            previous_host = None
            if event["callback_index"] > 0:
                previous_host = event["host_monotonic_ns"] - adapter[event["callback_index"] - 1][
                    "host_monotonic_ns"
                ]
            rows.append(
                {
                    "case": case,
                    "cpal_process_ordinal": process["process_ordinal"],
                    "cpal_wake_index": process["wake_index"],
                    "cpal_requested_frames": process["requested_frames"],
                    "cpal_write_window": [before, after],
                    "cpal_callback_ns": process["callback_timestamp_nanoseconds"],
                    "cpal_playback_ns": process["playback_timestamp_nanoseconds"],
                    "cpal_raw_qpc_100ns": process.get("stream_position_qpc_100ns"),
                    "padding_frames": process.get("padding_frames"),
                    "available_frames": process.get("available_frames"),
                    "adapter_callback_index": event["callback_index"],
                    "adapter_frames": event["frames"],
                    "adapter_supply_frame_cursor": cursor,
                    "adapter_callback_ns": event["callback_ns"],
                    "adapter_playback_ns": event["playback_ns"],
                    "adapter_host_delta_ns": previous_host,
                    "adapter_minus_cpal_callback_ns": event["callback_ns"]
                    - process["callback_timestamp_nanoseconds"],
                }
            )

    analysis = summary["analysis"]
    correlation = summary["cpal_raw_comparison"]["supply_frame_correlation"]
    return {
        "case": case,
        "source_files": [
            str(probe_root / f"cpal-wasapi-summary-{case}.json"),
            str(probe_root / f"cpal-wasapi-events-{case}.jsonl"),
        ],
        "fixed_conditions": summary["fixed_conditions"],
        "metric_regressions": {
            "cpal_callback": analysis["callback_timestamp_regressions"],
            "cpal_playback": analysis["playback_timestamp_regressions"],
            "adapter_callback": analysis["adapter_callback_timestamp_regressions"],
            "adapter_playback": analysis["adapter_playback_timestamp_regressions"],
            "raw_qpc": analysis["raw_qpc_regressions"],
            "stream_position": analysis["stream_position_regressions"],
            "device_position": analysis["device_position_regressions"],
        },
        "supply_frame_correlation": correlation,
        "focus_regressions": focus_regressions,
        "rows": sorted(rows, key=lambda row: (row["cpal_process_ordinal"], row["adapter_callback_index"])),
    }


def parse_stage_events(path: Path, kind: str) -> list[StageEvent]:
    events=[]
    for line in path.read_text(encoding='utf-8',errors='replace').splitlines():
        m=EVENT_RE.search(line)
        if not m or m.group('kind')!=kind: continue
        def num(name):
            v=m.group(name)
            return None if v=='none' else int(v)
        events.append(StageEvent(int(m.group('index')),int(m.group('frames')),int(m.group('cursor')),int(m.group('callback')),num('host_interval'),num('backstep')))
    return sorted(events,key=lambda e:e.index)


def stage_patterns(path: Path, kind: str, run: str, label: str) -> list[dict[str,Any]]:
    ev=parse_stage_events(path,kind); by={e.index:e for e in ev}; out=[]
    for e in ev:
        if e.regression_backstep_ns is None or e.index<24: continue
        base,split=by.get(e.index-2),by.get(e.index-1)
        if not base or not split: continue
        sd=split.callback_ns-base.callback_ns; nb=e.callback_ns-base.callback_ns
        supply=split.cursor==base.cursor+base.frames and e.cursor==split.cursor+split.frames
        close=split.host_interval_ns is not None and split.host_interval_ns<100_000
        match=all([sd==10_000_000,close,0<nb<sd,e.regression_backstep_ns==e.callback_ns-split.callback_ns,supply])
        out.append({'run_id':run,'label':label,'regression_index':e.index,'base_index':base.index,'split_index':split.index,'base_callback_ns':base.callback_ns,'split_callback_ns':split.callback_ns,'next_callback_ns':e.callback_ns,'split_delta_ns':sd,'next_from_base_ns':nb,'regression_backstep_ns':e.regression_backstep_ns,'split_host_interval_ns':split.host_interval_ns,'next_host_interval_ns':e.host_interval_ns,'frames':[base.frames,split.frames,e.frames],'supply_cursors':[base.cursor,split.cursor,e.cursor],'supply_continuous':supply,'close_split_host_under_100us':close,'exact_10ms_split_delta':sd==10_000_000,'positive_next_from_base':nb>0,'direct_cpal_write_window_evidence':False,'pattern_match':match})
    return out


def render_cpal_markdown(cases):
    lines=['# run 46988650530 CPAL raw / adapter correspondence','','Artifact `15663388268` (`sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016`)、head `00df0933ac1c60b84d361c015a4fe043965a3d37`。CPAL raw callback/playback/raw QPC/stream position/device position regression は両 case で 0。','']
    for case in cases:
        lines += [f"## {case['case']}",'','| CPAL process | write window | requested | CPAL callback ns | adapter idx | frames/cursor | adapter callback ns | host delta ns | adapter-CPAL ns |','| ---: | --- | ---: | ---: | ---: | --- | ---: | ---: | ---: |']
        for r in case['rows']:
            host='none' if r['adapter_host_delta_ns'] is None else str(r['adapter_host_delta_ns'])
            lines.append(f"| {r['cpal_process_ordinal']} | {r['cpal_write_window'][0]}..{r['cpal_write_window'][1]} | {r['cpal_requested_frames']} | {r['cpal_callback_ns']} | {r['adapter_callback_index']} | {r['adapter_frames']}/{r['adapter_supply_frame_cursor']} | {r['adapter_callback_ns']} | {host} | {r['adapter_minus_cpal_callback_ns']} |")
        lines += ['','| regression adapter idx | delta ns | related CPAL processes |','| ---: | ---: | --- |']
        for r in case['focus_regressions']:
            lines.append(f"| {r['index']} | {r['delta_ns']} | {', '.join(map(str,r['cpal_process_ordinals']))} |")
        c=case['supply_frame_correlation']
        lines += ['',f"supply frame correlation: complete={c['complete_adapter_matches']}, frame mismatches={c['frame_count_mismatches']}, cursor mismatches={c['adapter_cursor_mismatches']}, missing={c['missing_adapter_callback_windows']}, unconsumed={c['unconsumed_adapter_callbacks']}。",'']
    return '\n'.join(lines)+'\n'


def render_old_markdown(patterns):
    lines=['# 旧 regression event の chunk-split/close-callback 照合','','旧 artifact には CPAL write window がないため、`pattern_match` は adapter event triple（host 近接、正確な +10ms、供給 cursor 連続、次 callback が +10ms 未満）への照合。直接の CPAL raw 証明ではない。startup grace 内の index 3 は除外。','','| run | series | idx | base→split ns | split host interval ns | next-base ns | backstep ns | supply continuous | pattern |','| --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |']
    for x in patterns:
        lines.append(f"| {x['run_id']} | {x['label']} | {x['regression_index']} | {x['split_delta_ns']} | {x['split_host_interval_ns']} | {x['next_from_base_ns']} | {x['regression_backstep_ns']} | {x['supply_continuous']} | {x['pattern_match']} |")
    return '\n'.join(lines)+'\n'


def main():
    ap=argparse.ArgumentParser()
    ap.add_argument('--cpal-artifact',type=Path,required=True); ap.add_argument('--baseline-stage',type=Path,required=True); ap.add_argument('--roundtrip-stage',type=Path,required=True); ap.add_argument('--out',type=Path,required=True)
    a=ap.parse_args(); a.out.mkdir(parents=True,exist_ok=True)
    cases=[cpal_case_rows(a.cpal_artifact,'r01-control'),cpal_case_rows(a.cpal_artifact,'r03-post8_47ms')]
    old=[*stage_patterns(a.baseline_stage,'render_timestamp_event','46712402863','render-only baseline'),*stage_patterns(a.roundtrip_stage,'roundtrip_output_timestamp_event','45952355037','roundtrip output')]
    payload={'schema':'rf1118-adapter-chunk-attribution/v1','run_provenance':RUN_PROVENANCE,'cpal_cases':cases,'old_regression_patterns':old}
    (a.out/'adapter-chunk-attribution.json').write_text(json.dumps(payload,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
    (a.out/'run46988650530-correlation.md').write_text(render_cpal_markdown(cases),encoding='utf-8')
    (a.out/'old-run-correlation.md').write_text(render_old_markdown(old),encoding='utf-8')
    print(f'wrote {a.out}; cpal_cases={len(cases)} old_patterns={len(old)}')


if __name__=='__main__':
    main()
