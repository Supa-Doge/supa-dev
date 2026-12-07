use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Where Qwen Code tasks run. Settings written before modes existed mean `Gateway`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Cloud tasks; a local model edits prompts rejected with HTTP 400.
    #[default]
    Gateway,
    /// Cloud tasks through a passthrough gateway, no local editing.
    Cloud,
    /// All tasks run on the local model in LM Studio.
    Local,
}
impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Gateway, Mode::Cloud, Mode::Local];
    pub fn title(self) -> &'static str {
        match self {
            Mode::Gateway => "Гейтвей",
            Mode::Cloud => "Облако напрямую",
            Mode::Local => "Локально",
        }
    }
    pub fn needs_cloud_key(self) -> bool {
        self != Mode::Local
    }
    pub fn needs_local_model(self) -> bool {
        self != Mode::Cloud
    }
}

pub const LOCAL_CONTEXTS: [u32; 2] = [65536, 131072];

fn legacy_local_model() -> String {
    // Installations from before the model registry already have this model on disk.
    "huihui-qwen3.8-27b".into()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub workspace: String,
    pub cloud_model: String,
    pub gateway_port: u16,
    pub setup_completed: bool,
    pub yolo: bool,
    pub mode: Mode,
    /// Preset id from backend/config/gateway.json `providers`.
    pub provider: String,
    pub custom_base_url: String,
    /// Model id from backend/config/local-models.json.
    #[serde(default = "legacy_local_model")]
    pub local_model: String,
    pub local_context: u32,
}
impl Default for Settings {
    fn default() -> Self {
        let users = directories::UserDirs::new().expect("user directory");
        let desktop = users
            .desktop_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| users.home_dir().join("Desktop"));
        Self {
            workspace: desktop.join("qwen").to_string_lossy().into(),
            cloud_model: "qwen4-max".into(),
            gateway_port: 1236,
            setup_completed: false,
            yolo: true,
            mode: Mode::Gateway,
            provider: "qwencloud".into(),
            custom_base_url: String::new(),
            // New installs start on the main Qwen4 build; legacy files keep the 27B (field default).
            local_model: "qwen4-35b-a3b-mix33".into(),
            local_context: LOCAL_CONTEXTS[0],
        }
    }
}
/// Stored with DPAPI on Windows and 0600 on Linux; never written to logs or settings.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Secrets {
    pub qwen: String,
    pub kitani: String,
    pub custom: String,
    pub hf: String,
}
impl Secrets {
    /// Key for a provider preset's `secret` name from gateway.json.
    pub fn get_mut(&mut self, name: &str) -> &mut String {
        match name {
            "kitani" => &mut self.kitani,
            "custom" => &mut self.custom,
            "hf" => &mut self.hf,
            _ => &mut self.qwen,
        }
    }
    pub fn all(&self) -> [&str; 4] {
        [&self.qwen, &self.kitani, &self.custom, &self.hf]
    }
}
/// The provider presets and local model registry the backend ships with.
pub fn providers() -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(include_str!("../backend/config/gateway.json"))
        .expect("gateway catalog")["providers"]
        .clone()
}
pub fn local_models() -> serde_json::Value {
    serde_json::from_str(include_str!("../backend/config/local-models.json"))
        .expect("local model registry")
}
pub fn provider_secret(provider: &str) -> String {
    providers()[provider]["secret"]
        .as_str()
        .unwrap_or("qwen")
        .to_string()
}
/// Whether the selected mode has the credentials it needs to run.
pub fn has_required_key(settings: &Settings, secrets: &mut Secrets) -> bool {
    !settings.mode.needs_cloud_key()
        || !secrets
            .get_mut(&provider_secret(&settings.provider))
            .trim()
            .is_empty()
}

