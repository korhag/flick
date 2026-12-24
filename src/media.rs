//! Asynchronous image reads and bounded in-memory caches.
use gtk::{gdk, gdk_pixbuf, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::Arc,
};

const DISPLAY_BYTES: usize = 192 * 1024 * 1024;
const THUMB_BYTES: usize = 24 * 1024 * 1024;

#[derive(Default)]
struct Cache {
    entries: VecDeque<(String, gdk_pixbuf::Pixbuf, usize)>,
    bytes: usize,
}
impl Cache {
    fn contains(&self, uri: &str) -> bool {
        self.entries.iter().any(|(key, _, _)| key == uri)
    }
    fn is_animated_png(&self, uri: &str) -> bool {
        self.entries
            .iter()
            .find(|(key, _, _)| key == uri)
            .is_some_and(|(_, image, _)| image.option("flick-animated-png").as_deref() == Some("1"))
    }
    fn get(&mut self, uri: &str) -> Option<gdk_pixbuf::Pixbuf> {
        let index = self.entries.iter().position(|(key, _, _)| key == uri)?;
        let entry = self.entries.remove(index)?;
        let image = entry.1.clone();
        self.entries.push_back(entry);
        Some(image)
    }
    fn remove(&mut self, uri: &str) {
        if let Some(index) = self.entries.iter().position(|(key, _, _)| key == uri) {
            if let Some((_, _, size)) = self.entries.remove(index) {
                self.bytes -= size;
            }
        }
    }
    fn insert(&mut self, uri: String, image: &gdk_pixbuf::Pixbuf, limit: usize) {
        self.remove(&uri);
        let size = (image.rowstride() as usize).saturating_mul(image.height() as usize);
        if size > limit {
            return;
        }
        while self.bytes.saturating_add(size) > limit {
            let Some((_, _, old)) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old;
        }
        self.bytes += size;
        self.entries.push_back((uri, image.clone(), size));
    }
}

type ThumbnailCallback = Box<dyn FnOnce(Result<gdk::Texture, glib::Error>)>;
struct ThumbnailJob {
    file: gio::File,
    cancel: gio::Cancellable,
    callback: ThumbnailCallback,
    display: bool,
    video: bool,
}

