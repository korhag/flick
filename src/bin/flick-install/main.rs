#[cfg(windows)]
mod shell;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match install::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Flick installation failed: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This installer is for Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
mod install {
    use super::shell;
    use flick::windows_update::{check_install_target, verify_install};
    use std::{
        env, fs, io,
        path::{Path, PathBuf},
        process::Command,
    };

    const PIXBUF: &str = r"lib\gdk-pixbuf-2.0\2.10.0";
    const PNG: &[u8] =
        include_bytes!("../../../assets/icons/hicolor/256x256/apps/io.github.flick.Viewer.png");

    pub fn run() -> io::Result<()> {
        let root = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or_else(|| {
            io::Error::other("Cannot find the current user's local application directory.")
        })?)
        .join(r"Programs\Flick");
        let viewer = root.join(r"bin\flick.exe");
        let args: Vec<_> = env::args_os().skip(1).collect();
        let register_only = match args.as_slice() {
            [flag] if flag == "-RegisterOnly" => {
                require(&viewer)?;
                true
            }
            [build, runtime] => {
                check_install_target(&viewer)?;
                install_files(&root, Path::new(build), Path::new(runtime))?;
                false
            }
            _ => {
                return Err(io::Error::other(
                    "Use scripts\\install.cmd to install Flick.",
                ))
            }
        };
        let version = verify_install(&viewer)?;
        println!("Verified Flick {version} at {}", viewer.display());
        if !register_only {
            shell::shortcut(&root, &viewer)?;
            println!("Added Flick to the Start menu.");
        }
        shell::register(&root, &viewer)?;
        println!("Added Flick to Open with for images. Your default apps are unchanged.");
        Ok(())
    }

    fn require(path: &Path) -> io::Result<()> {
        if !path.is_file() {
            return Err(io::Error::other(format!(
                "Required file missing: {}",
                path.display()
            )));
        }
        Ok(())
    }

    fn copy(from: &Path, to: &Path) -> io::Result<()> {
        fs::copy(from, to).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Could not copy {} to {}: {error}",
                    from.display(),
                    to.display()
                ),
            )
        })?;
        Ok(())
    }

    fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                copy_tree(&entry.path(), &target)?;
            } else if kind.is_file() {
                copy(&entry.path(), &target)?;
            }
        }
        Ok(())
    }

    fn install_files(root: &Path, build: &Path, runtime: &Path) -> io::Result<()> {
        let updater = build.with_file_name("flick-updater.exe");
        let source = runtime.join("bin");
        require(build)?;
        require(&updater)?;
        for file in [
            "libgtk-4-1.dll",
            "gdk-pixbuf-query-loaders.exe",
            "jpegtran.exe",
        ] {
            require(&source.join(file))?;
        }
        require(
            &runtime
                .join(PIXBUF)
                .join("loaders/libpixbufloader-webp.dll"),
        )?;
        let bin = root.join("bin");
        if bin.try_exists()? {
            let destination = bin.canonicalize()?;
            if source.canonicalize()? == destination
                || updater.canonicalize()?.parent() == Some(&destination)
            {
                return Err(io::Error::other(
                    "Choose build and runtime files outside the installed Flick bin directory.",
                ));
            }
        }
        println!("Installing Flick, its updater and media libraries...");
        fs::create_dir_all(&bin)?;
        for entry in fs::read_dir(&source)? {
            let entry = entry?;
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_ascii_lowercase();
            // Don't ship the Rust compiler and LLVM with the GTK runtime.
            if lower.ends_with(".dll")
                && !lower.starts_with("rustc_driver-")
                && !lower.starts_with("libllvm")
                && !lower.starts_with("llvm-")
            {
                copy(&entry.path(), &bin.join(name))?;
            }
        }
        for name in [
            "gdk-pixbuf-query-loaders.exe",
            "jpegtran.exe",
            "gst-launch-1.0.exe",
            "gst-plugin-scanner.exe",
        ] {
            if source.join(name).is_file() {
                copy(&source.join(name), &bin.join(name))?;
            }
        }
        for dir in [
            "lib/gdk-pixbuf-2.0",
            "lib/gtk-4.0",
            "lib/gstreamer-1.0",
            "lib/gio",
            "libexec/gstreamer-1.0",
            "share/icons",
            "share/gtk-4.0",
            "share/glib-2.0/schemas",
            "share/mime",
        ] {
            if runtime.join(dir).is_dir() {
                copy_tree(&runtime.join(dir), &root.join(dir))?;
            }
        }
        loader_cache(root)?;
        fs::write(root.join("flick.ico"), icon())?;
        copy(&env::current_exe()?, &bin.join("flick-install.exe"))?;
        copy(&updater, &bin.join("flick-updater.exe"))?;
        copy(build, &bin.join("flick.exe"))
    }

    fn loader_cache(root: &Path) -> io::Result<()> {
        // Query the installed DLLs so the cache never points at the build tools.
        let base = root.join(PIXBUF);
        let mut query = Command::new(root.join("bin/gdk-pixbuf-query-loaders.exe"));
        for entry in fs::read_dir(base.join("loaders"))? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
            {
                query.arg(path);
            }
        }
        let output = query.output()?;
        if !output.status.success()
            || !String::from_utf8_lossy(&output.stdout).contains("libpixbufloader-webp.dll")
        {
            return Err(io::Error::other(format!(
                "Could not generate the image loader cache: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        fs::write(base.join("loaders.cache"), output.stdout)
    }

    fn icon() -> Vec<u8> {
        // ICO directory with one 256x256 PNG, encoded width and height zero.
        let mut bytes = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
        bytes.extend_from_slice(&(PNG.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&22u32.to_le_bytes());
        bytes.extend_from_slice(PNG);
        bytes
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn shortcut_icon_points_to_the_embedded_png() {
            let ico = icon();
            assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
            let length = u32::from_le_bytes(ico[14..18].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(ico[18..22].try_into().unwrap()) as usize;
            assert_eq!(&ico[offset..offset + length], PNG);
        }

        #[test]
        fn missing_updater_stops_before_creating_the_install_directory() {
            let temp = env::temp_dir().join(format!("flick setup {}", std::process::id()));
            fs::create_dir(&temp).unwrap();
            let viewer = temp.join("flick.exe");
            fs::write(&viewer, b"test").unwrap();
            let root = temp.join("install");
            let error = install_files(&root, &viewer, &temp).unwrap_err();
            assert!(error.to_string().contains("flick-updater.exe"));
            assert!(!root.exists());
            fs::remove_file(viewer).unwrap();
            fs::remove_dir(temp).unwrap();
        }
    }
}
