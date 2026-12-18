//! Release-shaped tarballs for plugin install tests: ustar members in a gzip of one stored
//! deflate block, which is what a release tarball is to the unpacker.

/// `(name, typeflag, link target, body)` per member, mode 0755, then the two zero blocks.
pub fn ustar(members: &[(&str, u8, &str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, kind, link, body) in members {
        let mut header = vec![0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000755\0");
        header[124..136].copy_from_slice(format!("{:011o}\0", body.len()).as_bytes());
        header[156] = *kind;
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header[257..262].copy_from_slice(b"ustar");
        tar.extend(header);
        tar.extend_from_slice(body);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.extend([0; 1024]);
    tar
}

/// The trailer carries the CRC-32 and length the unpacker now checks.
pub fn gzip_stored(tar: &[u8]) -> Result<Vec<u8>, std::num::TryFromIntError> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1];
    let len = u16::try_from(tar.len())?;
    out.extend(len.to_le_bytes());
    out.extend((!len).to_le_bytes());
    out.extend(tar);
    out.extend_from_slice(&yi_types::compress::crc32(tar.iter().copied()).to_le_bytes());
    out.extend_from_slice(&u32::try_from(tar.len())?.to_le_bytes());
    Ok(out)
}