#[derive(Default)]
pub struct Loader {
    display: RefCell<Cache>,
    thumbnail: RefCell<Cache>,
    queue: RefCell<VecDeque<ThumbnailJob>>,
    thumbnail_busy: Cell<bool>,
    active_preload: RefCell<Option<gio::Cancellable>>,
    revisions: RefCell<HashMap<String, String>>,
    disk: Arc<crate::disk_cache::DiskCache>,
}
impl Loader {
    pub fn has_cached_display(&self, uri: &str) -> bool {
        self.display.borrow().contains(uri)
    }
    pub fn is_animated_png(&self, uri: &str) -> bool {
        self.display.borrow().is_animated_png(uri)
    }
    #[cfg(test)]
    pub fn seed_display_for_test(&self, file: &gio::File) {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 1, 1).unwrap();
        self.display
            .borrow_mut()
            .insert(file.uri().to_string(), &image, DISPLAY_BYTES);
    }
    pub fn cached_display(&self, uri: &str) -> Option<gdk::Texture> {
        self.display
            .borrow_mut()
            .get(uri)
            .map(|image| gdk::Texture::for_pixbuf(&image))
    }
    pub fn cached_thumbnail(&self, uri: &str) -> Option<gdk::Texture> {
        self.thumbnail
            .borrow_mut()
            .get(uri)
            .map(|image| gdk::Texture::for_pixbuf(&image))
    }
    pub fn observe_metadata(&self, file: &gio::File, info: &gio::FileInfo) {
        let revision = info
            .etag()
            .map(|value| format!("etag:{value}"))
            .or_else(|| {
                if !info.has_attribute("time::modified") || !info.has_attribute("standard::size") {
                    return None;
                }
                Some(format!(
                    "mtime:{}:{}:{}",
                    info.attribute_uint64("time::modified"),
                    info.attribute_uint32("time::modified-usec"),
                    info.size()
                ))
            });
        let Some(revision) = revision else {
            return;
        };
        let uri = file.uri().to_string();
        let old = self
            .revisions
            .borrow_mut()
            .insert(uri.clone(), revision.clone());
        if old.is_some_and(|old| old != revision) {
            self.invalidate(&uri);
        }
    }
    pub fn forget_revision(&self, uri: &str) {
        self.revisions.borrow_mut().remove(uri);
        self.invalidate(uri);
    }
    pub fn invalidate(&self, uri: &str) {
        self.display.borrow_mut().remove(uri);
        self.thumbnail.borrow_mut().remove(uri);
    }
    pub fn read_display(
        self: &Rc<Self>,
        file: gio::File,
        cancel: gio::Cancellable,
        callback: impl FnOnce(Result<gdk::Texture, glib::Error>) + 'static,
    ) {
        let uri = file.uri().to_string();
        let revision = self.revisions.borrow().get(&uri).cloned();
        let loader = self.clone();
        let check = cancel.clone();
        let retry_file = file.clone();
        decode(file, 4096, cancel, move |result| {
            if check.is_cancelled() {
                return;
            }
            if loader.revisions.borrow().get(&uri) != revision.as_ref() {
                loader.read_display(retry_file, check, callback);
                return;
            }
            callback(result.map(|image| {
                loader
                    .display
                    .borrow_mut()
                    .insert(uri, &image, DISPLAY_BYTES);
                gdk::Texture::for_pixbuf(&image)
            }));
        });
    }
    pub fn read_thumbnail(
        self: &Rc<Self>,
        file: gio::File,
        cancel: gio::Cancellable,
        callback: impl FnOnce(Result<gdk::Texture, glib::Error>) + 'static,
    ) {
        if let Some(preload) = self.active_preload.borrow().as_ref() {
            preload.cancel();
        }
        self.queue.borrow_mut().push_front(ThumbnailJob {
            file,
            cancel,
            callback: Box::new(callback),
            display: false,
            video: false,
        });
        self.pump_thumbnails();
    }
    pub fn read_video_thumbnail(
        self: &Rc<Self>,
        file: gio::File,
        cancel: gio::Cancellable,
        callback: impl FnOnce(Result<gdk::Texture, glib::Error>) + 'static,
    ) {
        if let Some(preload) = self.active_preload.borrow().as_ref() {
            preload.cancel();
        }
        self.queue.borrow_mut().push_front(ThumbnailJob {
            file,
            cancel,
            callback: Box::new(callback),
            display: false,
            video: true,
        });
        self.pump_thumbnails();
    }
    pub fn preload_display(
        self: &Rc<Self>,
        file: gio::File,
        cancel: gio::Cancellable,
        finished: impl FnOnce() + 'static,
    ) {
        if self.cached_display(&file.uri()).is_some() {
            finished();
            return;
        }
        self.queue.borrow_mut().push_back(ThumbnailJob {
            file,
            cancel,
            callback: Box::new(move |_| finished()),
            display: true,
            video: false,
        });
        self.pump_thumbnails();
    }
    fn pump_thumbnails(self: &Rc<Self>) {
        if self.thumbnail_busy.get() {
            return;
        }
        let job = loop {
            let Some(job) = self.queue.borrow_mut().pop_front() else {
                return;
            };
            if !job.cancel.is_cancelled() {
                break job;
            }
        };
        self.thumbnail_busy.set(true);
        if job.display {
            *self.active_preload.borrow_mut() = Some(job.cancel.clone());
        }
        let uri = job.file.uri().to_string();
        let revision = self.revisions.borrow().get(&uri).cloned();
        let key = if job.display {
            None
        } else {
            revision
                .as_ref()
                .map(|revision| crate::disk_cache::DiskCache::key(&uri, revision))
        };
        if let Some(key) = key {
            let loader = self.clone();
            let disk = self.disk.clone();
            let lookup_key = key.clone();
            glib::MainContext::default().spawn_local(async move {
                let result = gio::spawn_blocking(move || disk.read(&lookup_key))
                    .await
                    .ok()
                    .flatten();
                if job.cancel.is_cancelled() {
                    loader.complete_job(job.display);
                    return;
                }
                if let Some(image) = result {
                    loader.finish_job(job, revision, Some(key), true, Ok(image.into_pixbuf()));
                } else {
                    loader.decode_job(job, revision, Some(key));
                }
            });
        } else {
            self.clone().decode_job(job, revision, None);
        }
    }
    fn decode_job(
        self: Rc<Self>,
        job: ThumbnailJob,
        revision: Option<String>,
        key: Option<String>,
    ) {
        let file = job.file.clone();
        let cancel = job.cancel.clone();
        let video = job.video;
        let display = job.display;
        let loader = self.clone();
        let finish = move |result| loader.finish_job(job, revision, key, false, result);
        if video {
            decode_video(file, cancel, finish);
        } else {
            decode(file, if display { 4096 } else { 256 }, cancel, finish);
        }
    }
    fn finish_job(
        self: Rc<Self>,
        job: ThumbnailJob,
        revision: Option<String>,
        key: Option<String>,
        from_disk: bool,
        result: Result<gdk_pixbuf::Pixbuf, glib::Error>,
    ) {
        let display = job.display;
        if job.cancel.is_cancelled() {
            self.complete_job(display);
            return;
        }
        let uri = job.file.uri().to_string();
        if self.revisions.borrow().get(&uri) != revision.as_ref() {
            self.queue.borrow_mut().push_front(job);
            self.complete_job(display);
            return;
        }
        let mut pending_write = None;
        match result {
            Ok(image) => {
                if display {
                    self.display.borrow_mut().insert(uri, &image, DISPLAY_BYTES);
                } else {
                    self.thumbnail.borrow_mut().insert(uri, &image, THUMB_BYTES);
                    if !from_disk {
                        if let (Some(key), Some(raw)) =
                            (key, crate::disk_cache::Thumbnail::from_pixbuf(&image))
                        {
                            pending_write = Some((key, raw));
                        }
                    }
                }
                (job.callback)(Ok(gdk::Texture::for_pixbuf(&image)));
            }
            Err(error) => (job.callback)(Err(error)),
        }
        if let Some((key, image)) = pending_write {
            let loader = self.clone();
            let disk = self.disk.clone();
            glib::MainContext::default().spawn_local(async move {
                let _ = gio::spawn_blocking(move || disk.write(&key, &image)).await;
                loader.complete_job(display);
            });
        } else {
            self.complete_job(display);
        }
    }
    fn complete_job(self: &Rc<Self>, display: bool) {
        if display {
            self.active_preload.borrow_mut().take();
        }
        self.thumbnail_busy.set(false);
        self.pump_thumbnails();
    }
}

