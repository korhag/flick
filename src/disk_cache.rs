//! Bounded, private thumbnail storage. Files are keyed by URI and source revision.
use gtk::{gdk_pixbuf, glib};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::SystemTime,
};

fn private_record(info: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        info.permissions().mode() & 0o077 == 0
    }
    #[cfg(windows)]
    {
        let _ = info;
        true
    }
}

const MAGIC: &[u8; 8] = b"FLICKT01";
const HEADER: usize = 12;
const MAX_DIMENSION: usize = 256;
const MAX_RECORD: usize = HEADER + MAX_DIMENSION * MAX_DIMENSION * 4;
const CACHE_LIMIT: u64 = 128 * 1024 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct Thumbnail {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
}
impl Thumbnail {
    pub fn from_pixbuf(image: &gdk_pixbuf::Pixbuf) -> Option<Self> {
        let width = usize::try_from(image.width()).ok()?;
        let height = usize::try_from(image.height()).ok()?;
        let channels = usize::try_from(image.n_channels()).ok()?;
        let stride = usize::try_from(image.rowstride()).ok()?;
        if width == 0
            || height == 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || ![3, 4].contains(&channels)
            || image.bits_per_sample() != 8
        {
            return None;
        }
        let pixels = image.read_pixel_bytes();
        let pixels = pixels.as_ref();
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let start = y.checked_mul(stride)?;
            let row = pixels.get(start..start.checked_add(width.checked_mul(channels)?)?)?;
            for pixel in row.chunks_exact(channels) {
                rgba.extend_from_slice(&[
                    pixel[0],
                    pixel[1],
                    pixel[2],
                    if channels == 4 { pixel[3] } else { 255 },
                ]);
            }
        }
        Some(Self {
            width: width as u16,
            height: height as u16,
            rgba,
        })
    }
    pub fn into_pixbuf(self) -> gdk_pixbuf::Pixbuf {
        let stride = i32::from(self.width) * 4;
        gdk_pixbuf::Pixbuf::from_bytes(
            &glib::Bytes::from_owned(self.rgba),
            gdk_pixbuf::Colorspace::Rgb,
            true,
            8,
            i32::from(self.width),
            i32::from(self.height),
            stride,
        )
    }
    fn bytes(&self) -> Vec<u8> {
        let mut output = Vec::with_capacity(HEADER + self.rgba.len());
        output.extend_from_slice(MAGIC);
        output.extend_from_slice(&self.width.to_be_bytes());
        output.extend_from_slice(&self.height.to_be_bytes());
        output.extend_from_slice(&self.rgba);
        output
    }
    fn parse(bytes: Vec<u8>) -> Option<Self> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return None;
        }
        let width = u16::from_be_bytes([bytes[8], bytes[9]]);
        let height = u16::from_be_bytes([bytes[10], bytes[11]]);
        if width == 0
            || height == 0
            || usize::from(width) > MAX_DIMENSION
            || usize::from(height) > MAX_DIMENSION
            || bytes.len() != HEADER + usize::from(width) * usize::from(height) * 4
        {
            return None;
        }
        Some(Self {
            width,
            height,
            rgba: bytes[HEADER..].to_vec(),
        })
    }
}

