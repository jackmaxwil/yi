//! Gzip containers and the CRC-32 that RFC 1952 and PNG both check.

/// CRC-32 (reflected polynomial 0xEDB8_8320) over the bytes.
pub fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let step = |crc: u32, _| (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
    !bytes.fold(!0u32, |crc, byte| (0..8).fold(crc ^ u32::from(byte), step))
}

/// RFC 1952: a 10-byte header, optional fields named by the flag byte, raw deflate, then an
/// 8-byte trailer holding the CRC-32 and uncompressed size, both checked here.
pub fn gunzip(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let bad = || "is not gzip".to_owned();
    if bytes.get(..3) != Some(&[0x1f, 0x8b, 8][..]) {
        return Err(bad());
    }
    let flags = *bytes.get(3).ok_or_else(bad)?;
    let mut at = 10usize;
    if flags & 0x04 != 0 {
        let len = bytes
            .get(at..at.saturating_add(2))
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .map(u16::from_le_bytes)
            .ok_or_else(bad)?;
        at = at.saturating_add(2).saturating_add(usize::from(len));
    }
    for name_or_comment in [0x08u8, 0x10] {
        if flags & name_or_comment != 0 {
            let rest = bytes.get(at..).ok_or_else(bad)?;
            let end = rest.iter().position(|byte| *byte == 0).ok_or_else(bad)?;
            at = at.saturating_add(end).saturating_add(1);
        }
    }
    if flags & 0x02 != 0 {
        at = at.saturating_add(2);
    }
    let trailer_at = bytes.len().checked_sub(8).ok_or_else(bad)?;
    let deflate = bytes.get(at..trailer_at).ok_or_else(bad)?;
    let trailer = bytes
        .get(trailer_at..)
        .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
        .ok_or_else(bad)?;
    let expected_crc = u32::from_le_bytes(
        trailer
            .get(..4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .ok_or_else(bad)?,
    );
    let expected_len = u32::from_le_bytes(
        trailer
            .get(4..)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .ok_or_else(bad)?,
    );
    let out = miniz_oxide::inflate::decompress_to_vec_with_limit(deflate, limit)
        .map_err(|error| format!("does not inflate: {:?}", error.status))?;
    if u64::try_from(out.len()).ok().map(|len| len & 0xffff_ffff) != Some(u64::from(expected_len)) {
        return Err("has the wrong length".to_owned());
    }
    if crc32(out.iter().copied()) != expected_crc {
        return Err("failed its checksum".to_owned());
    }
    Ok(out)
}
