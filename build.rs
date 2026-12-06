//! Windows only (spec 56): the client's icon and version information as a
//! resource in `shellsdr-client.exe`, compiled with MinGW's `windres`
//! (`WINDRES` overrides the tool). Other targets: nothing.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/windows/shellsdr.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "gnu" {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    // 0.5.0-b -> 0,5,0,0
    let mut n: Vec<u32> = ver
        .split(['.', '-'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    n.resize(4, 0);
    let icon = dir.join("assets/windows/shellsdr.ico");
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "ShellSDR"
      VALUE "FileDescription", "ShellSDR Client"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "shellsdr-client"
      VALUE "LegalCopyright", "GPL-3.0-or-later"
      VALUE "OriginalFilename", "shellsdr-client.exe"
      VALUE "ProductName", "ShellSDR Client"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = icon.display().to_string().replace('\\', "/"),
        a = n[0],
        b = n[1],
        c = n[2],
        d = n[3],
    );
    let rc_path = out.join("client.rc");
    std::fs::write(&rc_path, rc).expect("write client.rc");
    let obj = out.join("client-res.o");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    let ok = Command::new(&windres)
        .arg(&rc_path)
        .args(["-O", "coff", "-o"])
        .arg(&obj)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bin=shellsdr-client={}", obj.display());
    } else {
        println!("cargo:warning={windres} failed: shellsdr-client.exe has no icon");
    }
}
