fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    let target = std::env::var("TARGET").unwrap_or_default();
    let host = std::env::var("HOST").unwrap_or_default();
    if target.contains("windows") && host.contains("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icons/icon.ico");
        res.compile().expect("failed to embed windows icon");
    }
}
