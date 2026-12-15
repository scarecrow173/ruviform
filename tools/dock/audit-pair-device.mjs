// Opt-in C3.13 dual-stream witness, separate from C4 duration/ETW acceptance.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { auditPair, auditedClapPair } from './audit-pair.mjs';
import { check, digest, natural, positive, records } from './native-common.mjs';

const roles = [
  {name:'A-original', offset:48000, identity:'A', prior:'a-audio', after:'exit-A'},
  {name:'A-replacement', offset:96000, identity:'new-A', prior:'new-A-audio', after:'new-A-final'},
];
const clean = r => r && !r.mock && !r.fallback && !r.synthetic && !r.simulated;
const sameHandle = (a, b) => a?.length === 2 && b?.length === 2 && a.every((n,i)=>natural(n)&&n===b[i]);
const session = s => typeof s === 'string' &&
  /^[{]?[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}[}]?$/i.test(s);

export function verifyDual(pair, bRows, sides, reports) {
  const b=pair.wasapi;
  check(clean(b) && b.owner_pid === pair.B?.pid && sameHandle(b.owner_handle,pair.B?.handle) &&
    b.endpoint_returned === true && session(b.session_guid) && digest(b.endpoint_hash) &&
    positive(b.qpc_hz) && positive(b.period_frames) && bRows.length === b.sample_count &&
    reports.length === 2 && sides.length === 2, 'missing immutable B stream');
  const streams=new Set([b.session_guid.toLowerCase()]);
  let intervalEnd=0;
  for (const [i, spec] of roles.entries()) {
    const row=reports[i], samples=sides[i], d=row?.wasapi, owner=pair[spec.identity];
    check(clean(row) && clean(d) && row.role===spec.name && row.hardware_output==='NotRun' &&
      row.device_xrun==='NotRun' && row.native_dock_pass===false && row.endpoint_returned===true &&
      positive(row.owner_pid) && row.owner_pid===owner?.pid && row.owner_pid!==b.owner_pid &&
      sameHandle(row.owner_handle,owner.handle) && !sameHandle(row.owner_handle,b.owner_handle) &&
      positive(row.start) && positive(row.end) && row.start>=intervalEnd &&
      row.start>=pair[spec.prior]?.end && row.end>row.start && row.end<=pair[spec.after]?.start,
    'unbound owner, skipped detachment or overlapping run: '+spec.name);
    intervalEnd=row.end;
    const n=d.period_frames, guid=d.session_guid;
    check(d.reason==='cancelled' && d.backend==='wasapi-shared' && d.rate===48000 &&
      d.channels===2 && d.host_pid===b.host_pid && d.endpoint_hash===b.endpoint_hash &&
      d.qpc_hz===b.qpc_hz && n===b.period_frames && d.requested_frames===n &&
      d.device_xruns===null && d.underruns===null && d.warmup===8 &&
      d.signal_offset===spec.offset && d.samples_file===spec.name+'.jsonl' &&
      digest(d.samples_sha256) && session(guid) && !streams.has(guid.toLowerCase()) &&
      samples.length===d.sample_count && samples.length>=32,
    'same physical endpoint but separate true streams and patterns required: '+spec.name);
    streams.add(guid.toLowerCase());
    let last=row.start, p=0;
    for (const [j,s] of samples.entries()) {
      const l=s.legs?.[0], block=spec.offset+8+j;
      check(clean(s)&&clean(l)&&s.legs.length===1&&s.seq===j&&s.submitted===j*n&&s.frames===n&&
        positive(s.start_qpc)&&s.start_qpc>=last&&positive(s.end_qpc)&&s.end_qpc>=s.start_qpc&&
        s.end_qpc<=row.end&&natural(s.position)&&s.position>=p&&positive(s.position_qpc)&&
        l.status==='Observed'&&l.stimulus==='isolation'&&l.output==='isolation'&&
        l.stimulus_block===block&&l.output_block===block-2,
      'missing, substituted, stale or misrouted stream block: '+spec.name+' #'+j);
      last=s.end_qpc;
      p=s.position;
    }
    const start=samples[0].start_qpc;
    const span=last-start;
    check(span>=Math.ceil(0.9*b.qpc_hz) &&
      bRows.some(x=>x.end_qpc<start) && bRows.some(x=>x.start_qpc>last) &&
      bRows.filter(x=>x.start_qpc>=start&&x.end_qpc<=last).length>=32,
    'B did not bracket the same measured interval for '+spec.name);
  }
  check(reports[0].owner_pid!==reports[1].owner_pid &&
    !sameHandle(reports[0].owner_handle,reports[1].owner_handle),'same owner reused without retirement');
  return {verdict:'DualWasapiPairObserved',sessions:streams.size,physical_output:'NotRun',
    device_xrun:'NotRun',native_dock_pass:false};
}

async function readBounded(path,max,hash) {
  const out=[];
  for await (const row of records(path,false,hash)) {
    check(out.length<max,'unbounded audio evidence');
    out.push(row);
  }
  return out;
}
export async function auditDual(dir) {
  const result=await auditPair(dir);
  check(result.verdict==='PairReplacementObserved','base pair verdict missing');
  const pair=Object.fromEntries((await readBounded(join(dir,'pair.jsonl'),22)).map(r=>[r.sub,r.metrics]));
  const sha=createHash('sha256');
  const b=await readBounded(join(dir,'audio.jsonl'),25000,sha);
  check(sha.digest('hex')===pair.wasapi.samples_sha256,'B trace digest');
  return verifySideFiles(dir,pair,b);
}

export async function auditClapDual(dir) {
  const {rows,audio,result:base}=await auditedClapPair(dir);
  check(base.verdict==='ClapPairReplacementObserved','CLAP child or base pair evidence missing');
  const pair=Object.fromEntries(rows.map(r=>[r.sub,r.metrics]));
  const result=await verifySideFiles(dir,pair,audio);
  return {...result,verdict:'ClapDualWasapiPairObserved',output_endpoint_count:1};
}

async function verifySideFiles(dir,pair,b) {
  const reports=await readBounded(join(dir,'pair-device.jsonl'),2);
  const separate=[];
  for (const [i,r] of roles.entries()) {
    const hash=createHash('sha256');
    separate.push(await readBounded(join(dir,r.name+'.jsonl'),500,hash));
    check(hash.digest('hex')===reports[i]?.wasapi?.samples_sha256,'wrong isolation trace digest');
  }
  return verifyDual(pair,b,separate,reports);
}
if (process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    const args=process.argv.slice(2);
    check(args.length===1 || (args.length===2 && args[0]==='--clap'),
      'usage: node tools/dock/audit-pair-device.mjs [--clap] NEW_OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await (args.length===2?auditClapDual(args[1]):auditDual(args[0]))));
  } catch (e) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:e.message}));
    process.exitCode=1;
  }
}
