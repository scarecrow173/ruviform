// RF#1733 triage analyzer. It reads raw acquisition rows and the independent
// audit as context, then reports repeatability and time correlation without
// turning those exploratory correlations into a pass/fail oracle.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { quantiles } from './native-common.mjs';

const ARMS = ['closed','floating','b0-keys'];
const EDITOR_ARMS = ['floating','b0-keys'];
const LAG_BUCKETS = [
  ['0-1ms',0,1],['1-2ms',1,2],['2-5ms',2,5],['5-10ms',5,10],
  ['10-20ms',10,20],['20-100ms',20,100],['100-1000ms',100,1000],
];
const DISPLAY_LAG_BUCKETS = [
  ['0-1ms',0,1],['1-2ms',1,2],['2-5ms',2,5],['5-10ms',5,10],
  ['10-20ms',10,20],['20-50ms',20,50],
];

function rows(file, optional = false) {
  if (!existsSync(file)) {
    if (optional) return [];
    throw Error('missing evidence file: ' + file);
  }
  return readFileSync(file,'utf8').split(/\r?\n/).filter(Boolean).map((line,index) => {
    try { return JSON.parse(line); }
    catch { throw Error(file + ':' + (index + 1) + ': invalid JSON'); }
  });
}

function json(file, optional = false) {
  if (!existsSync(file)) {
    if (optional) return null;
    throw Error('missing evidence file: ' + file);
  }
  return JSON.parse(readFileSync(file,'utf8'));
}

function stats(values) {
  if (!values.length) return null;
  const sorted = [...values].sort((a,b) => a-b);
  return {
    n:sorted.length,
    mean:values.reduce((a,b) => a + b,0) / values.length,
    min:sorted[0],
    p50:sorted[Math.ceil(50 * sorted.length / 100) - 1],
    p95:sorted[Math.ceil(95 * sorted.length / 100) - 1],
    p99:sorted[Math.ceil(99 * sorted.length / 100) - 1],
    max:sorted[sorted.length - 1],
  };
}

function finite(value, digits = 3) {
  return typeof value === 'number' && Number.isFinite(value) ? Number(value.toFixed(digits)) : null;
}

function compactQuantiles(values, hz) {
  const q = quantiles([...values]);
  if (!q) return null;
  return {...q, mean_ticks:finite(values.reduce((a,b) => a + b,0) / values.length),
    p50_us:finite(q.p50 * 1e6 / hz), p99_us:finite(q.p99 * 1e6 / hz)};
}

function bucketStats(assign, buckets, hz) {
  const grouped = new Map(buckets.map(([name]) => [name,[]]));
  const overlap = [];
  for (const item of assign()) {
    if (item.overlap) overlap.push(item.duration);
    for (const [name,min,max] of buckets) {
      if (item.lagMs >= min && item.lagMs < max) grouped.get(name).push(item.duration);
    }
  }
  return {
    overlap_send_or_paint:compactQuantiles(overlap,hz),
    buckets:Object.fromEntries([...grouped.entries()].map(([name,values]) => [name,compactQuantiles(values,hz)])),
  };
}

function inputTiming(inputs, hz) {
  if (!inputs.length) return null;
  const schedule = inputs.map(row => (row.down_start_qpc - row.scheduled_qpc) * 1000 / hz);
  const down = inputs.map(row => (row.down_end_qpc - row.down_start_qpc) * 1000 / hz);
  const up = inputs.map(row => (row.up_end_qpc - row.down_end_qpc) * 1000 / hz);
  const pair = inputs.map(row => (row.up_end_qpc - row.down_start_qpc) * 1000 / hz);
  return {count:inputs.length, schedule_delay_ms:stats(schedule), down_ms:stats(down), up_ms:stats(up), pair_ms:stats(pair)};
}

