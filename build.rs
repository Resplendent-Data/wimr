fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "linux" => return,
        "macos" => {}
        _ => panic!("WIMR requires macOS or Linux"),
    }
    println!("cargo:rerun-if-changed=src/apple.m");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=IOKit");
    cc::Build::new()
        .file("src/apple.m")
        .flag("-fobjc-arc")
        .compile("apple");
}
