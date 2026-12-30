//! Gives pounce.exe its icon and version.

use std::env;

fn main() {
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    println!("cargo:rerun-if-env-changed=POUNCE_VERSION");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // set when a release is built
    let version = env::var("POUNCE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
    let number = version.split('.').chain(["0"; 4]).take(4).fold(0, |n, part| n << 16 | part.parse::<u64>().unwrap_or(0));
    let mut r = winresource::WindowsResource::new();
    r.set_icon("../assets/icon.ico")
        .set("ProductName", "Pounce")
        .set("FileDescription", "Pounce")
        .set("LegalCopyright", "Copyright (c) 2026 KyawIT, MIT License")
        .set("ProductVersion", &version)
        .set("FileVersion", &version)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, number)
        .set_version_info(winresource::VersionInfo::FILEVERSION, number);
    r.compile().expect("the icon and version cannot be added");
}
