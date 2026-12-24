//! Bounded, control-thread conversion between a framed RF state and the
//! component/controller subset of a VST3 v1 preset. No IO or plug-in calls.
//! Unknown chunks are rejected rather than dropped on a round trip.
use crate::host::{frame_state, unframe_state};
use ruviform_plugin_core::wire::WIRE_MAX_STATE_BYTES;
use std::ops::Range;

const HEADER: usize = 48;
const ENTRY: usize = 20;
const MAX_STATE: usize = WIRE_MAX_STATE_BYTES as usize;
const MAX_FILE: usize = MAX_STATE + HEADER + 8 + 2 * ENTRY;

/// The selected component's class identifier in canonical display order,
/// not the controller identifier or a scan-time native byte dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetClassId(pub [u8; 16]);

impl PresetClassId {
    /// Convert a little-endian COM GUID in memory to canonical display order.
    #[must_use]
    pub fn from_com(mut id: [u8; 16]) -> Self {
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
        Self(id)
    }

    /// Converts a native VST3 component descriptor ID reported by
    /// this platform's Ruviform VST3 adapter into preset display order.
    ///
    /// Accepts exactly 32 ASCII hexadecimal digits, in either case.
    /// Windows presents the first three COM GUID fields in native
    /// little-endian memory order; other platforms use display order.
    /// No separators, braces, whitespace or incomplete IDs are accepted.
    ///
    /// The caller has to establish that this is the selected **VST3**
    /// component's native descriptor on the current platform. This
    /// is not a format detector, class-membership or artifact check,
    /// nor a parser for already canonical preset identifiers.
    #[must_use]
    pub fn from_native_descriptor_id(id: &str) -> Option<Self> {
        let native = Self::parse(id.as_bytes()).ok()?;
        Some(if cfg!(windows) {
            Self::from_com(native.0)
        } else {
            native
        })
    }

    fn parse(hex: &[u8]) -> Result<Self, PresetError> {
        if hex.len() != 32 || !hex.iter().all(u8::is_ascii_hexdigit) {
            return Err(PresetError::InvalidFormat);
        }
        let mut bytes = [0; 16];
        for (slot, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
            let digit = |b: u8| {
                char::from(b)
                    .to_digit(16)
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or(PresetError::InvalidFormat)
            };
            *slot = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(Self(bytes))
    }
}

/// Topology of the already selected component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PresetLayout {
    /// Controller state belongs to the component.
    Single,
    /// A separate controller may have its own state.
    Distributed,
}

/// A lossless conversion within the supported profile was not possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PresetError {
    /// Bad framing, missing or duplicate component, or invalid span.
    InvalidFormat,
    /// The file does not use version one.
    UnsupportedVersion,
    /// The preset belongs to a different component.
    ClassMismatch,
    /// Separate controller data cannot be applied to a single component.
    LayoutMismatch,
    /// RF framing cannot preserve this chunk.
    UnsupportedChunk,
    /// RF state or preset exceeds the conversion budget.
    TooLarge,
}

impl std::fmt::Display for PresetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidFormat => "invalid preset or RF state",
            Self::UnsupportedVersion => "unsupported preset version",
            Self::ClassMismatch => "preset component class mismatch",
            Self::LayoutMismatch => "preset controller layout mismatch",
            Self::UnsupportedChunk => "unsupported preset chunk",
            Self::TooLarge => "preset exceeds conversion budget",
        })
    }
}

impl std::error::Error for PresetError {}

fn size(field: &[u8]) -> Result<usize, PresetError> {
    let bytes = field.try_into().map_err(|_| PresetError::InvalidFormat)?;
    usize::try_from(i64::from_le_bytes(bytes)).map_err(|_| PresetError::InvalidFormat)
}

