use super::*;
use crate::annotation::{Content, Cutout, Rect, Repair};

#[derive(Clone, Copy)]
pub(super) enum ExportFormat {
    Png,
    Jpeg,
}

fn compose(
    image: &gdk_pixbuf::Pixbuf,
    marks: &[Mark],
    opaque: bool,
) -> Result<cairo::ImageSurface, String> {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, image.width(), image.height())
        .map_err(|e| e.to_string())?;
    let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
    let source = surface_for(image)?;
    paint_layers(&cr, &source, marks.iter()).map_err(|e| e.to_string())?;
    if opaque {
        cr.set_operator(cairo::Operator::DestOver);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().map_err(|e| e.to_string())?;
    }
    Ok(surface)
}

/// Cairo's native premultiplied pixels can be handed directly to GDK. Avoid
/// encoding PNG on the worker and decoding it back on the GTK thread.
pub(super) struct ClipboardImage {
    width: i32,
    height: i32,
    stride: usize,
    bytes: glib::Bytes,
}

impl ClipboardImage {
    pub fn render(image: ImageSnapshot, marks: &[Mark]) -> Result<Self, String> {
        let surface = compose(&image.into_pixbuf(), marks, false)?;
        Self::from_surface(surface)
    }
    fn from_surface(surface: cairo::ImageSurface) -> Result<Self, String> {
        let (width, height, stride) =
            (surface.width(), surface.height(), surface.stride() as usize);
        let pixels = surface.take_data().map_err(|err| err.to_string())?;
        Ok(Self {
            width,
            height,
            stride,
            bytes: glib::Bytes::from_owned(pixels),
        })
    }
    /// Capture in image coordinates, before drawing selection handles or guides.
    pub fn region(source: &cairo::Surface, marks: &[Mark], r: Rect) -> Result<Self, String> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, r.w, r.h)
            .map_err(|e| e.to_string())?;
        {
            let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            cr.translate(-f64::from(r.x), -f64::from(r.y));
            paint_layers(&cr, source, marks.iter()).map_err(|e| e.to_string())?;
        }
        Self::from_surface(surface)
    }

    pub fn piece(source: &cairo::Surface, piece: &Cutout) -> Result<Self, String> {
        let t = piece.target;
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, t.w, t.h)
            .map_err(|e| e.to_string())?;
        {
            let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            cr.translate(-f64::from(t.x), -f64::from(t.y));
            paint_piece(&cr, source, piece).map_err(|e| e.to_string())?;
        }
        Self::from_surface(surface)
    }

    pub fn into_bytes(self) -> glib::Bytes {
        self.bytes
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn from_texture(texture: &gdk::Texture) -> Result<Self, String> {
        let (width, height) = (texture.width(), texture.height());
        let stride = cairo::Format::ARgb32
            .stride_for_width(width as u32)
            .map_err(|e| e.to_string())? as usize;
        let mut downloader = gdk::TextureDownloader::new(texture);
        downloader.set_format(Self::format());
        let (bytes, pitch) = downloader.download_bytes();
        // External clipboard providers may pad their scanlines.
        let bytes = if pitch == stride {
            bytes
        } else {
            let mut packed = Vec::with_capacity(stride * height as usize);
            for row in bytes.chunks(pitch).take(height as usize) {
                packed.extend_from_slice(&row[..stride]);
            }
            glib::Bytes::from_owned(packed)
        };
        Ok(Self {
            width,
            height,
            stride,
            bytes,
        })
    }

    pub fn format() -> gdk::MemoryFormat {
        if cfg!(target_endian = "little") {
            gdk::MemoryFormat::B8g8r8a8Premultiplied
        } else {
            gdk::MemoryFormat::A8r8g8b8Premultiplied
        }
    }
    pub fn texture(&self) -> gdk::MemoryTexture {
        gdk::MemoryTexture::new(
            self.width,
            self.height,
            Self::format(),
            &self.bytes,
            self.stride,
        )
    }
}

fn render_format(
    image: &gdk_pixbuf::Pixbuf,
    marks: &[Mark],
    format: ExportFormat,
) -> Result<Vec<u8>, String> {
    let surface = compose(image, marks, matches!(format, ExportFormat::Jpeg))?;
    let mut bytes = Vec::new();
    match format {
        ExportFormat::Png => surface
            .write_to_png(&mut bytes)
            .map_err(|e| e.to_string())?,
        ExportFormat::Jpeg => {
            let width = u16::try_from(image.width()).map_err(|_| "Image is too wide for JPEG")?;
            let height = u16::try_from(image.height()).map_err(|_| "Image is too tall for JPEG")?;
            let stride = surface.stride() as usize;
            let mut surface = surface;
            surface.flush();
            let pixels = surface.data().map_err(|e| e.to_string())?;
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let i = y * stride + x * 4;
                    let pixel = u32::from_ne_bytes(pixels[i..i + 4].try_into().unwrap());
                    rgb.extend_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8]);
                }
            }
            jpeg_encoder::Encoder::new(&mut bytes, 95)
                .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
