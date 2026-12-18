fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/main.slint", config).expect("slint compile");

    // speech recognition lies in DLLs next to the exe: loaded only when it is first needed, so the
    // program starts without them too (the portable exe alone)
    if std::env::var_os("CARGO_FEATURE_LOCAL_STT").is_some() {
        println!("cargo:rustc-link-arg=/DELAYLOAD:sherpa-onnx-c-api.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }

    // exe icon + version info (shown in Explorer, taskbar pins, task manager)
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icon.ico");
        res.set("ProductName", "Nortex Assist");
        res.set("FileDescription", "Nortex Assist");
        res.set("CompanyName", "Nortex");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the exe icon: {e}");
        }
    }
}
