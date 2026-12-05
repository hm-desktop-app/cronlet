//! 把图标与版本信息编进 exe。
//!
//! 找不到 rc.exe 时静默跳过：程序功能不依赖资源，只是缺图标和文件属性。

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/runner.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));

    if let Some(manifest) = embed_manifest(&out_dir) {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }

    let Some(resource_file) = compile_resources() else {
        return;
    };

    println!("cargo:rustc-link-arg-bins={}", resource_file.display());
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" name="Cronlet" type="win32"/>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#;

/// 进程级 DPI 感知必须来自 manifest：运行时再调 SetProcessDpiAwareness 太晚。
fn embed_manifest(out_dir: &Path) -> Option<PathBuf> {
    let manifest = out_dir.join("cronlet.manifest");
    std::fs::write(&manifest, MANIFEST).ok()?;
    Some(manifest)
}

fn compile_resources() -> Option<PathBuf> {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").ok()?);
    // canonicalize 在 Windows 上会带上 \\?\ 前缀，rc.exe 不认
    let icon_text = Path::new("assets/runner.ico")
        .canonicalize()
        .ok()?
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        // rc 把路径里的反斜杠当转义符，统一换成正斜杠
        .replace('\\', "/");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0.0".to_string());
    let numbers = version_numbers(&version);

    let script = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
 FILEVERSION {a},{b},{c},{d}
 PRODUCTVERSION {a},{b},{c},{d}
 FILEFLAGSMASK 0x3fL
 FILEFLAGS 0x0L
 FILEOS 0x40004L
 FILETYPE 0x1L
 BEGIN
   BLOCK "StringFileInfo"
   BEGIN
     BLOCK "080404b0"
     BEGIN
       VALUE "CompanyName", "HiroMuraki"
       VALUE "FileDescription", "Cronlet"
       VALUE "FileVersion", "{version}"
       VALUE "ProductName", "Cronlet"
       VALUE "ProductVersion", "{version}"
     END
   END
   BLOCK "VarFileInfo"
   BEGIN
     VALUE "Translation", 0x0804, 1200
   END
 END
"#,
        icon = icon_text,
        a = numbers.0,
        b = numbers.1,
        c = numbers.2,
        d = numbers.3,
        version = version,
    );

    let rc_path = out_dir.join("cronlet.rc");
    std::fs::write(&rc_path, script).ok()?;

    let rc = find_rc()?;
    let res_path = out_dir.join("cronlet.res");

    let status = Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .ok()?;

    if status.success() {
        Some(res_path)
    } else {
        None
    }
}

fn version_numbers(version: &str) -> (u32, u32, u32, u32) {
    let mut numbers = [0u32; 4];
    let main = version.split('+').next().unwrap_or(version);

    for (index, part) in main.split(['.', '-']).take(4).enumerate() {
        numbers[index] = part.parse().unwrap_or(0);
    }

    (numbers[0], numbers[1], numbers[2], numbers[3])
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("RC") {
        return Some(PathBuf::from(path));
    }

    if Command::new("rc.exe")
        .arg("/nologo")
        .arg("/?")
        .output()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let base = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();

    versions.sort();
    versions.reverse();

    for version in versions {
        let candidate = version.join("x64").join("rc.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }

    None
}
