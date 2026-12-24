// Choosing historical replay does not grant current-generation evidence.
// Resolve the live version from the wire contract, not another drifting
// handwritten pin. Historical generations remain explicit.
import { readFileSync } from 'node:fs';

const source = readFileSync(new URL('../../crates/ruviform-plugin-core/src/wire.rs', import.meta.url), 'utf8');
const line = source.match(/^pub const WIRE_VERSION: u16 = (\d+);$/m);
if (!line) throw new Error('missing authoritative wire version');
const current = Number(line[1]);

export function evidenceWire(mode = 'current') {
  if (mode === 'current') return current;
  const historical = /^historical-v(18|19|20)$/.exec(mode);
  if (historical && Number(historical[1]) < current) return Number(historical[1]);
  throw new Error('unknown Dock evidence generation mode');
}
