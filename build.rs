//! What Windows wants in a program: its icon and version, and that it can do
//! without WinFsp. On Linux, packaging/windows.sh makes it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/teleshelf.ico");
    println!("cargo:rerun-if-changed=packaging/teleshelf.manifest");
    println!("cargo:rerun-if-env-changed=WINFSP_LIB");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    #[cfg(windows)]
    winfsp_wrs_build::build();
    // Made elsewhere, its library has to be named, and is only looked for when
    // it's needed, as there.
    #[cfg(not(windows))]
    if let Ok(lib) = std::env::var("WINFSP_LIB") {
        for a in [lib.as_str(), "-ldelayimp", "-Wl,--delayload=winfsp-x64.dll"] {
            println!("cargo:rustc-link-arg={a}");
        }
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/teleshelf.ico").set_manifest_file("packaging/teleshelf.manifest").set("ProductName", "Teleshelf").set("FileDescription", "Teleshelf").set("LegalCopyright", "MIT License");
    r.compile().expect("the icon and version go into the program");
}
