// Choosing historical replay does not grant current-generation evidence.
export function evidenceWire(mode = 'current') {
  if (mode === 'current') return 19;
  if (mode === 'historical-v18') return 18;
  throw new Error('unknown Dock evidence generation mode');
}