struct Record {
    size: u64,
    modified: SystemTime,
}
#[derive(Default)]
struct Index {
    loaded: bool,
    total: u64,
    entries: HashMap<String, Record>,
}
pub struct DiskCache {
    root: PathBuf,
    limit: u64,
    index: Mutex<Index>,
}
impl Default for DiskCache {
    fn default() -> Self {
        Self::new(glib::user_cache_dir().join("flick/thumbnails"), CACHE_LIMIT)
    }
}
impl DiskCache {
    fn new(root: PathBuf, limit: u64) -> Self {
        Self {
            root,
            limit,
            index: Mutex::new(Index::default()),
        }
    }
    pub fn key(uri: &str, revision: &str) -> String {
        let mut checksum =
            glib::Checksum::new(glib::ChecksumType::Sha256).expect("SHA-256 is available");
        checksum.update(b"flick-thumbnail-v1\0");
        checksum.update(uri.as_bytes());
        checksum.update(b"\0");
        checksum.update(revision.as_bytes());
        format!("{}.thumb", checksum.string().expect("SHA-256 hash"))
    }
    fn prepare(&self, index: &mut Index) -> std::io::Result<()> {
        if index.loaded {
            return Ok(());
        }
        fs::create_dir_all(&self.root)?;
        #[cfg(unix)]
        fs::set_permissions(&self.root, fs::Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(".tmp-") {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            if !is_cache_name(&name) {
                continue;
            }
            let info = match entry.metadata() {
                Ok(info) if info.is_file() => info,
                _ => continue,
            };
            if info.len() > MAX_RECORD as u64 || !private_record(&info) {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            index.total += info.len();
            index.entries.insert(
                name,
                Record {
                    size: info.len(),
                    modified: info.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                },
            );
        }
        index.loaded = true;
        self.prune(index, 0);
        Ok(())
    }
    fn prune(&self, index: &mut Index, incoming: u64) {
        while index.total.saturating_add(incoming) > self.limit {
            let Some(key) = index
                .entries
                .iter()
                .min_by_key(|(_, record)| record.modified)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let path = self.root.join(&key);
            if fs::remove_file(&path).is_err() && path.exists() {
                break;
            }
            if let Some(record) = index.entries.remove(&key) {
                index.total -= record.size;
            }
        }
    }
    pub fn read(&self, key: &str) -> Option<Thumbnail> {
        if !is_cache_name(key) {
            return None;
        }
        let mut index = self.index.lock().ok()?;
        self.prepare(&mut index).ok()?;
        let path = self.root.join(key);
        let file = OpenOptions::new().read(true).open(&path).ok()?;
        let info = file.metadata().ok()?;
        if info.len() > MAX_RECORD as u64 || !private_record(&info) {
            return None;
        }
        let mut bytes = Vec::with_capacity(info.len() as usize);
        file.take(MAX_RECORD as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let Some(image) = Thumbnail::parse(bytes) else {
            let _ = fs::remove_file(&path);
            if let Some(record) = index.entries.remove(key) {
                index.total -= record.size;
            }
            return None;
        };
        // Access time is kept in the in-process index; the file timestamp also
        // persists the recency across restarts.
        let now = SystemTime::now();
        if let Ok(file) = OpenOptions::new().write(true).open(&path) {
            let _ = file.set_times(fs::FileTimes::new().set_modified(now));
        }
        if let Some(record) = index.entries.get_mut(key) {
            record.modified = now;
        }
        Some(image)
    }
    pub fn write(&self, key: &str, image: &Thumbnail) -> std::io::Result<()> {
        if !is_cache_name(key) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid cache key",
            ));
        }
        let bytes = image.bytes();
        if bytes.len() as u64 > self.limit {
            return Ok(());
        }
        let mut index = self
            .index
            .lock()
            .map_err(|_| std::io::Error::other("Cache lock poisoned"))?;
        self.prepare(&mut index)?;
        if index.entries.contains_key(key) {
            if self.root.join(key).is_file() {
                return Ok(());
            }
            if let Some(old) = index.entries.remove(key) {
                index.total -= old.size;
            }
        }
        self.prune(&mut index, bytes.len() as u64);
        if index.total.saturating_add(bytes.len() as u64) > self.limit {
            return Ok(());
        }
        let temp_name = format!(
            ".tmp-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        );
        let temp = self.root.join(temp_name);
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let mut file = options.open(&temp)?;
            file.write_all(&bytes)?;
            drop(file);
            fs::rename(&temp, self.root.join(key))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
            return result;
        }
        index.total += bytes.len() as u64;
        index.entries.insert(
            key.to_string(),
            Record {
                size: bytes.len() as u64,
                modified: SystemTime::now(),
            },
        );
        Ok(())
    }
}
fn is_cache_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext == "thumb")
        && name
            .strip_suffix(".thumb")
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "flick-cache-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ))
    }
    #[test]
    fn disk_entries_are_private_revision_specific_and_bounded() {
        let root = root();
        let _ = fs::remove_dir_all(&root);
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 4, 4).unwrap();
        image.fill(0x12345678);
        let thumbnail = Thumbnail::from_pixbuf(&image).unwrap();
        let record_size = thumbnail.bytes().len() as u64;
        let cache = DiskCache::new(root.clone(), record_size * 2);
        let first = DiskCache::key("file:///photo.png", "etag:one");
        let changed = DiskCache::key("file:///photo.png", "etag:two");
        let second = DiskCache::key("file:///other.png", "etag:one");
        let third = DiskCache::key("file:///third.png", "etag:one");
        cache.write(&first, &thumbnail).unwrap();
        cache.write(&second, &thumbnail).unwrap();
        assert!(cache.read(&changed).is_none());
        assert!(cache.read(&first).is_some());
        std::thread::sleep(std::time::Duration::from_millis(10));
        cache.write(&third, &thumbnail).unwrap();
        assert!(cache.read(&second).is_none());
        assert!(cache.read(&first).is_some());
        assert!(cache.read(&third).is_some());
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(root.join(&first))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn corrupt_or_oversized_records_are_rejected() {
        assert!(Thumbnail::parse(b"FLICKT01\0\0\0\0".to_vec()).is_none());
        assert!(Thumbnail::parse(b"FLICKT01\x01\x01\x00\x01".to_vec()).is_none());
    }
}