function keyCorrelation(samples, inputs, hz) {
  if (!inputs.length) return null;
  const sortedInputs = [...inputs].sort((a,b) => a.down_start_qpc - b.down_start_qpc);
  const lagged = [];
  let cursor = 0;
  for (const sample of samples) {
    while (cursor + 1 < sortedInputs.length && sortedInputs[cursor + 1].down_start_qpc <= sample.start_qpc) ++cursor;
    const input = sortedInputs[cursor];
    if (!input || input.down_start_qpc > sample.start_qpc) continue;
    const overlap = sample.end_qpc >= input.down_start_qpc && sample.start_qpc <= input.up_end_qpc;
    const lagMs = (sample.start_qpc - input.up_end_qpc) * 1000 / hz;
    if (lagMs < 1000 || overlap)
      lagged.push({seq:sample.seq,duration:sample.end_qpc - sample.start_qpc,lagMs:Math.max(0,lagMs),overlap});
  }
  const offsetBuckets = new Map();
  const anchored = [];
  for (const input of sortedInputs) {
    let anchor = 0;
    for (let i = 0; i < samples.length; ++i)
      if (Math.abs(samples[i].start_qpc - input.down_start_qpc) <
        Math.abs(samples[anchor].start_qpc - input.down_start_qpc)) anchor = i;
    anchored.push({input_id:input.input_id,anchor_seq:samples[anchor]?.seq,
      callback_start_minus_down_ticks:(samples[anchor]?.start_qpc ?? 0) - input.down_start_qpc,
      down_duration_ticks:input.down_end_qpc - input.down_start_qpc,
      up_duration_ticks:input.up_end_qpc - input.down_end_qpc});
    for (let offset = -3; offset <= 8; ++offset) {
      const sample = samples[anchor + offset];
      if (!sample) continue;
      if (!offsetBuckets.has(offset)) offsetBuckets.set(offset,[]);
      offsetBuckets.get(offset).push(sample.end_qpc - sample.start_qpc);
    }
  }
  const durations = samples.map(sample => sample.end_qpc - sample.start_qpc);
  const callbackP99 = quantiles(durations)?.p99 ?? null;
  const topSeqs = new Set(samples.filter(sample =>
    callbackP99 != null && sample.end_qpc - sample.start_qpc >= callbackP99).map(sample => sample.seq));
  const emptyLagCounts = () => ({overlap:0,'0-20ms':0,'20-100ms':0,'100-1000ms':0});
  const lagClass = item => item.overlap ? 'overlap' : item.lagMs < 20 ? '0-20ms' : item.lagMs < 100 ? '20-100ms' : '100-1000ms';
  const coverageRows = emptyLagCounts();
  const topRowsByLag = emptyLagCounts();
  const classifiedSeqs = new Set();
  for (const item of lagged) {
    const klass = lagClass(item);
    classifiedSeqs.add(item.seq);
    coverageRows[klass] += 1;
    if (topSeqs.has(item.seq)) topRowsByLag[klass] += 1;
  }
  const unclassified = samples.filter(sample => !classifiedSeqs.has(sample.seq));
  const topCallbackComposition = {
    callback_p99_ticks:callbackP99,
    top_row_count:topSeqs.size,
    classified_row_count:classifiedSeqs.size,
    unclassified_row_count:unclassified.length,
    unclassified_top_row_count:unclassified.filter(sample => topSeqs.has(sample.seq)).length,
    coverage_rows:coverageRows,
    top_rows_by_lag:topRowsByLag,
  };
  return {
    input_timing:inputTiming(sortedInputs,hz),
    lag_after_key_up:bucketStats(() => lagged,LAG_BUCKETS,hz),
    top_callback_composition:topCallbackComposition,
    nearest_callback_anchor:{
      anchors:anchored,
      callback_start_minus_down_ticks:compactQuantiles(anchored.map(row => row.callback_start_minus_down_ticks),hz),
      offsets:Object.fromEntries([...offsetBuckets.entries()].sort((a,b) => a[0] - b[0])
        .map(([offset,values]) => [String(offset),compactQuantiles(values,hz)])),
    },
  };
}

