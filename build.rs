fn main() -> Result<(), Box<dyn std::error::Error>> {
    const ICON: &str = "src/icons/gume.ico";
    println!("cargo:rerun-if-changed={ICON}");
    winresource::WindowsResource::new()
        .set_icon(ICON)
        .set_icon_with_id(ICON, "2")
        .set("ProductName", "Gume")
        .set("FileDescription", "Gume - Assistente local de programação")
        .set("CompanyName", "Gume")
        .set("FileVersion", env!("CARGO_PKG_VERSION"))
        .set("ProductVersion", env!("CARGO_PKG_VERSION"))
        .set("LegalCopyright", "Copyright © 2026 cprime7113-cmd")
        .compile()?;
    Ok(())
}
