use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let resource = out.join("flick-version.rc");
    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        "CARGO_PKG_VERSION_MAJOR",
        "CARGO_PKG_VERSION_MINOR",
        "CARGO_PKG_VERSION_PATCH",
    ]
    .map(|name| {
        env::var(name)
            .unwrap()
            .parse::<u16>()
            .expect("Windows version component")
    });
    fs::write(
        &resource,
        format!(
            r#"1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Flick"
            VALUE "FileVersion", "{version}"
            VALUE "ProductName", "Flick"
            VALUE "ProductVersion", "{version}"
            VALUE "OriginalFilename", "flick.exe"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
        ),
    )
    .expect("write Flick version resource");

    let (mut compiler, object) = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let object = out.join("flick-version.res");
        let mut compiler = Command::new("rc.exe");
        compiler
            .arg("/nologo")
            .arg("/fo")
            .arg(&object)
            .arg(&resource);
        (compiler, object)
    } else {
        let object = out.join("flick-version.o");
        let mut compiler = Command::new("windres");
        compiler
            .arg("--output-format=coff")
            .arg(&resource)
            .arg(&object);
        (compiler, object)
    };
    assert!(
        compiler
            .status()
            .expect("run Windows resource compiler")
            .success(),
        "compile Flick version resource"
    );
    println!("cargo:rustc-link-arg-bin=flick={}", object.display());
}