function displayCorrelation(samples, displayRows, hz) {
  if (!displayRows.length) return null;
  const displays = [...displayRows].sort((a,b) => a.present_qpc - b.present_qpc);
  const lagged = [];
  let cursor = 0;
  for (const sample of samples) {
    while (cursor + 1 < displays.length && displays[cursor + 1].present_qpc <= sample.start_qpc) ++cursor;
    const display = displays[cursor];
    if (!display || display.present_qpc > sample.start_qpc) continue;
    const overlap = sample.end_qpc >= display.child_qpc && sample.start_qpc <= display.present_qpc;
    const lagMs = (sample.start_qpc - display.present_qpc) * 1000 / hz;
    if (lagMs < 50 || overlap)
      lagged.push({seq:sample.seq,duration:sample.end_qpc - sample.start_qpc,lagMs:Math.max(0,lagMs),overlap});
  }
  const gaps = [];
  for (let i = 1; i < displays.length; ++i) gaps.push((displays[i].present_qpc - displays[i - 1].present_qpc) * 1000 / hz);
  const durations = samples.map(sample => sample.end_qpc - sample.start_qpc);
  const callbackP99 = quantiles(durations)?.p99 ?? null;
  const topSeqs = new Set(samples.filter(sample =>
    callbackP99 != null && sample.end_qpc - sample.start_qpc >= callbackP99).map(sample => sample.seq));
  const emptyLagCounts = () => ({overlap:0,'0-20ms':0,'20-50ms':0});
  const lagClass = item => item.overlap ? 'overlap' : item.lagMs < 20 ? '0-20ms' : '20-50ms';
  const coverageRows = emptyLagCounts();
  const topRowsByLag = emptyLagCounts();
  const classifiedSeqs = new Set();
  for (const item of lagged) {
    const klass = lagClass(item);
    classifiedSeqs.add(item.seq);
    coverageRows[klass] += 1;
    if (topSeqs.has(item.seq)) topRowsByLag[klass] += 1;
  }
  const unclassified = samples.filter(sample => !classifiedSeqs.has(sample.seq));
  const near = lagged.filter(item => !item.overlap && item.lagMs < 2).map(item => item.duration);
  const baseline = lagged.filter(item => !item.overlap && item.lagMs >= 20).map(item => item.duration);
  const nearStats = compactQuantiles(near,hz);
  const baselineStats = compactQuantiles(baseline,hz);
  return {
    attributed_rows:displays.length,
    present_gap_ms:stats(gaps),
    client_sizes:displays.reduce((out,row) => {
      const key = `${row.width}x${row.height}`;
      return {...out,[key]:(out[key] ?? 0) + 1};
    },{}),
    marker_kinds:displays.reduce((out,row) => ({...out,[row.marker_kind]:(out[row.marker_kind] ?? 0) + 1}),{}),
    present_transient:{
      near_0_2ms:nearStats,
      baseline_20_50ms:baselineStats,
      p50_delta_ticks:nearStats && baselineStats ? nearStats.p50 - baselineStats.p50 : null,
      mean_delta_ticks:nearStats && baselineStats ? finite(nearStats.mean_ticks - baselineStats.mean_ticks,1) : null,
    },
    lag_after_present:bucketStats(() => lagged,DISPLAY_LAG_BUCKETS,hz),
    top_callback_composition:{
      callback_p99_ticks:callbackP99,
      top_row_count:topSeqs.size,
      classified_row_count:classifiedSeqs.size,
      unclassified_row_count:unclassified.length,
      unclassified_top_row_count:unclassified.filter(sample => topSeqs.has(sample.seq)).length,
      coverage_rows:coverageRows,
      top_rows_by_lag:topRowsByLag,
    },
  };
}

function sequenceModulation(samples) {
  const bins = Array.from({length:100},() => []);
  for (const sample of samples) bins[sample.seq % 100].push(sample.end_qpc - sample.start_qpc);
  const byBin = bins.map((values,index) => ({index,...(stats(values) ?? {})}));
  return {
    top_mean_bins:byBin.filter(row => row.n).sort((a,b) => b.mean - a.mean).slice(0,8)
      .map(row => ({...row,mean:finite(row.mean)})),
    nominal_key_bins:[0,1,2,3,4,5,10,50].map(index => ({...byBin[index],mean:finite(byBin[index].mean)})),
  };
}

function analyzeArm(rawDir, arm, hz) {
  const samples = rows(path.join(rawDir,`${arm}.audio.jsonl`));
  const activity = rows(path.join(rawDir,`${arm}.activity.jsonl`));
  const inputs = activity.filter(row => row.kind === 'input');
  const durations = samples.map(row => row.end_qpc - row.start_qpc);
  return {
    callback_ticks_recomputed:compactQuantiles(durations,hz),
    sample_count:samples.length,
    input_count:inputs.length,
    key:keyCorrelation(samples,inputs,hz),
    sequence_modulation:sequenceModulation(samples),
  };
}

