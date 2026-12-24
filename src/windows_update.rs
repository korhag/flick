use std::{
    env,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    ptr::{self, null_mut},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
    UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u16, u16, u16);

impl Version {
    fn parse(version: &str) -> Option<Self> {
        let mut parts = version.split('.');
        let version = Self(
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        );
        parts.next().is_none().then_some(version)
    }

    fn read(path: &Path) -> Option<Self> {
        let path = wide(path.as_os_str());
        let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), null_mut()) };
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
            return None;
        }
        let (mut info, mut size) = (null_mut(), 0);
        // The fixed file version is stored at the root of the version resource.
        if unsafe {
            VerQueryValueW(
                data.as_ptr().cast(),
                windows_sys::w!("\\"),
                &mut info,
                &mut size,
            )
        } == 0
            || info.is_null()
            || (size as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let info = unsafe { ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>()) };
        (info.dwSignature == 0xfeef04bd).then_some(Self(
            (info.dwFileVersionMS >> 16) as u16,
            info.dwFileVersionMS as u16,
            (info.dwFileVersionLS >> 16) as u16,
        ))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub struct Update {
    executable: PathBuf,
    candidate: PathBuf,
    version: Version,
}

impl Update {
    pub fn available() -> Option<Self> {
        let executable = env::current_exe().ok()?.canonicalize().ok()?;
        let installed =
            PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Programs/Flick/bin/flick.exe");
        if executable != installed.canonicalize().ok()?
            || !executable.with_file_name("flick-updater.exe").is_file()
        {
            return None;
        }
        let candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/flick.exe");
        let version = Version::read(&candidate)?;
        (version > Version::parse(env!("CARGO_PKG_VERSION"))?).then_some(Self {
            executable,
            candidate,
            version,
        })
    }

    pub fn version(&self) -> String {
        self.version.to_string()
    }

    pub fn prepare(self) -> io::Result<PreparedUpdate> {
        if other_viewers_running(&self.executable, process::id())? {
            return Err(io::Error::other(
                "Close the other Flick windows before updating.",
            ));
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let stage = self
            .executable
            .with_file_name(format!("flick-update-{}-{timestamp}.exe", process::id()));
        let staged = TemporaryFile::copy(&self.candidate, stage)?;
        if Version::read(staged.path()) != Some(self.version) {
            return Err(io::Error::other(
                "The project build changed. Try the update again.",
            ));
        }
        validate_startup(staged.path(), self.version)?;
        Ok(PreparedUpdate {
            executable: self.executable,
            staged,
            version: self.version,
        })
    }
}

pub struct PreparedUpdate {
    executable: PathBuf,
    staged: TemporaryFile,
    version: Version,
}

impl PreparedUpdate {
    pub fn start(mut self, reopen: Option<&str>) -> io::Result<()> {
        Command::new(self.executable.with_file_name("flick-updater.exe"))
            .arg(process::id().to_string())
            .arg(self.staged.path())
            .arg(self.version.to_string())
            .args(reopen)
            .spawn()?;
        self.staged.keep();
        Ok(())
    }
}

struct TemporaryFile(Option<PathBuf>);

impl TemporaryFile {
    fn copy(source: &Path, target: PathBuf) -> io::Result<Self> {
        let mut from = File::open(source)?;
        let mut to = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let cleanup = Self(Some(target));
        let result = io::copy(&mut from, &mut to).and_then(|_| to.sync_all());
        drop(to);
        result?;
        Ok(cleanup)
    }

    fn path(&self) -> &Path {
        self.0.as_deref().expect("temporary file path")
    }

