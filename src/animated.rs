//! Decode selected animated images off the UI thread.
use gtk::{gdk_pixbuf, gio, glib, prelude::*};
use std::{
    io::{Cursor, Read},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    time::{Duration, SystemTime},
};

pub struct Frame {
    bytes: Vec<u8>,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
}
impl Frame {
    pub fn into_pixbuf(self) -> gdk_pixbuf::Pixbuf {
        gdk_pixbuf::Pixbuf::from_bytes(
            &glib::Bytes::from_owned(self.bytes),
            gdk_pixbuf::Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.stride,
        )
    }
}

pub struct Playback {
    pub cancel: gio::Cancellable,
    pub frames: Receiver<Frame>,
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn animated_webp(header: &[u8]) -> bool {
    header.len() >= 21
        && &header[..4] == b"RIFF"
        && &header[8..16] == b"WEBPVP8X"
        && header[20] & 0x02 != 0
}

struct CancellableReader {
    input: gio::FileInputStream,
    cancel: gio::Cancellable,
}
impl Read for CancellableReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.input
            .read(buffer, Some(&self.cancel))
            .map_err(std::io::Error::other)
    }
}

fn wait_frame(cancel: &gio::Cancellable, delay: Duration) -> bool {
    let until = std::time::Instant::now() + delay.max(Duration::from_millis(20));
    while !cancel.is_cancelled() && std::time::Instant::now() < until {
        std::thread::sleep(
            until
                .saturating_duration_since(std::time::Instant::now())
                .min(Duration::from_millis(25)),
        );
    }
    !cancel.is_cancelled()
}

fn send_frame(send: &SyncSender<Frame>, frame: Frame) -> bool {
    match send.try_send(frame) {
        Ok(()) | Err(TrySendError::Full(_)) => true,
        Err(TrySendError::Disconnected(_)) => false,
    }
}

fn paint_apng(
    canvas: &mut [u8],
    canvas_width: usize,
    control: &::png::FrameControl,
    info: &::png::OutputInfo,
    data: &[u8],
) -> Option<()> {
    if canvas_width == 0 {
        return None;
    }
    let channels = match info.color_type {
        ::png::ColorType::Grayscale => 1,
        ::png::ColorType::GrayscaleAlpha => 2,
        ::png::ColorType::Rgb => 3,
        ::png::ColorType::Rgba => 4,
        ::png::ColorType::Indexed => return None,
    };
    if info.bit_depth != ::png::BitDepth::Eight
        || info.width != control.width
        || info.height != control.height
        || (control.x_offset as usize).checked_add(control.width as usize)? > canvas_width
        || (control.y_offset as usize).checked_add(control.height as usize)?
            > canvas.len() / canvas_width.checked_mul(4)?
    {
        return None;
    }
    for y in 0..control.height as usize {
        for x in 0..control.width as usize {
            let src = y
                .checked_mul(info.line_size)?
                .checked_add(x.checked_mul(channels)?)?;
            let p = data.get(src..src.checked_add(channels)?)?;
            let rgba = match channels {
                1 => [p[0], p[0], p[0], 255],
                2 => [p[0], p[0], p[0], p[1]],
                3 => [p[0], p[1], p[2], 255],
                _ => [p[0], p[1], p[2], p[3]],
            };
            let dst = (y + control.y_offset as usize)
                .checked_mul(canvas_width)?
                .checked_add(x + control.x_offset as usize)?
                .checked_mul(4)?;
            let pixel = canvas.get_mut(dst..dst + 4)?;
            if control.blend_op == ::png::BlendOp::Source {
                pixel.copy_from_slice(&rgba);
                continue;
            }
            let sa = u32::from(rgba[3]);
            let da = u32::from(pixel[3]);
            let alpha = sa * 255 + da * (255 - sa);
            if alpha == 0 {
                pixel.fill(0);
                continue;
            }
            for c in 0..3 {
                pixel[c] = ((u32::from(rgba[c]) * sa * 255
                    + u32::from(pixel[c]) * da * (255 - sa)
                    + alpha / 2)
                    / alpha) as u8;
            }
            pixel[3] = ((alpha + 127) / 255) as u8;
        }
    }
    Some(())
}