fn parse_directory(
    data: &[u8],
    list: usize,
) -> Result<(Range<usize>, Option<Range<usize>>), PresetError> {
    let bad = PresetError::InvalidFormat;
    let dir = data.get(list..).ok_or(bad)?;
    if list < HEADER || dir.len() < 8 || &dir[..4] != b"List" {
        return Err(bad);
    }
    let count = i32::from_le_bytes(dir[4..8].try_into().map_err(|_| bad)?);
    let entries = &dir[8..];
    if count <= 0
        || entries.len() % ENTRY != 0
        || usize::try_from(count).ok() != Some(entries.len() / ENTRY)
    {
        return Err(bad);
    }
    if count > 2 {
        return Err(PresetError::UnsupportedChunk);
    }
    let (mut comp, mut ctrl) = (None, None);
    for entry in entries.as_chunks::<ENTRY>().0 {
        let slot = match &entry[..4] {
            b"Comp" => &mut comp,
            b"Cont" => &mut ctrl,
            _ => return Err(PresetError::UnsupportedChunk),
        };
        let start = size(&entry[4..12])?;
        let end = start.checked_add(size(&entry[12..])?).ok_or(bad)?;
        if start < HEADER || end > list || slot.replace(start..end).is_some() {
            return Err(bad);
        }
    }
    let comp = comp.ok_or(bad)?;
    if let Some(c) = &ctrl
        && comp.start.max(c.start) < comp.end.min(c.end)
    {
        return Err(bad);
    }
    Ok((comp, ctrl))
}

/// Decode a complete preset, verifying the class and topology before copying.
///
/// # Errors
/// Returns a [`PresetError`] for unsupported chunks, incompatible identifiers,
/// invalid ranges or excessive size. Legacy unframed states are not presets.
pub fn decode_v1(
    data: &[u8],
    expected: PresetClassId,
    layout: PresetLayout,
) -> Result<Vec<u8>, PresetError> {
    if data.len() > MAX_FILE {
        return Err(PresetError::TooLarge);
    }
    if data.len() < HEADER || &data[..4] != b"VST3" {
        return Err(PresetError::InvalidFormat);
    }
    if data[4..8] != 1i32.to_le_bytes() {
        return Err(PresetError::UnsupportedVersion);
    }
    if PresetClassId::parse(&data[8..40])? != expected {
        return Err(PresetError::ClassMismatch);
    }
    let (comp, ctrl) = parse_directory(data, size(&data[40..48])?)?;
    if ctrl.is_some() && layout == PresetLayout::Single {
        return Err(PresetError::LayoutMismatch);
    }
    let ctrl = ctrl.unwrap_or(HEADER..HEADER);
    // Both disjoint spans have already been bounded by MAX_FILE.
    if comp.len() + ctrl.len() + 8 > MAX_STATE {
        return Err(PresetError::TooLarge);
    }
    Ok(frame_state(&data[comp], &data[ctrl]))
}

fn write_size(output: &mut Vec<u8>, n: usize) -> Result<(), PresetError> {
    output.extend_from_slice(
        &i64::try_from(n)
            .map_err(|_| PresetError::TooLarge)?
            .to_le_bytes(),
    );
    Ok(())
}

/// Write a canonical v1 preset with a required component and, for distributed
/// plug-ins only, an optional nonempty controller.
///
/// # Errors
/// Returns a [`PresetError`] for malformed, oversized or incompatible RF states.
pub fn encode_v1(
    state: &[u8],
    id: PresetClassId,
    layout: PresetLayout,
) -> Result<Vec<u8>, PresetError> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if state.len() > MAX_STATE {
        return Err(PresetError::TooLarge);
    }
    let (comp, ctrl) = unframe_state(state).ok_or(PresetError::InvalidFormat)?;
    if !ctrl.is_empty() && layout == PresetLayout::Single {
        return Err(PresetError::LayoutMismatch);
    }
    let mut out = Vec::with_capacity(state.len() + HEADER + 2 * ENTRY);
    out.extend_from_slice(b"VST3");
    out.extend_from_slice(&1i32.to_le_bytes());
    for b in id.0 {
        out.push(HEX[usize::from(b >> 4)]);
        out.push(HEX[usize::from(b & 15)]);
    }
    write_size(&mut out, HEADER + comp.len() + ctrl.len())?;
    out.extend_from_slice(comp);
    out.extend_from_slice(ctrl);
    out.extend_from_slice(b"List");
    out.extend_from_slice(&(if ctrl.is_empty() { 1i32 } else { 2 }).to_le_bytes());
    out.extend_from_slice(b"Comp");
    write_size(&mut out, HEADER)?;
    write_size(&mut out, comp.len())?;
    if !ctrl.is_empty() {
        out.extend_from_slice(b"Cont");
        write_size(&mut out, HEADER + comp.len())?;
        write_size(&mut out, ctrl.len())?;
    }
    Ok(out)
}
