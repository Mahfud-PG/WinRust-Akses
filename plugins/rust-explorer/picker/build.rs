fn main() {
    println!("cargo:rerun-if-changed=../app.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref()==Ok("msvc") {
        // Use Explorer's common controls and DPI settings for the companion only.
        // Copy the manifest into OUT_DIR: the link arguments stay cached in target\, and a path into
        // the source tree stops existing when another checkout shares the same target directory.
        let dir=std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let out=std::env::var("OUT_DIR").unwrap();
        let manifest=std::path::Path::new(&out).join("winrust-picker.manifest");
        std::fs::copy(std::path::Path::new(&dir).join("../app.manifest"), &manifest).expect("app.manifest");
        println!("cargo:rustc-link-arg-bin=winrust-picker=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=winrust-picker=/MANIFESTINPUT:{}", manifest.display());
    }
}
