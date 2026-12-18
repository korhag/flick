//! Lossless rotation encoding and safe per-file writes for pending edits.
use gtk::cairo::{self, Context, Format, ImageSurface};
use gtk::gio::{self, prelude::*};
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatKind {
    Png,
    Jpeg,
}

pub fn format_kind(data: &[u8]) -> Result<FormatKind, String> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(FormatKind::Png)
    } else if data.starts_with(b"\xff\xd8\xff") {
        Ok(FormatKind::Jpeg)
    } else {
        Err("Rotation supports static PNG and JPEG images".into())
    }
}

fn read_u16(data: &[u8], at: usize, little: bool) -> Option<u16> {
    let bytes: [u8; 2] = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(if little {
        u16::from_le_bytes(bytes)
    } else {
        u16::from_be_bytes(bytes)
    })
}
fn read_u32(data: &[u8], at: usize, little: bool) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    })
}

pub(crate) fn tiff_orientation(tiff: &[u8]) -> Result<Option<u16>, String> {
    let little = match tiff.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err("Invalid EXIF byte order".into()),
    };
    if read_u16(tiff, 2, little) != Some(42) {
        return Err("Invalid EXIF header".into());
    }
    let offset = read_u32(tiff, 4, little).ok_or("Incomplete EXIF header")? as usize;
    let entries = read_u16(tiff, offset, little).ok_or("Incomplete EXIF directory")? as usize;
    for i in 0..entries {
        let entry = offset
            .checked_add(2)
            .and_then(|n| n.checked_add(i.checked_mul(12)?))
            .ok_or("Invalid EXIF directory")?;
        let tag = read_u16(tiff, entry, little).ok_or("Incomplete EXIF directory")?;
        if tag == 0x0112 {
            if read_u16(tiff, entry + 2, little) != Some(3)
                || read_u32(tiff, entry + 4, little) != Some(1)
            {
                return Err("Invalid EXIF orientation".into());
            }
            let value = read_u16(tiff, entry + 8, little).ok_or("Incomplete EXIF orientation")?;
            return if (1..=8).contains(&value) {
                Ok(Some(value))
            } else {
                Err("Invalid EXIF orientation".into())
            };
        }
    }
    Ok(None)
}

fn jpeg_orientation(data: &[u8]) -> Result<u16, String> {
    let mut pos = 2usize;
    while pos < data.len() {
        if data[pos] != 0xff {
            return Err("Invalid JPEG marker".into());
        }
        while data.get(pos) == Some(&0xff) {
            pos += 1;
        }
        let marker = *data.get(pos).ok_or("Truncated JPEG marker")?;
        pos += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = read_u16(data, pos, false).ok_or("Truncated JPEG segment")? as usize;
        if length < 2 {
            return Err("Invalid JPEG segment".into());
        }
        let end = pos
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or("Truncated JPEG segment")?;
        if marker == 0xe1 && length >= 8 && data.get(pos + 2..pos + 8) == Some(b"Exif\0\0") {
            if let Some(orientation) = tiff_orientation(&data[pos + 8..end])? {
                return Ok(orientation);
            }
        }
        pos = end;
    }
    Ok(1)
}

pub fn reject_animated_png(data: &[u8]) -> Result<(), String> {
    let mut offset = 8usize;
    while offset < data.len() {
        let length = read_u32(data, offset, false).ok_or("Truncated PNG chunk")? as usize;
        let kind = data
            .get(offset + 4..offset + 8)
            .ok_or("Truncated PNG chunk")?;
        let next = offset
            .checked_add(12)
            .and_then(|n| n.checked_add(length))
            .filter(|n| *n <= data.len())
            .ok_or("Truncated PNG chunk")?;
        if kind == b"acTL" {
            return Err("Animated PNG cannot be rotated as a static image".into());
        }
        if kind == b"IEND" {
            return Ok(());
        }
        offset = next;
    }
    Err("Incomplete PNG".into())
}

