use std::path::PathBuf;
use std::process::ExitCode;

use uiprobe::prelude::*;

fn harness_window() -> Result<toloo_app::AppWindow, slint::PlatformError> {
    toloo_app::harness_window()
}

fn main() -> ExitCode {
    Harness::new()
        .sizes([(1120, 760), (900, 700), (640, 480)])
        .formats([Format::Markdown, Format::Html, Format::Text])
        .coverage(
            Coverage::scan(concat!(env!("CARGO_MANIFEST_DIR"), "/ui"))
                .allow_file("coverage_allow.toml")
                .gate_when(GateRule::Always),
        )
        .scenario("startup", |ctx| {
            let app = ctx.launch(harness_window)?;
            let labels = ctx.view(&app).labels();
            eprintln!("uiprobe labels: {} {:?}", labels.len(), labels);
            let ui_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/ui");
            let slint_files = std::fs::read_dir(ui_dir)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok())
                        .filter(|entry| {
                            entry.path().extension().is_some_and(|ext| ext == "slint")
                        })
                        .count()
                })
                .unwrap_or(0);
            eprintln!("uiprobe ui dir {ui_dir}: {slint_files} slint file(s)");
            ctx.sweep_at_sizes(&app, "startup");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("hooks", |ctx| {
            let app = ctx.launch(harness_window)?;
            let path = PathBuf::from("/tmp/toloo-uiprobe-input.txt");
            let save = PathBuf::from("/tmp/toloo-uiprobe-export.txt");
            std::fs::write(&path, "uiprobe import").expect("fixture file");
            ctx.hooks().queue_pick(path);
            ctx.hooks().queue_pick(save);
            toloo_app::harness_exercise_hooks();
            if !ctx.hooks().take_picker_failures().is_empty() {
                return Err(Finding::simple("hooks", "picker queue was not consumed"));
            }
            let writes = ctx.hooks().take_clipboard_writes();
            if !writes.iter().any(|text| text == "uiprobe clipboard") {
                return Err(Finding::simple("hooks", "clipboard write was not captured"));
            }
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("smoke", |ctx| {
            // Native dialogs are not hooked in the spike; deny the controls
            // that would invoke them.
            let smoke = Smoke::new("startup").deny([
                "Start relay host",
                "Export JSON",
                "Encrypted export",
            ]);
            ctx.smoke(smoke, |ctx| {
                for _ in 0..12 {
                    ctx.hooks().queue_cancel();
                }
                Ok(vec![ctx.launch(harness_window)?])
            });
            Ok(())
        })
        .run()
}
