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

## Dry offline preview, v1

`offline::prepare` verifies the same bytes and unique physical preset, then borrows
the real mono PCM16 samples. `Prepared::new_session` starts a single performance
channel at frame zero, fixed at 48 kHz/stereo. This is a dry sample preview profile,
not a general GM/EMU synthesizer or the stock RustySynth render engine. The MIT
RustySynth parser pin is unchanged.

Selected preset zones support instrument selection and key/velocity ranges; local
instrument zones support sample selection, key/velocity ranges, no loop or
continuous loop, and volume delay/attack/release (zero-time sentinel or -12000
through +5000 timecents). Only mono samples, MIDI root pitches, no pitch correction,
and 400–192000 Hz are admitted. Reject global zones, explicit modulators, other
generators or sample modes/types rather than skipping them. At most 4096 expanded
pairs per preset. A note outside every admitted range legitimately starts no voices.

V1 uses linear sample interpolation at equal-tempered pitch, center equal-power
pan on both channels, squared velocity and CC7 volume (default 127), no filter,
effects, dithering, clipping, or other implicit GM modulation. Delay/attack/release
default to -12000 timecents (47 frames); duration rounds to the nearest frame.
Attack is linear, sustain full, release falls at a constant dB rate until −100 dB of
the full envelope (so release from mid-attack ends sooner). A nonlooping sample ends at its exclusive end and
interpolation never reads outside the sample. Audio sums in voice insertion order.
A NoteOff (or zero-velocity NoteOn) releases all held layers of that key, or holds
them until CC64 falls below 64. A later NoteOn never steals an existing layer.

`session.render(n, events)` accepts absolute frames in `[session.frame(), frame+n)`,
preserving input order on ties; an end-boundary event belongs only to the next
call. The result contains stereo frames and a source/renderer recipe. A failed
call leaves every voice, controller and the frame position unchanged; retry with
a corrected block. Calls are capped at 1048576 frames; stream longer previews
in blocks. `reset_to(frame)` discards all sound and controllers; the caller
reconstructs any state it wants after a timeline seek. Voice IDs are unique
within the session, including across resets.
