//! Toloo application: Slint UI over the native toloo-lib engine.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use toloo_lib::avatar::AvatarSpec;

mod emoji_data;
mod engine;
mod platform;
mod pool_lock;
mod relay_host;

#[cfg(target_os = "android")]
mod android_relay;

slint::include_modules!();

#[cfg(target_os = "android")]
static JAVA_VM: std::sync::atomic::AtomicPtr<std::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

#[cfg(target_os = "android")]
static ACTIVITY_CLASS: Mutex<Option<jni::objects::GlobalRef>> = Mutex::new(None);

#[cfg(target_os = "android")]
fn cache_activity_class(app: &slint::android::AndroidApp) {
    use jni::objects::JObject;
    use std::sync::atomic::Ordering;
    let vm = JAVA_VM.load(Ordering::Acquire);
    if vm.is_null() {
        return;
    }
    // SAFETY: the VM pointer comes from AndroidApp and remains valid for the
    // lifetime of the process.
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(vm.cast::<jni::sys::JavaVM>()) }) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    // SAFETY: activity_as_ptr is a valid JNI local reference for this call.
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    let Ok(class) = env.get_object_class(&activity) else {
        return;
    };
    let Ok(global) = env.new_global_ref(&class) else {
        return;
    };
    if let Ok(mut slot) = ACTIVITY_CLASS.lock() {
        *slot = Some(global);
    }
}

#[cfg(target_os = "android")]
fn with_activity<R>(f: impl FnOnce(&mut jni::JNIEnv, &jni::objects::JClass) -> R) -> Option<R> {
    use jni::objects::JClass;
    use std::sync::atomic::Ordering;
    let vm = JAVA_VM.load(Ordering::Acquire);
    if vm.is_null() {
        return None;
    }
    // SAFETY: the VM pointer comes from AndroidApp and remains valid for the
    // lifetime of the process.
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(vm.cast::<jni::sys::JavaVM>()) }) else {
        return None;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return None;
    };
    let guard = ACTIVITY_CLASS.lock().ok()?;
    let global = guard.as_ref()?;
    // SAFETY: the global reference keeps the class alive for this call.
    let class = unsafe { JClass::from_raw(global.as_obj().as_raw() as jni::sys::jclass) };
    let result = f(&mut env, &class);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    Some(result)
}

#[cfg(target_os = "android")]
fn call_activity(method: &str) {
    use jni::signature::{Primitive, ReturnType};
    let _ = with_activity(|env, class| {
        let Ok(method_id) = env.get_static_method_id(class, method, "()V") else {
            return;
        };
        // SAFETY: method_id was resolved from this exact jclass.
        let _ = unsafe {
            env.call_static_method_unchecked(
                class,
                method_id,
                ReturnType::Primitive(Primitive::Void),
                &[],
            )
        };
    });
}

#[cfg(target_os = "android")]
fn android_call_string(method: &str, value: &str) {
    use jni::objects::JValue;
    use jni::signature::{Primitive, ReturnType};
    let _ = with_activity(|env, class| {
        let Ok(value) = env.new_string(value) else {
            return;
        };
        let Ok(method_id) = env.get_static_method_id(class, method, "(Ljava/lang/String;)V") else {
            return;
        };
        let args = [JValue::Object(&value).as_jni()];
        // SAFETY: method_id was resolved from this exact jclass.
        let _ = unsafe {
            env.call_static_method_unchecked(
                class,
                method_id,
                ReturnType::Primitive(Primitive::Void),
                &args,
            )
        };
        let _ = env.delete_local_ref(value);
    });
}

#[cfg(target_os = "android")]
fn android_call_strings(method: &str, first: &str, second: &str) {
    use jni::objects::JValue;
    use jni::signature::{Primitive, ReturnType};
    let _ = with_activity(|env, class| {
        let (Ok(first), Ok(second)) = (env.new_string(first), env.new_string(second)) else {
            return;
        };
        let Ok(method_id) =
            env.get_static_method_id(class, method, "(Ljava/lang/String;Ljava/lang/String;)V")
        else {
            return;
        };
        let args = [
            JValue::Object(&first).as_jni(),
            JValue::Object(&second).as_jni(),
        ];
        // SAFETY: method_id was resolved from this exact jclass.
        let _ = unsafe {
            env.call_static_method_unchecked(
                class,
                method_id,
                ReturnType::Primitive(Primitive::Void),
                &args,
            )
        };
        let _ = env.delete_local_ref(first);
        let _ = env.delete_local_ref(second);
    });
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_TolooActivity_nativeOnFilePicked(
    mut env: jni::JNIEnv,
    _this: jni::objects::JObject,
    text: jni::objects::JString,
) {
    let value: String = env.get_string(&text).map(Into::into).unwrap_or_default();
    platform::set_file_event(platform::FileEvent::Opened(value));
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_TolooActivity_nativeOnFileStatus(
    mut env: jni::JNIEnv,
    _this: jni::objects::JObject,
    text: jni::objects::JString,
) {
    let value: String = env.get_string(&text).map(Into::into).unwrap_or_default();
    platform::set_file_event(platform::FileEvent::Status(value));
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_TolooActivity_nativeOnAttachment(
    mut env: jni::JNIEnv,
    _this: jni::objects::JObject,
    path: jni::objects::JString,
    name: jni::objects::JString,
    mime: jni::objects::JString,
) {
    let path: String = env.get_string(&path).map(Into::into).unwrap_or_default();
    let name: String = env.get_string(&name).map(Into::into).unwrap_or_default();
    let mime: String = env.get_string(&mime).map(Into::into).unwrap_or_default();
    platform::set_file_event(platform::FileEvent::Attachment(
        platform::PickedAttachment {
            path: PathBuf::from(path),
            name,
            mime,
            temporary: true,
        },
    ));
}

#[cfg(target_os = "android")]
static FRAME_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "android")]
static CONTENT_SNAPSHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(target_os = "android")]
static CONTENT_NOTIFIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "android")]
fn maybe_notify_content() {
    use std::sync::atomic::Ordering;
    if FRAME_READY.load(Ordering::Acquire)
        && CONTENT_SNAPSHOT.load(Ordering::Acquire)
        && !CONTENT_NOTIFIED.swap(true, Ordering::AcqRel)
    {
        call_activity("contentReady");
    }
}

