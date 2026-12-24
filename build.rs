//! What Windows wants in a program: its icon and version, and that it can do
//! without WinFsp.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/teleshelf.ico");
    println!("cargo:rerun-if-changed=packaging/teleshelf.manifest");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp_wrs_build::build();
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/teleshelf.ico").set_manifest_file("packaging/teleshelf.manifest").set("ProductName", "Teleshelf").set("FileDescription", "Teleshelf").set("LegalCopyright", "MIT License");
        r.compile().expect("the icon and version go into the program");
    }
}