fn play_apng(
    file: &gio::File,
    input: gio::FileInputStream,
    cancel: &gio::Cancellable,
    send: &SyncSender<Frame>,
) -> Option<()> {
    let probe = ::png::Decoder::new(CancellableReader {
        input,
        cancel: cancel.clone(),
    })
    .read_info()
    .ok()?;
    probe.info().animation_control?;
    drop(probe);
    let (data, _) = file.load_contents(Some(cancel)).ok()?;
    let orientation = crate::rotation::png_orientation(&data).unwrap_or(1);
    let mut plays = 0u32;
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let mut decoder = ::png::Decoder::new(Cursor::new(data.as_ref()));
        decoder.set_transformations(::png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let control = reader.info().animation_control?;
        let (width, height) = (reader.info().width as usize, reader.info().height as usize);
        let len = width.checked_mul(height)?.checked_mul(4)?;
        if len > 192 * 1024 * 1024 || reader.output_buffer_size() > 192 * 1024 * 1024 {
            return None;
        }
        let stride = i32::try_from(width.checked_mul(4)?).ok()?;
        let mut canvas = vec![0u8; len];
        let mut buffer = vec![0u8; reader.output_buffer_size()];
        let default_separate = reader.info().frame_control.is_none();
        if default_separate {
            reader.next_frame(&mut buffer).ok()?;
        }
        let mut previous: Option<(::png::FrameControl, Option<Vec<u8>>)> = None;
        for _ in 0..control.num_frames {
            if cancel.is_cancelled() {
                return None;
            }
            let info = reader.next_frame(&mut buffer).ok()?;
            let current = *reader.info().frame_control.as_ref()?;
            if let Some((prev, backup)) = previous.take() {
                match prev.dispose_op {
                    ::png::DisposeOp::None => (),
                    ::png::DisposeOp::Previous => canvas = backup?,
                    ::png::DisposeOp::Background => {
                        for y in prev.y_offset as usize..(prev.y_offset + prev.height) as usize {
                            let start = y
                                .checked_mul(width)?
                                .checked_add(prev.x_offset as usize)?
                                .checked_mul(4)?;
                            canvas
                                .get_mut(start..start.checked_add(prev.width as usize * 4)?)?
                                .fill(0);
                        }
                    }
                }
            }
            let backup = (current.dispose_op == ::png::DisposeOp::Previous).then(|| canvas.clone());
            paint_apng(&mut canvas, width, &current, &info, &buffer)?;
            let mut frame = Frame {
                bytes: canvas.clone(),
                width: i32::try_from(width).ok()?,
                height: i32::try_from(height).ok()?,
                stride,
                alpha: true,
            };
            if orientation != 1 {
                let image = frame.into_pixbuf();
                image.set_option("orientation", &orientation.to_string());
                let image = image.apply_embedded_orientation().unwrap_or(image);
                frame = Frame {
                    bytes: image.read_pixel_bytes().as_ref().to_vec(),
                    width: image.width(),
                    height: image.height(),
                    stride: image.rowstride(),
                    alpha: image.has_alpha(),
                };
            }
            if !send_frame(send, frame) {
                return None;
            }
            previous = Some((current, backup));
            let denominator = if current.delay_den == 0 {
                100
            } else {
                current.delay_den
            };
            if !wait_frame(
                cancel,
                Duration::from_secs_f64(f64::from(current.delay_num) / f64::from(denominator)),
            ) {
                return None;
            }
        }
        plays = plays.saturating_add(1);
        if control.num_plays != 0 && plays >= control.num_plays {
            return Some(());
        }
    }
}

