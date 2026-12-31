fn main() -> Result<(), Box<dyn std::error::Error>> {
    slint_build::compile("ui/app.slint")?;
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("FileDescription", "Ludus - 游戏存档备份工具");
        res.set("ProductName", "Ludus");
        res.set("CompanyName", "Ludus");
        res.set("OriginalFilename", "Ludus.exe");
        res.set("InternalName", "Ludus");
        res.set(
            "LegalCopyright",
            "Copyright (C) 2026 XJungit and Ludus contributors",
        );
        res.set("FileVersion", "0.7.4");
        res.set("ProductVersion", "0.7.4");
        res.compile()?;
    }
    println!("cargo:rerun-if-changed=ui/app.slint");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.png");
    Ok(())
}