export function analyzeEvidence(dir) {
  const audit = json(path.join(dir,'audit.json'));
  const lab = json(path.join(dir,'lab.json'),true);
  const resolvedAbi = lab?.abi ?? (existsSync(path.join(dir,'vst3')) ? 'vst3' : 'clap');
  const rawDir = path.join(dir,resolvedAbi);
  const runRows = rows(path.join(rawDir,'run.jsonl'));
  const header = runRows.find(row => row.kind === 'run');
  const hz = header?.qpc_hz ?? 10_000_000;
  const display = rows(path.join(rawDir,'display.jsonl'),true);
  const arms = {};
  for (const arm of ARMS) {
    arms[arm] = analyzeArm(rawDir,arm,hz);
    if (EDITOR_ARMS.includes(arm))
      arms[arm].display = displayCorrelation(
        rows(path.join(rawDir,`${arm}.audio.jsonl`)),
        display.filter(row => row.arm === arm),hz);
  }
  const measured = audit.audio?.measured ?? {};
  const closedP99 = measured.closed?.callback_ticks?.p99;
  const floatingP99 = measured.floating?.callback_ticks?.p99;
  const b0P99 = measured['b0-keys']?.callback_ticks?.p99;
  return {
    path:dir,
    imported:path.basename(dir).startsWith('imported-'),
    abi:resolvedAbi,
    sha:lab?.sha ?? null,
    machine:lab?.machine ?? header?.machine ?? null,
    audit:{
      verdict:audit.verdict,failures:audit.failures ?? [],not_run:audit.not_run ?? [],
      audio_verdict:audit.audio?.verdict,budget_failures:audit.audio?.budget?.failures ?? [],
      negative_control_detected:audit.negative_control?.audio?.detected === true,
      audio_positive_control:audit.positive_control?.audio?.pass === true,
      visual_positive_control:audit.positive_control?.visual?.pass === true,
    },
    arms,
    measured:Object.fromEntries(ARMS.map(arm => [arm,{
      callback_ticks:measured[arm]?.callback_ticks ?? null,
      late:measured[arm]?.late ?? null,
      legs:measured[arm]?.legs ?? null,
      short:measured[arm]?.short ?? null,
      tail_callbacks:measured[arm]?.tail_callbacks ?? null,
    }])),
    ratios:{
      b0_closed_p99:closedP99 && b0P99 ? b0P99 / closedP99 : null,
      b0_floating_p99:floatingP99 && b0P99 ? b0P99 / floatingP99 : null,
      floating_closed_p99:closedP99 && floatingP99 ? floatingP99 / closedP99 : null,
    },
    visual:Object.fromEntries(EDITOR_ARMS.map(arm => [arm,{
      verdict:audit.visual?.arms?.[arm]?.verdict ?? null,
      matches:audit.visual?.arms?.[arm]?.matches ?? null,
      latency_ms:audit.visual?.arms?.[arm]?.latency_ms ?? null,
      missing_inputs:audit.visual?.arms?.[arm]?.missing_inputs ?? null,
    }])),
    resources:{
      stats:audit.resources?.stats ?? null,
      verdict:audit.resources?.verdict ?? null,
      failures:audit.resources?.failures ?? [],
      not_run:audit.resources?.not_run ?? [],
    },
    lab:lab ? {
      runner_exit:lab.runner_exit,observer_exit:lab.observer_exit,audit_exit:lab.audit_exit,
      residual_processes:lab.residual_processes,started:lab.started,capture_started:lab.capture_started,
      capture_ended:lab.capture_ended,ended:lab.ended,
    } : null,
  };
}

function distribution(values) {
  const clean = values.filter(value => typeof value === 'number' && Number.isFinite(value));
  if (!clean.length) return null;
  const s = stats(clean);
  return {n:s.n,min:finite(s.min),median:finite(s.p50),max:finite(s.max),mean:finite(s.mean)};
}

