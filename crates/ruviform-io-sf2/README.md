# ruviform-io-sf2

Pass the previously recorded byte length and SHA-256 alongside an immutable bank to
`inspect`, or pass an already opened reader (including a Ruviform rooted file) to
`inspect_reader`. `Bank::select(bank, program)` selects only an exact, unique match.
List order is physical preset-header order. No path is opened, no synthesizer is
created, and no note, device, or plugin is used.

The initial profile accepts bounded, little-endian, 16-bit PCM SF2 2.00–2.04 with
ordered INFO/sdta/pdta lists. Unsupported encodings (including SF3, sm24, ROM and
odd-sized padded chunks unsupported by the pinned parser) do not imply corrupt PCM.
The 64 MiB input, 65536 records/table and 64 generators/zone limits bound parser
work before its first allocation. The catalog is metadata, not evidence of playback.
