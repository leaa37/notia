//! What this backend's device offers, in one place: the interface hides
//! what it does not offer instead of deciding by platform here and there.
//! Only what the device can do is listed; who runs the library's services
//! (Telegram, WhatsApp, the webhook, the actions) is `device_role`'s call.

use serde::Serialize;

use crate::host::AppHandle;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceCapabilities {
    pub(crate) platform: &'static str,
    /// Telegram, WhatsApp and the webhook are configured and run on a
    /// computer; never on a phone.
    pub(crate) telegram: bool,
    pub(crate) whatsapp: bool,
    pub(crate) webhook: bool,
    /// Automatic backups of the library (Windows).
    pub(crate) backups: bool,
    /// Publication of the Task Manager and public spaces (Windows, Linux).
    pub(crate) publication: bool,
    /// The assistant's terminal, browser and Python scripts.
    pub(crate) terminal: bool,
    pub(crate) browser: bool,
    pub(crate) scripts: bool,
    /// The second, more precise pass of Meeting (GPU model).
    pub(crate) meeting_final_pass: bool,
}

pub(crate) fn device_capabilities(app: &AppHandle) -> DeviceCapabilities {
    let computer = !cfg!(any(target_os = "android", target_os = "ios"));
    DeviceCapabilities {
        platform: std::env::consts::OS,
        telegram: computer,
        whatsapp: computer,
        webhook: computer,
        backups: cfg!(target_os = "windows"),
        publication: cfg!(any(target_os = "windows", target_os = "linux")),
        terminal: crate::terminal::is_available(app),
        browser: crate::browser::is_available(app),
        scripts: crate::agent_scripts::is_available(app),
        meeting_final_pass: computer,
    }
}