fn notify_native_ready() {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::Ordering;
        static NOTIFIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if NOTIFIED.swap(true, Ordering::Relaxed) {
            return;
        }
        FRAME_READY.store(true, Ordering::Release);
        call_activity("nativeReady");
        maybe_notify_content();
    }
}

fn notify_content_snapshot() {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::Ordering;
        CONTENT_SNAPSHOT.store(true, Ordering::Release);
        maybe_notify_content();
    }
}

static NOTIFIED_ROOMS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

fn maybe_notify(
    room_id: &str,
    room_name: &str,
    messages: &[engine::MessageView],
    enabled: bool,
    show_sender: bool,
    show_preview: bool,
) {
    if !enabled || room_id.is_empty() {
        return;
    }
    let Some(latest) = messages.iter().rev().find(|message| !message.mine) else {
        return;
    };
    let Ok(mut guard) = NOTIFIED_ROOMS.lock() else {
        return;
    };
    let seen = guard.get_or_insert_with(HashMap::new);
    if let Some(previous) = seen.get(room_id) {
        if previous != &latest.eid {
            let title = if show_sender {
                format!("Toloo · {room_name} · {}", latest.author)
            } else {
                format!("Toloo · {room_name}")
            };
            let body = if show_preview {
                latest.body.clone()
            } else {
                "New message".to_owned()
            };
            platform::notify_message(&title, &body);
        }
    }
    seen.insert(room_id.to_owned(), latest.eid.clone());
}

