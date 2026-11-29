fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("FileDescription", "Redmi Buds control panel");
        res.set("ProductName", "Redmi Buds");
        res.compile().expect("embedding icon");
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
