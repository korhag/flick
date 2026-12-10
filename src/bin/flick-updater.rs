#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use flick::windows_update::{finish_update, show_update_error};
    use std::{env, io, path::Path};

    let mut args = env::args_os().skip(1);
    let (Some(parent), Some(staged), Some(version)) = (args.next(), args.next(), args.next())
    else {
        return std::process::ExitCode::FAILURE;
    };
    let Some(pid) = parent.to_str().and_then(|parent| parent.parse().ok()) else {
        return std::process::ExitCode::FAILURE;
    };
    let reopen = args.next();
    if let Err(error) = version
        .to_str()
        .ok_or_else(|| io::Error::other("Invalid update version."))
        .and_then(|version| finish_update(pid, Path::new(&staged), version, reopen.as_deref()))
    {
        show_update_error(&error.to_string());
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() {}
