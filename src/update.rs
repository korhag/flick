use std::{
    env, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Update {
    project: PathBuf,
    executable: PathBuf,
    build: PathBuf,
    release: bool,
    pub version: String,
}

impl Update {
    pub fn available() -> Option<Self> {
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let manifest = fs::read_to_string(project.join("Cargo.toml")).ok()?;
        let version = package_version(&manifest)?;
        if version_parts(version)? <= version_parts(VERSION)? {
            return None;
        }

        let executable = env::current_exe().ok()?;
        let installed = gtk::glib::home_dir().join(".local/bin/flick");
        let (build, release) = build_location(&project, &executable, &installed)?;

        Some(Self {
            project,
            executable,
            build,
            release,
            version: version.to_owned(),
        })
    }

    pub fn rebuild(self) -> Result<PathBuf, String> {
        let mut command = Command::new("cargo");
        command
            .args(["build", "--offline", "--locked", "--target-dir"])
            .arg(self.project.join("target"));
        if self.release {
            command.arg("--release");
        }
        let output = command
            .current_dir(&self.project)
            .output()
            .map_err(|error| format!("Could not start Cargo: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }

        if self.executable != self.build {
            install(&self.build, &self.executable)
                .map_err(|error| format!("Could not install the new build: {error}"))?;
        }
        Ok(self.executable)
    }
}

fn build_location(project: &Path, executable: &Path, installed: &Path) -> Option<(PathBuf, bool)> {
    let debug = project.join("target/debug/flick");
    let release = project.join("target/release/flick");
    if executable == release {
        Some((release, true))
    } else if executable == debug || executable == installed {
        Some((debug, false))
    } else {
        None
    }
}

fn package_version(manifest: &str) -> Option<&str> {
    let package = manifest
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['));
    for line in package {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() == "version" {
            let value = value.trim_start();
            return value
                .strip_prefix('"')?
                .split_once('"')
                .map(|(version, _)| version);
        }
    }
    None
}

fn version_parts(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.');
    let result = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(result)
}

fn install(build: &Path, executable: &Path) -> io::Result<()> {
    let temporary = executable.with_extension(format!("update-{}", std::process::id()));
    let mut destination = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;

    let result = (|| {
        io::copy(&mut fs::File::open(build)?, &mut destination)?;
        destination.set_permissions(fs::Permissions::from_mode(0o755))?;
        destination.sync_all()?;
        fs::rename(&temporary, executable)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_package_version_and_compares_numerically() {
        let manifest =
            "[package]\nname = \"flick\"\nversion = \"0.1.10\"\n[dependencies]\nother = \"9.0.0\"";
        let version = package_version(manifest).unwrap();
        assert_eq!(version, "0.1.10");
        assert!(version_parts(version) > version_parts("0.1.9"));
        assert!(version_parts("invalid").is_none());
    }

    #[test]
    fn rebuild_uses_the_running_project_profile() {
        let project = Path::new("/project");
        let installed = Path::new("/home/user/.local/bin/flick");
        assert_eq!(
            build_location(
                project,
                Path::new("/project/target/release/flick"),
                installed
            ),
            Some((project.join("target/release/flick"), true))
        );
        assert_eq!(
            build_location(project, Path::new("/project/target/debug/flick"), installed),
            Some((project.join("target/debug/flick"), false))
        );
        assert_eq!(
            build_location(project, installed, installed),
            Some((project.join("target/debug/flick"), false))
        );
        assert!(build_location(project, Path::new("/other/flick"), installed).is_none());
    }
}