pub fn home() -> PathBuf {
    std::env::var_os("SUPA_DEV_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            directories::ProjectDirs::from("", "", "SupaDev")
                .expect("app directory")
                .data_local_dir()
                .into()
        })
}
pub fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().context("parent directory")?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o700))?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        std::io::Write::write_all(&mut file, bytes)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(windows)]
    fs::write(path, bytes)?;
    Ok(())
}
pub fn editor_enabled() -> bool {
    fs::read(home().join("local-editor.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value["enabled"].as_bool())
        .unwrap_or(true)
}
pub fn load() -> (Settings, Secrets) {
    let dir = home();
    let settings = fs::read(dir.join("config.json"))
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default();
    let secrets = fs::read(dir.join("secrets.bin"))
        .ok()
        .and_then(|v| unseal(&v).ok())
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default();
    (settings, secrets)
}
pub fn save(settings: &Settings, secrets: &Secrets) -> Result<()> {
    anyhow::ensure!(
        settings.gateway_port > 1024 && settings.gateway_port != 1234,
        "Выберите порт шлюза выше 1024, отличный от 1234"
    );
    anyhow::ensure!(
        !settings.workspace.trim().is_empty(),
        "Укажите рабочую папку"
    );
    anyhow::ensure!(
        LOCAL_CONTEXTS.contains(&settings.local_context),
        "Контекст локальной модели: 65536 или 131072 токенов"
    );
    if settings.provider == "custom" && settings.mode.needs_cloud_key() {
        validate_custom_url(&settings.custom_base_url)?;
    }
    private_write(
        &home().join("config.json"),
        &serde_json::to_vec_pretty(settings)?,
    )?;
    private_write(
        &home().join("secrets.bin"),
        &seal(&serde_json::to_vec(secrets)?)?,
    )
}
/// The key goes to this server: plain http is allowed only through a loopback tunnel.
pub fn validate_custom_url(url: &str) -> Result<()> {
    let url = url.trim();
    let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|prefix| {
            url.strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
        });
    anyhow::ensure!(
        url.starts_with("https://") || loopback,
        "Адрес своего сервера должен начинаться с https:// (или http://127.0.0.1 для SSH-туннеля)"
    );
    Ok(())
}
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}
pub fn import_qwen_key() -> Option<String> {
    if let Ok(key) = std::env::var("QWENCLOUD_TOKEN_PLAN_API_KEY") {
        if !key.is_empty() {
            return Some(key);
        }
    }
    let path = directories::UserDirs::new()?
        .home_dir()
        .join(".qwen/settings.json");
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    value
        .pointer("/env/QWENCLOUD_TOKEN_PLAN_API_KEY")?
        .as_str()
        .map(str::to_string)
}
#[cfg(windows)]
fn crypt(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    anyhow::ensure!(
        ok != 0,
        "Не удалось открыть локальное хранилище ключей: {}",
        std::io::Error::last_os_error()
    );
    let result =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}
#[cfg(windows)]
fn seal(data: &[u8]) -> Result<Vec<u8>> {
    crypt(data, true)
}
#[cfg(windows)]
fn unseal(data: &[u8]) -> Result<Vec<u8>> {
    crypt(data, false)
}
#[cfg(not(windows))]
fn seal(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}
#[cfg(not(windows))]
fn unseal(data: &[u8]) -> Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secret_roundtrip() {
        let value = b"synthetic-only";
        assert_eq!(unseal(&seal(value).unwrap()).unwrap(), value);
    }
    #[test]
    fn defaults_keep_local_and_cloud_ports_separate() {
        assert_ne!(Settings::default().gateway_port, 1234);
    }
    #[test]
    fn settings_without_mode_migrate_to_gateway_and_keep_downloaded_model() {
        let legacy: Settings = serde_json::from_str(
            r#"{"workspace":"w","cloud_model":"qwen3.7-plus","gateway_port":1300,"setup_completed":true,"yolo":false}"#,
        )
        .unwrap();
        assert_eq!(legacy.mode, Mode::Gateway);
        assert_eq!(legacy.provider, "qwencloud");
        assert_eq!(legacy.local_model, "huihui-qwen3.8-27b");
        assert_eq!(legacy.local_context, 65536);
        assert_eq!(
            (
                legacy.cloud_model.as_str(),
                legacy.gateway_port,
                legacy.yolo
            ),
            ("qwen3.7-plus", 1300, false)
        );
        let json = serde_json::to_value(&legacy).unwrap();
        assert_eq!(json["mode"], "gateway");
        assert!(json.get("qwen").is_none() && json.get("hf").is_none());
    }
    #[test]
    fn modes_roundtrip_and_old_secrets_keep_qwen_key() {
        for mode in Mode::ALL {
            let value = Settings {
                mode,
                ..Settings::default()
            };
            let back: Settings =
                serde_json::from_str(&serde_json::to_string(&value).unwrap()).unwrap();
            assert_eq!(back.mode, mode);
        }
        let secrets: Secrets = serde_json::from_str(r#"{"qwen":"synthetic-only"}"#).unwrap();
        assert_eq!(secrets.qwen, "synthetic-only");
        assert!(secrets.hf.is_empty() && secrets.kitani.is_empty());
    }
    #[test]
    fn required_key_follows_mode_and_provider() {
        let mut secrets = Secrets::default();
        let mut settings = Settings::default();
        assert!(!has_required_key(&settings, &mut secrets));
        settings.mode = Mode::Local;
        assert!(has_required_key(&settings, &mut secrets));
        settings.mode = Mode::Cloud;
        settings.provider = "kitani".into();
        secrets.qwen = "synthetic-only".into();
        assert!(!has_required_key(&settings, &mut secrets));
        secrets.kitani = "synthetic-only".into();
        assert!(has_required_key(&settings, &mut secrets));
    }
    #[test]
    fn custom_server_requires_https_or_loopback() {
        for ok in [
            "https://gpu.example/v1",
            "http://127.0.0.1:8080/v1",
            "http://localhost/v1",
        ] {
            assert!(validate_custom_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://203.0.113.5:1234/v1",
            "http://localhost.evil/v1",
            "",
            "ftp://x",
        ] {
            assert!(validate_custom_url(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn bundled_catalogs_match_settings_defaults() {
        let defaults = Settings::default();
        assert!(providers()[&defaults.provider]["baseUrl"].is_string());
        let registry = local_models();
        let ids: Vec<_> = registry["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&defaults.local_model.as_str()));
        assert!(ids.contains(&registry["default"].as_str().unwrap()));
    }
}
