use yi_compress::gunzip;
use yi_types::compress::crc32;

const HELLO: &[u8] = b"hello from yi\n";
const HELLO_GZ: &[u8] = include_bytes!("fixtures/hello.gz");

#[test]
fn a_gzip_body_decodes() {
    assert_eq!(gunzip(HELLO_GZ, 1024).as_deref(), Ok(HELLO));
    assert_eq!(crc32(b"IEND".iter().copied()), 0xAE42_6082);
}

#[test]
fn a_bad_checksum_is_refused() {
    let mut bytes = HELLO_GZ.to_vec();
    let at = bytes.len().saturating_sub(8);
    if let Some(byte) = bytes.get_mut(at) {
        *byte ^= 0xff;
    }
    assert_eq!(
        gunzip(&bytes, 1024).err().as_deref(),
        Some("failed its checksum")
    );
}

#[test]
fn a_wrong_length_is_refused() {
    let mut bytes = HELLO_GZ.to_vec();
    let at = bytes.len().saturating_sub(4);
    if let Some(byte) = bytes.get_mut(at) {
        *byte ^= 0x01;
    }
    assert_eq!(
        gunzip(&bytes, 1024).err().as_deref(),
        Some("has the wrong length")
    );
}
