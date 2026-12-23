//! [INPUT]: depends on assets/app.rc and the files it names; depends on rc.exe from the Windows SDK; depends on the DLL that cargo builds from crates/source
//! [OUTPUT]: provides the icons, manifest and version block inside rustcam.exe, its DLL search rule, and SOURCE_DLL, the path install.rs embeds
//! [POS]: the only build step of the workspace; without the manifest the tray icon is blurry on scaled screens
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use std::env;
use std::fs::OpenOptions;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_required().unwrap();

    // Take DLLs from System32 only. The administrator step runs in the download folder, where anybody
    // can have left a DLL with a system name.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");

    // From target/<profile>/build/<package>/out to target/<profile>/deps.
    let out = env::var_os("OUT_DIR").unwrap();
    let dll = Path::new(&out).ancestors().nth(3).unwrap().join("deps").join("rustcam_source.dll");
    // `cargo check` makes no DLL, and an empty file is enough for it. A real build overwrites the file
    // before it compiles the exe.
    if env::var("PROFILE").is_ok_and(|profile| profile == "debug") {
        let _ = OpenOptions::new().write(true).create_new(true).open(&dll);
    }
    println!("cargo:rustc-env=SOURCE_DLL={}", dll.display());
}
