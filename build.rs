use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("assets").join("banana.ico");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("banana.rc");
    let res_path = out_dir.join("banana.res");

    let ico_rc = ico.display().to_string().replace('\\', "\\\\");
    std::fs::write(&rc_path, format!("1 ICON \"{ico_rc}\"\n")).expect("write rc");

    let windres = find_windres();
    let status = Command::new(&windres)
        .arg("-O")
        .arg("coff")
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&res_path)
        .status()
        .unwrap_or_else(|err| panic!("无法运行 {windres:?}: {err}"));
    if !status.success() {
        panic!("windres 编译图标失败");
    }

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
    println!("cargo:rerun-if-changed={}", ico.display());
}

fn find_windres() -> String {
    if let Ok(path) = std::env::var("WINDRES") {
        if !path.is_empty() {
            return path;
        }
    }
    let candidates = [
        r"C:\software\mingw64\bin\windres.exe",
        r"C:\msys64\mingw64\bin\windres.exe",
    ];
    for candidate in candidates {
        if PathBuf::from(candidate).is_file() {
            return candidate.to_string();
        }
    }
    "windres".to_string()
}
