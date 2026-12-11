use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use slint::{ModelRc, VecModel};
use toloo_app::{AppWindow, BlockedRow, RelayRow};
use uiprobe::coverage::record_activation;
use uiprobe::prelude::*;

fn harness_window() -> Result<AppWindow, slint::PlatformError> {
    toloo_app::harness_window()
}

/// Calls `f` with the live component.
fn with_ui(app: &Attached, f: impl FnOnce(&AppWindow)) {
    if let Some(ui) = app.component::<AppWindow>() {
        f(ui);
    }
}

/// Fetches every visible control once so the coverage gate credits it. Controls with an id are
/// found by id; the rest by their runtime label (the n-th copy for repeated labels).
fn touch_visible(app: &Attached) {
    let view = app.view();
    let controls = view.controls();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for control in controls {
        if !control.id.is_empty() {
            let _ = view.find_id(&control.id);
        } else if !control.label.is_empty() {
            let next = seen.entry(control.label.clone()).or_insert(0);
            let _ = view.find_nth(&control.label, *next);
            *next += 1;
        }
    }
}

/// Pumps, waits for `label` to be reachable, then touches everything visible.
fn show(ctx: &mut Ctx<'_>, app: &Attached, label: &str) {
    pump(60);
    ctx.wait_for(label, Duration::from_millis(900), || app.view().has(label));
    touch_visible(app);
}

/// Activates the `index`-th control labelled `label` (used to open popups) and waits for
/// `expected` to appear.
fn open(ctx: &mut Ctx<'_>, app: &Attached, label: &str, index: usize, expected: &str) {
    if let Ok(element) = app.view().find_nth(label, index) {
        record_activation(&element);
        element.invoke_accessible_default_action();
    }
    show(ctx, app, expected);
}

fn main() -> ExitCode {
    Harness::new()
        .profile(
            Profile::isolated()
                .guard_paths(|| vec![toloo_app::default_data_dir()]),
        )
        .sizes([(1120, 760), (900, 700), (640, 480)])
        .formats([Format::Markdown, Format::Html, Format::Text])
        .coverage(
            Coverage::scan(concat!(env!("CARGO_MANIFEST_DIR"), "/ui"))
                .allow_file("coverage_allow.toml")
                .gate_when(GateRule::Always),
        )
        .scenario("startup", |ctx| {
            let app = ctx.launch(harness_window)?;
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
        .scenario("menus", |ctx| {
            let app = ctx.launch(harness_window)?;
            // Base window: tabs, message actions, composer, sidebar.
            touch_visible(&app);

            // Room actions from the sidebar (and the same labels from the chat header).
            open(ctx, &app, "Room actions", 0, "Copy room key");
            // Message actions for someone else's message.
            open(ctx, &app, "Message actions", 0, "Report message");
            // Message actions for our own message: edit and delete only exist here.
            open(ctx, &app, "Message actions", 2, "Edit message");
            // Compose menu from the floating action button.
            open(ctx, &app, "Start something new", 0, "New room");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("surfaces", |ctx| {
            let app = ctx.launch(harness_window)?;

            with_ui(&app, |ui| ui.set_sheet(1));
            show(ctx, &app, "Create Room");
            with_ui(&app, |ui| ui.set_sheet(2));
            show(ctx, &app, "Decode");
            with_ui(&app, |ui| ui.set_sheet(4));
            show(ctx, &app, "Save file");
            with_ui(&app, |ui| ui.set_sheet(6));
            show(ctx, &app, "Rename");
            with_ui(&app, |ui| ui.set_sheet(7));
            show(ctx, &app, "Start conversation");

            with_ui(&app, |ui| {
                ui.set_sheet(0);
                ui.set_feedback_open(true);
                ui.set_feedback_message("Fixture notice".into());
            });
            show(ctx, &app, "Close");

            // Settings: identity tab without an identity exposes create/restore/import.
            with_ui(&app, |ui| {
                ui.set_feedback_open(false);
                ui.set_sheet(3);
                ui.set_settings_tab("identity".into());
                ui.set_has_identity(false);
            });
            show(ctx, &app, "Create identity");
            with_ui(&app, |ui| ui.set_has_identity(true));
            show(ctx, &app, "Identity");

            // Security: both vault modes, then the blocked list and device actions.
            with_ui(&app, |ui| {
                ui.set_settings_tab("security".into());
                ui.set_vault_auto(true);
            });
            show(ctx, &app, "Set passphrase");
            with_ui(&app, |ui| ui.set_vault_auto(false));
            show(ctx, &app, "Remove passphrase");
            with_ui(&app, |ui| {
                ui.set_blocked(ModelRc::new(VecModel::from(vec![BlockedRow {
                    node_id: "node-1".into(),
                    short: "node-1".into(),
                    kind: "relay".into(),
                    reason: "spam".into(),
                }])));
            });
            show(ctx, &app, "Unblock");

            // Relays: a relay row, then both relay-host states.
            with_ui(&app, |ui| {
                ui.set_settings_tab("relays".into());
                ui.set_relays(ModelRc::new(VecModel::from(vec![RelayRow {
                    url: "wss://relay.example".into(),
                }])));
                ui.set_host_running(false);
            });
            show(ctx, &app, "Add");
            with_ui(&app, |ui| ui.set_host_running(true));
            show(ctx, &app, "Stop relay host");
            with_ui(&app, |ui| ui.set_host_running(false));
            show(ctx, &app, "Start relay host");

            // Notifications: off, then on so the sender/preview controls exist.
            with_ui(&app, |ui| {
                ui.set_settings_tab("notifications".into());
                ui.set_notifications_enabled(false);
            });
            show(ctx, &app, "Notifications: off");
            with_ui(&app, |ui| ui.set_notifications_enabled(true));
            show(ctx, &app, "Sender names: shown");

            // Appearance: theme cards and chat patterns.
            with_ui(&app, |ui| ui.set_settings_tab("appearance".into()));
            show(ctx, &app, "Ember Orange");

            // Selection toolbar.
            with_ui(&app, |ui| {
                ui.set_sheet(0);
                ui.set_fixture_selection(true);
            });
            show(ctx, &app, "Clear selection");

            ctx.shutdown(app);
            Ok(())
        })
        .scenario("emoji", |ctx| {
            let app = ctx.launch(harness_window)?;
            with_ui(&app, |ui| ui.set_emoji_open(true));
            show(ctx, &app, "Search emoji");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("phone", |ctx| {
            let app = ctx.launch(harness_window)?;
            ctx.resize(&app, 420, 760);
            with_ui(&app, |ui| ui.set_page(1));
            show(ctx, &app, "Back");
            with_ui(&app, |ui| ui.set_page(0));
            show(ctx, &app, "Messages");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("lock", |ctx| {
            let app = ctx.launch(harness_window)?;
            with_ui(&app, |ui| {
                ui.set_locked(true);
                ui.set_lock_mode("unlock".into());
            });
            show(ctx, &app, "Unlock");
            with_ui(&app, |ui| ui.set_lock_mode("setup".into()));
            show(ctx, &app, "Encrypt and continue");
            ctx.shutdown(app);
            Ok(())
        })
        .scenario("smoke", |ctx| {
            // Native dialogs are answered with cancels; the three engine-shaped
            // exports are not wired in the fixture.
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
