fn main() {
    slint_build::compile("ui/app.slint").expect("interfaccia non valida");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/piri.ico")
            .set("ProductName", "PIRI")
            .set("FileDescription", "PIRI - controllo dei propri PC tramite Tailscale")
            .compile()
            .expect("risorse Windows non valide");
    }
}
