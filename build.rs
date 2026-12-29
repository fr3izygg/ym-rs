fn main() {
    println!("cargo:rerun-if-changed=assets/ym-rs.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/ym-rs.ico");
        res.set("ProductName", "YM-RS — Яндекс Музыка");
        res.set("FileDescription", "Ultra-lightweight native Yandex Music desktop client in Rust");
        res.set("LegalCopyright", "MIT License");
        res.compile().expect("Failed to compile Windows icon resource");
    }
}