#[derive(Debug)]
struct DecodedPixels {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: i32,
    alpha: bool,
    animated_png: bool,
}

impl DecodedPixels {
    fn into_pixbuf(self) -> gdk_pixbuf::Pixbuf {
        let image = gdk_pixbuf::Pixbuf::from_bytes(
            &self.bytes,
            gdk_pixbuf::Colorspace::Rgb,
            self.alpha,
            8,
            self.width,
            self.height,
            self.stride,
        );
        if self.animated_png {
            image.set_option("flick-animated-png", "1");
        }
        image
    }
}

// GdkPixbuf's from_stream_at_scale also *enlarges* small images to the
// requested bounding box. Decode on a worker and request a size only when
// the source is larger, keeping tiny images small and reads cancellable.
fn decode_pixels(
    file: gio::File,
    max_size: i32,
    cancel: gio::Cancellable,
) -> Result<DecodedPixels, glib::Error> {
    let original = decode_pixels_regular(file.clone(), max_size, cancel.clone());
    if original.is_ok() || cancel.is_cancelled() {
        return original;
    }
    let is_png = file.basename().is_some_and(|name| {
        name.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    });
    if !is_png {
        return original;
    }
    let Ok((bytes, _)) = file.load_contents(Some(&cancel)) else {
        return original;
    };
    let Ok(Some(frame)) = crate::png::first_frame(&bytes) else {
        return original;
    };
    if cancel.is_cancelled() {
        return Err(glib::Error::new(
            gio::IOErrorEnum::Cancelled,
            "Image loading cancelled",
        ));
    }
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.connect_size_prepared(move |loader, width, height| {
        let max = width.max(height);
        if max > max_size {
            loader.set_size(
                ((width as i64 * max_size as i64) / max as i64).max(1) as i32,
                ((height as i64 * max_size as i64) / max as i64).max(1) as i32,
            );
        }
    });
    loader.write(&frame)?;
    loader.close()?;
    let image = loader.pixbuf().ok_or_else(|| {
        glib::Error::new(
            gio::IOErrorEnum::InvalidData,
            "Image decoder returned no image",
        )
    })?;
    let image = crate::png::oriented(image, &frame);
    Ok(DecodedPixels {
        bytes: image.read_pixel_bytes(),
        width: image.width(),
        height: image.height(),
        stride: image.rowstride(),
        alpha: image.has_alpha(),
        animated_png: true,
    })
}

