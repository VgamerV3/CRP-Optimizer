use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::security::{build_strict_client, is_allowed_https_url, CARTIER_ALLOWED_HOSTS};
use crate::system::SystemInfo;

pub const API_BASE_URL: &str = "https://web.cartier-rp.com";
pub const MANUAL_AUTH_URL: &str = "https://web.cartier-rp.com/optimizer/auth";
const LOOPBACK_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("Nu s-a putut contacta serverul web Cartier RP. Verifică conexiunea la internet.")]
    Network,
    #[error("Sesiunea de autentificare a expirat sau a fost revocată. Autentifică-te din nou.")]
    Unauthorized,
    #[error("Prea multe încercări într-un timp scurt. Așteaptă câteva secunde și încearcă din nou.")]
    RateLimited,
    #[error("Serviciul de autentificare Cartier RP nu a putut procesa cererea (cod HTTP {0}).")]
    ServerStatus(u16),
    #[error("Răspuns invalid primit de la serverul de autentificare.")]
    InvalidResponse,
    #[error("Link-ul de autorizare primit nu aparține domeniului oficial web.cartier-rp.com.")]
    UntrustedAuthorizeUrl,
    #[error("Trebuie să accepți consimțământul explicit pentru telemetrie înainte de a trimite date.")]
    ConsentRequired,
    #[error("Nu s-a putut salva sau citi sesiunea locală criptată.")]
    Storage,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceAuthStart {
    pub poll_token: String,
    pub code: String,
    pub authorize_url: String,
    pub expires_at: Option<String>,
    pub interval: u64,
}

impl std::fmt::Debug for DeviceAuthStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceAuthStart")
            .field("poll_token", &"[REDACTED]")
            .field("code", &self.code)
            .field("authorize_url", &self.authorize_url)
            .field("expires_at", &self.expires_at)
            .field("interval", &self.interval)
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
struct DeviceAuthStartWire {
    #[serde(alias = "pollToken", alias = "poll_token", alias = "deviceCode", alias = "device_code")]
    poll_token: String,
    #[serde(alias = "code", alias = "userCode", alias = "user_code")]
    code: String,
    #[serde(alias = "authorizeUrl", alias = "authorize_url")]
    authorize_url: String,
    #[serde(default, alias = "expiresAt", alias = "expires_at")]
    expires_at: Option<String>,
    #[serde(default = "default_poll_interval", alias = "interval")]
    interval: u64,
}

fn default_poll_interval() -> u64 {
    4
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthUser {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default, alias = "mcName", alias = "mc_name", alias = "displayName")]
    pub mc_name: Option<String>,
}

impl AuthUser {
    pub fn display_label(&self) -> &str {
        self.mc_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if !self.username.trim().is_empty() {
                    Some(self.username.as_str())
                } else {
                    None
                }
            })
            .unwrap_or("Jucător Cartier RP")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollResult {
    Pending,
    Approved {
        token: String,
        user: AuthUser,
        consent_accepted_at: Option<String>,
    },
    Denied,
    Expired,
}

#[derive(Debug, Clone, Deserialize)]
struct PollWireResponse {
    status: String,
    #[serde(default, alias = "accessToken", alias = "access_token", alias = "token")]
    token: Option<String>,
    #[serde(default)]
    user: Option<AuthUser>,
    #[serde(default, alias = "consentAcceptedAt", alias = "consent_accepted_at")]
    consent_accepted_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredSession {
    pub token: String,
    pub user: AuthUser,
    pub consent_accepted: bool,
    pub consent_accepted_at: Option<DateTime<Utc>>,
    pub logged_in_at: DateTime<Utc>,
}

impl std::fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredSession")
            .field("token", &"[REDACTED]")
            .field("user", &self.user)
            .field("consent_accepted", &self.consent_accepted)
            .field("consent_accepted_at", &self.consent_accepted_at)
            .field("logged_in_at", &self.logged_in_at)
            .finish()
    }
}