    fn keep(&mut self) {
        self.0.take();
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Check only the installed copy. A developer may have other builds open.
pub fn check_install_target(executable: &Path) -> io::Result<()> {
    if executable.try_exists()? && other_viewers_running(&executable.canonicalize()?, 0)? {
        return Err(io::Error::other(
            "Close the installed Flick windows before reinstalling.",
        ));
    }
    Ok(())
}

/// Require both the Windows version resource and the running viewer to agree.
pub fn verify_install(executable: &Path) -> io::Result<String> {
    let version = Version::read(executable)
        .ok_or_else(|| io::Error::other("Cannot read the Flick build version."))?;
    validate_startup(executable, version)?;
    Ok(version.to_string())
}

fn validate_startup(staged: &Path, version: Version) -> io::Result<()> {
    let mut child = Command::new(staged)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(
                "The new build did not respond to the version check.",
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output()?;
    let reported = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|version| Version::parse(version.trim()));
    if !output.status.success() || reported != Some(version) {
        return Err(io::Error::other(
            "The new build could not start with the installed Flick runtime.",
        ));
    }
    Ok(())
}

pub fn finish_update(
    pid: u32,
    staged: &Path,
    expected: &str,
    reopen: Option<&OsStr>,
) -> io::Result<()> {
    let helper = env::current_exe()?.canonicalize()?;
    let bin = helper
        .parent()
        .ok_or_else(|| io::Error::other("Missing Flick installation folder."))?;
    let executable = bin.join("flick.exe");
    let staged = staged.canonicalize()?;
    if staged.parent() != Some(bin)
        || !staged.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name.starts_with(&format!("flick-update-{pid}-")) && name.ends_with(".exe")
        })
    {
        return Err(io::Error::other("Invalid staged Flick build."));
    }
    let staged = TemporaryFile(Some(staged));

    let _update_lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(bin.join("flick-update.lock"))
        .map_err(|error| {
            io::Error::other(format!(
                "Could not lock the Flick installation for updating. {error}"
            ))
        })?;
    wait_for_viewer(pid, &executable)?;
    if other_viewers_running(&executable, pid)? {
        return Err(io::Error::other(
            "Close the other Flick windows before updating.",
        ));
    }

    let current = Version::read(&executable)
        .ok_or_else(|| io::Error::other("Could not read the installed version."))?;
    let next = Version::read(staged.path())
        .filter(|next| Some(*next) == Version::parse(expected) && *next > current);
    if next.is_none() {
        let _ = start_viewer(&executable, reopen);
        return Err(io::Error::other(
            "The staged build is no longer a newer Flick version.",
        ));
    }
    let backup = staged.path().with_extension("bak");
    let mut backup = match TemporaryFile::copy(&executable, backup) {
        Ok(backup) => backup,
        Err(error) => {
            let _ = start_viewer(&executable, reopen);
            return Err(error);
        }
    };
    if let Err(error) = fs::rename(staged.path(), &executable) {
        let _ = start_viewer(&executable, reopen);
        return Err(io::Error::other(format!(
            "Could not replace the installed Flick executable. {error}"
        )));
    }
    if let Err(error) = start_viewer(&executable, reopen) {
        if let Err(restore_error) = fs::rename(backup.path(), &executable) {
            let message = format!(
                "The new Flick build failed to start. {error}\nCould not restore the previous build. {restore_error}\nBackup: {}",
                backup.path().display()
            );
            backup.keep();
            return Err(io::Error::other(message));
        }
        let _ = start_viewer(&executable, reopen);
        return Err(io::Error::other(format!(
            "Flick restored the previous build after the update failed to start. {error}"
        )));
    }
    Ok(())
}

fn start_viewer(executable: &Path, reopen: Option<&OsStr>) -> io::Result<()> {
    let mut child = Command::new(executable).args(reopen).spawn()?;
    // Catch failures during process initialization, including missing DLLs.
    let deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(status.to_string()))
            };
        }
        thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

fn wait_for_viewer(pid: u32, executable: &Path) -> io::Result<()> {
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if process_executable(&handle).as_deref() != Some(executable) {
        return Ok(());
    }
    match unsafe { WaitForSingleObject(handle.as_raw_handle(), 15_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err(io::Error::other(
            "Flick did not close in time for the update.",
        )),
        _ => Err(io::Error::last_os_error()),
    }
}

fn other_viewers_running(executable: &Path, except: u32) -> io::Result<bool> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        let name_len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = OsString::from_wide(&entry.szExeFile[..name_len]);
        if entry.th32ProcessID != except && name.eq_ignore_ascii_case("flick.exe") {
            let handle =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
            if !handle.is_null() {
                let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
                if process_executable(&handle).as_deref() == Some(executable) {
                    return Ok(true);
                }
            }
        }
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(false)
}

fn process_executable(handle: &OwnedHandle) -> Option<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    };
    (ok != 0)
        .then(|| PathBuf::from(OsString::from_wide(&path[..length as usize])))?
        .canonicalize()
        .ok()
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

pub fn show_update_error(error: &str) {
    let error = wide(OsStr::new(error));
    unsafe {
        MessageBoxW(
            null_mut(),
            error.as_ptr(),
            windows_sys::w!("Could not update Flick"),
            MB_OK | MB_ICONERROR,
        )
    };
}
