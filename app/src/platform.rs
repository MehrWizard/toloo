//! Capability-aware platform integration for the native client.

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{bail, Context, Result};

const MAX_TEXT_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct PickedAttachment {
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub temporary: bool,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug)]
pub enum FileEvent {
    Opened(String),
    Attachment(PickedAttachment),
    Status(String),
}

static FILE_EVENT: Mutex<Option<FileEvent>> = Mutex::new(None);
static PENDING_ATTACHMENT_SAVE: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

pub fn set_pending_attachment_save(name: String, path: PathBuf) {
    if let Ok(mut slot) = PENDING_ATTACHMENT_SAVE.lock() {
        *slot = Some((name, path));
    }
}

pub fn take_pending_attachment_save() -> Option<(String, PathBuf)> {
    PENDING_ATTACHMENT_SAVE
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_file_event(event: FileEvent) {
    if let Ok(mut slot) = FILE_EVENT.lock() {
        *slot = Some(event);
    }
}

pub fn take_file_event() -> Option<FileEvent> {
    FILE_EVENT.lock().ok().and_then(|mut slot| slot.take())
}

pub fn copy_text(text: &str) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        crate::android_call_string("copyToClipboard", text);
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(feature = "ui-harness")]
        if uiprobe_hooks::clipboard::capture(text) {
            return Ok(());
        }
        let mut clipboard = arboard::Clipboard::new()?;
        clipboard.set_text(text.to_owned())?;
        Ok(())
    }
}

pub fn open_text_file() -> Result<Option<String>> {
    #[cfg(target_os = "android")]
    {
        crate::call_activity("openTextFile");
        Ok(None)
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(feature = "ui-harness")]
        let picked = uiprobe_hooks::picker::next("Open file");
        #[cfg(not(feature = "ui-harness"))]
        let picked = rfd::FileDialog::new()
            .add_filter("Toloo files", &["toloo", "json", "txt"])
            .pick_file();
        let Some(path) = picked else {
            return Ok(None);
        };
        let size = std::fs::metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .len();
        if size > MAX_TEXT_FILE_BYTES {
            bail!("Selected file is too large");
        }
        Ok(Some(
            std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?,
        ))
    }
}

pub fn pick_attachment() -> Result<Option<PickedAttachment>> {
    #[cfg(target_os = "android")]
    {
        crate::call_activity("openAttachment");
        Ok(None)
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(feature = "ui-harness")]
        let picked = uiprobe_hooks::picker::next("Open attachment");
        #[cfg(not(feature = "ui-harness"))]
        let picked = rfd::FileDialog::new().pick_file();
        let Some(path) = picked else {
            return Ok(None);
        };
        let size = std::fs::metadata(&path)
            .with_context(|| format!("reading {}", path.display()))?
            .len();
        if size == 0 {
            bail!("Selected file is empty");
        }
        if size > MAX_ATTACHMENT_BYTES {
            bail!("Selected file is too large (max 16 MiB)");
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment")
            .to_owned();
        let mime = mime_for_name(&name).to_owned();
        Ok(Some(PickedAttachment {
            path,
            name,
            mime,
            temporary: false,
        }))
    }
}

pub fn save_attachment_path(name: &str, source: &std::path::Path) -> Result<Option<String>> {
    #[cfg(target_os = "android")]
    {
        crate::android_call_strings("saveAttachment", name, &source.to_string_lossy());
        Ok(None)
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(feature = "ui-harness")]
        let picked = uiprobe_hooks::picker::next("Save attachment");
        #[cfg(not(feature = "ui-harness"))]
        let picked = rfd::FileDialog::new().set_file_name(name).save_file();
        let Some(path) = picked else {
            return Ok(None);
        };
        std::fs::copy(source, &path).with_context(|| format!("writing {}", path.display()))?;
        std::fs::remove_file(source).ok();
        Ok(Some(path.display().to_string()))
    }
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn mime_for_name(name: &str) -> &'static str {
    let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

pub fn save_text_file(name: &str, text: &str) -> Result<Option<String>> {
    #[cfg(target_os = "android")]
    {
        crate::android_call_strings("saveTextFile", name, text);
        Ok(None)
    }
    #[cfg(not(target_os = "android"))]
    {
        #[cfg(feature = "ui-harness")]
        let picked = uiprobe_hooks::picker::next("Save file");
        #[cfg(not(feature = "ui-harness"))]
        let picked = rfd::FileDialog::new()
            .set_file_name(name)
            .add_filter("Toloo files", &["toloo", "json", "txt", "key"])
            .save_file();
        let Some(path) = picked else {
            return Ok(None);
        };
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        Ok(Some(path.display().to_string()))
    }
}

pub fn host_started(address: &str, relay_config: &str) {
    #[cfg(target_os = "android")]
    crate::android_call_strings("startRelayService", address, relay_config);
    #[cfg(not(target_os = "android"))]
    let _ = (address, relay_config);
}

pub fn host_stopped() {
    #[cfg(target_os = "android")]
    crate::call_activity("stopRelayService");
}

/// Stop any relay-service process before the UI engine opens the pool.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn reclaim_relay_host() {
    #[cfg(target_os = "android")]
    crate::call_activity("stopRelayService");
}

pub fn enable_notifications() {
    #[cfg(target_os = "android")]
    crate::call_activity("requestNotifications");
}

pub fn notify_message(title: &str, body: &str) {
    #[cfg(target_os = "android")]
    crate::android_call_strings("notifyMessage", title, body);
    #[cfg(all(unix, not(target_os = "android")))]
    {
        let _ = notify_rust::Notification::new()
            .summary(title)
            .body(body)
            .show();
    }
    #[cfg(target_os = "windows")]
    {
        use tauri_winrt_notification::Toast;
        let _ = Toast::new(Toast::POWERSHELL_APP_ID)
            .title(title)
            .text1(body)
            .show();
    }
}

pub fn share_text(text: &str, title: &str) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        crate::android_call_strings("shareText", text, title);
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = title;
        copy_text(text)
    }
}