export function summarizeRuns(runs) {
  const out = {};
  for (const abi of [...new Set(runs.map(run => run.abi))].sort()) {
    const selected = runs.filter(run => run.abi === abi);
    const ratios = selected.map(run => run.ratios.b0_closed_p99);
    const failures = selected.filter(run => run.ratios.b0_closed_p99 * 10 > 11).length;
    const negativeMissing = selected.filter(run => !run.audit.negative_control_detected).length;
    const measuredDelta = (left,right,field) => selected.map(run => {
      const a = run.measured[left]?.callback_ticks?.[field];
      const b = run.measured[right]?.callback_ticks?.[field];
      return typeof a === 'number' && typeof b === 'number' ? a - b : null;
    });
    const recomputedMeanDelta = (left,right) => selected.map(run => {
      const a = run.arms?.[left]?.callback_ticks_recomputed?.mean_ticks;
      const b = run.arms?.[right]?.callback_ticks_recomputed?.mean_ticks;
      return typeof a === 'number' && typeof b === 'number' ? a - b : null;
    });
    const cpuDelta = select => selected.map(run => {
      const stats = run.resources?.stats;
      if (!stats?.floating || !stats['b0-keys']) return null;
      const a = select(stats['b0-keys']);
      const b = select(stats.floating);
      return typeof a === 'number' && typeof b === 'number' ? a - b : null;
    });
    const pairedDelta = (left,right) => ({
      p50_ticks:distribution(measuredDelta(left,right,'p50')),
      mean_ticks:distribution(recomputedMeanDelta(left,right)),
      p99_ticks:distribution(measuredDelta(left,right,'p99')),
    });
    out[abi] = {
      runs:selected.length,
      threshold_failures:failures,
      negative_control_missing:negativeMissing,
      b0_closed_p99_ratio:distribution(ratios),
      callback_p99_ticks:Object.fromEntries(ARMS.map(arm => [arm,
        distribution(selected.map(run => run.measured[arm]?.callback_ticks?.p99))])),
      callback_p50_ticks:Object.fromEntries(ARMS.map(arm => [arm,
        distribution(selected.map(run => run.measured[arm]?.callback_ticks?.p50))])),
      paired_deltas:{
        b0_minus_floating:pairedDelta('b0-keys','floating'),
        b0_minus_closed:pairedDelta('b0-keys','closed'),
      },
      resource_cpu_delta_b0_minus_floating:{
        mean_percent:distribution(cpuDelta(arm => arm.cpu_mean_percent)),
        p95_percent:distribution(cpuDelta(arm => arm.cpu_quantiles?.p95)),
      },
      late_max:Math.max(...selected.map(run => run.measured['b0-keys']?.late ?? 0)),
      missing_max:Math.max(...selected.map(run => run.measured['b0-keys']?.legs?.[0]?.Missing ?? 0)),
      submit_dropped_max:Math.max(...selected.map(run => run.measured['b0-keys']?.legs?.[0]?.SubmitDropped ?? 0)),
      classification:failures === selected.length ? 'stable threshold excess in this sample' :
        failures === 0 ? 'no threshold excess in this sample' : 'intermittent threshold excess in this sample',
    };
  }
  return out;
}

function fmt(value,digits = 3) {
  return value == null ? '—' : Number.isInteger(value) ? String(value) : value.toFixed(digits);
}

