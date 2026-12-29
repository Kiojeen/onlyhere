fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // The picture that Explorer shows for both programs.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        winresource::WindowsResource::new().set_icon("assets/icon.ico").compile().expect("assets/icon.ico");
    }
    #[cfg(feature = "gui")]
    slint_build::compile_with_config("ui/window.slint", slint_build::CompilerConfiguration::new().with_style("fluent".into())).expect("ui/window.slint");
}