pub fn start(file: gio::File) -> Option<Playback> {
    let name = file.basename()?;
    let ext = name.extension()?.to_string_lossy().to_ascii_lowercase();
    if ext != "gif" && ext != "webp" && ext != "png" {
        return None;
    }
    let cancel = gio::Cancellable::new();
    let worker_cancel = cancel.clone();
    let (send, frames) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let Ok(input) = file.read(Some(&worker_cancel)) else {
            return;
        };
        if ext == "png" {
            let _ = play_apng(&file, input, &worker_cancel, &send);
            return;
        }
        let buffered = gio::BufferedInputStream::new(&input);
        if ext == "webp" {
            if buffered.fill(32, Some(&worker_cancel)).is_err()
                || !animated_webp(&buffered.peek_buffer())
            {
                return;
            }
        }
        let Ok(animation) =
            gdk_pixbuf::PixbufAnimation::from_stream(&buffered, Some(&worker_cancel))
        else {
            return;
        };
        if animation.is_static_image() {
            return;
        }
        let iter = animation.iter(Some(SystemTime::now()));
        loop {
            if worker_cancel.is_cancelled() {
                break;
            }
            let image = iter.pixbuf();
            let image = image.apply_embedded_orientation().unwrap_or(image);
            let frame = Frame {
                bytes: image.read_pixel_bytes().as_ref().to_vec(),
                width: image.width(),
                height: image.height(),
                stride: image.rowstride(),
                alpha: image.has_alpha(),
            };
            match send.try_send(frame) {
                Ok(()) | Err(TrySendError::Full(_)) => (),
                Err(TrySendError::Disconnected(_)) => break,
            }
            let Some(delay) = iter.delay_time() else {
                break;
            };
            let until = std::time::Instant::now() + delay.max(Duration::from_millis(20));
            while !worker_cancel.is_cancelled() && std::time::Instant::now() < until {
                std::thread::sleep(
                    until
                        .saturating_duration_since(std::time::Instant::now())
                        .min(Duration::from_millis(25)),
                );
            }
            if worker_cancel.is_cancelled() {
                break;
            }
            iter.advance(SystemTime::now());
        }
    });
    Some(Playback { cancel, frames })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifies_animated_webp_without_reading_static_images_twice() {
        let mut data = *b"RIFFxxxxWEBPVP8Xxxxx\x02";
        assert!(animated_webp(&data));
        data[20] = 0;
        assert!(!animated_webp(&data));
        assert!(!animated_webp(b"short"));
    }

    #[test]
    fn apng_composites_partial_frames_and_disposal_operations() {
        let path = std::env::temp_dir().join(format!("flick-apng-{}.png", std::process::id()));
        let mut bytes = Vec::new();
        {
            let mut encoder = ::png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(::png::ColorType::Rgba);
            encoder.set_depth(::png::BitDepth::Eight);
            encoder.set_animated(4, 1).unwrap();
            encoder.set_frame_delay(1, 100).unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[
                    255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
                ])
                .unwrap();
            writer.set_frame_dimension(1, 1).unwrap();
            writer.set_frame_position(1, 0).unwrap();
            writer.set_blend_op(::png::BlendOp::Over).unwrap();
            writer.set_dispose_op(::png::DisposeOp::Previous).unwrap();
            writer.write_image_data(&[0, 0, 255, 128]).unwrap();
            writer.set_frame_position(0, 1).unwrap();
            writer.set_blend_op(::png::BlendOp::Source).unwrap();
            writer.set_dispose_op(::png::DisposeOp::Background).unwrap();
            writer.write_image_data(&[0, 255, 0, 255]).unwrap();
            writer.set_frame_position(1, 1).unwrap();
            writer.set_dispose_op(::png::DisposeOp::None).unwrap();
            writer.write_image_data(&[0, 0, 255, 255]).unwrap();
            writer.finish().unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        let playback = start(gio::File::for_path(&path)).unwrap();
        let get = || {
            playback
                .frames
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .bytes
        };
        let first = get();
        let second = get();
        let third = get();
        let fourth = get();
        assert_eq!(&first[4..8], &[255, 0, 0, 255]);
        assert_eq!(&second[4..8], &[127, 0, 128, 255]);
        assert_eq!(&third[4..8], &[255, 0, 0, 255]);
        assert_eq!(&third[8..12], &[0, 255, 0, 255]);
        assert_eq!(&fourth[8..12], &[0, 0, 0, 0]);
        assert_eq!(&fourth[12..16], &[0, 0, 255, 255]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn apng_skips_separate_default_image_and_honors_finite_play_count() {
        let path =
            std::env::temp_dir().join(format!("flick-apng-default-{}.png", std::process::id()));
        let mut bytes = Vec::new();
        {
            let mut encoder = ::png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(::png::ColorType::Rgba);
            encoder.set_depth(::png::BitDepth::Eight);
            encoder.set_animated(1, 1).unwrap();
            encoder.set_sep_def_img(true).unwrap();
            encoder.set_frame_delay(1, 100).unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255, 0, 0, 255]).unwrap();
            writer.write_image_data(&[0, 0, 255, 128]).unwrap();
            writer.finish().unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        let playback = start(gio::File::for_path(&path)).unwrap();
        let frame = playback
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(&frame.bytes, &[0, 0, 255, 128]);
        assert!(matches!(
            playback.frames.recv_timeout(Duration::from_secs(1)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn apng_frames_apply_exif_orientation_before_display() {
        let path =
            std::env::temp_dir().join(format!("flick-apng-orientation-{}.png", std::process::id()));
        let mut bytes = Vec::new();
        {
            let mut encoder = ::png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(::png::ColorType::Rgba);
            encoder.set_depth(::png::BitDepth::Eight);
            encoder.set_animated(1, 1).unwrap();
            let mut writer = encoder.write_header().unwrap();
            let exif = [
                b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 1, 18, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0,
                0,
            ];
            writer.write_chunk(::png::chunk::eXIf, &exif).unwrap();
            writer
                .write_image_data(&[255, 0, 0, 255, 0, 0, 255, 255])
                .unwrap();
            writer.finish().unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        let playback = start(gio::File::for_path(&path)).unwrap();
        let frame = playback
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!((frame.width, frame.height), (1, 2));
        assert_eq!(&frame.bytes[..4], &[255, 0, 0, 255]);
        assert_eq!(
            &frame.bytes[frame.stride as usize..frame.stride as usize + 4],
            &[0, 0, 255, 255]
        );
        std::fs::remove_file(path).unwrap();
    }
}