function reportMarkdown(runs,summary) {
  const lines = [];
  lines.push('# RF#1733 B0 callback p99 triage');
  lines.push('');
  lines.push('探索的相関は独立 auditor の合否ではなく、raw rows からの帰属候補の絞り込み。閾値・workload・production コードは変更していない。');
  lines.push('');
  lines.push('## Run 分布');
  lines.push('');
  lines.push('| ABI | run | harness sha | residual | imported | audit | closed p99 | floating p99 | B0 p99 | B0/closed | B0/floating | late | Missing | SubmitDropped | negative control | visual control |');
  lines.push('| --- | --- | --- | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |');
  for (const run of runs) {
    const b0 = run.measured['b0-keys'];
    const visual = run.audit.visual_positive_control ? 'pass' : (run.visual.floating.verdict ?? 'missing');
    const sha = run.sha ? run.sha.slice(0,8) : '—';
    const residual = run.lab?.residual_processes?.processes?.length ?? 0;
    lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${sha} | ${residual} | ${run.imported ? 'yes' : 'no'} | ${run.audit.verdict} | ${run.measured.closed.callback_ticks.p99} | ${run.measured.floating.callback_ticks.p99} | ${b0.callback_ticks.p99} | ${fmt(run.ratios.b0_closed_p99)} | ${fmt(run.ratios.b0_floating_p99)} | ${b0.late} | ${b0.legs?.[0]?.Missing ?? '—'} | ${b0.legs?.[0]?.SubmitDropped ?? '—'} | ${run.audit.negative_control_detected ? 'detected' : 'missing'} | ${visual} |`);
  }
  lines.push('');
  lines.push('## ABI ごとの分布');
  lines.push('');
  lines.push('| ABI | runs | threshold excess | ratio median [min,max] | closed p99 median [min,max] | B0 p99 median [min,max] | classification |');
  lines.push('| --- | ---: | ---: | --- | --- | --- | --- |');
  for (const [abi,item] of Object.entries(summary)) {
    const r = item.b0_closed_p99_ratio, c = item.callback_p99_ticks.closed, b = item.callback_p99_ticks['b0-keys'];
    lines.push(`| ${abi} | ${item.runs} | ${item.threshold_failures} | ${fmt(r?.median)} [${fmt(r?.min)}, ${fmt(r?.max)}] | ${fmt(c?.median,0)} [${fmt(c?.min,0)}, ${fmt(c?.max,0)}] | ${fmt(b?.median,0)} [${fmt(b?.min,0)}, ${fmt(b?.max,0)}] | ${item.classification} |`);
  }
  lines.push('');
  lines.push('## run 内 paired delta');
  lines.push('');
  lines.push('p50/p99 は auditor の measured rows、mean は raw callback rows からの再計算。fixed arm order のため causal attribution ではない。');
  lines.push('');
  lines.push('| ABI | comparison | p50 delta median [min,max] | mean delta median [min,max] | p99 delta median [min,max] |');
  lines.push('| --- | --- | --- | --- | --- |');
  const distCell = value => value ? `${fmt(value.median,1)} [${fmt(value.min,1)}, ${fmt(value.max,1)}]` : '—';
  for (const [abi,item] of Object.entries(summary)) {
    for (const [key,label] of [['b0_minus_floating','B0 - floating'],['b0_minus_closed','B0 - closed']]) {
      const delta = item.paired_deltas?.[key];
      lines.push(`| ${abi} | ${label} | ${distCell(delta?.p50_ticks)} | ${distCell(delta?.mean_ticks)} | ${distCell(delta?.p99_ticks)} |`);
    }
  }
  lines.push('');
  lines.push('## resource CPU delta (B0 - floating)');
  lines.push('');
  lines.push('process-group CPU 使用率の run 内差。1 core を 100% とする auditor 互換の百分率。CPU oracle は stats が揃い CPU failure がない run を Pass、CPU failure がある run を Fail とする。resource 全体の NotRun は GPU attribution unavailable に由来し、CPU oracle の未実行ではない。');
  lines.push('');
  lines.push('| ABI | run | mean delta % | p95 delta % | CPU oracle | resource failures |');
  lines.push('| --- | --- | ---: | ---: | --- | --- |');
  for (const run of runs) {
    const stats = run.resources?.stats;
    const mean = stats?.['b0-keys'] && stats?.floating ? stats['b0-keys'].cpu_mean_percent - stats.floating.cpu_mean_percent : null;
    const p95 = stats?.['b0-keys'] && stats?.floating ? stats['b0-keys'].cpu_quantiles?.p95 - stats.floating.cpu_quantiles?.p95 : null;
    const failures = run.resources?.failures?.length ? run.resources.failures.join('; ') : '—';
    const cpuVerdict = mean == null || p95 == null ? 'NotRun' : run.resources?.failures?.some(failure => failure.includes('CPU')) ? 'Fail' : 'Pass';
    lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${fmt(mean,1)} | ${fmt(p95,1)} | ${cpuVerdict} | ${failures} |`);
  }
  lines.push('');
  lines.push('## key → callback 時間相関');
  lines.push('');
  lines.push('| ABI | run | arm | inputs | key pair ms p50/p99 | overlap callbacks | 5-10ms p50/p99 ticks | 10-20ms p50/p99 ticks | 20-100ms p50/p99 ticks | 100-1000ms p50/p99 ticks |');
  lines.push('| --- | --- | --- | ---: | --- | ---: | --- | --- | --- | --- |');
  for (const run of runs) {
    for (const arm of EDITOR_ARMS) {
      const key = run.arms[arm].key;
      const lag = key?.lag_after_key_up;
      const cell = bucket => bucket ? `${bucket.p50}/${bucket.p99}` : '—';
      lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${arm} | ${key?.input_timing?.count ?? 0} | ${fmt(key?.input_timing?.pair_ms?.p50)}/${fmt(key?.input_timing?.pair_ms?.p99)} | ${lag?.overlap_send_or_paint?.n ?? 0} | ${cell(lag?.buckets?.['5-10ms'])} | ${cell(lag?.buckets?.['10-20ms'])} | ${cell(lag?.buckets?.['20-100ms'])} | ${cell(lag?.buckets?.['100-1000ms'])} |`);
    }
  }
  lines.push('');
  lines.push('## p99 tail rows の key 近接構成');
  lines.push('');
  lines.push('各セルは top rows に占める割合 / 全 classified rows に占める割合。100-1000ms が多数派なのは key が 1 秒周期で callback が 10 ms 周期だからであり、占有率そのものは因果を示さない。');
  lines.push('');
  lines.push('| ABI | run | arm | p99 ticks | top rows | 0-20ms | 20-100ms | 100-1000ms | unclassified top rows |');
  lines.push('| --- | --- | --- | ---: | ---: | --- | --- | --- | ---: |');
  const shareCell = (top,key) => {
    if (!top?.classified_row_count || !top?.top_row_count) return '—';
    const topCount = top.top_rows_by_lag?.[key] ?? 0;
    const coverage = top.coverage_rows?.[key] ?? 0;
    return `${fmt(100 * topCount / top.top_row_count,1)}%/${fmt(100 * coverage / top.classified_row_count,1)}%`;
  };
  for (const run of runs) {
    for (const arm of EDITOR_ARMS) {
      const top = run.arms[arm].key?.top_callback_composition;
      lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${arm} | ${fmt(top?.callback_p99_ticks,0)} | ${top?.top_row_count ?? 0} | ${shareCell(top,'0-20ms')} | ${shareCell(top,'20-100ms')} | ${shareCell(top,'100-1000ms')} | ${top?.unclassified_top_row_count ?? 0} |`);
    }
  }
  lines.push('');
  lines.push('## GUI present transient (0-2ms vs 20-50ms)');
  lines.push('');
  lines.push('同一 run/arm 内で present 直後 0-2ms に開始した callback と 20-50ms後の baseline を比較する探索指標。因果ではなく、present 近接の scheduling/render interference 候補。');
  lines.push('');
  lines.push('| ABI | run | arm | near n | near p50/mean ticks | baseline n | baseline p50/mean ticks | p50 delta | mean delta |');
  lines.push('| --- | --- | --- | ---: | --- | ---: | --- | ---: | ---: |');
  for (const run of runs) {
    for (const arm of EDITOR_ARMS) {
      const transient = run.arms[arm].display?.present_transient;
      const near = transient?.near_0_2ms, baseline = transient?.baseline_20_50ms;
      const cell = value => value ? `${value.p50}/${fmt(value.mean_ticks,0)}` : '—';
      lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${arm} | ${near?.n ?? 0} | ${cell(near)} | ${baseline?.n ?? 0} | ${cell(baseline)} | ${fmt(transient?.p50_delta_ticks,0)} | ${fmt(transient?.mean_delta_ticks,0)} |`);
    }
  }
  lines.push('');
  lines.push('## GUI present → callback 時間相関');
  lines.push('');
  lines.push('| ABI | run | arm | surface | present gap ms p50/p95 | attributed rows | overlap paint-present | 0-1ms n:p50/p99 ticks | 1-5ms n:p50/p99 ticks | 20-50ms n:p50/p99 ticks |');
  lines.push('| --- | --- | --- | --- | --- | ---: | ---: | --- | --- | --- |');
  for (const run of runs) {
    for (const arm of EDITOR_ARMS) {
      const display = run.arms[arm].display;
      const lag = display?.lag_after_present;
      const one = lag?.buckets?.['0-1ms'];
      const a = lag?.buckets?.['1-2ms'], b = lag?.buckets?.['2-5ms'];
      const sizes = display?.client_sizes ? Object.keys(display.client_sizes).join('/') : '—';
      const cell = bucket => bucket ? `${bucket.n}:${bucket.p50}/${bucket.p99}` : '—';
      lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${arm} | ${sizes} | ${fmt(display?.present_gap_ms?.p50,1)}/${fmt(display?.present_gap_ms?.p95,1)} | ${display?.attributed_rows ?? 0} | ${lag?.overlap_send_or_paint?.n ?? 0} | ${cell(one)} | 1-2:${cell(a)} / 2-5:${cell(b)} | ${cell(lag?.buckets?.['20-50ms'])} |`);
    }
  }
  lines.push('');
  lines.push('## p99 tail rows の present 近接構成');
  lines.push('');
  lines.push('display row は optical token が validate できた更新だけなので、50 ms 窓に入らない callback は unclassified になる。各セルは top rows に占める割合 / 全 classified rows に占める割合。');
  lines.push('');
  lines.push('| ABI | run | arm | p99 ticks | top rows | overlap | 0-20ms | 20-50ms | unclassified top rows |');
  lines.push('| --- | --- | --- | ---: | ---: | --- | --- | --- | ---: |');
  for (const run of runs) {
    for (const arm of EDITOR_ARMS) {
      const top = run.arms[arm].display?.top_callback_composition;
      lines.push(`| ${run.abi} | ${path.basename(run.path)} | ${arm} | ${fmt(top?.callback_p99_ticks,0)} | ${top?.top_row_count ?? 0} | ${shareCell(top,'overlap')} | ${shareCell(top,'0-20ms')} | ${shareCell(top,'20-50ms')} | ${top?.unclassified_top_row_count ?? 0} |`);
    }
  }
  lines.push('');
  lines.push('## 観測限界');
  lines.push('');
  lines.push('- host-wire key は 60 tick 周期で、WASAPI 10 ms callback に対してほぼ 100 callback 周期へ位相固定される。raw rows では因果ではなく時間相関だけを示す。');
  lines.push('- VST3 の fixture journal は OS window message 用で、wire `SendGuiKey` は HWND message として現れない。したがって VST3 では host 側 send の QPC と optical token / audio row の相関までしか観測できない。');
  lines.push('- desktop observer は attributed paint/present row を記録するが、全 GUI message の ETW 相当ではない。GUI メッセージ処理との相関が見えない場合も、message-level の寄与なしとは言えない。');
  lines.push('- display row は optical token が validate できた update だけであり、present gap が frame 周期より粗い。frame 単位の因果や無相関はこの rows からは証明できない。');
  lines.push('- floating と b0-keys は同じ key workload を受けるが、この harness では surface size も異なる。B0−floating は docked/floating topology 差に近い一方、描画面積差を分離できない。');
  lines.push('- floating と b0-keys は同じ key workload を受ける。したがって B0−closed は editor 生成と key workload を同時に含む。');
  lines.push('- callback ticks は fixed input block に対する wall-clock duration であり、plugin 内部の追加処理と scheduling/preemption/cache interference を分離しない。');
  lines.push('- process-group CPU は harness/observer を含む全体の使用率であり、GUI render thread だけの消費ではない。');
  lines.push('- arm 順は fixed workload の closed → floating → b0-keys であり、run 内の順序効果と B0 帰属はこのデータだけでは分離できない。');
  return lines.join('\n') + '\n';
}

