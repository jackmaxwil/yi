//! Release-shaped tarballs for plugin install tests: ustar members in a gzip of one stored
//! deflate block, which is what a release tarball is to the unpacker.

#[path = "../../../types/tests/support/gzip.rs"]
mod gzip_support;
pub use gzip_support::gzip;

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