fn decode_pixels_regular(
    file: gio::File,
    max_size: i32,
    cancel: gio::Cancellable,
) -> Result<DecodedPixels, glib::Error> {
    let stream = file.read(Some(&cancel))?;
    let loader = gdk_pixbuf::PixbufLoader::new();
    loader.connect_size_prepared(move |loader, width, height| {
        let max = width.max(height);
        if max > max_size {
            let width = ((width as i64 * max_size as i64) / max as i64).max(1) as i32;
            let height = ((height as i64 * max_size as i64) / max as i64).max(1) as i32;
            loader.set_size(width, height);
        }
    });
    let result = (|| {
        let mut orientation = crate::png::OrientationProbe::default();
        loop {
            let chunk = stream.read_bytes(64 * 1024, Some(&cancel))?;
            if chunk.is_empty() {
                break;
            }
            orientation.push(&chunk);
            loader.write(&chunk)?;
        }
        if cancel.is_cancelled() {
            return Err(glib::Error::new(
                gio::IOErrorEnum::Cancelled,
                "Image loading cancelled",
            ));
        }
        loader.close()?;
        let animated_png = file.basename().is_some_and(|name| {
            name.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        }) && loader
            .animation()
            .is_some_and(|animation| !animation.is_static_image());
        let image = loader.pixbuf().ok_or_else(|| {
            glib::Error::new(
                gio::IOErrorEnum::InvalidData,
                "Image decoder returned no image",
            )
        })?;
        let image = orientation.apply(image);
        Ok(DecodedPixels {
            bytes: image.read_pixel_bytes(),
            width: image.width(),
            height: image.height(),
            stride: image.rowstride(),
            alpha: image.has_alpha(),
            animated_png,
        })
    })();
    if result.is_err() {
        let _ = loader.close();
    }
    let _ = stream.close(Some(&cancel));
    result
}

fn decode(
    file: gio::File,
    max_size: i32,
    cancel: gio::Cancellable,
    callback: impl FnOnce(Result<gdk_pixbuf::Pixbuf, glib::Error>) + 'static,
) {
    glib::MainContext::default().spawn_local(async move {
        let result = match gio::spawn_blocking(move || decode_pixels(file, max_size, cancel)).await
        {
            Ok(result) => result.map(DecodedPixels::into_pixbuf),
            Err(_) => Err(glib::Error::new(
                gio::IOErrorEnum::Failed,
                "Image decoder worker failed",
            )),
        };
        callback(result);
    });
}

fn decode_video(
    file: gio::File,
    cancel: gio::Cancellable,
    callback: impl FnOnce(Result<gdk_pixbuf::Pixbuf, glib::Error>) + 'static,
) {
    use std::ffi::OsStr;
    let location = format!("location={}", file.uri());
    let args = [
        "gst-launch-1.0",
        "-q",
        "giosrc",
        &location,
        "!",
        "decodebin",
        "!",
        "videoconvert",
        "!",
        "videoscale",
        "add-borders=true",
        "!",
        "video/x-raw,width=256,height=144,pixel-aspect-ratio=1/1",
        "!",
        "pngenc",
        "snapshot=true",
        "!",
        "fdsink",
        "fd=1",
    ];
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let process = match gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    ) {
        Ok(process) => process,
        Err(error) => {
            callback(Err(error));
            return;
        }
    };
    let done = Rc::new(Cell::new(false));
    let timer_process = process.clone();
    let timer_done = done.clone();
    glib::timeout_add_seconds_local_once(8, move || {
        if !timer_done.get() {
            timer_process.force_exit();
        }
    });
    let completion_process = process.clone();
    let callback_cancel = cancel.clone();
    process.communicate_async(None::<&glib::Bytes>, Some(&cancel), move |result| {
        done.set(true);
        let output = match result {
            Ok((Some(output), _)) if completion_process.is_successful() => output,
            Ok((_, stderr)) => {
                let message = stderr
                    .map(|s| String::from_utf8_lossy(&s).into_owned())
                    .unwrap_or_else(|| "Video thumbnail failed".into());
                callback(Err(glib::Error::new(gio::IOErrorEnum::Failed, &message)));
                return;
            }
            Err(error) => {
                completion_process.force_exit();
                callback(Err(error));
                return;
            }
        };
        let stream = gio::MemoryInputStream::from_bytes(&output);
        gdk_pixbuf::Pixbuf::from_stream_async(&stream, Some(&callback_cancel), callback);
    });
}

