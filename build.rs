fn main() {
    assert_eq!(
        std::env::var("CARGO_CFG_TARGET_OS").unwrap(),
        "macos",
        "WIMR requires macOS"
    );
    println!("cargo:rerun-if-changed=src/apple.m");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=IOKit");
    cc::Build::new()
        .file("src/apple.m")
        .flag("-fobjc-arc")
        .compile("apple");
}