/// Exact camelCase telemetry payload matching `POST https://web.cartier-rp.com/api/optimizer/telemetry`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryPayload {
    pub hwid: String,
    #[serde(rename = "deviceName", skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(rename = "osName")]
    pub os_name: String,
    #[serde(rename = "osBuild", skip_serializing_if = "Option::is_none")]
    pub os_build: Option<String>,
    #[serde(rename = "cpuModel")]
    pub cpu_model: String,
    #[serde(rename = "cpuCoresTotal")]
    pub cpu_cores_total: usize,
    #[serde(rename = "cpuPCores", skip_serializing_if = "Option::is_none")]
    pub cpu_p_cores: Option<usize>,
    #[serde(rename = "cpuECores", skip_serializing_if = "Option::is_none")]
    pub cpu_e_cores: Option<usize>,
    #[serde(rename = "ramTotalMb")]
    pub ram_total_mb: u64,
    #[serde(rename = "gpuModel")]
    pub gpu_model: String,
    #[serde(rename = "gpuVramMb", skip_serializing_if = "Option::is_none")]
    pub gpu_vram_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
    #[serde(rename = "javaVersion", skip_serializing_if = "Option::is_none")]
    pub java_version: Option<String>,
    #[serde(rename = "appVersion")]
    pub app_version: String,
    #[serde(rename = "appliedTweaks")]
    pub applied_tweaks: Vec<String>,
    #[serde(rename = "gameModeActive")]
    pub game_mode_active: bool,
}