// PNG stores the same TIFF orientation field as JPEG, in an eXIf chunk.
// Cairo decodes the raw pixels, so compose that orientation before the user's
// turn and omit the old metadata from the newly encoded PNG.
pub(crate) fn png_orientation(data: &[u8]) -> Result<u16, String> {
    let mut offset = 8usize;
    while offset < data.len() {
        let length = read_u32(data, offset, false).ok_or("Truncated PNG chunk")? as usize;
        let next = offset
            .checked_add(12)
            .and_then(|n| n.checked_add(length))
            .filter(|n| *n <= data.len())
            .ok_or("Truncated PNG chunk")?;
        let kind = data
            .get(offset + 4..offset + 8)
            .ok_or("Truncated PNG chunk")?;
        if kind == b"eXIf" {
            return Ok(tiff_orientation(&data[offset + 8..next - 4])?.unwrap_or(1));
        }
        if kind == b"IEND" {
            break;
        }
        offset = next;
    }
    Ok(1)
}

pub fn rotate(data: &[u8], turns: u8) -> Result<Vec<u8>, String> {
    let turns = turns % 4;
    if turns == 0 {
        return Ok(data.to_vec());
    }
    match format_kind(data)? {
        FormatKind::Png => {
            reject_animated_png(data)?;
            let source =
                ImageSurface::create_from_png(&mut Cursor::new(data)).map_err(|e| e.to_string())?;
            let (raw_w, raw_h) = (source.width(), source.height());
            let orientation = png_orientation(data)?;
            let (w, h) = if orientation >= 5 {
                (raw_h, raw_w)
            } else {
                (raw_w, raw_h)
            };
            let (new_w, new_h) = if turns % 2 == 1 { (h, w) } else { (w, h) };
            let result =
                ImageSurface::create(Format::ARgb32, new_w, new_h).map_err(|e| e.to_string())?;
            let cr = Context::new(&result).map_err(|e| e.to_string())?;
            match turns {
                1 => {
                    cr.translate(h as f64, 0.0);
                    cr.rotate(std::f64::consts::FRAC_PI_2);
                }
                2 => {
                    cr.translate(w as f64, h as f64);
                    cr.rotate(std::f64::consts::PI);
                }
                3 => {
                    cr.translate(0.0, w as f64);
                    cr.rotate(-std::f64::consts::FRAC_PI_2);
                }
                _ => unreachable!(),
            }
            match orientation {
                1 => (),
                2 => {
                    cr.translate(raw_w as f64, 0.0);
                    cr.scale(-1.0, 1.0);
                }
                3 => {
                    cr.translate(raw_w as f64, raw_h as f64);
                    cr.rotate(std::f64::consts::PI);
                }
                4 => {
                    cr.translate(0.0, raw_h as f64);
                    cr.scale(1.0, -1.0);
                }
                5 => cr.transform(cairo::Matrix::new(0.0, 1.0, 1.0, 0.0, 0.0, 0.0)),
                6 => {
                    cr.translate(raw_h as f64, 0.0);
                    cr.rotate(std::f64::consts::FRAC_PI_2);
                }
                7 => cr.transform(cairo::Matrix::new(
                    0.0,
                    -1.0,
                    -1.0,
                    0.0,
                    raw_h as f64,
                    raw_w as f64,
                )),
                8 => {
                    cr.translate(0.0, raw_w as f64);
                    cr.rotate(-std::f64::consts::FRAC_PI_2);
                }
                _ => unreachable!(),
            }
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_surface(&source, 0.0, 0.0)
                .map_err(|e| e.to_string())?;
            cr.paint().map_err(|e| e.to_string())?;
            drop(cr);
            let mut bytes = Vec::new();
            result.write_to_png(&mut bytes).map_err(|e| e.to_string())?;
            Ok(bytes)
        }
        FormatKind::Jpeg => {
            let orientation = jpeg_orientation(data)?;
            // A reflection reverses rotation direction. Keeping the orientation tag
            // unchanged makes the transform match the image as it is displayed.
            let actual = if [2, 4, 5, 7].contains(&orientation) {
                (4 - turns) % 4
            } else {
                turns
            };
            let mut child = Command::new("jpegtran")
                .args([
                    "-copy",
                    "all",
                    "-perfect",
                    "-rotate",
                    &(u16::from(actual) * 90).to_string(),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Could not start jpegtran: {e}"))?;
            let mut stdin = child.stdin.take().ok_or("Could not start JPEG input")?;
            let input = data.to_vec();
            let writer = std::thread::spawn(move || stdin.write_all(&input));
            let output = child.wait_with_output().map_err(|e| e.to_string())?;
            let write_result = writer.join().map_err(|_| "JPEG input failed")?;
            if !output.status.success() {
                return Err(format!(
                    "JPEG cannot be rotated without cropping or re-encoding: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            write_result.map_err(|e| e.to_string())?;
            Ok(output.stdout)
        }
    }
}

/// Replace only if the backend still reports the revision captured for the edit.
pub fn replace(file: &gio::File, data: &[u8], etag: Option<&str>) -> Result<(), String> {
    let etag =
        etag.ok_or("The storage backend does not provide a revision; save a copy instead")?;
    file.replace_contents(
        data,
        Some(etag),
        false,
        gio::FileCreateFlags::NONE,
        None::<&gio::Cancellable>,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Create a new file without replacing an existing one, including under concurrent saves.
pub fn save_copy(file: &gio::File, data: &[u8]) -> Result<gio::File, String> {
    let parent = file.parent().ok_or("Image has no containing folder")?;
    let name = file.basename().ok_or("Image has no filename")?;
    let path = std::path::Path::new(&name);
    let stem = path
        .file_stem()
        .ok_or("Image has no filename")?
        .to_string_lossy();
    let extension = path
        .extension()
        .ok_or("Image has no extension")?
        .to_string_lossy();
    for number in 1..=10000 {
        let suffix = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let target = parent.child(format!("{stem}-rotated{suffix}.{extension}"));
        match target.create(gio::FileCreateFlags::NONE, None::<&gio::Cancellable>) {
            Ok(stream) => {
                let result =
                    stream
                        .write_all(data, None::<&gio::Cancellable>)
                        .and_then(|(_, error)| match error {
                            Some(e) => Err(e),
                            None => stream.close(None::<&gio::Cancellable>),
                        });
                if let Err(error) = result {
                    let _ = target.delete(None::<&gio::Cancellable>);
                    return Err(error.to_string());
                }
                return Ok(target);
            }
            Err(error) if error.matches(gio::IOErrorEnum::Exists) => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Could not find an available copy name".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_rotation_respects_embedded_orientation() {
        let mut source = ImageSurface::create(Format::ARgb32, 3, 2).unwrap();
        {
            let mut pixels = source.data().unwrap();
            pixels[2 * 4 + 2] = 255;
            pixels[2 * 4 + 3] = 255;
        }
        source.mark_dirty();
        let mut bytes = Vec::new();
        source.write_to_png(&mut bytes).unwrap();
        let exif: [u8; 38] = [
            0, 0, 0, 26, 101, 88, 73, 102, 77, 77, 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0, 0,
            1, 0, 6, 0, 0, 0, 0, 0, 0, 214, 103, 75, 105,
        ];
        bytes.splice(33..33, exif);
        assert_eq!(png_orientation(&bytes).unwrap(), 6);
        let result = rotate(&bytes, 1).unwrap();
        let mut image = ImageSurface::create_from_png(&mut Cursor::new(result)).unwrap();
        assert_eq!((image.width(), image.height()), (3, 2));
        let stride = image.stride() as usize;
        let pixels = image.data().unwrap();
        assert_eq!(&pixels[stride..stride + 4], &[0, 0, 255, 255]);
        assert_eq!(&pixels[8..12], &[0, 0, 0, 0]);
    }

    #[test]
    fn png_turn_matches_displayed_orientation_for_all_exif_values() {
        use gtk::{gdk_pixbuf, prelude::*};
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for byte in bytes {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
                }
            }
            !crc
        }
        fn decode(bytes: &[u8]) -> gdk_pixbuf::Pixbuf {
            let loader = gdk_pixbuf::PixbufLoader::new();
            loader.write(bytes).unwrap();
            loader.close().unwrap();
            loader.pixbuf().unwrap()
        }
        let mut source = ImageSurface::create(Format::ARgb32, 3, 2).unwrap();
        {
            let stride = source.stride() as usize;
            let mut pixels = source.data().unwrap();
            for y in 0..2 {
                for x in 0..3 {
                    let p = y * stride + x * 4;
                    pixels[p..p + 4].copy_from_slice(&[0, 0, (x * 60 + y * 20) as u8, 255]);
                }
            }
        }
        source.mark_dirty();
        let mut png = Vec::new();
        source.write_to_png(&mut png).unwrap();
        for orientation in 1..=8 {
            let mut chunk: [u8; 38] = [
                0, 0, 0, 26, 101, 88, 73, 102, 77, 77, 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0,
                0, 1, 0, 6, 0, 0, 0, 0, 0, 0, 214, 103, 75, 105,
            ];
            chunk[27] = orientation;
            let crc = crc32(&chunk[4..34]);
            chunk[34..].copy_from_slice(&crc.to_be_bytes());
            let mut input = png.clone();
            input.splice(33..33, chunk);
            let displayed = crate::png::oriented(decode(&input), &input);
            // Some Windows PNG loaders ignore eXIf. Verify against an
            // explicit orientation, independent of the installed loader.
            let reference = decode(&png);
            reference.set_option("orientation", &orientation.to_string());
            let reference = reference.apply_embedded_orientation().unwrap();
            assert_eq!(displayed.width(), reference.width());
            assert_eq!(displayed.height(), reference.height());
            for (turns, angle) in [
                (1, gdk_pixbuf::PixbufRotation::Clockwise),
                (2, gdk_pixbuf::PixbufRotation::Upsidedown),
                (3, gdk_pixbuf::PixbufRotation::Counterclockwise),
            ] {
                let expected = reference.rotate_simple(angle).unwrap();
                let preview = displayed.rotate_simple(angle).unwrap();
                let actual = decode(&rotate(&input, turns).unwrap());
                assert_eq!(
                    (actual.width(), actual.height()),
                    (expected.width(), expected.height()),
                    "orientation {orientation}, turns {turns}"
                );
                let a = actual.read_pixel_bytes();
                let b = expected.read_pixel_bytes();
                let c = preview.read_pixel_bytes();
                for y in 0..actual.height() as usize {
                    for x in 0..actual.width() as usize {
                        let ai = y * actual.rowstride() as usize + x * actual.n_channels() as usize;
                        let bi =
                            y * expected.rowstride() as usize + x * expected.n_channels() as usize;
                        let ci =
                            y * preview.rowstride() as usize + x * preview.n_channels() as usize;
                        assert_eq!(
                            &c[ci..ci + 3],
                            &b[bi..bi + 3],
                            "display orientation {orientation}"
                        );
                        assert_eq!(
                            &a[ai..ai + 3],
                            &b[bi..bi + 3],
                            "orientation {orientation}, turns {turns}, pixel {x},{y}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn png_quarter_turn_preserves_pixels_and_transparency() {
        let mut source = ImageSurface::create(Format::ARgb32, 3, 2).unwrap();
        {
            let stride = source.stride() as usize;
            let mut pixels = source.data().unwrap();
            pixels[2 * 4 + 2] = 255;
            pixels[2 * 4 + 3] = 255;
            assert!(stride >= 12);
        }
        source.mark_dirty();
        let mut bytes = Vec::new();
        source.write_to_png(&mut bytes).unwrap();
        let result = rotate(&bytes, 1).unwrap();
        let mut result = ImageSurface::create_from_png(&mut Cursor::new(result)).unwrap();
        assert_eq!((result.width(), result.height()), (2, 3));
        result.flush();
        let stride = result.stride() as usize;
        let pixels = result.data().unwrap();
        assert_eq!(pixels[2 * stride + 4 + 3], 255);
        assert_eq!(pixels[3], 0);
    }
    #[test]
    fn copies_do_not_overwrite_and_replacement_requires_revision() {
        let directory = std::env::temp_dir().join(format!(
            "flick-rotation-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("photo.png");
        std::fs::write(&path, b"original").unwrap();
        let file = gio::File::for_path(&path);
        let first = save_copy(&file, b"first").unwrap();
        let second = save_copy(&file, b"second").unwrap();
        assert_eq!(
            first.basename().unwrap().to_string_lossy(),
            "photo-rotated.png"
        );
        assert_eq!(
            second.basename().unwrap().to_string_lossy(),
            "photo-rotated-2.png"
        );
        assert_eq!(std::fs::read(first.path().unwrap()).unwrap(), b"first");
        assert!(replace(&file, b"bad", None).is_err());
        assert!(replace(&file, b"bad", Some("incorrect-revision")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        let (_, revision) = file.load_contents(None::<&gio::Cancellable>).unwrap();
        let revision = revision.unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        file.replace_contents(
            b"externally changed",
            None,
            false,
            gio::FileCreateFlags::NONE,
            None::<&gio::Cancellable>,
        )
        .unwrap();
        assert!(replace(&file, b"my edit", Some(&revision)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"externally changed");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn jpeg_turn_matches_displayed_orientation_for_all_exif_values() {
        fn run(program: &str, args: &[&str], input: &[u8]) -> Vec<u8> {
            let program = if cfg!(windows) && program == "convert" {
                "magick"
            } else {
                program
            };
            let mut process = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            process.stdin.take().unwrap().write_all(input).unwrap();
            let result = process.wait_with_output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            result.stdout
        }
        let jpeg = run(
            "convert",
            &[
                "-size",
                "32x16",
                "gradient:red-blue",
                "-sampling-factor",
                "1x1",
                "jpeg:-",
            ],
            &[],
        );
        for orientation in 1u8..=8 {
            let mut exif = vec![
                0xff,
                0xe1,
                0,
                34,
                b'E',
                b'x',
                b'i',
                b'f',
                0,
                0,
                b'I',
                b'I',
                42,
                0,
                8,
                0,
                0,
                0,
                1,
                0,
                0x12,
                0x01,
                3,
                0,
                1,
                0,
                0,
                0,
                orientation,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ];
            let mut input = jpeg[..2].to_vec();
            input.append(&mut exif);
            input.extend_from_slice(&jpeg[2..]);
            let original = run("convert", &["jpeg:-", "-auto-orient", "rgb:-"], &input);
            let rotated = rotate(&input, 1).unwrap();
            let result = run("convert", &["jpeg:-", "-auto-orient", "rgb:-"], &rotated);
            let (width, height) = if orientation >= 5 {
                (16usize, 32usize)
            } else {
                (32usize, 16usize)
            };
            assert_eq!(result.len(), width * height * 3);
            for y in 0..height {
                for x in 0..width {
                    let before = (y * width + x) * 3;
                    let after = (x * height + (height - 1 - y)) * 3;
                    for channel in 0..3 {
                        assert!(
                            (original[before + channel] as i16 - result[after + channel] as i16)
                                .abs()
                                <= 4,
                            "orientation {orientation} at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn parses_exif_and_rejects_broken_headers() {
        let tiff = [
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0,
            0,
        ];
        assert_eq!(tiff_orientation(&tiff).unwrap(), Some(6));
        assert!(tiff_orientation(&tiff[..10]).is_err());
    }
}
