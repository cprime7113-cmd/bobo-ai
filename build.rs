fn main() {
    winresource::WindowsResource::new()
        .set_icon("Gume.ico")
        .set_icon_with_id("Gume-caption.ico", "2")
        .set("ProductName", "Gume")
        .set(
            "FileDescription",
            "Gume — Assistente local de programação",
        )
        .set("CompanyName", "Gume")
        .set("FileVersion", env!("CARGO_PKG_VERSION"))
        .set("ProductVersion", env!("CARGO_PKG_VERSION"))
        .set("LegalCopyright", "Copyright © 2026 cprime7113-cmd")
        .compile()
        .unwrap();
}