impl TelemetryPayload {
    pub fn from_system(
        sys: &SystemInfo,
        launcher: &str,
        java_version: &str,
        mut applied_tweaks: Vec<String>,
        game_mode_active: bool,
    ) -> Self {
        applied_tweaks.truncate(100);
        let cores_total = sys.logical_cores.clamp(1, 512);
        let (p_cores, e_cores) = if sys.hybrid_cpu.is_hybrid
            && sys.hybrid_cpu.p_core_logical_count <= cores_total
            && sys.hybrid_cpu.e_core_logical_count <= cores_total
        {
            (
                Some(sys.hybrid_cpu.p_core_logical_count),
                Some(sys.hybrid_cpu.e_core_logical_count),
            )
        } else {
            (None, None)
        };
        let os_name = sanitize_text(&sys.os_name, 120);
        let cpu_model = sanitize_text(&sys.cpu_model, 160);
        let gpu_model = sanitize_text(&sys.gpu_model, 160);
        Self {
            hwid: sys.hwid.clone(),
            device_name: sanitize_optional_text(&sys.device_name, 80),
            os_name: if os_name.is_empty() {
                "Windows".into()
            } else {
                os_name
            },
            os_build: sanitize_optional_text(&sys.os_build, 64),
            cpu_model: if cpu_model.is_empty() {
                "Unknown CPU".into()
            } else {
                cpu_model
            },
            cpu_cores_total: cores_total,
            cpu_p_cores: p_cores,
            cpu_e_cores: e_cores,
            ram_total_mb: sys.total_ram_mb.clamp(256, 4_194_304),
            gpu_model: if gpu_model.is_empty() {
                "Unknown GPU".into()
            } else {
                gpu_model
            },
            gpu_vram_mb: if sys.gpu_vram_mb > 0 {
                Some(sys.gpu_vram_mb.min(1_048_576))
            } else {
                None
            },
            launcher: sanitize_optional_text(launcher, 80),
            java_version: sanitize_optional_text(java_version, 80),
            app_version: sanitize_text(env!("CARGO_PKG_VERSION"), 40),
            applied_tweaks,
            game_mode_active,
        }
    }
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

fn sanitize_optional_text(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned = sanitize_text(raw, max_chars);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn map_http_status_error(status: u16) -> AuthError {
    match status {
        401 | 403 => AuthError::Unauthorized,
        429 => AuthError::RateLimited,
        code => AuthError::ServerStatus(code),
    }
}

pub fn generate_callback_state() -> Result<String, AuthError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| AuthError::Storage)?;
    Ok(hex::encode(bytes))
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

fn is_valid_callback_state(state: &str) -> bool {
    (16..=128).contains(&state.len())
        && state
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn build_auth_start_body(
    app_version: &str,
    callback: Option<(u16, &str)>,
) -> serde_json::Value {
    let version = sanitize_text(app_version, 40);
    if let Some((port, state)) = callback {
        let cleaned_state = state.trim();
        if port >= 1024 && is_valid_callback_state(cleaned_state) {
            return serde_json::json!({
                "appVersion": version,
                "callbackPort": port,
                "callbackState": cleaned_state,
            });
        }
    }
    serde_json::json!({
        "appVersion": version,
    })
}

pub fn build_auth_poll_body(poll_token: &str) -> serde_json::Value {
    serde_json::json!({
        "pollToken": poll_token.trim(),
    })
}

pub fn start_device_auth(callback: Option<(u16, &str)>) -> Result<DeviceAuthStart, AuthError> {
    let url = format!("{}/api/optimizer/auth/start", API_BASE_URL);
    let client = build_strict_client(CARTIER_ALLOWED_HOSTS, 15).map_err(|_| AuthError::Network)?;

    let body = build_auth_start_body(env!("CARGO_PKG_VERSION"), callback);

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .map_err(|_| AuthError::Network)?;

    if !resp.status().is_success() {
        return Err(map_http_status_error(resp.status().as_u16()));
    }

    let wire: DeviceAuthStartWire = resp.json().map_err(|_| AuthError::InvalidResponse)?;
    let full_authorize_url = if wire.authorize_url.starts_with('/') {
        format!("{}{}", API_BASE_URL, wire.authorize_url)
    } else {
        wire.authorize_url.clone()
    };

    if !is_allowed_https_url(&full_authorize_url, CARTIER_ALLOWED_HOSTS) {
        return Err(AuthError::UntrustedAuthorizeUrl);
    }

    Ok(DeviceAuthStart {
        poll_token: wire.poll_token,
        code: wire.code,
        authorize_url: full_authorize_url,
        expires_at: wire.expires_at,
        interval: wire.interval.clamp(2, 30),
    })
}

pub fn poll_device_auth(poll_token: &str) -> Result<PollResult, AuthError> {
    let url = format!("{}/api/optimizer/auth/poll", API_BASE_URL);
    let client = build_strict_client(CARTIER_ALLOWED_HOSTS, 15).map_err(|_| AuthError::Network)?;

    let body = build_auth_poll_body(poll_token);

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .map_err(|_| AuthError::Network)?;

    if !resp.status().is_success() {
        return Err(map_http_status_error(resp.status().as_u16()));
    }

    let wire: PollWireResponse = resp.json().map_err(|_| AuthError::InvalidResponse)?;
    parse_poll_wire(wire)
}

fn parse_poll_wire(wire: PollWireResponse) -> Result<PollResult, AuthError> {
    match wire.status.to_ascii_lowercase().as_str() {
        "pending" | "authorization_pending" => Ok(PollResult::Pending),
        "approved" | "authorized" | "ok" => {
            let token = wire
                .token
                .filter(|t| !t.trim().is_empty())
                .ok_or(AuthError::InvalidResponse)?;
            let user = wire.user.unwrap_or(AuthUser {
                id: String::new(),
                username: "Jucător Cartier RP".into(),
                mc_name: None,
            });
            Ok(PollResult::Approved {
                token,
                user,
                consent_accepted_at: wire.consent_accepted_at,
            })
        }
        "denied" | "rejected" => Ok(PollResult::Denied),
        "expired" => Ok(PollResult::Expired),
        _ => Err(AuthError::InvalidResponse),
    }
}

pub fn revoke_auth(token: &str) -> Result<(), AuthError> {
    let url = format!("{}/api/optimizer/auth/revoke", API_BASE_URL);
    let client = build_strict_client(CARTIER_ALLOWED_HOSTS, 10).map_err(|_| AuthError::Network)?;

    let resp = client
        .post(&url)
        .bearer_auth(token)
        .send()
        .map_err(|_| AuthError::Network)?;

    if resp.status().is_success() || resp.status().as_u16() == 401 {
        Ok(())
    } else {
        Err(map_http_status_error(resp.status().as_u16()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountDevice {
    #[serde(default, alias = "deviceKey", alias = "device_key")]
    pub device_key: String,
    #[serde(default, alias = "tokenId", alias = "token_id")]
    pub token_id: String,
    #[serde(default, alias = "deviceName", alias = "device_name")]
    pub device_name: String,
    #[serde(default, alias = "hwidPrefix", alias = "hwid_prefix")]
    pub hwid_prefix: Option<String>,
    #[serde(default, alias = "osName", alias = "os_name")]
    pub os_name: Option<String>,
    #[serde(default, alias = "osBuild", alias = "os_build")]
    pub os_build: Option<String>,
    #[serde(default, alias = "cpuModel", alias = "cpu_model")]
    pub cpu_model: Option<String>,
    #[serde(default, alias = "cpuCoresTotal", alias = "cpu_cores_total")]
    pub cpu_cores_total: Option<usize>,
    #[serde(default, alias = "gpuModel", alias = "gpu_model")]
    pub gpu_model: Option<String>,
    #[serde(default, alias = "gpuVramMb", alias = "gpu_vram_mb")]
    pub gpu_vram_mb: Option<u64>,
    #[serde(default, alias = "ramTotalMb", alias = "ram_total_mb")]
    pub ram_total_mb: Option<u64>,
    #[serde(default)]
    pub launcher: Option<String>,
    #[serde(default, alias = "appVersion", alias = "app_version")]
    pub app_version: Option<String>,
    #[serde(default, alias = "lastSeenAt", alias = "last_seen_at")]
    pub last_seen_at: Option<String>,
    #[serde(default, alias = "isCurrentToken", alias = "is_current_token")]
    pub is_current_token: bool,
    #[serde(default, alias = "isRevoked", alias = "is_revoked")]
    pub is_revoked: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct DevicesWireResponse {
    #[serde(default)]
    devices: Vec<AccountDevice>,
}

pub fn is_local_device(device: &AccountDevice, local_hwid: &str) -> bool {
    if let Some(prefix) = device.hwid_prefix.as_deref() {
        let p = prefix.trim().to_ascii_lowercase();
        let h = local_hwid.trim().to_ascii_lowercase();
        if p.len() >= 8 && h.starts_with(&p) {
            return true;
        }
        return false;
    }
    device.is_current_token
}

pub fn has_different_hardware(device: &AccountDevice, local_sys: &SystemInfo) -> bool {
    let cpu_diff = device
        .cpu_model
        .as_deref()
        .map(|c| {
            !c.trim().is_empty()
                && !c.trim().eq_ignore_ascii_case(local_sys.cpu_model.trim())
        })
        .unwrap_or(false);
    let gpu_diff = device
        .gpu_model
        .as_deref()
        .map(|g| {
            !g.trim().is_empty()
                && !g.trim().eq_ignore_ascii_case(local_sys.gpu_model.trim())
        })
        .unwrap_or(false);
    let ram_diff = device
        .ram_total_mb
        .map(|r| r > 0 && r.abs_diff(local_sys.total_ram_mb) > 512)
        .unwrap_or(false);
    cpu_diff || gpu_diff || ram_diff
}

pub fn fetch_account_devices(token: &str) -> Result<Vec<AccountDevice>, AuthError> {
    let url = format!("{}/api/optimizer/devices", API_BASE_URL);
    let client = build_strict_client(CARTIER_ALLOWED_HOSTS, 15).map_err(|_| AuthError::Network)?;

    let resp = client
        .get(&url)
        .bearer_auth(token)
        .send()
        .map_err(|_| AuthError::Network)?;

    let code = resp.status().as_u16();
    if code == 404 {
        return Ok(Vec::new());
    }
    if !resp.status().is_success() {
        return Err(map_http_status_error(code));
    }

    let wire: DevicesWireResponse = resp.json().map_err(|_| AuthError::InvalidResponse)?;
    Ok(wire.devices)
}

pub fn send_telemetry(
    token: &str,
    payload: &TelemetryPayload,
    consent_accepted: bool,
) -> Result<(), AuthError> {
    if !consent_accepted {
        return Err(AuthError::ConsentRequired);
    }
    let url = format!("{}/api/optimizer/telemetry", API_BASE_URL);
    let client = build_strict_client(CARTIER_ALLOWED_HOSTS, 15).map_err(|_| AuthError::Network)?;

    let resp = client
        .post(&url)
        .bearer_auth(token)
        .json(payload)
        .send()
        .map_err(|_| AuthError::Network)?;

    if resp.status().is_success() {
        return Ok(());
    }

    let status = resp.status().as_u16();
    if status == 400 && payload.device_name.is_some() {
        // Fallback for older website deployments whose strict schema predates `deviceName`.
        let mut fallback = payload.clone();
        fallback.device_name = None;
        let retry = client
            .post(&url)
            .bearer_auth(token)
            .json(&fallback)
            .send()
            .map_err(|_| AuthError::Network)?;
        if retry.status().is_success() {
            return Ok(());
        }
        return Err(map_http_status_error(retry.status().as_u16()));
    }

    Err(map_http_status_error(status))
}

pub fn save_session(path: &Path, session: &StoredSession) -> Result<(), AuthError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| AuthError::Storage)?;
    }
    let plaintext = serde_json::to_vec(session).map_err(|_| AuthError::Storage)?;
    let protected = protect_bytes(&plaintext)?;
    let tmp = path.with_extension("dat.tmp");
    write_restricted_file(&tmp, &protected)?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(AuthError::Storage);
    }
    Ok(())
}

pub fn load_session(path: &Path) -> Result<Option<StoredSession>, AuthError> {
    if !path.exists() {
        return Ok(None);
    }
    let blob = fs::read(path).map_err(|_| AuthError::Storage)?;
    if blob.is_empty() {
        return Ok(None);
    }
    let plaintext = unprotect_bytes(&blob)?;
    let session: StoredSession =
        serde_json::from_slice(&plaintext).map_err(|_| AuthError::Storage)?;
    Ok(Some(session))
}

pub fn clear_session(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(windows)]
fn protect_bytes(data: &[u8]) -> Result<Vec<u8>, AuthError> {
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &mut input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(AuthError::Storage);
    }

    let result =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(windows)]
fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>, AuthError> {
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &mut input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(AuthError::Storage);
    }

    let result =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(not(windows))]
fn protect_bytes(data: &[u8]) -> Result<Vec<u8>, AuthError> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>, AuthError> {
    Ok(data.to_vec())
}

#[cfg(unix)]
fn write_restricted_file(path: &Path, bytes: &[u8]) -> Result<(), AuthError> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| AuthError::Storage)?;
    file.write_all(bytes).map_err(|_| AuthError::Storage)?;
    file.sync_all().map_err(|_| AuthError::Storage)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_restricted_file(path: &Path, bytes: &[u8]) -> Result<(), AuthError> {
    fs::write(path, bytes).map_err(|_| AuthError::Storage)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopbackOutcome {
    Approved,
    Denied,
}

pub struct LoopbackAuthListener {
    port: u16,
    state: String,
    cancel: Arc<AtomicBool>,
}

impl LoopbackAuthListener {
    pub fn bind_and_spawn<F>(on_outcome: F) -> Result<Self, AuthError>
    where
        F: FnOnce(LoopbackOutcome) + Send + 'static,
    {
        Self::bind_and_spawn_with_timeout(Duration::from_secs(LOOPBACK_TIMEOUT_SECS), on_outcome)
    }

    pub fn bind_and_spawn_with_timeout<F>(
        timeout: Duration,
        on_outcome: F,
    ) -> Result<Self, AuthError>
    where
        F: FnOnce(LoopbackOutcome) + Send + 'static,
    {
        let state = generate_callback_state()?;
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| AuthError::Network)?;
        let port = listener
            .local_addr()
            .map_err(|_| AuthError::Network)?
            .port();
        if port < 1024 {
            return Err(AuthError::Network);
        }
        listener
            .set_nonblocking(true)
            .map_err(|_| AuthError::Network)?;

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_bg = Arc::clone(&cancel);
        let expected_state = state.clone();

        thread::spawn(move || {
            run_loopback_server(listener, expected_state, timeout, cancel_bg, on_outcome);
        });

        Ok(Self {
            port,
            state,
            cancel,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl Drop for LoopbackAuthListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_loopback_server<F>(
    listener: TcpListener,
    expected_state: String,
    timeout: Duration,
    cancel: Arc<AtomicBool>,
    on_outcome: F,
) where
    F: FnOnce(LoopbackOutcome),
{
    let deadline = Instant::now() + timeout;
    let mut callback = Some(on_outcome);

    while !cancel.load(Ordering::SeqCst) && Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _addr)) => {
                if let Some(outcome) = handle_loopback_connection(&mut stream, &expected_state) {
                    if let Some(cb) = callback.take() {
                        cb(outcome);
                    }
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn read_http_request_head(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while buf.len() < 4096 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(4096 - buf.len());
                buf.extend_from_slice(&chunk[..take]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n")
                    || buf.windows(2).any(|w| w == b"\n\n")
                {
                    break;
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(_) => return None,
        }
    }

    if buf.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn handle_loopback_connection(
    stream: &mut TcpStream,
    expected_state: &str,
) -> Option<LoopbackOutcome> {
    let request = read_http_request_head(stream)?;
    let first_line = request.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;

    if !method.eq_ignore_ascii_case("GET") {
        write_http_response(
            stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "Method Not Allowed",
        );
        return None;
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };

    if path == "/favicon.ico" {
        write_http_no_content(stream);
        return None;
    }

    if path != "/callback" {
        write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "Not Found",
        );
        return None;
    }

    let mut state_param: Option<String> = None;
    let mut status_param: Option<String> = None;
    if let Some(q) = query {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode(k);
            let val = percent_decode(v);
            match key.as_str() {
                "state" => state_param = Some(val),
                "status" => status_param = Some(val),
                _ => {}
            }
        }
    }

    let state_ok = state_param
        .as_deref()
        .map(|provided| constant_time_eq(provided.as_bytes(), expected_state.as_bytes()))
        .unwrap_or(false);

    if !state_ok {
        let html = render_callback_html(
            false,
            "Acces respins",
            "Parametrul de securitate nu corespunde sesiunii active. Poti inchide aceasta fila si incerca din nou din CRP-Optimizer.",
        );
        write_http_response(stream, "403 Forbidden", "text/html; charset=utf-8", &html);
        return None;
    }

    match status_param
        .as_deref()
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("approved") => {
            let html = render_callback_html(
                true,
                "Conectare reusita",
                "Cont conectat cu succes! Poti inchide aceasta fila si reveni in CRP-Optimizer.",
            );
            write_http_response(stream, "200 OK", "text/html; charset=utf-8", &html);
            Some(LoopbackOutcome::Approved)
        }
        Some("denied") => {
            let html = render_callback_html(
                false,
                "Conectare anulata",
                "Conectarea a fost anulata. Poti inchide aceasta fila.",
            );
            write_http_response(stream, "200 OK", "text/html; charset=utf-8", &html);
            Some(LoopbackOutcome::Denied)
        }
        _ => {
            let html = render_callback_html(
                false,
                "Cerere invalida",
                "Raspunsul primit din browser este incomplet. Poti inchide aceasta fila si incerca din nou.",
            );
            write_http_response(stream, "400 Bad Request", "text/html; charset=utf-8", &html);
            None
        }
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn write_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         \r\n\
         {body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

fn write_http_no_content(stream: &mut TcpStream) {
    let response = "HTTP/1.1 204 No Content\r\n\
                    Content-Length: 0\r\n\
                    Connection: close\r\n\
                    Cache-Control: no-store\r\n\
                    X-Content-Type-Options: nosniff\r\n\
                    \r\n";
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

fn render_callback_html(success: bool, heading: &str, message: &str) -> String {
    let accent = if success { "#2ea060" } else { "#d04848" };
    let badge = if success { "CONFIRMARE" } else { "ATENTIE" };
    format!(
        "<!DOCTYPE html>\
<html lang=\"ro\">\
<head>\
<meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>CRP-Optimizer - {heading}</title>\
<style>\
body{{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#0e1016;color:#eceff6;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;padding:24px;box-sizing:border-box;}}\
.card{{max-width:480px;width:100%;background:#1c202c;border:1px solid #2e3448;border-radius:14px;padding:32px;text-align:center;box-shadow:0 18px 42px rgba(0,0,0,0.45);}}\
.brand{{color:#dab14a;font-size:13px;font-weight:700;letter-spacing:0.12em;text-transform:uppercase;margin-bottom:14px;}}\
.badge{{display:inline-block;padding:5px 12px;border-radius:999px;font-size:12px;font-weight:700;letter-spacing:0.06em;background:rgba(255,255,255,0.06);color:{accent};border:1px solid {accent};margin-bottom:16px;}}\
h1{{margin:0 0 12px;font-size:22px;font-weight:700;color:#eceff6;}}\
p{{margin:0;font-size:15px;line-height:1.55;color:#b8c0d4;}}\
</style>\
</head>\
<body>\
<main class=\"card\">\
<div class=\"brand\">CRP-Optimizer - Cartier RP</div>\
<div class=\"badge\">{badge}</div>\
<h1>{heading}</h1>\
<p>{message}</p>\
</main>\
</body>\
</html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tempfile::tempdir;

    fn send_local_get(port: u16, path_and_query: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let req = format!(
            "GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn session_save_and_load_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("session.dat");

        let session = StoredSession {
            token: "tok_test_example_12345".into(),
            user: AuthUser {
                id: "42".into(),
                username: "PlayerOne".into(),
                mc_name: Some("PlayerOneMC".into()),
            },
            consent_accepted: true,
            consent_accepted_at: Some(Utc::now()),
            logged_in_at: Utc::now(),
        };

        save_session(&path, &session).unwrap();
        let debug_str = format!("{:?}", session);
        assert!(!debug_str.contains("tok_test_example_12345"));
        assert!(debug_str.contains("[REDACTED]"));

        let loaded = load_session(&path).unwrap().unwrap();
        assert_eq!(loaded.token, session.token);
        assert_eq!(loaded.user, session.user);
        assert!(loaded.consent_accepted);

        clear_session(&path);
        assert!(load_session(&path).unwrap().is_none());
    }

    #[test]
    fn wire_deserialization_matches_crpwebsite_contract() {
        let start_json = r#"{
            "ok": true,
            "code": "ABCD-1234",
            "pollToken": "pt_secret_999",
            "authorizeUrl": "https://web.cartier-rp.com/optimizer/auth?code=ABCD-1234",
            "expiresAt": "2026-12-20T16:10:00Z"
        }"#;
        let parsed: DeviceAuthStartWire = serde_json::from_str(start_json).unwrap();
        assert_eq!(parsed.code, "ABCD-1234");
        assert_eq!(parsed.poll_token, "pt_secret_999");

        let poll_json = r#"{
            "ok": true,
            "status": "approved",
            "token": "bearer_tok_123",
            "user": { "id": "7", "username": "alex", "mcName": "AlexRP" },
            "consentAcceptedAt": "2026-12-20T16:01:00Z"
        }"#;
        let wire: PollWireResponse = serde_json::from_str(poll_json).unwrap();
        match parse_poll_wire(wire).unwrap() {
            PollResult::Approved {
                token,
                user,
                consent_accepted_at,
            } => {
                assert_eq!(token, "bearer_tok_123");
                assert_eq!(user.mc_name.as_deref(), Some("AlexRP"));
                assert!(consent_accepted_at.is_some());
            }
            _ => panic!("Expected Approved"),
        }
    }

    #[test]
    fn request_bodies_match_strict_crpwebsite_zod_schemas() {
        let start_no_cb = build_auth_start_body("1.0.2", None);
        let start_no_cb_obj = start_no_cb.as_object().unwrap();
        assert_eq!(start_no_cb_obj.len(), 1);
        assert_eq!(start_no_cb_obj["appVersion"], "1.0.2");

        let state = generate_callback_state().unwrap();
        assert_eq!(state.len(), 64);
        assert!(is_valid_callback_state(&state));

        let start_with_cb = build_auth_start_body("1.0.2", Some((54321, &state)));
        let start_with_cb_obj = start_with_cb.as_object().unwrap();
        assert_eq!(start_with_cb_obj.len(), 3);
        assert_eq!(start_with_cb_obj["appVersion"], "1.0.2");
        assert_eq!(start_with_cb_obj["callbackPort"], 54321);
        assert_eq!(start_with_cb_obj["callbackState"], state);

        // Invalid callback params fall back strictly to appVersion only
        let start_bad_port = build_auth_start_body("1.0.2", Some((80, &state)));
        assert_eq!(start_bad_port.as_object().unwrap().len(), 1);

        let start_bad_state = build_auth_start_body("1.0.2", Some((54321, "short")));
        assert_eq!(start_bad_state.as_object().unwrap().len(), 1);

        let poll = build_auth_poll_body("pt_secret_token_1234567890");
        let poll_obj = poll.as_object().unwrap();
        assert_eq!(poll_obj.len(), 1);
        assert_eq!(poll_obj["pollToken"], "pt_secret_token_1234567890");
    }

    #[test]
    fn constant_time_state_comparison_is_exact() {
        let state_a = generate_callback_state().unwrap();
        let state_b = generate_callback_state().unwrap();
        assert_ne!(state_a, state_b);
        assert!(constant_time_eq(state_a.as_bytes(), state_a.as_bytes()));
        assert!(!constant_time_eq(state_a.as_bytes(), state_b.as_bytes()));
        assert!(!constant_time_eq(b"abcdef1234567890", b"abcdef1234567891"));
        assert!(!constant_time_eq(b"abcdef", b"abcdef0"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn loopback_listener_handles_favicon_bad_state_and_approved_roundtrip() {
        let (tx, rx) = mpsc::channel();
        let listener = LoopbackAuthListener::bind_and_spawn_with_timeout(
            Duration::from_secs(10),
            move |outcome| {
                let _ = tx.send(outcome);
            },
        )
        .unwrap();

        let port = listener.port();
        let state = listener.state().to_string();
        assert!(port >= 1024);
        assert_eq!(state.len(), 64);

        // 1. /favicon.ico returns 204 and does not consume session
        let fav_resp = send_local_get(port, "/favicon.ico");
        assert!(fav_resp.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(fav_resp.contains("Cache-Control: no-store\r\n"));
        assert!(fav_resp.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(rx.try_recv().is_err());

        // 2. Bad state returns 403 and does not consume session
        let bad_resp = send_local_get(port, "/callback?state=wrong_state_value&status=approved");
        assert!(bad_resp.starts_with("HTTP/1.1 403 Forbidden\r\n"));
        assert!(bad_resp.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(bad_resp.contains("Connection: close\r\n"));
        assert!(bad_resp.contains("Cache-Control: no-store\r\n"));
        assert!(bad_resp.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(rx.try_recv().is_err());

        // 3. Valid state + approved returns Romanian HTML 200 and notifies Approved
        let ok_resp = send_local_get(port, &format!("/callback?state={state}&status=approved"));
        assert!(ok_resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(ok_resp.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(ok_resp.contains("Connection: close\r\n"));
        assert!(ok_resp.contains("Cache-Control: no-store\r\n"));
        assert!(ok_resp.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(ok_resp.contains(
            "Cont conectat cu succes! Poti inchide aceasta fila si reveni in CRP-Optimizer."
        ));

        let outcome = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(outcome, LoopbackOutcome::Approved);
    }

    #[test]
    fn loopback_listener_handles_denied_roundtrip() {
        let (tx, rx) = mpsc::channel();
        let listener = LoopbackAuthListener::bind_and_spawn_with_timeout(
            Duration::from_secs(10),
            move |outcome| {
                let _ = tx.send(outcome);
            },
        )
        .unwrap();

        let port = listener.port();
        let state = listener.state().to_string();

        let denied_resp = send_local_get(port, &format!("/callback?state={state}&status=denied"));
        assert!(denied_resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(denied_resp.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(denied_resp.contains("Cache-Control: no-store\r\n"));
        assert!(denied_resp.contains("X-Content-Type-Options: nosniff\r\n"));
        assert!(denied_resp.contains("Conectarea a fost anulata. Poti inchide aceasta fila."));

        let outcome = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(outcome, LoopbackOutcome::Denied);
    }

    #[test]
    fn telemetry_serializes_exact_camel_case_contract_and_checks_consent() {
        let payload = TelemetryPayload {
            hwid: "0".repeat(64),
            device_name: Some("LAPTOP-TEST (Laptop)".into()),
            os_name: "Windows 11".into(),
            os_build: Some("22631".into()),
            cpu_model: "Intel i5-12450HX".into(),
            cpu_cores_total: 12,
            cpu_p_cores: Some(8),
            cpu_e_cores: Some(4),
            ram_total_mb: 16384,
            gpu_model: "RTX 3050".into(),
            gpu_vram_mb: Some(4096),
            launcher: Some("Official".into()),
            java_version: Some("Temurin 25".into()),
            app_version: "1.0.17".into(),
            applied_tweaks: vec!["optimize_fps_input_lag".into()],
            game_mode_active: true,
        };

        let val = serde_json::to_value(&payload).unwrap();
        assert_eq!(val["deviceName"], "LAPTOP-TEST (Laptop)");
        assert_eq!(val["osName"], "Windows 11");
        assert_eq!(val["osBuild"], "22631");
        assert_eq!(val["cpuModel"], "Intel i5-12450HX");
        assert_eq!(val["cpuCoresTotal"], 12);
        assert_eq!(val["cpuPCores"], 8);
        assert_eq!(val["cpuECores"], 4);
        assert_eq!(val["ramTotalMb"], 16384);
        assert_eq!(val["gpuModel"], "RTX 3050");
        assert_eq!(val["gpuVramMb"], 4096);
        assert_eq!(val["javaVersion"], "Temurin 25");
        assert_eq!(val["appVersion"], "1.0.17");
        assert_eq!(val["appliedTweaks"][0], "optimize_fps_input_lag");
        assert_eq!(val["gameModeActive"], true);

        let err = send_telemetry("fake_token", &payload, false).unwrap_err();
        assert!(matches!(err, AuthError::ConsentRequired));
    }

    #[test]
    fn parses_account_devices_and_detects_local_and_different_hardware() {
        let json = r#"{
            "ok": true,
            "devices": [
                {
                    "deviceKey": "hwid:abcdef0123456789ffff",
                    "tokenId": "tok-1",
                    "deviceName": "DESKTOP-MAIN (Desktop)",
                    "hwidPrefix": "abcdef0123456789",
                    "osName": "Windows 11 Pro",
                    "cpuModel": "Intel Core i7-13700K",
                    "cpuCoresTotal": 24,
                    "gpuModel": "RTX 4070",
                    "gpuVramMb": 12288,
                    "ramTotalMb": 32768,
                    "appVersion": "1.0.17",
                    "lastSeenAt": "2026-12-21T18:00:00.000Z",
                    "isCurrentToken": true,
                    "isRevoked": false
                },
                {
                    "deviceKey": "hwid:9999888877776666aaaa",
                    "tokenId": "tok-2",
                    "deviceName": "LAPTOP-TRAVEL (Laptop)",
                    "hwidPrefix": "9999888877776666",
                    "osName": "Windows 10 Home",
                    "cpuModel": "Intel Core i5-12450HX",
                    "cpuCoresTotal": 12,
                    "gpuModel": "RTX 4060 Laptop GPU",
                    "gpuVramMb": 8192,
                    "ramTotalMb": 16384,
                    "appVersion": "1.0.17",
                    "lastSeenAt": "2026-12-21T15:00:00.000Z",
                    "isCurrentToken": false,
                    "isRevoked": false
                }
            ]
        }"#;

        let wire: DevicesWireResponse = serde_json::from_str(json).unwrap();
        assert_eq!(wire.devices.len(), 2);

        let local_hwid = "abcdef01234567890000111122223333444455556666777788889999aaaabbbb";
        assert!(is_local_device(&wire.devices[0], local_hwid));
        assert!(!is_local_device(&wire.devices[1], local_hwid));

        let mut sys = SystemInfo::detect();
        sys.cpu_model = "Intel Core i7-13700K".into();
        sys.gpu_model = "RTX 4070".into();
        sys.total_ram_mb = 32768;

        assert!(!has_different_hardware(&wire.devices[0], &sys));
        assert!(has_different_hardware(&wire.devices[1], &sys));
    }
}
