use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::Path};
use windows::{
    core::{Interface, HSTRING},
    Win32::{
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ},
        },
        UI::Shell::{
            FOLDERID_Programs, IShellLinkW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
            KF_FLAG_CREATE, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
        },
    },
};

pub fn shortcut(root: &Path, viewer: &Path) -> io::Result<()> {
    // Initialize the installer thread only and release its COM objects before teardown.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let result = save_link(root, viewer);
    unsafe { CoUninitialize() };
    result.map_err(io::Error::other)
}

fn save_link(root: &Path, viewer: &Path) -> windows::core::Result<()> {
    unsafe {
        let folder = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_CREATE, None)?;
        let programs = OsString::from_wide(folder.as_wide());
        CoTaskMemFree(Some(folder.0.cast()));
        let file = Path::new(&programs).join("Flick.lnk");
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(viewer.as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(root.as_os_str()))?;
        link.SetIconLocation(&HSTRING::from(root.join("flick.ico").as_os_str()), 0)?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(file.as_os_str()), true)
    }
}

fn set_value(key: &str, name: &str, value: &str) -> io::Result<()> {
    let data = HSTRING::from(value);
    // RegSetKeyValueW creates absent subkeys. REG_SZ includes the trailing NUL.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            ((data.len() + 1) * 2) as u32,
        )
        .ok()
        .map_err(|error| io::Error::other(format!("Cannot register {key} ({name}): {error}")))
    }
}

pub fn register(root: &Path, viewer: &Path) -> io::Result<()> {
    const CAPABILITIES: &str = r"Software\Flick\Capabilities";
    const PROG_ID: &str = r"Software\Classes\Flick.Image";
    const APP: &str = r"Software\Classes\Applications\flick.exe";
    set_value(CAPABILITIES, "ApplicationName", "Flick")?;
    set_value(
        CAPABILITIES,
        "ApplicationDescription",
        "View images with Flick.",
    )?;
    set_value(r"Software\RegisteredApplications", "Flick", CAPABILITIES)?;
    set_value(PROG_ID, "", "Flick image")?;
    let command = format!(r#""{}" "%1""#, viewer.display());
    let icon = format!(r#""{}""#, root.join("flick.ico").display());
    for key in [PROG_ID, APP] {
        set_value(key, "FriendlyAppName", "Flick")?;
        set_value(&format!(r"{key}\shell\open\command"), "", &command)?;
        set_value(&format!(r"{key}\DefaultIcon"), "", &icon)?;
    }
    // Offer Flick as a choice without touching extension defaults or UserChoice.
    for ext in [
        ".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".tif", ".tiff",
    ] {
        set_value(
            &format!(r"{CAPABILITIES}\FileAssociations"),
            ext,
            "Flick.Image",
        )?;
        set_value(&format!(r"{APP}\SupportedTypes"), ext, "")?;
        set_value(
            &format!(r"Software\Classes\{ext}\OpenWithProgids"),
            "Flick.Image",
            "",
        )?;
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}
