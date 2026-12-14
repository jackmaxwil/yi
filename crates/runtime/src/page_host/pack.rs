//! A frame's PNG packed again before it crosses a slow link.

/// The most pixel bytes a frame may unpack to: the largest page a watcher may ask for, at scale 2.
const MAX_RAW: usize = 4_096 * 4_097 * 4;

/// Incident: the engine's PNG of a 390 by 700 page was 603 KB, 7 s a frame at 1 Mbit; packed
/// at level 6 the same pixels are 16 KB. A frame that is no PNG, or gets no smaller, goes as is.
pub(super) fn packed(data: String) -> String {
    repack(&data).unwrap_or(data)
}

/// PNG's checksum of a chunk's name and body (CRC-32, reflected, polynomial 0xEDB88320).
fn crc(bytes: impl Iterator<Item = u8>) -> u32 {
    let step = |crc: u32, _| (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
    !bytes.fold(!0u32, |crc, byte| (0..8).fold(crc ^ u32::from(byte), step))
}

fn repack(data: &str) -> Option<String> {
    let png = yi_types::image::strict_base64(data)?;
    let (magic, mut rest) = png.split_at_checked(8)?;
    if magic != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let (mut out, mut pixels, mut ended) = (magic.to_vec(), Vec::new(), false);
    while let Some((head, tail)) = rest.split_at_checked(8) {
        let (len, name) = head.split_at_checked(4)?;
        let len = usize::try_from(u32::from_be_bytes(len.try_into().ok()?)).ok()?;
        let (body, tail) = tail.split_at_checked(len.checked_add(4)?)?;
        rest = tail;
        if name == b"IDAT" {
            pixels.extend_from_slice(body.get(..len)?);
            continue;
        }
        if name == b"IEND" {
            let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&pixels, MAX_RAW);
            let again = miniz_oxide::deflate::compress_to_vec_zlib(&raw.ok()?, 6);
            if again.len() >= pixels.len() {
                return None;
            }
            out.extend_from_slice(&u32::try_from(again.len()).ok()?.to_be_bytes());
            out.extend_from_slice(b"IDAT");
            let sum = crc(b"IDAT".iter().chain(&again).copied());
            out.extend_from_slice(&again);
            out.extend_from_slice(&sum.to_be_bytes());
            ended = true;
        }
        out.extend_from_slice(head);
        out.extend_from_slice(body);
    }
    (ended && rest.is_empty()).then(|| yi_types::encoding::base64(&out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut chunk = u32::try_from(body.len())
            .unwrap_or(0)
            .to_be_bytes()
            .to_vec();
        chunk.extend_from_slice(name);
        chunk.extend_from_slice(body);
        chunk.extend_from_slice(&crc(name.iter().chain(body).copied()).to_be_bytes());
        chunk
    }

    /// A 64 by 64 picture as the page engine writes one: the pixels stored, not packed, in two
    /// IDAT chunks.
    fn stored() -> (Vec<u8>, Vec<u8>) {
        let row = |y: u8| std::iter::once(0).chain((0..64u8).flat_map(move |x| [x, y, 200, 255]));
        let raw: Vec<u8> = (0..64u8).flat_map(row).collect();
        let idat = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 0);
        let (first, second) = idat.split_at(idat.len() / 2);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &[0, 0, 0, 64, 0, 0, 0, 64, 8, 6, 0, 0, 0]));
        png.extend(chunk(b"IDAT", first));
        png.extend(chunk(b"IDAT", second));
        png.extend(chunk(b"IEND", &[]));
        (png, raw)
    }

    /// Dies with a frame a decoder refuses: the checksum is checked against the one every PNG
    /// ends with, and the packed frame must hold the same pixels in fewer bytes.
    #[test]
    fn a_packed_frame_is_smaller_and_holds_the_same_pixels()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            crc(b"IEND".iter().copied()),
            0xAE42_6082,
            "every PNG's last four bytes"
        );
        let (png, raw) = stored();
        let data = yi_types::encoding::base64(&png);
        let packed = packed(data.clone());
        assert!(
            packed.len() * 2 < data.len(),
            "{} of {}",
            packed.len(),
            data.len()
        );
        let png = yi_types::image::strict_base64(&packed).ok_or("not base64")?;
        let head = png.get(..33).ok_or("no header")?;
        assert_eq!(
            head,
            stored().0.get(..33).ok_or("no header")?,
            "the header is kept"
        );
        assert_eq!(png.get(37..41), Some(&b"IDAT"[..]));
        let end = png.len().checked_sub(16).ok_or("short")?;
        let idat = png.get(41..end).ok_or("no pixels")?;
        let sum = crc(b"IDAT".iter().chain(idat).copied()).to_be_bytes();
        assert_eq!(
            png.get(end..end + 4),
            Some(&sum[..]),
            "the chunk's own checksum"
        );
        assert_eq!(png.get(end + 4..), Some(&chunk(b"IEND", &[])[..]));
        assert_eq!(
            miniz_oxide::inflate::decompress_to_vec_zlib(idat).ok(),
            Some(raw)
        );
        for bad in ["", "not base64!", "aGVsbG8gd29ybGQh"] {
            assert_eq!(
                super::packed(bad.to_owned()),
                bad,
                "a frame that is no PNG goes as it came"
            );
        }
        Ok(())
    }
}