pub type TileTasks = Rc<RefCell<HashMap<usize, gio::Cancellable>>>;

pub fn bind_thumbnail(
    item: &gtk::ListItem,
    state: &Rc<RefCell<crate::State>>,
    tasks: &TileTasks,
    visible: bool,
) {
    let id = item.as_ptr() as usize;
    if let Some(cancel) = tasks.borrow_mut().remove(&id) {
        cancel.cancel();
    }
    let (Some(child), Some(value)) = (item.child(), item.item()) else {
        return;
    };
    let (Ok(picture), Ok(value)) = (
        child.downcast::<gtk::Picture>(),
        value.downcast::<gtk::StringObject>(),
    ) else {
        return;
    };
    let uri = value.string().to_string();
    let (loader, pending) = {
        let state = state.borrow();
        (
            state.loader.clone(),
            state.pending.get(&uri).and_then(|edit| edit.texture()),
        )
    };
    if let Some(texture) = pending.or_else(|| loader.cached_thumbnail(&uri)) {
        picture.set_paintable(Some(&texture));
        return;
    }
    picture.set_paintable(None::<&gdk::Paintable>);
    if !visible {
        return;
    }
    let cancel = gio::Cancellable::new();
    tasks.borrow_mut().insert(id, cancel.clone());
    let weak_item = item.downgrade();
    let state = state.clone();
    let captured_uri = uri.clone();
    loader.read_thumbnail(gio::File::for_uri(&uri), cancel, move |result| {
        let Some(item) = weak_item.upgrade() else {
            return;
        };
        let Some(value) = item.item().and_downcast::<gtk::StringObject>() else {
            return;
        };
        if value.string() != captured_uri {
            return;
        }
        let Some(picture) = item.child().and_downcast::<gtk::Picture>() else {
            return;
        };
        if state.borrow().pending.contains_key(&captured_uri) {
            return;
        }
        match result {
            Ok(texture) => picture.set_paintable(Some(&texture)),
            Err(_) => {
                let theme =
                    gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&picture));
                let icon = theme.lookup_icon(
                    "image-missing-symbolic",
                    &[],
                    24,
                    1,
                    gtk::TextDirection::None,
                    gtk::IconLookupFlags::empty(),
                );
                picture.set_paintable(Some(&icon));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // Run the Windows test executable with just the installed Flick bin directory
    // on PATH to check the deployed DLLs and loader cache without MSYS2.
    #[cfg(windows)]
    #[test]
    fn windows_runtime_decodes_jpeg_png_and_webp() {
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 90)
            .encode(&[255, 0, 0], 1, 1, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        let png = include_bytes!("../assets/icons/hicolor/256x256/apps/io.github.flick.Viewer.png");
        // A 2x2 red lossless WebP test image.
        let webp =
            b"RIFF\x1c\0\0\0WEBPVP8L\x0f\0\0\0/\x01@\0\0\x07\x10\xf5\x8f\xfe\x07\x22\xa2\xff\x01\0";
        for (ext, data, size) in [
            ("jpg", jpeg.as_slice(), 1),
            ("png", png.as_slice(), 256),
            ("webp", webp.as_slice(), 2),
        ] {
            let path =
                std::env::temp_dir().join(format!("flick-runtime-{}.{ext}", std::process::id()));
            std::fs::write(&path, data).unwrap();
            let result = decode_pixels(gio::File::for_path(&path), 4096, gio::Cancellable::new());
            std::fs::remove_file(path).unwrap();
            let image = result.unwrap_or_else(|error| panic!("Cannot load {ext}: {error}"));
            assert_eq!((image.width, image.height), (size, size), "{ext}");
        }
    }

    #[test]
    fn animated_png_marker_follows_display_cache_invalidation() {
        let loader = Loader::default();
        let uri = "file:///tmp/flick-animated.png";
        let image = DecodedPixels {
            bytes: glib::Bytes::from_owned(vec![255, 0, 0, 255]),
            width: 1,
            height: 1,
            stride: 4,
            alpha: true,
            animated_png: true,
        }
        .into_pixbuf();
        loader
            .display
            .borrow_mut()
            .insert(uri.into(), &image, DISPLAY_BYTES);
        assert!(loader.is_animated_png(uri));
        loader.invalidate(uri);
        assert!(!loader.is_animated_png(uri));
    }
    #[test]
    fn background_read_started_before_metadata_retries_when_revision_arrives() {
        let _lock = crate::TEST_MAIN_CONTEXT_LOCK.lock().unwrap();
        let context = glib::MainContext::default();
        let _guard = context.acquire().expect("main context available");
        for display in [false, true] {
            let loader = Rc::new(Loader::default());
            let file = gio::File::for_path("/tmp/flick-revision-race.png");
            let uri = file.uri().to_string();
            let cancel = gio::Cancellable::new();
            let called = Rc::new(Cell::new(false));
            let callback_called = called.clone();
            let job = ThumbnailJob {
                file: file.clone(),
                cancel: cancel.clone(),
                callback: Box::new(move |_| callback_called.set(true)),
                display,
                video: false,
            };
            let info = gio::FileInfo::new();
            info.set_attribute_string("etag::value", "new-revision");
            loader.observe_metadata(&file, &info);
            loader.thumbnail_busy.set(true);
            let stale =
                gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 1, 1).unwrap();
            loader.clone().finish_job(job, None, None, false, Ok(stale));
            assert!(!called.get(), "stale pixels were delivered");
            assert!(!loader.has_cached_display(&uri), "stale pixels were cached");
            assert!(loader.thumbnail_busy.get(), "the request was not retried");
            cancel.cancel();
        }
    }
    #[test]
    fn display_decode_keeps_small_images_small_and_honors_cancellation() {
        let path =
            std::env::temp_dir().join(format!("flick-small-decode-{}.png", std::process::id()));
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 120, 80).unwrap();
        image.fill(0xff000080);
        std::fs::write(&path, image.save_to_bufferv("png", &[]).unwrap()).unwrap();
        let file = gio::File::for_path(&path);
        let image = decode_pixels(file.clone(), 4096, gio::Cancellable::new())
            .unwrap()
            .into_pixbuf();
        assert_eq!((image.width(), image.height()), (120, 80));
        assert!(image.has_alpha());
        assert_eq!(&image.read_pixel_bytes()[..4], &[255, 0, 0, 128]);
        let large =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, 5000, 100).unwrap();
        large.fill(0x00ff00ff);
        std::fs::write(&path, large.save_to_bufferv("png", &[]).unwrap()).unwrap();
        let scaled = decode_pixels(file.clone(), 4096, gio::Cancellable::new())
            .unwrap()
            .into_pixbuf();
        assert_eq!((scaled.width(), scaled.height()), (4096, 81));
        let cancel = gio::Cancellable::new();
        cancel.cancel();
        assert!(decode_pixels(file, 4096, cancel)
            .unwrap_err()
            .matches(gio::IOErrorEnum::Cancelled));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn changed_listing_metadata_invalidates_both_caches() {
        let loader = Loader::default();
        let file = gio::File::for_path("/tmp/flick-metadata-test.png");
        let uri = file.uri().to_string();
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 4, 4).unwrap();
        let info = gio::FileInfo::new();
        info.set_attribute_string("etag::value", "revision-one");
        loader.observe_metadata(&file, &info);
        loader
            .display
            .borrow_mut()
            .insert(uri.clone(), &image, DISPLAY_BYTES);
        loader
            .thumbnail
            .borrow_mut()
            .insert(uri.clone(), &image, THUMB_BYTES);
        loader.observe_metadata(&file, &info);
        assert!(loader.display.borrow_mut().get(&uri).is_some());
        info.set_attribute_string("etag::value", "revision-two");
        loader.observe_metadata(&file, &info);
        assert!(loader.display.borrow_mut().get(&uri).is_none());
        assert!(loader.thumbnail.borrow_mut().get(&uri).is_none());
    }

    #[test]
    fn cache_evicts_least_recently_used_images_and_invalidates() {
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 4, 4).unwrap();
        let size = image.rowstride() as usize * image.height() as usize;
        let mut cache = Cache::default();
        cache.insert("a".into(), &image, size * 2);
        cache.insert("b".into(), &image, size * 2);
        assert!(cache.get("a").is_some());
        cache.insert("c".into(), &image, size * 2);
        assert!(cache.get("b").is_none());
        assert!(cache.get("a").is_some());
        cache.remove("a");
        assert!(cache.get("a").is_none());
        assert_eq!(cache.bytes, size);
    }
}