export function discoverEvidenceDirs(root) {
  const out = [];
  const visit = dir => {
    if (existsSync(path.join(dir,'audit.json')) &&
      (existsSync(path.join(dir,'vst3','run.jsonl')) || existsSync(path.join(dir,'clap','run.jsonl')))) {
      out.push(dir);
      return;
    }
    for (const entry of readdirSync(dir,{withFileTypes:true})) {
      if (entry.isDirectory() && !entry.name.startsWith('.')) visit(path.join(dir,entry.name));
    }
  };
  visit(root);
  return out.sort();
}

async function main() {
  const args = process.argv.slice(2);
  if (args.length < 2 || args[0] !== '--root')
    throw Error('usage: node tools/dock/analyze-rf1733-triage.mjs --root EVIDENCE_ROOT [--out-prefix PREFIX]');
  const root = path.resolve(args[1]);
  const outIndex = args.indexOf('--out-prefix');
  const prefix = outIndex >= 0 ? path.resolve(args[outIndex + 1]) : path.join(root,'triage-analysis');
  const dirs = discoverEvidenceDirs(root);
  if (!dirs.length) throw Error('no RF#1733 evidence directories under ' + root);
  const runs = dirs.map(analyzeEvidence);
  const summary = summarizeRuns(runs);
  mkdirSync(path.dirname(prefix),{recursive:true});
  const result = {
    schema:'rf1733-triage-analysis-v1',
    generated_from:root,
    runs,
    summary,
    interpretation_limits:[
      'exploratory correlations are not the predeclared oracle',
      'fixed arm order cannot separate B0 attribution from within-run order effects',
      'floating and b0-keys both receive keys, so B0 minus closed includes editor creation and key workload together',
      'VST3 wire keys have no per-HWND raw-message receipt journal',
      'display rows are attributed paint/present observations, not a complete GUI message trace',
      'display rows only cover validated optical-token updates and cannot prove frame-level causality',
      'floating and b0-keys use different surface sizes in this harness, so render-area cost is not separated from dock topology',
      'callback wall-clock duration does not separate plugin work from scheduling/preemption interference',
    ],
  };
  writeFileSync(prefix + '.json',JSON.stringify(result,null,2) + '\n');
  writeFileSync(prefix + '.md',reportMarkdown(runs,summary));
  console.log(`analyzed ${runs.length} runs -> ${prefix}.json / ${prefix}.md`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch(error => { console.error(error.stack || error.message); process.exitCode = 1; });
}
