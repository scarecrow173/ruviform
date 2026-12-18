// Bounded RF#1733 audio-attribution feasibility probe. It captures the
// manifest glitch provider plus the three TraceLogging providers needed to
// resolve stream/session identity, then runs the private WASAPI control.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { startTrace, stopTrace } from './etw.mjs';
import { AUDIO_CORRELATION_PROVIDER_SPECS, writeAudioCorrelationArtifacts } from './audio-correlation.mjs';

const root = fileURLToPath(new URL('../../',import.meta.url));
const releaseBinary = join(root,'target','dock-lab','x86_64-pc-windows-msvc','release','plugin-dock-b0-perf-rf1733.exe');
export const AUDIO_CORRELATION_PROVIDERS = AUDIO_CORRELATION_PROVIDER_SPECS;

export function planAudioCorrelationProbe(args,env,platform,arch) {
  if (platform !== 'win32' || arch !== 'x64') throw Error('NotRun: interactive Windows x64 required');
  if (![1,2].includes(args.length) || !args[0]?.trim())
    throw Error('usage: node tools/dock/probe-rf1733-audio-correlation.mjs NEW_OUTPUT_DIR [plugin-dock-b0-perf-rf1733.exe]');
  const out = resolve(args[0]);
  if (existsSync(out)) throw Error('new output directory required; refusing to overwrite');
  const binary = resolve(args[1] ?? releaseBinary);
  if (!existsSync(binary)) throw Error(`control executable missing: ${binary}`);
  if (env.RUVIFORM_L1_REAL_PLUGIN_DIR !== undefined) throw Error('unset RUVIFORM_L1_REAL_PLUGIN_DIR');
  return {out,binary};
}

export async function probeAudioCorrelation(args,env=process.env,platform=process.platform,arch=process.arch) {
  const {out,binary} = planAudioCorrelationProbe(args,env,platform,arch);
  mkdirSync(out);
  const unique = `${process.pid}-${Date.now().toString(36)}`;
  let traces = [];
  let control = null;
  try {
    for (const spec of AUDIO_CORRELATION_PROVIDERS) {
      traces.push({
        ...spec,
        ...startTrace({
          name:`rf1733-ac-${spec.label}-${unique}`,
          provider:spec.provider,
          keyword:spec.keyword,
          etl:join(out,`${spec.label}.etl`),
        }),
      });
    }
    control = spawnSync(binary,['--audio-glitch-control'],{encoding:'utf8',timeout:10_000});
  } finally {
    traces = traces.map(trace => trace.started ? stopTrace(trace) : trace);
  }

  const result = writeAudioCorrelationArtifacts(out,traces,control,binary,
    'bounded private WASAPI stream control; correlation evidence links session, stream, audio-client GUID, and cross-process starvation without machine-wide input or priority manipulation');
  return {out,event_rows:result.event_rows};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  probeAudioCorrelation(process.argv.slice(2))
    .then(result => console.log(JSON.stringify(result)))
    .catch(error => {
      console.error(error instanceof Error ? error.message : String(error));
      process.exitCode = error.message.startsWith('NotRun:') ? 2 : 1;
    });
}