fn render(image: &gdk_pixbuf::Pixbuf, marks: &[Mark]) -> Result<Vec<u8>, String> {
    render_format(image, marks, ExportFormat::Png)
}

#[derive(Clone)]
pub(super) struct ImageSnapshot {
    pub(super) bytes: glib::Bytes,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) stride: i32,
    pub(super) alpha: bool,
}

impl ImageSnapshot {
    pub(super) fn from_texture(texture: &gdk::Texture) -> Result<Self, String> {
        // Pixbuf needs straight RGBA even when the clipboard uses premultiplied BGRA.
        let mut pixels = gdk::TextureDownloader::new(texture);
        pixels.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = pixels.download_bytes();
        Ok(Self {
            bytes,
            width: texture.width(),
            height: texture.height(),
            stride: stride.try_into().map_err(|_| "Image is too wide")?,
            alpha: true,
        })
    }

    pub(super) fn capture(image: &gdk_pixbuf::Pixbuf) -> Self {
        Self {
            bytes: image.read_pixel_bytes(),
            width: image.width(),
            height: image.height(),
            stride: image.rowstride(),
            alpha: image.has_alpha(),
        }
    }

    pub(super) fn into_pixbuf(self) -> gdk_pixbuf::Pixbuf {
        gdk_pixbuf::Pixbuf::from_bytes(
            &self.bytes,
            gdk_pixbuf::Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.stride,
        )
    }
    pub(super) fn render(self, marks: &[Mark], format: ExportFormat) -> Result<Vec<u8>, String> {
        render_format(&self.into_pixbuf(), marks, format)
    }
}

pub(super) fn surface_for(image: &gdk_pixbuf::Pixbuf) -> Result<cairo::Surface, String> {
    // Convert the source once per editor, not once per stroke or cutout.
    let surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).map_err(|e| e.to_string())?;
    let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
    cr.set_source_pixbuf(image, 0., 0.);
    let pattern =
        cairo::SurfacePattern::try_from(cr.source()).map_err(|_| "Cannot prepare image")?;
    pattern.surface().map_err(|e| e.to_string())
}

fn clip(cr: &cairo::Context, r: Rect) {
    cr.rectangle(r.x as f64, r.y as f64, r.w as f64, r.h as f64);
    cr.clip();
}

pub(super) fn paint_layers<'a>(
    cr: &cairo::Context,
    source: &cairo::Surface,
    marks: impl Iterator<Item = &'a Mark> + Clone,
) -> Result<(), cairo::Error> {
    cr.set_source_surface(source, 0., 0.)?;
    cr.paint()?;
    // Original-only repairs belong below every piece, including swapped regions.
    let originals = marks.clone().filter_map(|m| match &m.geometry {
        Geometry::Cutout(c) if c.original() => Some(c),
        _ => None,
    });
    for piece in originals.clone() {
        paint_repair(cr, piece)?;
    }
    for piece in originals {
        paint_piece(cr, source, piece)?;
    }
    // Visible cuts mask earlier annotations, but never cover later edits.
    for m in marks {
        match &m.geometry {
            Geometry::Cutout(c) if c.original() => {}
            Geometry::Cutout(c) => {
                paint_repair(cr, c)?;
                paint_piece(cr, source, c)?;
            }
            _ => m.draw(cr)?,
        }
    }
    Ok(())
}

fn paint_repair(cr: &cairo::Context, piece: &Cutout) -> Result<(), cairo::Error> {
    let Some(fill) = piece.repair else {
        return Ok(());
    };
    let r = piece.source;
    cr.save()?;
    clip(cr, r);
    cr.set_operator(cairo::Operator::Source);
    match fill {
        Repair::Solid((r, g, b, a)) => cr.set_source_rgba(r, g, b, a),
        Repair::Gradient(a, b, vertical) => {
            let (x, y) = (r.x as f64, r.y as f64);
            let (u, v) = if vertical {
                (x, y + r.h as f64)
            } else {
                (x + r.w as f64, y)
            };
            let gradient = cairo::LinearGradient::new(x, y, u, v);
            gradient.add_color_stop_rgba(0., a.0, a.1, a.2, a.3);
            gradient.add_color_stop_rgba(1., b.0, b.1, b.2, b.3);
            cr.set_source(&gradient)?;
        }
    }
    cr.paint()?;
    cr.restore()?;
    Ok(())
}

