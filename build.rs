// Symbol und Versionsangabe für Windows. ableton-sync.res entsteht in tools/cargo-win.sh
fn main() {
    println!("cargo:rerun-if-changed=symbol/ableton-sync.res");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bins={}/symbol/ableton-sync.res", env!("CARGO_MANIFEST_DIR"));
    }
}
