"""First-party synthetic SoundFont 2.01; no third-party samples or bank.
The fixture and its generation source have the same terms as this workspace.
Only used to author two-banks.sf2. The Rust tests load the committed bytes.
"""
from pathlib import Path
from struct import pack


def chunk(kind, payload):
    return kind + pack("<I", len(payload)) + payload + bytes(len(payload) % 2)


def lst(kind, payload):
    return chunk(b"LIST", kind + payload)


def named(value):
    return value.encode("ascii").ljust(20, b"\0")


def preset(name, bank, index):
    return named(name) + pack("<HHHIII", 0, bank, index, 0, 0, 0)


def bag(index):
    return pack("<HH", index, 0)


def gen(op):
    return pack("<HH", op, 0)


info = lst(b"INFO", chunk(b"ifil", pack("<HH", 2, 1)) +
           chunk(b"isng", b"EMU8000\0") + chunk(b"INAM", b"Ruviform\0\0"))
# 64 sample points with an authored bipolar pulse and 46 SF2 guard samples.
pts = [0, 8192, -8192, 0] * 16 + [0] * 46
sdta = lst(b"sdta", chunk(b"smpl", pack(f"<{len(pts)}h", *pts)))
phdr = preset("First", 0, 0) + preset("Second", 42, 1) + preset("EOP", 0, 2)
inst = named("Pulse") + pack("<H", 0) + named("EOI") + pack("<H", 1)
shdr = (named("Original pulse") + pack("<IIIIIBbHH", 0, 64, 8, 56, 44100, 60, 0, 0, 1)
        + named("EOS") + bytes(26))
pdta = lst(b"pdta", b"".join(chunk(tag, data) for tag, data in [
    (b"phdr", phdr), (b"pbag", bag(0) + bag(1) + bag(2)), (b"pmod", bytes(10)),
    (b"pgen", gen(41) + gen(41) + gen(0)), (b"inst", inst),
    (b"ibag", bag(0) + bag(1)), (b"imod", bytes(10)), (b"igen", gen(53) + gen(0)),
    (b"shdr", shdr)]))
bank = chunk(b"RIFF", b"sfbk" + info + sdta + pdta)
Path(__file__).with_name("two-banks.sf2").write_bytes(bank)
