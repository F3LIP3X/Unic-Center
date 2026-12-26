// Genera el icono del ejecutable a partir de src/logo.rs.
#[allow(dead_code)]
mod logo {
    include!("src/logo.rs");
}

fn main() {
    println!("cargo:rerun-if-changed=src/logo.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = out.join("app.ico");
    std::fs::write(&ico, logo::ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).unwrap();
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap());
    res.set("ProductName", "Unic Center");
    res.set("FileDescription", &format!("Unic Center {}.{}", env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")));
    res.set("CompanyName", "F3LIP3X");
    res.set("LegalCopyright", "F3LIP3X");
    res.set("OriginalFilename", "Unic Center.exe");
    res.compile().unwrap();
}