fn paint_piece(
    cr: &cairo::Context,
    source: &cairo::Surface,
    piece: &Cutout,
) -> Result<(), cairo::Error> {
    if piece.hole() {
        return Ok(());
    }
    let (r, t) = (piece.source, piece.target);
    cr.save()?;
    clip(cr, t);
    cr.translate(t.x as f64, t.y as f64);
    cr.scale(t.w as f64 / r.w as f64, t.h as f64 / r.h as f64);
    if let Content::Frozen(bytes) = &piece.content {
        let pixels = cairo::ImageSurface::create_for_data(
            bytes.to_vec(),
            cairo::Format::ARgb32,
            r.w,
            r.h,
            r.w * 4,
        )?;
        cr.set_source_surface(&pixels, 0., 0.)?;
        cr.source().set_extend(cairo::Extend::Pad);
    } else {
        cr.set_source_surface(source, -(r.x as f64), -(r.y as f64))?;
    }
    cr.source().set_filter(if r.w == t.w && r.h == t.h {
        cairo::Filter::Nearest
    } else {
        cairo::Filter::Bilinear
    });
    cr.paint()?;
    cr.restore()
}

pub(super) fn new_copy(file: &gio::File, bytes: &[u8]) -> Result<gio::File, String> {
    let parent = file.parent().ok_or("Choose a destination with Save As.")?;
    let name = file.basename().unwrap_or_default();
    let stem = std::path::Path::new(&name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    for n in 1..=10000 {
        let target = parent.child(format!("{stem}-annotated-{n}.png"));
        match write_new(&target, bytes) {
            Ok(()) => return Ok(target),
            Err(e) if e.matches(gio::IOErrorEnum::Exists) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("No available copy name. Choose Save As.".into())
}

pub(crate) fn choose_png(
    window: &gtk::ApplicationWindow,
    original: Option<&gio::File>,
    cancel: Option<&gio::Cancellable>,
    done: impl FnOnce(Result<Option<gio::File>, String>) + 'static,
) {
    let dialog = gtk::FileDialog::new();
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("PNG image"));
    filter.add_suffix("png");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    dialog.set_filters(Some(&filters));
    dialog.set_default_filter(Some(&filter));
    if let Some(file) = original {
        if let Some(folder) = file.parent() {
            dialog.set_initial_folder(Some(&folder));
        }
        let name = file.basename().unwrap_or_default();
        let stem = name.file_stem().unwrap_or_default().to_string_lossy();
        dialog.set_initial_name(Some(&format!("{stem}-annotated.png")));
    } else {
        let name = glib::DateTime::now_local()
            .and_then(|now| now.format("Clipboard %Y-%m-%d %H.%M.%S.png"))
            .unwrap_or_else(|_| "Clipboard.png".into());
        dialog.set_initial_name(Some(&name));
    }
    let original = original.cloned();
    dialog.save(Some(window), cancel, move |result| {
        done(match result {
            Ok(target) => png_target(target, original.as_ref()).map(Some),
            Err(e)
                if e.matches(gtk::DialogError::Dismissed)
                    || e.matches(gtk::DialogError::Cancelled) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
        });
    });
}

fn png_target(mut target: gio::File, original: Option<&gio::File>) -> Result<gio::File, String> {
    let name = target.basename().unwrap_or_default();
    if let Some(ext) = name.extension() {
        if !ext.eq_ignore_ascii_case("png") {
            return Err("Use a .png extension for the copy.".into());
        }
    } else if let Some(parent) = target.parent() {
        target = parent.child(format!("{}.png", name.to_string_lossy()));
    }
    if original.is_some_and(|file| target.equal(file)) {
        return Err("Choose a separate PNG copy.".into());
    }
    Ok(target)
}

pub(crate) fn save_new_png(target: gio::File, bytes: &[u8]) -> Result<gio::File, String> {
    write_new(&target, bytes).map_err(|e| {
        if e.matches(gio::IOErrorEnum::Exists) {
            "A file with that name exists. Choose a new PNG name.".to_string()
        } else {
            e.to_string()
        }
    })?;
    Ok(target)
}

fn write_new(target: &gio::File, bytes: &[u8]) -> Result<(), glib::Error> {
    let stream = target.create(gio::FileCreateFlags::NONE, gio::Cancellable::NONE)?;
    let result = stream
        .write_all(bytes, gio::Cancellable::NONE)
        .and_then(|(_, err)| err.map_or(Ok(()), Err));
    let close = stream.close(gio::Cancellable::NONE);
    if let Err(e) = result.and(close) {
        drop(stream);
        let _ = target.delete(gio::Cancellable::NONE);
        return Err(e);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_pixels_keep_color_alpha_and_resolution_in_the_editor() {
        let texture = gdk::MemoryTexture::new(
            2,
            1,
            gdk::MemoryFormat::B8g8r8a8Premultiplied,
            &glib::Bytes::from_static(&[0, 0, 128, 128, 255, 0, 0, 255]),
            8,
        );
        let snapshot = ImageSnapshot::from_texture(texture.upcast_ref()).unwrap();
        let image = snapshot.into_pixbuf();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(
            &image.read_pixel_bytes()[..8],
            &[255, 0, 0, 128, 0, 0, 255, 255]
        );
    }

    #[test]
    fn clipboard_save_adds_png_and_never_replaces_an_existing_file() {
        let path = std::env::temp_dir().join(format!("flick-paste-{}", glib::uuid_string_random()));
        let file = png_target(gio::File::for_path(&path), None).unwrap();
        assert_eq!(file.path().unwrap(), path.with_extension("png"));
        assert!(png_target(gio::File::for_path(path.with_extension("jpg")), None).is_err());
        assert!(png_target(file.clone(), Some(&file)).is_err());
        save_new_png(file.clone(), b"first").unwrap();
        assert!(save_new_png(file.clone(), b"second").is_err());
        assert_eq!(std::fs::read(file.path().unwrap()).unwrap(), b"first");
        file.delete(gio::Cancellable::NONE).unwrap();
    }

    #[test]
    fn clipboard_and_png_agree_when_swapping_and_duplicating_controls() {
        use crate::annotation::Cutout;
        let mut pixels = vec![0u8; 64 * 48 * 4];
        let a = Rect {
            x: 4,
            y: 4,
            w: 10,
            h: 10,
        };
        let b = Rect { x: 24, ..a };
        for (r, color) in [(a, [255, 0, 0, 255]), (b, [0, 255, 0, 255])] {
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    let i = ((y * 64 + x) * 4) as usize;
                    pixels[i..i + 4].copy_from_slice(&color);
                }
            }
        }
        let image = ImageSnapshot {
            bytes: glib::Bytes::from_owned(pixels),
            width: 64,
            height: 48,
            stride: 256,
            alpha: true,
        };
        let style = Style {
            color: (0., 0., 1., 1.),
            width: 3.,
            text_size: 12.,
            ..Style::default()
        };
        let piece = |source, target, repair| Mark {
            style: style.clone(),
            geometry: Geometry::Cutout(Cutout {
                content: Content::Original,
                source,
                target,
                repair,
            }),
        };
        let clear = Some(Repair::Solid((0., 0., 0., 0.)));
        let marks = [
            piece(a, b, clear),
            piece(b, a, clear),
            piece(
                a,
                Rect {
                    x: 40,
                    y: 2,
                    w: 20,
                    h: 20,
                },
                None,
            ),
            Mark {
                style,
                geometry: Geometry::Arrow(vec![
                    Point { x: 4., y: 30. },
                    Point { x: 30., y: 40. },
                    Point { x: 50., y: 30. },
                ]),
            },
        ];
        let clipboard = ClipboardImage::render(image.clone(), &marks).unwrap();
        let bytes = image.clone().render(&marks, ExportFormat::Png).unwrap();
        let mut png =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(
            (clipboard.width, clipboard.height, clipboard.stride),
            (64, 48, 256)
        );
        assert_eq!(&*png.data().unwrap(), clipboard.bytes.as_ref());
        let pixel = |x: usize, y: usize| {
            let i = y * clipboard.stride + x * 4;
            u32::from_ne_bytes(clipboard.bytes[i..i + 4].try_into().unwrap())
        };
        assert_eq!(pixel(9, 9), 0xff00ff00);
        assert_eq!(pixel(29, 9), 0xffff0000);
        assert_eq!(pixel(49, 9), 0xffff0000);
        assert_eq!(pixel(30, 40), 0xff0000ff);
        let moved = ClipboardImage::render(image, &marks[..1]).unwrap();
        assert_eq!(&moved.bytes[9 * 256 + 36..9 * 256 + 40], &[0; 4]);
    }

    #[test]
    fn translucent_and_borderless_shapes_match_clipboard_and_png_pixels() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 80, 40).unwrap();
        image.fill(0);
        let mut style = Style {
            color: (1., 0., 0., 1.),
            ..Style::default()
        };
        style.set_custom_color((0., 0., 1., 1.));
        style.set_opacity(0.5);
        let rect = Mark {
            geometry: Geometry::Rectangle(Point { x: 6., y: 6. }, Point { x: 34., y: 34. }),
            style: style.clone(),
        };
        style.set_outline(false);
        let ellipse = Mark {
            geometry: Geometry::Ellipse(Point { x: 46., y: 6. }, Point { x: 74., y: 34. }),
            style,
        };
        let marks = [rect, ellipse];
        let clipboard = ClipboardImage::render(ImageSnapshot::capture(&image), &marks).unwrap();
        let png = render(&image, &marks).unwrap();
        let mut decoded = cairo::ImageSurface::create_from_png(&mut png.as_slice()).unwrap();
        assert_eq!(&*decoded.data().unwrap(), clipboard.bytes.as_ref());
        let pixel = |x: usize, y: usize| {
            let i = y * clipboard.stride + x * 4;
            u32::from_ne_bytes(clipboard.bytes[i..i + 4].try_into().unwrap())
        };
        assert_eq!(pixel(6, 20), 0xffff0000);
        assert_eq!(pixel(20, 20), 0x80000080);
        assert_eq!(pixel(60, 20), 0x80000080);
        assert_eq!(pixel(45, 20), 0);
        assert_eq!(pixel(46, 6), 0);
    }

    #[test]
    fn numbered_copies_preserve_the_source_and_existing_names() {
        let folder =
            std::env::temp_dir().join(format!("flick-copies-{}", glib::uuid_string_random()));
        std::fs::create_dir(&folder).unwrap();
        let file = gio::File::for_path(folder.join("window.v1.jpg"));
        write_new(&file, b"original").unwrap();
        let a = new_copy(&file, b"first").unwrap();
        assert!(write_new(&a, b"conflict")
            .unwrap_err()
            .matches(gio::IOErrorEnum::Exists));
        let b = new_copy(&file, b"second").unwrap();
        assert_eq!(b.path().unwrap(), folder.join("window.v1-annotated-2.png"));
        assert_eq!(std::fs::read(file.path().unwrap()).unwrap(), b"original");
        assert_eq!(std::fs::read(a.path().unwrap()).unwrap(), b"first");
        for f in [file, a, b] {
            f.delete(gio::Cancellable::NONE).unwrap();
        }
        std::fs::remove_dir(folder).unwrap();
    }

    #[test]
    fn background_snapshot_renders_the_same_pixels_and_alpha() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 64, 48).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 40.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 4.0,
                text_size: 12.0,
                ..Style::default()
            },
        };
        let expected = render(&image, std::slice::from_ref(&mark)).unwrap();
        let snapshot = ImageSnapshot::capture(&image);
        let output =
            std::thread::spawn(move || snapshot.render(&[mark], ExportFormat::Png).unwrap())
                .join()
                .unwrap();
        assert_eq!(output, expected);
    }

    #[test]
    fn jpeg_export_is_decodable_and_keeps_dimensions_and_marks() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 32, 24).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 26.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 6.0,
                text_size: 12.0,
                ..Style::default()
            },
        };
        let jpeg = render_format(&image, &[mark], ExportFormat::Jpeg).unwrap();
        let mut convert = Command::new(if cfg!(windows) { "magick" } else { "convert" })
            .args(["jpeg:-", "-depth", "8", "rgb:-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        convert.stdin.take().unwrap().write_all(&jpeg).unwrap();
        let result = convert.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let rgb = result.stdout;
        assert_eq!(rgb.len(), 32 * 24 * 3);
        assert!(rgb[0] > 240 && rgb[1] > 240 && rgb[2] > 240);
        let index = (12 * 32 + 15) * 3;
        assert!(rgb[index] > 200 && rgb[index + 1] < 80 && rgb[index + 2] < 80);
    }

    #[test]
    fn png_export_preserves_size_transparency_and_marks() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 32, 24).unwrap();
        image.fill(0);
        let mark = Mark {
            geometry: Geometry::Line(Point { x: 5.0, y: 12.0 }, Point { x: 25.0, y: 12.0 }),
            style: Style {
                color: (1.0, 0.0, 0.0, 1.0),
                width: 4.0,
                text_size: 12.0,
                ..Style::default()
            },
        };
        let bytes = render(&image, &[mark]).unwrap();
        let mut result =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        assert_eq!((result.width(), result.height()), (32, 24));
        result.flush();
        let stride = result.stride() as usize;
        let data = result.data().unwrap();
        assert_eq!(data[3], 0);
        assert!(data[12 * stride + 15 * 4 + 3] > 200);
    }
}
