// Short-lived ETW capture helpers for the manual RF#1733 Windows lab.
// Sessions are uniquely named, bounded to one run, and stopped before export.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

export const AUDIO_PROVIDER = '{AE4BD3BE-F36F-45B6-8D21-BDD6FB832853}';
export const AUDIO_GLITCH_KEYWORD = '0x0400000000000000';
export const AUDIO_CLIENT_PROVIDER = '{6E7B1892-5288-5FE5-8F34-E3B0DC671FD2}';
export const AUDIO_SERVICE_PROVIDER = '{3D2B6366-47A4-5E10-6974-E5F7DE0D3F28}';
export const AUDIO_CROSSPROCESS_PROVIDER = '{D375F14E-9624-5A18-F53E-5BCE2043A97F}';
export const D3D11_PROVIDER = '{DB6F6DDB-AC77-4E88-8253-819DF9BBF140}';
export const D3D11_RESOURCES_KEYWORD = '0x4';

function invoke(command, args) {
  const result = spawnSync(command,args,{encoding:'utf8'});
  return {
    status:result.status,
    error:result.error?.message ?? null,
    stdout:result.stdout ?? '',
    stderr:result.stderr ?? '',
  };
}

export function sha256File(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

export function startTrace({name, provider, keyword, etl}) {
  const result = invoke('logman',[
    'create','trace',name,'-o',etl,'-p',provider,keyword,'0xff','-ct','perf','-ets',
  ]);
  if (result.error || result.status !== 0)
    throw Error(`logman create ${name} failed: ${result.error ?? result.status}; ${result.stderr || result.stdout}`);
  return {name,provider,keyword,etl,started:true};
}

export function stopTrace(session) {
  const stopped = invoke('logman',['stop',session.name,'-ets']);
  return {...session,started:false,stop: {
    status:stopped.status,error:stopped.error,stdout:stopped.stdout,stderr:stopped.stderr,
  }};
}

export function exportXml(session, xml) {
  const result = invoke('tracerpt',[session.etl,'-of','XML','-rts','-o',xml,'-y']);
  if (result.error || result.status !== 0)
    throw Error(`tracerpt ${session.etl} failed: ${result.error ?? result.status}; ${result.stderr || result.stdout}`);
  return xml;
}

function text(tag, xml) {
  return new RegExp(`<${tag}>([^<]*)</${tag}>`).exec(xml)?.[1]?.trim() ?? null;
}

function xmlText(value) {
  const entities = {'&amp;':'&','&lt;':'<','&gt;':'>','&quot;':'"','&apos;':"'"};
  return value.replace(/&(?:amp|lt|gt|quot|apos);/g,entity => entities[entity]);
}

function numberOrString(value) {
  if (value == null) return null;
  const trimmed = xmlText(value).trim();
  if (/^0x[0-9a-f]+$/i.test(trimmed)) return trimmed.toUpperCase();
  const number = Number(trimmed);
  return Number.isSafeInteger(number) ? number : trimmed;
}

// tracerpt emits one complete XML event at a time. Keep only typed primitive
// fields; this parser never evaluates messages or trusts rendered verdicts.
export function parseXmlEvents(xmlPath) {
  const xml = readFileSync(xmlPath,'utf8');
  const events = [];
  for (const match of xml.matchAll(/<Event\b[\s\S]*?<\/Event>/g)) {
    const block = match[0];
    const data = {};
    for (const field of block.matchAll(/<Data Name="([^"]+)">([^<]*)<\/Data>/g))
      data[field[1]] = numberOrString(field[2]);
    events.push({
      provider:(/<Provider(?:\s+Name="[^"]*")?\s+Guid="([^"]+)"/.exec(block)?.[1] ?? '').toUpperCase(),
      event_id:Number(text('EventID',block)),
      version:Number(text('Version',block)),
      opcode:Number(text('Opcode',block)),
      task:Number(text('Task',block)),
      keywords:text('Keywords',block),
      activity_id:/<Correlation ActivityID="([^"]+)"/.exec(block)?.[1]?.toUpperCase() ?? null,
      task_name:(/<RenderingInfo\b[\s\S]*?<Task>([^<]*)<\/Task>/.exec(block)?.[1] ?? '').trim() || null,
      qpc:Number(/<TimeCreated RawTime="(\d+)"/.exec(block)?.[1] ?? 0),
      pid:Number(/<Execution ProcessID="(\d+)"/.exec(block)?.[1] ?? 0),
      tid:Number(/\sThreadID="(\d+)"/.exec(block)?.[1] ?? 0),
      data,
    });
  }
  return events;
}

export function writeJson(file,value) {
  writeFileSync(file,JSON.stringify(value,null,2) + '\n',{flag:'wx'});
}

export function writeJsonl(file,rows) {
  writeFileSync(file,rows.map(row => JSON.stringify(row)).join('\n') + (rows.length ? '\n' : ''),{flag:'wx'});
}
