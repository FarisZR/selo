use serde::Serialize;

#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "swift", derive(uniffi::Error))]
pub enum CliError {
    #[error("{0}")]
    Message(String),
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub connected: bool,
    #[serde(rename = "versionNote", skip_serializing_if = "String::is_empty")]
    pub version_note: String,
    pub receives: Vec<String>,
    /// Only while connected, and only if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery: Option<CliBattery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub ring: Option<CliRing>,
    #[serde(rename = "lastSeenMs", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub last_seen_ms: Option<u64>,
}

/// How it goes with a device that was asked to ring.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliRing {
    pub on: bool,
    pub failed: bool,
    pub note: String,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliBattery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliTransfer {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    pub incoming: bool,
    pub phase: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub title: String,
    pub error: String,
    // Available to a live receiver only. Never include message bodies in history.
    #[serde(skip)]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub bytes_per_second: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub seconds_remaining: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliFeatures {
    pub clipboard: bool,
    pub notifications: bool,
    pub calls: bool,
    /// `None` where there is nothing to switch.
    pub media: Option<bool>,
}

#[derive(Default, PartialEq)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliChanges {
    pub clipboard: Option<bool>,
    pub notifications: Option<bool>,
    pub calls: Option<bool>,
    pub media: Option<bool>,
}

#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliSettings {
    pub name: String,
    pub relay: String,
    pub folder: String,
    pub features: CliFeatures,
    pub mute_on_call: Option<bool>,
}

#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliApp {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct CliApps {
    pub allow_new: bool,
    pub apps: Vec<CliApp>,
}

#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct Invitation {
    pub link: String,
    pub id: String,
}

#[cfg_attr(feature = "swift", derive(uniffi::Enum))]
pub enum CliEvent {
    Transfer(CliTransfer),
    Paired(String),
    /// Something about a device changed, such as whether it rings.
    Devices,
    Interrupted,
    Timeout,
}

// Subscribe before starting a send or invitation. Fast local transfers can
// finish before the transport delivers the reply containing their IDs.
#[cfg_attr(feature = "swift", uniffi::export(callback_interface))]
pub trait CliClient {
    fn devices(&self) -> Result<Vec<CliDevice>, CliError>;
    fn transfers(&self) -> Result<Vec<CliTransfer>, CliError>;
    fn send(
        &self,
        ids: Vec<String>,
        paths: Vec<String>,
        text: String,
        link: Option<String>,
    ) -> Result<Vec<String>, CliError>;
    fn cancel(&self, id: String) -> Result<(), CliError>;
    fn ring(&self, id: String, on: bool) -> Result<(), CliError>;
    fn clipboard(&self) -> Result<Option<String>, CliError>;
    fn push_clipboard(
        &self,
        text: String,
        ids: Vec<String>,
        everyone: bool,
    ) -> Result<(), CliError>;
    fn settings(&self, device: Option<String>) -> Result<CliSettings, CliError>;
    fn configure(
        &self,
        device: Option<String>,
        name: Option<String>,
        relay: Option<String>,
        features: Option<CliChanges>,
        mute: Option<bool>,
    ) -> Result<(), CliError>;
    fn apps(&self, id: String) -> Result<CliApps, CliError>;
    fn filter(&self, id: String, app: Option<String>, enabled: bool) -> Result<(), CliError>;
    fn pair(&self, link: String) -> Result<String, CliError>;
    fn unpair(&self, id: String) -> Result<(), CliError>;
    fn leave(&self, anyway: bool) -> Result<bool, CliError>;
    fn start_pairing(&self) -> Result<String, CliError>;
    fn stop_pairing(&self) -> Result<(), CliError>;
    fn receive(&self) -> Result<Invitation, CliError>;
    fn stop_receiving(&self, id: String) -> Result<(), CliError>;
    fn next_event(&self, timeout_ms: Option<u64>) -> Result<CliEvent, CliError>;
}