fn migrate_legacy_dir(old: PathBuf, new: PathBuf) -> PathBuf {
    if new.exists() || !old.exists() {
        return new;
    }
    if std::fs::rename(&old, &new).is_ok() {
        new
    } else {
        old
    }
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(feature = "ui-harness")]
    if let Some(path) = uiprobe_hooks::paths::data_dir() {
        return path;
    }
    if let Some(path) =
        std::env::var_os("TOLOO_APP_DATA_DIR").or_else(|| std::env::var_os("TOLOO_NATIVE_DATA_DIR"))
    {
        return PathBuf::from(path);
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let base = PathBuf::from(appdata);
            return migrate_legacy_dir(base.join("toloo-native"), base.join("toloo-app"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let base = PathBuf::from(home)
                .join("Library")
                .join("Application Support");
            return migrate_legacy_dir(base.join("toloo-native"), base.join("toloo-app"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
            let base = PathBuf::from(data_home);
            return migrate_legacy_dir(base.join("toloo-native"), base.join("toloo-app"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            let base = PathBuf::from(home).join(".local").join("share");
            return migrate_legacy_dir(base.join("toloo-native"), base.join("toloo-app"));
        }
    }
    migrate_legacy_dir(PathBuf::from(".toloo-native"), PathBuf::from(".toloo-app"))
}

fn is_error_status(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("error") || lower.contains("failed") || lower.contains("could not")
}

fn set_status(ui: &AppWindow, message: &str) {
    ui.set_status(message.into());
    if is_error_status(message) {
        if ui.get_feedback_message().as_str() != message {
            ui.set_feedback_message(message.into());
            ui.set_feedback_open(true);
        }
    } else if !ui.get_feedback_open() {
        ui.set_feedback_message("".into());
    }
}

fn export_filename(kind: &str) -> String {
    match kind {
        "invite" => "toloo-invite.toloo",
        "messages" => "toloo-messages.toloo",
        "identity" => "toloo-identity.json",
        "encrypted-identity" => "toloo-identity.toloo-key",
        _ => "toloo-export.txt",
    }
    .to_owned()
}

fn avatar_for(public_key: &str) -> (String, i32) {
    match AvatarSpec::from_pubkey_b64(public_key) {
        Ok(spec) => (spec.to_svg_path(), spec.palette as i32),
        Err(_) => (String::new(), 0),
    }
}

struct UiState {
    messages: Rc<VecModel<MessageRow>>,
    rooms: Rc<VecModel<RoomRow>>,
    dm_rows: Rc<VecModel<DmRow>>,
    relays: Rc<VecModel<RelayRow>>,
    blocked: Rc<VecModel<BlockedRow>>,
    avatars: HashMap<String, (String, i32)>,
    drafts: HashMap<String, String>,
    scroll: HashMap<String, (f32, bool)>,
    last_revision: u64,
    active_key: String,
    fixture_edit_pending: bool,
}

impl UiState {
    fn new(ui: &AppWindow) -> Self {
        let messages = Rc::new(VecModel::from(Vec::new()));
        let rooms = Rc::new(VecModel::from(Vec::new()));
        let dm_rows = Rc::new(VecModel::from(Vec::new()));
        let relays = Rc::new(VecModel::from(Vec::new()));
        let blocked = Rc::new(VecModel::from(Vec::new()));
        ui.set_messages(ModelRc::new(messages.clone()));
        ui.set_rooms(ModelRc::new(rooms.clone()));
        ui.set_dm_rows(ModelRc::new(dm_rows.clone()));
        ui.set_relays(ModelRc::new(relays.clone()));
        ui.set_blocked(ModelRc::new(blocked.clone()));
        Self {
            messages,
            rooms,
            dm_rows,
            relays,
            blocked,
            avatars: HashMap::new(),
            drafts: HashMap::new(),
            scroll: HashMap::new(),
            last_revision: 0,
            active_key: String::new(),
            fixture_edit_pending: std::env::var_os("TOLOO_UI_FIXTURE_EDIT").is_some(),
        }
    }

    fn avatar(&mut self, public_key: &str) -> (String, i32) {
        if let Some(value) = self.avatars.get(public_key) {
            return value.clone();
        }
        let value = avatar_for(public_key);
        self.avatars.insert(public_key.to_owned(), value.clone());
        value
    }
}

fn reconcile<T: Clone + 'static>(
    model: &VecModel<T>,
    rows: Vec<T>,
    force: bool,
    id: impl Fn(&T) -> String,
) {
    if force {
        model.set_vec(rows);
        return;
    }
    let desired_len = rows.len();
    let desired: Vec<String> = rows.iter().map(&id).collect();
    for index in (0..model.row_count()).rev() {
        let keep = model
            .row_data(index)
            .map(|row| desired.iter().any(|value| value == &id(&row)))
            .unwrap_or(false);
        if !keep {
            model.remove(index);
        }
    }
    for (index, row) in rows.into_iter().enumerate() {
        let row_id = id(&row);
        if let Some(current) = model.row_data(index) {
            if id(&current) == row_id {
                model.set_row_data(index, row);
                continue;
            }
            if let Some(found) = (index + 1..model.row_count()).find(|candidate| {
                model.row_data(*candidate).map(|item| id(&item)) == Some(row_id.clone())
            }) {
                model.remove(found);
            }
            model.insert(index, row);
        } else {
            model.insert(index, row);
        }
    }
    while model.row_count() > desired_len {
        model.remove(model.row_count() - 1);
    }
}

fn apply_snapshot(ui: &AppWindow, state: &mut UiState, snapshot: engine::Snapshot) {
    if snapshot.revision < state.last_revision {
        return;
    }
    state.last_revision = snapshot.revision;
    let active_changed = snapshot.active_key != state.active_key;
    if active_changed {
        if !state.active_key.is_empty() {
            state
                .drafts
                .insert(state.active_key.clone(), ui.get_message_input().to_string());
        }
        let draft = state
            .drafts
            .get(&snapshot.active_key)
            .cloned()
            .unwrap_or_default();
        ui.set_message_input(draft.into());
        let (scroll_y, scroll_bottom) = state
            .scroll
            .get(&snapshot.active_key)
            .copied()
            .unwrap_or((0.0, true));
        ui.set_scroll_restore_y(scroll_y);
        ui.set_scroll_restore_bottom(scroll_bottom);
        state.active_key = snapshot.active_key.clone();
    }
    let notify_room_id = snapshot.active_room_id.clone();
    let notify_room_name = snapshot.active_room.clone();
    maybe_notify(
        &notify_room_id,
        &notify_room_name,
        &snapshot.messages,
        snapshot.notifications_enabled,
        snapshot.notify_sender,
        snapshot.notify_preview,
    );
    ui.set_has_identity(snapshot.has_identity);
    ui.set_vault_auto(snapshot.vault_auto);
    ui.set_identity_label(snapshot.identity_label.into());
    ui.set_identity_initial(snapshot.identity_initial.into());
    let (identity_avatar_path, identity_avatar_palette) = state.avatar(&snapshot.identity_sig_pub);
    ui.set_identity_avatar_path(identity_avatar_path.into());
    ui.set_identity_avatar_palette(identity_avatar_palette);
    ui.set_identity_sig_pub(snapshot.identity_sig_pub.into());
    ui.set_identity_enc_pub(snapshot.identity_enc_pub.into());
    set_status(ui, &snapshot.status);
    ui.set_network_label(snapshot.network_label.into());
    ui.set_socks5(snapshot.socks5.into());
    let (room_avatar_path, room_avatar_palette) = state.avatar(&snapshot.active_room_id);
    ui.set_active_room(snapshot.active_room.into());
    ui.set_active_room_id(snapshot.active_room_id.into());
    ui.set_room_key(snapshot.room_key.into());
    ui.set_room_initial(snapshot.room_initial.into());
    ui.set_room_avatar_path(room_avatar_path.into());
    ui.set_room_avatar_palette(room_avatar_palette);
    ui.set_room_has_key(snapshot.room_has_key);
    ui.set_members_label(snapshot.members_label.into());
    let (active_dm_avatar_path, active_dm_avatar_palette) = state.avatar(&snapshot.active_dm);
    ui.set_active_dm(snapshot.active_dm.into());
    ui.set_active_dm_name(snapshot.active_dm_name.into());
    ui.set_active_dm_initial(snapshot.active_dm_initial.into());
    ui.set_active_dm_key(snapshot.active_dm_key.into());
    ui.set_active_dm_avatar_path(active_dm_avatar_path.into());
    ui.set_active_dm_avatar_palette(active_dm_avatar_palette);
    if ui.get_sheet() == 6 && ui.get_selected_room_id().is_empty() {
        ui.set_selected_room_id(ui.get_active_room_id());
        ui.set_selected_room_name(ui.get_active_room());
        ui.set_selected_room_has_key(ui.get_room_has_key());
    }
    ui.set_rtl(snapshot.rtl);
    ui.set_notifications_enabled(snapshot.notifications_enabled);
    ui.set_notify_sender(snapshot.notify_sender);
    ui.set_notify_preview(snapshot.notify_preview);
    ui.set_latency_ms(snapshot.latency_ms);
    ui.set_theme(snapshot.theme.into());
    ui.set_chat_pattern(snapshot.chat_pattern.into());
    ui.set_animations(snapshot.animations);
    ui.set_host_running(snapshot.host_running);
    ui.set_host_auto_start(snapshot.host_auto_start);
    ui.set_host_address(snapshot.host_address.into());
    ui.set_host_connections(snapshot.host_connections);
    ui.set_host_port(snapshot.host_port.into());
    ui.set_locked(snapshot.locked);
    ui.set_lock_mode(snapshot.lock_mode.into());
    ui.set_lock_error(snapshot.lock_error.into());
    if !snapshot.locked {
        ui.set_lock_passphrase("".into());
        ui.set_lock_confirm("".into());
    }
    ui.set_warming(snapshot.warming);
    ui.set_export_text(snapshot.export_text.into());
    ui.set_export_kind(snapshot.export_kind.into());

    let relays: Vec<RelayRow> = snapshot
        .relays
        .into_iter()
        .map(|relay| RelayRow {
            url: relay.url.into(),
        })
        .collect();
    reconcile(&state.relays, relays, false, |row| row.url.to_string());

    let blocked: Vec<BlockedRow> = snapshot
        .blocked
        .into_iter()
        .map(|blocked| BlockedRow {
            node_id: blocked.node_pub.into(),
            short: blocked.short.into(),
            kind: blocked.kind.into(),
            reason: blocked.reason.into(),
        })
        .collect();
    reconcile(&state.blocked, blocked, false, |row| {
        row.node_id.to_string()
    });

    let mut chat_rows: Vec<RoomRow> = snapshot
        .rooms
        .into_iter()
        .map(|room| {
            let (avatar_path, avatar_palette) = state.avatar(&room.room_id);
            RoomRow {
                room_id: room.room_id.into(),
                peer_id: "".into(),
                kind: "room".into(),
                display_name: room.display_name.into(),
                initial: room.initial.into(),
                avatar_path: avatar_path.into(),
                avatar_palette,
                selected: room.selected,
                has_key: room.has_key,
                preview: room.preview.into(),
                time_label: room.time_label.into(),
                timestamp: room.latest_ts as f32,
                unread: room.unread,
                member_count: room.member_count,
            }
        })
        .collect();

    let dm_rows: Vec<DmRow> = snapshot
        .dm_rows
        .into_iter()
        .map(|dm| {
            let (avatar_path, avatar_palette) = state.avatar(&dm.peer_id);
            chat_rows.push(RoomRow {
                room_id: dm.peer_id.clone().into(),
                peer_id: dm.peer_id.clone().into(),
                kind: "dm".into(),
                display_name: dm.display_name.clone().into(),
                initial: dm.initial.clone().into(),
                avatar_path: avatar_path.clone().into(),
                avatar_palette,
                selected: dm.selected,
                has_key: false,
                preview: dm.preview.clone().into(),
                time_label: dm.time_label.clone().into(),
                timestamp: dm.latest_ts as f32,
                unread: dm.unread,
                member_count: 0,
            });
            DmRow {
                peer_id: dm.peer_id.into(),
                display_name: dm.display_name.into(),
                initial: dm.initial.into(),
                avatar_path: avatar_path.into(),
                avatar_palette,
                preview: dm.preview.into(),
                time_label: dm.time_label.into(),
                unread: dm.unread,
                selected: dm.selected,
            }
        })
        .collect();
    chat_rows.sort_by(|a, b| {
        b.timestamp
            .partial_cmp(&a.timestamp)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.display_name.as_str().cmp(b.display_name.as_str()))
    });
    reconcile(&state.rooms, chat_rows, false, |row| {
        format!("{}:{}", row.kind, row.room_id)
    });
    reconcile(&state.dm_rows, dm_rows, false, |row| {
        row.peer_id.to_string()
    });

    let messages: Vec<MessageRow> = snapshot
        .messages
        .into_iter()
        .map(|message| {
            let (avatar_path, avatar_palette) = state.avatar(&message.author_id);
            MessageRow {
                eid: message.eid.into(),
                author: message.author.into(),
                author_id: message.author_id.into(),
                author_initial: message.author_initial.into(),
                avatar_path: avatar_path.into(),
                avatar_palette,
                body: message.body.into(),
                clock: message.clock.into(),
                mine: message.mine,
                committed: message.committed,
                status: message.status.into(),
                day_label: message.day_label.into(),
                new_day: message.new_day,
                grouped: message.grouped,
                edited: message.edited,
                reactions: ModelRc::new(VecModel::from(
                    message
                        .reactions
                        .into_iter()
                        .map(|reaction| ReactionRow {
                            emoji: reaction.emoji.into(),
                            count: reaction.count,
                            mine: reaction.mine,
                        })
                        .collect::<Vec<_>>(),
                )),
                attachment_hash: message.attachment_hash.into(),
                attachment_name: message.attachment_name.into(),
                attachment_mime: message.attachment_mime.into(),
                attachment_size: message.attachment_size.into(),
            }
        })
        .collect();
    reconcile(&state.messages, messages, active_changed, |row| {
        row.eid.to_string()
    });
    if state.fixture_edit_pending && state.messages.row_count() > 0 {
        ui.set_fixture_edit(true);
        state.fixture_edit_pending = false;
    }

    if !ui.get_warming() {
        notify_content_snapshot();
    }
}

fn start_engine(
    data_dir: PathBuf,
) -> Result<(
    mpsc::Sender<engine::Command>,
    mpsc::Receiver<engine::Snapshot>,
)> {
    let (command_tx, command_rx) = mpsc::channel();
    let (update_tx, update_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("toloo-engine".to_owned())
        .spawn(move || engine::run(data_dir, command_rx, update_tx))?;
    Ok((command_tx, update_rx))
}

#[cfg(test)]
mod tests {
    use super::{migrate_legacy_dir, reconcile};
    use slint::{Model, VecModel};
    use std::fs;

    #[derive(Clone, Debug, PartialEq)]
    struct Row {
        id: String,
        value: i32,
    }

    fn row(id: &str, value: i32) -> Row {
        Row {
            id: id.to_owned(),
            value,
        }
    }

    #[test]
    fn reconciles_rows_by_id() {
        let model = VecModel::from(vec![row("a", 1), row("b", 2), row("c", 3)]);
        reconcile(
            &model,
            vec![row("b", 20), row("c", 3), row("d", 4)],
            false,
            |r| r.id.clone(),
        );
        assert_eq!(model.row_count(), 3);
        assert_eq!(model.row_data(0), Some(row("b", 20)));
        assert_eq!(model.row_data(1), Some(row("c", 3)));
        assert_eq!(model.row_data(2), Some(row("d", 4)));

        reconcile(&model, vec![row("d", 4), row("b", 21)], false, |r| {
            r.id.clone()
        });
        assert_eq!(model.row_count(), 2);
        assert_eq!(model.row_data(0), Some(row("d", 4)));
        assert_eq!(model.row_data(1), Some(row("b", 21)));
    }

    #[test]
    fn force_reconcile_replaces_the_list() {
        let model = VecModel::from(vec![row("a", 1), row("b", 2)]);
        reconcile(&model, vec![row("z", 9)], true, |r| r.id.clone());
        assert_eq!(model.row_count(), 1);
        assert_eq!(model.row_data(0), Some(row("z", 9)));
    }

    #[test]
    fn migrates_legacy_data_dir() {
        let root = std::env::temp_dir().join(format!("toloo-app-migration-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let legacy = root.join("toloo-native");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("config.json"), "{}").unwrap();

        let migrated = migrate_legacy_dir(legacy.clone(), root.join("toloo-app"));
        assert_eq!(migrated, root.join("toloo-app"));
        assert!(migrated.join("config.json").exists());
        assert!(!legacy.exists());

        let _ = fs::remove_dir_all(&root);
    }
}

fn run_ui(
    command_tx: mpsc::Sender<engine::Command>,
    update_rx: mpsc::Receiver<engine::Snapshot>,
) -> Result<()> {
    let ui = AppWindow::new()?;
    if std::env::var_os("TOLOO_UI_TEST_NOTIFICATION").is_some() {
        platform::notify_message("Toloo synthetic test", "Notification path OK");
    }
    #[cfg(not(target_os = "android"))]
    if let Ok(mode) = std::env::var("TOLOO_UI_TEST_FILE_DIALOG") {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1_200));
            let result = if mode == "save" {
                platform::save_text_file("toloo-test.txt", "synthetic export")
            } else {
                platform::open_text_file()
            };
            eprintln!("[toloo] synthetic file dialog result: {result:?}");
        });
    }
    if let Ok(tab) = std::env::var("TOLOO_UI_SETTINGS_TAB") {
        ui.set_settings_tab(tab.into());
        ui.set_sheet(3);
    }
    let ui_state = Rc::new(RefCell::new(UiState::new(&ui)));

    let emoji_categories = emoji_data::CATEGORIES
        .iter()
        .map(|category| EmojiCategoryRow {
            id: category.id.into(),
            title: category.title.into(),
            glyph: category.glyph.into(),
        })
        .collect::<Vec<_>>();
    ui.set_emoji_categories(ModelRc::new(VecModel::from(emoji_categories)));
    let emoji_results: Rc<VecModel<slint::SharedString>> = Rc::new(VecModel::from(
        emoji_data::search("smileys", "")
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ));
    ui.set_emoji_results(ModelRc::new(emoji_results.clone()));
    ui.on_search_emoji(move |query, category| {
        emoji_results.set_vec(
            emoji_data::search(category.as_str(), query.as_str())
                .into_iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        );
    });

    let scroll_state = Rc::clone(&ui_state);
    ui.on_save_scroll(move |key, y, bottom| {
        if !key.is_empty() {
            scroll_state
                .borrow_mut()
                .scroll
                .insert(key.to_string(), (y, bottom));
        }
    });

    let tx = command_tx.clone();
    ui.on_unlock_config(move |passphrase| {
        let _ = tx.send(engine::Command::UnlockConfig(passphrase.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_setup_config(move |passphrase| {
        let _ = tx.send(engine::Command::SetupConfig(passphrase.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_set_vault_passphrase(move |passphrase| {
        let _ = tx.send(engine::Command::SetVaultPassphrase(
            passphrase.to_string(),
        ));
    });
    let tx = command_tx.clone();
    ui.on_remove_vault_passphrase(move || {
        let _ = tx.send(engine::Command::RemoveVaultPassphrase);
    });
    let tx = command_tx.clone();
    ui.on_create_identity(move || {
        let _ = tx.send(engine::Command::CreateIdentity);
    });
    let tx = command_tx.clone();
    ui.on_restore_identity(move |sig_seed, enc_priv| {
        let _ = tx.send(engine::Command::RestoreIdentity {
            sig_seed: sig_seed.to_string(),
            enc_priv: enc_priv.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_add_relay(move |url| {
        let _ = tx.send(engine::Command::AddRelay(url.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_set_socks5(move |value| {
        let _ = tx.send(engine::Command::SetSocks5(value.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_create_room(move |name| {
        let _ = tx.send(engine::Command::CreateRoom(name.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_join_room(move |invite| {
        let _ = tx.send(engine::Command::JoinRoom(invite.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_select_room(move |room_id| {
        let _ = tx.send(engine::Command::SelectRoom(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_sync_now(move || {
        let _ = tx.send(engine::Command::Sync);
    });
    let tx = command_tx.clone();
    ui.on_sync_room(move |room_id| {
        let _ = tx.send(engine::Command::SyncRoom(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_send_message(move |body| {
        let _ = tx.send(engine::Command::SendMessage(body.to_string()));
    });
    let attach_tx = command_tx.clone();
    let attach_weak = ui.as_weak();
    ui.on_attach_file(move || {
        let result = platform::pick_attachment();
        match result {
            Ok(Some(file)) => {
                let _ = attach_tx.send(engine::Command::SendAttachment {
                    name: file.name,
                    mime: file.mime,
                    path: file.path,
                    temporary: file.temporary,
                });
            }
            Ok(None) => {}
            Err(error) => {
                if let Some(ui) = attach_weak.upgrade() {
                    set_status(&ui, &format!("Could not attach file: {error:#}"));
                }
            }
        }
    });
    let download_tx = command_tx.clone();
    ui.on_download_attachment(move |hash, name| {
        let _ = download_tx.send(engine::Command::DownloadAttachment {
            hash: hash.to_string(),
            name: name.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_add_dm_contact(move |sig_pub, enc_pub, name| {
        let _ = tx.send(engine::Command::AddDmContact {
            sig_pub: sig_pub.to_string(),
            enc_pub: enc_pub.to_string(),
            name: name.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_select_dm(move |peer| {
        let _ = tx.send(engine::Command::SelectDm(peer.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_clear_active_dm(move || {
        let _ = tx.send(engine::Command::ClearActiveDm);
    });
    let tx = command_tx.clone();
    ui.on_sync_dms(move || {
        let _ = tx.send(engine::Command::SyncDms);
    });
    let tx = command_tx.clone();
    ui.on_send_dm(move |body| {
        let _ = tx.send(engine::Command::SendDm(body.to_string()));
    });
    ui.on_cancel_transfer(engine::cancel_transfer);
    let tx = command_tx.clone();
    ui.on_search_changed(move |query| {
        let _ = tx.send(engine::Command::SetSearch(query.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_load_identity_json(move |json| {
        let _ = tx.send(engine::Command::LoadIdentityJson(json.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_export_identity(move || {
        let _ = tx.send(engine::Command::ExportIdentity);
    });
    let tx = command_tx.clone();
    ui.on_export_encrypted_identity(move |passphrase| {
        let _ = tx.send(engine::Command::ExportEncryptedIdentity(
            passphrase.to_string(),
        ));
    });
    let tx = command_tx.clone();
    ui.on_load_encrypted_identity(move |blob, passphrase| {
        let _ = tx.send(engine::Command::LoadEncryptedIdentity {
            blob: blob.to_string(),
            passphrase: passphrase.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_remove_identity(move || {
        let _ = tx.send(engine::Command::RemoveIdentity);
    });
    let tx = command_tx.clone();
    ui.on_remove_relay(move |url| {
        let _ = tx.send(engine::Command::RemoveRelay(url.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_import_discovery(move |input| {
        let _ = tx.send(engine::Command::ImportDiscovery(input.to_string()));
    });
    let open_weak = ui.as_weak();
    ui.on_open_file(move || match platform::open_text_file() {
        Ok(Some(text)) => {
            if let Some(ui) = open_weak.upgrade() {
                ui.set_import_input(text.into());
            }
        }
        Ok(None) => {}
        Err(error) => {
            if let Some(ui) = open_weak.upgrade() {
                set_status(&ui, &format!("Could not open file: {error:#}"));
            }
        }
    });
    let save_weak = ui.as_weak();
    ui.on_save_file(move |text, kind| {
        let name = export_filename(kind.as_str());
        let message = match platform::save_text_file(&name, text.as_str()) {
            Ok(Some(path)) => format!("Saved to {path}"),
            Ok(None) => "Choose a destination for the export".to_owned(),
            Err(error) => format!("Could not save file: {error:#}"),
        };
        if let Some(ui) = save_weak.upgrade() {
            set_status(&ui, &message);
        }
    });
    let tx = command_tx.clone();
    ui.on_export_invite(move |room_id| {
        let _ = tx.send(engine::Command::ExportInvite(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_export_messages(move |room_id| {
        let _ = tx.send(engine::Command::ExportMessages(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_rename_room(move |room_id, name| {
        let _ = tx.send(engine::Command::RenameRoom {
            room_id: room_id.to_string(),
            name: name.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_leave_room(move |room_id| {
        let _ = tx.send(engine::Command::LeaveRoom(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_remove_room(move |room_id| {
        let _ = tx.send(engine::Command::RemoveRoom(room_id.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_delete_message(move |room_id, target| {
        let _ = tx.send(engine::Command::DeleteMessage {
            room_id: room_id.to_string(),
            target: target.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_flag_message(move |room_id, target, category| {
        let _ = tx.send(engine::Command::FlagMessage {
            room_id: room_id.to_string(),
            target: target.to_string(),
            category: category.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_block_node(move |node_pub, kind, reason| {
        let _ = tx.send(engine::Command::BlockNode {
            node_pub: node_pub.to_string(),
            kind: kind.to_string(),
            reason: reason.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_unblock_node(move |node_pub| {
        let _ = tx.send(engine::Command::UnblockNode(node_pub.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_attest_node(move |target, level| {
        let _ = tx.send(engine::Command::AttestNode {
            target: target.to_string(),
            level: level.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_start_host(move |port, proto| {
        let _ = tx.send(engine::Command::StartHost {
            port: port.trim().parse().unwrap_or(0),
            proto: proto.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_stop_host(move || {
        let _ = tx.send(engine::Command::StopHost);
    });
    let tx = command_tx.clone();
    ui.on_set_host_auto_start(move |enabled, port, proto| {
        let _ = tx.send(engine::Command::SetHostAutoStart {
            enabled,
            port: port.to_string(),
            proto: proto.to_string(),
        });
    });
    let tx = command_tx.clone();
    ui.on_set_notifications(move |enabled| {
        if enabled {
            platform::enable_notifications();
        }
        let _ = tx.send(engine::Command::SetNotifications(enabled));
    });
    let tx = command_tx.clone();
    ui.on_set_rtl(move |enabled| {
        let _ = tx.send(engine::Command::SetRtl(enabled));
    });
    let tx = command_tx.clone();
    ui.on_set_notify_sender(move |enabled| {
        let _ = tx.send(engine::Command::SetNotifySender(enabled));
    });
    let tx = command_tx.clone();
    ui.on_set_notify_preview(move |enabled| {
        let _ = tx.send(engine::Command::SetNotifyPreview(enabled));
    });
    let tx = command_tx.clone();
    ui.on_set_theme(move |theme| {
        let _ = tx.send(engine::Command::SetTheme(theme.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_set_chat_pattern(move |pattern| {
        let _ = tx.send(engine::Command::SetChatPattern(pattern.to_string()));
    });
    let tx = command_tx.clone();
    ui.on_set_animations(move |enabled| {
        let _ = tx.send(engine::Command::SetAnimations(enabled));
    });

    let status_weak = ui.as_weak();
    ui.on_copy_text(move |text| {
        let message = match platform::copy_text(text.as_str()) {
            Ok(()) => "Copied to clipboard".to_owned(),
            Err(error) => format!("Could not copy: {error:#}"),
        };
        if let Some(ui) = status_weak.upgrade() {
            set_status(&ui, &message);
        }
    });
    let selection_weak = ui.as_weak();
    ui.on_copy_selected(move |eids| {
        if let Some(ui) = selection_weak.upgrade() {
            let selected: Vec<String> = eids.iter().map(|eid| eid.to_string()).collect();
            let messages = ui.get_messages();
            let mut lines = Vec::new();
            for message in messages.iter() {
                if selected.iter().any(|eid| eid == message.eid.as_str()) {
                    lines.push(message.body.to_string());
                }
            }
            if !lines.is_empty() {
                if let Err(error) = platform::copy_text(&lines.join("\n")) {
                    set_status(&ui, &format!("Could not copy: {error:#}"));
                }
            }
        }
    });
    let react_tx = command_tx.clone();
    ui.on_react_message(move |room_id, target, emoji| {
        let _ = react_tx.send(engine::Command::ReactMessage {
            room_id: room_id.to_string(),
            target: target.to_string(),
            emoji: emoji.to_string(),
        });
    });
    let edit_tx = command_tx.clone();
    ui.on_edit_message(move |room_id, target, body| {
        let _ = edit_tx.send(engine::Command::EditMessage {
            room_id: room_id.to_string(),
            target: target.to_string(),
            body: body.to_string(),
        });
    });
    let selection_weak = ui.as_weak();
    let delete_tx = command_tx.clone();
    ui.on_delete_selected(move |eids| {
        if let Some(ui) = selection_weak.upgrade() {
            let room_id = ui.get_active_room_id().to_string();
            for eid in eids.iter() {
                let _ = delete_tx.send(engine::Command::DeleteMessage {
                    room_id: room_id.clone(),
                    target: eid.to_string(),
                });
            }
        }
    });
    let status_weak = ui.as_weak();
    ui.on_share_text(move |text| {
        let message = match platform::share_text(text.as_str(), "Toloo") {
            Ok(()) => "Share opened".to_owned(),
            Err(error) => format!("Could not share: {error:#}"),
        };
        if let Some(ui) = status_weak.upgrade() {
            set_status(&ui, &message);
        }
    });

    let file_weak = ui.as_weak();
    let file_tx = command_tx.clone();
    let _file_timer = Timer::default();
    _file_timer.start(
        TimerMode::Repeated,
        std::time::Duration::from_millis(200),
        move || {
            if let Some(ui) = file_weak.upgrade() {
                let transfer = engine::transfer_snapshot();
                ui.set_transfer_active(transfer.active);
                ui.set_transfer_label(transfer.label.into());
                ui.set_transfer_progress(if transfer.total > 0 {
                    (transfer.done as f32 / transfer.total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                });
            }
            if let Some(event) = platform::take_file_event() {
                if let Some(ui) = file_weak.upgrade() {
                    match event {
                        platform::FileEvent::Opened(text) => {
                            ui.set_import_input(text.into());
                        }
                        platform::FileEvent::Attachment(file) => {
                            let _ = file_tx.send(engine::Command::SendAttachment {
                                name: file.name,
                                mime: file.mime,
                                path: file.path,
                                temporary: file.temporary,
                            });
                        }
                        platform::FileEvent::Status(message) => {
                            set_status(&ui, &message);
                        }
                    }
                }
            }
            if let Some((name, path)) = platform::take_pending_attachment_save() {
                let message = match platform::save_attachment_path(&name, &path) {
                    Ok(Some(path)) => format!("Saved to {path}"),
                    Ok(None) => "Choose a destination for the attachment".to_owned(),
                    Err(error) => format!("Could not save attachment: {error:#}"),
                };
                if let Some(ui) = file_weak.upgrade() {
                    set_status(&ui, &message);
                }
            }
        },
    );

    if ui
        .window()
        .set_rendering_notifier(|state, _graphics| {
            if matches!(state, slint::RenderingState::AfterRendering) {
                notify_native_ready();
            }
        })
        .is_err()
    {
        notify_native_ready();
    }

    let pending_snapshot = Arc::new(Mutex::new(None::<engine::Snapshot>));
    let update_pending = Arc::clone(&pending_snapshot);
    std::thread::Builder::new()
        .name("toloo-ui-updates".to_owned())
        .spawn(move || {
            while let Ok(snapshot) = update_rx.recv() {
                if let Ok(mut slot) = update_pending.lock() {
                    *slot = Some(snapshot);
                }
            }
        })?;

    let apply_timer = Timer::default();
    let timer_state = Rc::clone(&ui_state);
    let timer_ui = ui.as_weak();
    let timer_pending = Arc::clone(&pending_snapshot);
    apply_timer.start(
        TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        move || {
            let Some(ui) = timer_ui.upgrade() else {
                return;
            };
            let snapshot = timer_pending.lock().ok().and_then(|mut slot| slot.take());
            let Some(snapshot) = snapshot else {
                return;
            };
            if let Ok(mut state) = timer_state.try_borrow_mut() {
                apply_snapshot(&ui, &mut state, snapshot);
            }
        },
    );

    ui.run()?;
    drop(apply_timer);
    Ok(())
}

/// Exercise the platform hooks without a UI event loop.
#[cfg(feature = "ui-harness")]
pub fn harness_exercise_hooks() {
    let _ = platform::open_text_file();
    let _ = platform::save_text_file("toloo-export.txt", "uiprobe export");
    let _ = platform::copy_text("uiprobe clipboard");
}

/// A populated, engine-free window for the uiprobe integration spike.
#[cfg(feature = "ui-harness")]
pub fn harness_window() -> std::result::Result<AppWindow, slint::PlatformError> {
    let ui = AppWindow::new()?;
    let mut state = UiState::new(&ui);
    let avatar_a = toloo_lib::base64url::encode(
        &toloo_lib::crypto::ed25519_pub_from_seed(&[1u8; 32]).unwrap(),
    );
    let avatar_b = toloo_lib::base64url::encode(
        &toloo_lib::crypto::ed25519_pub_from_seed(&[2u8; 32]).unwrap(),
    );
    let mut snapshot = engine::Snapshot::default();
    snapshot.has_identity = true;
    snapshot.identity_label = "Alice".to_owned();
    snapshot.identity_initial = "A".to_owned();
    snapshot.identity_sig_pub = avatar_a.clone();
    snapshot.identity_enc_pub = avatar_b.clone();
    snapshot.network_label = "1 relay".to_owned();
    snapshot.active_room = "Fireflies".to_owned();
    snapshot.active_room_id = "harness-room".to_owned();
    snapshot.room_key = "harness-key".to_owned();
    snapshot.room_initial = "F".to_owned();
    snapshot.room_has_key = true;
    snapshot.members_label = "2 members".to_owned();
    snapshot.latency_ms = 42;
    snapshot.theme = "ember".to_owned();
    snapshot.chat_pattern = "dots".to_owned();
    snapshot.animations = false;
    snapshot.vault_auto = true;
    snapshot.rooms = vec![
        engine::RoomView {
            room_id: "harness-room".to_owned(),
            display_name: "Fireflies".to_owned(),
            initial: "F".to_owned(),
            selected: true,
            has_key: true,
            preview: "Meet at the usual channel after dark.".to_owned(),
            time_label: "00:00".to_owned(),
            latest_ts: 1,
            unread: 0,
            member_count: 2,
        },
        engine::RoomView {
            room_id: "harness-night".to_owned(),
            display_name: "Night Shift".to_owned(),
            initial: "N".to_owned(),
            selected: false,
            has_key: true,
            preview: String::new(),
            time_label: String::new(),
            latest_ts: 0,
            unread: 0,
            member_count: 2,
        },
    ];
    let message = |eid: &str, author: &str, author_id: &str, body: &str, mine: bool, clock: &str| {
        engine::MessageView {
            eid: eid.to_owned(),
            author: author.to_owned(),
            author_id: author_id.to_owned(),
            author_initial: author.chars().next().unwrap_or('?').to_string(),
            body: body.to_owned(),
            clock: clock.to_owned(),
            mine,
            committed: true,
            status: if mine { "sent".to_owned() } else { String::new() },
            day_label: "2026-12-01".to_owned(),
            new_day: eid == "m1",
            grouped: false,
            edited: false,
            reactions: if eid == "m2" {
                vec![engine::ReactionView {
                    emoji: "👍".to_owned(),
                    count: 2,
                    mine: false,
                }]
            } else {
                Vec::new()
            },
            attachment_hash: String::new(),
            attachment_name: String::new(),
            attachment_mime: String::new(),
            attachment_size: String::new(),
        }
    };
    snapshot.messages = vec![
        message("m1", "Bob", &avatar_b, "The signal is clean tonight.", false, "00:00"),
        message("m2", "Bob", &avatar_b, "Relay hops look stable from here.", false, "00:01"),
        message("m3", "Alice", &avatar_a, "This message is mine so I can edit it.", true, "00:02"),
    ];
    apply_snapshot(&ui, &mut state, snapshot);

    let categories = emoji_data::CATEGORIES
        .iter()
        .map(|category| EmojiCategoryRow {
            id: category.id.into(),
            title: category.title.into(),
            glyph: category.glyph.into(),
        })
        .collect::<Vec<_>>();
    ui.set_emoji_categories(ModelRc::new(VecModel::from(categories)));
    ui.set_emoji_results(ModelRc::new(VecModel::from(
        emoji_data::search("smileys", "")
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    )));
    ui.on_open_file(|| {
        let _ = platform::open_text_file();
    });
    ui.on_save_file(|text, _kind| {
        let _ = platform::save_text_file("toloo-export.txt", text.as_str());
    });
    ui.on_copy_text(|text| {
        let _ = platform::copy_text(text.as_str());
    });
    ui.on_share_text(|text| {
        let _ = platform::share_text(text.as_str(), "Toloo");
    });
    Ok(ui)
}

pub fn run(data_dir: PathBuf) -> Result<()> {
    let (command_tx, update_rx) = start_engine(data_dir)?;
    run_ui(command_tx, update_rx)
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    JAVA_VM.store(app.vm_as_ptr(), std::sync::atomic::Ordering::Release);
    cache_activity_class(&app);
    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| PathBuf::from("."));
    let started = std::time::Instant::now();
    let (command_tx, update_rx) = match start_engine(data_dir) {
        Ok(channels) => channels,
        Err(error) => {
            eprintln!("Toloo engine failed to start: {error:#}");
            return;
        }
    };
    eprintln!(
        "toloo: engine started at {}ms",
        started.elapsed().as_millis()
    );
    if let Err(error) = slint::android::init(app) {
        eprintln!("Slint Android init failed: {error}");
        return;
    }
    eprintln!(
        "toloo: Slint initialized at {}ms",
        started.elapsed().as_millis()
    );
    if let Err(error) = run_ui(command_tx, update_rx) {
        eprintln!("Toloo failed to start: {error:#}");
    }
}
