fn main() {
    println!("cargo:rerun-if-env-changed=PIRI_UPDATE_TOKEN");
    slint_build::compile("ui/app.slint").expect("interfaccia non valida");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/piri.ico")
            .set("ProductName", "PIRI")
            .set("FileDescription", "PIRI")
            .compile()
            .expect("risorse Windows non valide");
    }
}
