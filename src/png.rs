//! Extract the default PNG image from an animated PNG without changing its pixels.
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

pub fn first_frame(data: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    if !data.starts_with(SIGNATURE) {
        return Ok(None);
    }
    // acTL must precede IDAT. Stop before copying pixel data for ordinary PNGs.
    let mut position = SIGNATURE.len();
    loop {
        let header_end = position.checked_add(8).ok_or("Truncated PNG chunk")?;
        let header = data
            .get(position..header_end)
            .ok_or("Truncated PNG chunk")?;
        let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let end = position
            .checked_add(12)
            .and_then(|n| n.checked_add(length))
            .filter(|n| *n <= data.len())
            .ok_or("Truncated PNG chunk")?;
        match &header[4..8] {
            b"acTL" => break,
            b"IDAT" | b"IEND" => return Ok(None),
            _ => position = end,
        }
    }
    let mut output = Vec::new();
    output.extend_from_slice(SIGNATURE);
    let mut offset = SIGNATURE.len();
    let mut animated = false;
    let mut image_data = false;
    while offset < data.len() {
        let header = data.get(offset..offset + 8).ok_or("Truncated PNG chunk")?;
        let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let end = offset
            .checked_add(12)
            .and_then(|n| n.checked_add(length))
            .filter(|n| *n <= data.len())
            .ok_or("Truncated PNG chunk")?;
        let kind = &header[4..8];
        if kind == b"acTL" {
            animated = true;
        }
        if kind == b"IDAT" {
            image_data = true;
        }
        if !matches!(kind, b"acTL" | b"fcTL" | b"fdAT") {
            output.extend_from_slice(&data[offset..end]);
        }
        offset = end;
        if kind == b"IEND" {
            return if animated && image_data {
                Ok(Some(output))
            } else {
                Ok(None)
            };
        }
    }
    Err("Incomplete PNG")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(data);
        chunk.extend_from_slice(&[0; 4]);
        chunk
    }
    #[test]
    fn removes_animation_chunks_and_preserves_default_image_chunks() {
        let mut data = SIGNATURE.to_vec();
        for (kind, payload) in [
            (b"IHDR", &b"header"[..]),
            (b"acTL", &b"animation"[..]),
            (b"fcTL", &b"first"[..]),
            (b"IDAT", &b"pixels"[..]),
            (b"fdAT", &b"second"[..]),
            (b"IEND", &b""[..]),
        ] {
            data.extend(chunk(kind, payload));
        }
        let result = first_frame(&data).unwrap().unwrap();
        let mut expected = SIGNATURE.to_vec();
        for (kind, payload) in [
            (b"IHDR", &b"header"[..]),
            (b"IDAT", &b"pixels"[..]),
            (b"IEND", &b""[..]),
        ] {
            expected.extend(chunk(kind, payload));
        }
        assert_eq!(result, expected);
        assert!(first_frame(&data[..data.len() - 2]).is_err());
        assert!(first_frame(&expected).unwrap().is_none());
    }

    #[test]
    fn skips_animation_frame_data_without_copying_it_into_default_image() {
        let mut data = SIGNATURE.to_vec();
        data.extend(chunk(b"IHDR", b"header"));
        data.extend(chunk(b"acTL", b"animation"));
        data.extend(chunk(b"IDAT", b"first frame"));
        data.extend(chunk(b"fdAT", &vec![0; 2 * 1024 * 1024]));
        data.extend(chunk(b"IEND", b""));
        let first = first_frame(&data).unwrap().unwrap();
        assert!(first.len() < 100);
        assert!(first.capacity() < data.len());
    }
}
