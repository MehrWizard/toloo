fn main() {
    // The chat UI uses array lookup helpers for multi-select state.
    unsafe { std::env::set_var("SLINT_ENABLE_EXPERIMENTAL_FEATURES", "1") };
    let mut config = slint_build::CompilerConfiguration::new();
    if std::env::var_os("CARGO_FEATURE_UI_HARNESS").is_some() {
        config = config.with_debug_info(true);
    }
    slint_build::compile_with_config("ui/app.slint", config)
        .expect("failed to compile Slint UI");
}
