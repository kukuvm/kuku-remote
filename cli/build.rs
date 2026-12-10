use std::fs;
use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let mut ver = None;
    for rel in ["../VERSION", "../../VERSION", "../../../VERSION"] {
        let p = Path::new(&manifest_dir).join(rel);
        println!("cargo:rerun-if-changed={}", p.display());
        if let Ok(s) = fs::read_to_string(&p) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                ver = Some(trimmed.to_owned());
                break;
            }
        }
    }
    let ver = ver.unwrap_or_else(|| "0.1.8.0000".to_owned());
    println!("cargo:rustc-env=KUKU_NATIVE_BUILD_VERSION={ver}");
}
