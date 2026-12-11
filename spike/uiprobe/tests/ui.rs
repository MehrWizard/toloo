use std::process::ExitCode;

use uiprobe::prelude::*;

fn harness_window() -> Result<toloo_app::AppWindow, slint::PlatformError> {
    toloo_app::harness_window()
}

fn main() -> ExitCode {
    Harness::new()
        .sizes([(1120, 760), (900, 700), (640, 480)])
        .formats([Format::Markdown, Format::Html, Format::Text])
        .scenario("startup", |ctx| {
            let app = ctx.launch(harness_window)?;
            ctx.sweep_at_sizes(&app, "startup");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("smoke", |ctx| {
            // Native dialogs are not hooked in the spike; deny the controls
            // that would invoke them.
            let smoke = Smoke::new("startup").deny([
                "Open file",
                "Save file",
                "Start relay host",
                "Export JSON",
                "Encrypted export",
            ]);
            ctx.smoke(smoke, |ctx| Ok(vec![ctx.launch(harness_window)?]));
            Ok(())
        })
        .run()
}
