//! Checked absolute seeks for header reads and size backpatches.
use ruviform_media_io::{Error, ErrorKind, Result};
use std::io::{Seek, SeekFrom};

pub(crate) fn jump(s: &mut impl Seek, pos: u64) -> Result<()> {
    let actual = s
        .seek(SeekFrom::Start(pos))
        .map_err(|e| Error::with_source(ErrorKind::Io, e))?;
    if actual != pos {
        return Err(Error::from_kind(ErrorKind::Io));
    }
    Ok(())
}

// Even if a seek lands exactly, an append-mode file redirects every write
// to EOF. Verify the extent again after patching before issuing a receipt.
pub(crate) fn check_end(s: &mut impl Seek, expected: u64) -> Result<()> {
    let end = s
        .seek(SeekFrom::End(0))
        .map_err(|e| Error::with_source(ErrorKind::Io, e))?;
    if end != expected {
        return Err(Error::from_kind(ErrorKind::InvalidData));
    }
    Ok(())
}
