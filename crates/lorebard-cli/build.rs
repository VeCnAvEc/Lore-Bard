// rust-embed needs the folder to exist at compile time, even before the web UI is built.
fn main() {
    let dist = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../web/dist");
    std::fs::create_dir_all(&dist).ok();
    println!("cargo:rerun-if-changed=../../web/dist");
}
