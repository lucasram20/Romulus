//! Device panel bridges (`adb` for Android, `xcrun simctl` for iOS simulators).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::error::{RuntimeError, RuntimeResult};

const MAX_DEVICE_ID_LEN: usize = 256;
const SIMCTL_RUNTIME_PREFIX: &str = "com.apple.CoreSimulator.SimRuntime.";
const SIMCTL_DEVICE_TYPE_PREFIX: &str = "com.apple.CoreSimulator.SimDeviceType.";

/// Target mobile device platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    /// Android physical device or emulator managed via `adb`.
    Android,
    /// Apple iOS/tvOS/watchOS simulator managed via `xcrun simctl`.
    Ios,
}

/// Reported runtime state of a discovered mobile device or simulator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    /// Android device connected and ready (`adb` state `device`).
    Online,
    /// iOS simulator currently booted (`simctl` state `Booted`).
    Booted,
    /// Device disconnected or offline.
    Offline,
    /// Simulator powered off (`simctl` state `Shutdown`).
    Shutdown,
    /// Android device awaiting USB debugging authorization.
    Unauthorized,
    /// Any other transitional or unrecognized state.
    Unknown,
}

/// Normalized metadata describing a mobile device or simulator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDescriptor {
    /// Platform-native identifier (Android serial/transport address or iOS UDID).
    pub id: String,
    /// Device platform.
    pub platform: DevicePlatform,
    /// Display name (model/simulator name, falling back to id).
    pub name: String,
    /// Current runtime state.
    pub state: DeviceState,
    /// Optional hardware/device model identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional OS/runtime version string (e.g. `"iOS 18.2"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    /// Whether the target is an emulator or simulator rather than physical hardware.
    pub is_emulator: bool,
}

/// Validates a device identifier before passing it as an argument to `adb` or `xcrun`.
///
/// Rejects empty ids, ids longer than 256 bytes, leading `-` (option injection), path traversal
/// (`..`), whitespace, and shell metacharacters.
pub fn validate_device_id(id: &str) -> RuntimeResult<&str> {
    if id.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "device id must not be empty".to_owned(),
        ));
    }
    if id.len() > MAX_DEVICE_ID_LEN {
        return Err(RuntimeError::InvalidInput(format!(
            "device id exceeds maximum length of {MAX_DEVICE_ID_LEN} bytes"
        )));
    }
    if id.starts_with('-') {
        return Err(RuntimeError::InvalidInput(format!(
            "device id '{id}' must not start with '-'"
        )));
    }
    if id == "." || id.contains("..") {
        return Err(RuntimeError::InvalidInput(format!(
            "device id '{id}' contains disallowed path segment"
        )));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'-'))
    {
        return Err(RuntimeError::InvalidInput(format!(
            "device id '{id}' contains disallowed characters"
        )));
    }
    Ok(id)
}

/// Parses stdout from `adb devices -l` into normalized [`DeviceDescriptor`] records.
#[must_use]
pub fn parse_adb_devices_output(stdout: &str) -> Vec<DeviceDescriptor> {
    let mut devices = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('*')
            || trimmed.to_ascii_lowercase().starts_with("list of devices")
        {
            continue;
        }

        let mut tokens = trimmed.split_whitespace();
        let (Some(id), Some(raw_state)) = (tokens.next(), tokens.next()) else {
            continue;
        };
        if validate_device_id(id).is_err() {
            continue;
        }

        let state = match raw_state {
            "device" => DeviceState::Online,
            "offline" => DeviceState::Offline,
            "unauthorized" => DeviceState::Unauthorized,
            _ => DeviceState::Unknown,
        };

        let mut model: Option<String> = None;
        let mut product: Option<String> = None;
        let mut device_code: Option<String> = None;
        let mut os_version: Option<String> = None;

        for token in tokens {
            let Some((key, value)) = token.split_once(':') else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            match key {
                "model" => model = Some(value.to_owned()),
                "product" => product = Some(value.to_owned()),
                "device" => device_code = Some(value.to_owned()),
                "android" => os_version = Some(value.to_owned()),
                _ => {}
            }
        }

        let is_emulator = id.starts_with("emulator-")
            || product.as_deref().is_some_and(|p| {
                p.starts_with("sdk_") || p.to_ascii_lowercase().contains("emulator")
            })
            || device_code
                .as_deref()
                .is_some_and(|d| d.starts_with("emu") || d.starts_with("generic"));

        let name = model
            .clone()
            .or(product)
            .or(device_code)
            .unwrap_or_else(|| id.to_owned());

        devices.push(DeviceDescriptor {
            id: id.to_owned(),
            platform: DevicePlatform::Android,
            name,
            state,
            model,
            os_version,
            is_emulator,
        });
    }

    devices
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct SimctlDevicesOutput {
    devices: BTreeMap<String, Vec<SimctlDeviceEntry>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimctlDeviceEntry {
    udid: String,
    name: String,
    state: String,
    #[serde(default = "default_true")]
    is_available: bool,
    #[serde(default)]
    availability_error: Option<String>,
    #[serde(default)]
    device_type_identifier: Option<String>,
}

fn parse_simctl_runtime_version(runtime_key: &str) -> Option<String> {
    let trimmed = runtime_key
        .strip_prefix(SIMCTL_RUNTIME_PREFIX)
        .unwrap_or(runtime_key)
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((family, version_part)) = trimmed.split_once('-') {
        let dotted = version_part.replace('-', ".");
        Some(format!("{family} {dotted}"))
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_simctl_device_type(identifier: &str) -> Option<String> {
    let trimmed = identifier
        .strip_prefix(SIMCTL_DEVICE_TYPE_PREFIX)
        .unwrap_or(identifier)
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.replace('-', " "))
}

/// Parses JSON stdout from `xcrun simctl list devices -j` into normalized [`DeviceDescriptor`]
/// records, omitting unavailable simulators.
pub fn parse_simctl_devices_json(json_str: &str) -> RuntimeResult<Vec<DeviceDescriptor>> {
    let parsed: SimctlDevicesOutput = serde_json::from_str(json_str)?;
    let mut devices = Vec::new();

    for (runtime_key, entries) in parsed.devices {
        let os_version = parse_simctl_runtime_version(&runtime_key);
        for entry in entries {
            if !entry.is_available || entry.availability_error.is_some() {
                continue;
            }
            if validate_device_id(&entry.udid).is_err() {
                continue;
            }

            let state = if entry.state.eq_ignore_ascii_case("booted") {
                DeviceState::Booted
            } else if entry.state.eq_ignore_ascii_case("shutdown")
                || entry.state.eq_ignore_ascii_case("shutting down")
            {
                DeviceState::Shutdown
            } else {
                DeviceState::Unknown
            };

            let model = entry
                .device_type_identifier
                .as_deref()
                .and_then(parse_simctl_device_type)
                .or_else(|| Some(entry.name.clone()));

            devices.push(DeviceDescriptor {
                id: entry.udid,
                platform: DevicePlatform::Ios,
                name: entry.name,
                state,
                model,
                os_version: os_version.clone(),
                is_emulator: true,
            });
        }
    }

    Ok(devices)
}

/// Safe argv-only bridge over `adb` and `xcrun simctl`.
#[derive(Debug, Clone, Default)]
pub struct DeviceBridge {
    adb_path: Option<PathBuf>,
    xcrun_path: Option<PathBuf>,
}

impl DeviceBridge {
    /// Creates a bridge that discovers `adb` and `xcrun` dynamically via `PATH`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a bridge with explicit binary path overrides.
    #[must_use]
    pub fn with_paths(adb_path: Option<PathBuf>, xcrun_path: Option<PathBuf>) -> Self {
        Self {
            adb_path,
            xcrun_path,
        }
    }

    /// Resolves the `adb` binary path or returns [`RuntimeError::Unavailable`].
    pub fn resolve_adb(&self) -> RuntimeResult<PathBuf> {
        if let Some(ref explicit) = self.adb_path {
            return Ok(explicit.clone());
        }
        which::which("adb")
            .map_err(|err| RuntimeError::Unavailable(format!("adb not found on PATH: {err}")))
    }

    /// Resolves the `xcrun` binary path or returns [`RuntimeError::Unavailable`].
    pub fn resolve_xcrun(&self) -> RuntimeResult<PathBuf> {
        if let Some(ref explicit) = self.xcrun_path {
            return Ok(explicit.clone());
        }
        which::which("xcrun")
            .map_err(|err| RuntimeError::Unavailable(format!("xcrun not found on PATH: {err}")))
    }

    /// Lists Android devices by executing `adb devices -l` directly without a shell.
    pub async fn list_android_devices(&self) -> RuntimeResult<Vec<DeviceDescriptor>> {
        let adb = self.resolve_adb()?;
        let output = Command::new(adb).args(["devices", "-l"]).output().await?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RuntimeError::Internal(format!(
                "adb devices failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_adb_devices_output(&stdout))
    }

    /// Lists iOS simulators by executing `xcrun simctl list devices -j` directly without a shell.
    pub async fn list_ios_devices(&self) -> RuntimeResult<Vec<DeviceDescriptor>> {
        let xcrun = self.resolve_xcrun()?;
        let output = Command::new(xcrun)
            .args(["simctl", "list", "devices", "-j"])
            .output()
            .await?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RuntimeError::Internal(format!(
                "xcrun simctl list devices failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        parse_simctl_devices_json(&stdout)
    }

    /// Lists devices for one platform, or aggregates all available local platforms when `platform`
    /// is `None`.
    pub async fn list_devices(
        &self,
        platform: Option<DevicePlatform>,
    ) -> RuntimeResult<Vec<DeviceDescriptor>> {
        match platform {
            Some(DevicePlatform::Android) => self.list_android_devices().await,
            Some(DevicePlatform::Ios) => self.list_ios_devices().await,
            None => {
                let mut devices = Vec::new();
                let mut any_available = false;
                let mut unavailable_reasons = Vec::new();

                match self.list_android_devices().await {
                    Ok(android) => {
                        any_available = true;
                        devices.extend(android);
                    }
                    Err(RuntimeError::Unavailable(reason)) => unavailable_reasons.push(reason),
                    Err(err) => return Err(err),
                }

                match self.list_ios_devices().await {
                    Ok(ios) => {
                        any_available = true;
                        devices.extend(ios);
                    }
                    Err(RuntimeError::Unavailable(reason)) => unavailable_reasons.push(reason),
                    Err(err) => return Err(err),
                }

                if !any_available {
                    return Err(RuntimeError::Unavailable(format!(
                        "no local device toolchains available: {}",
                        unavailable_reasons.join("; ")
                    )));
                }
                Ok(devices)
            }
        }
    }

    /// Captures a PNG screenshot from `device_id` using argv-only process execution.
    ///
    /// Always validates `device_id` before resolving binaries or spawning processes.
    pub async fn capture_screenshot(
        &self,
        platform: DevicePlatform,
        device_id: &str,
    ) -> RuntimeResult<Vec<u8>> {
        let valid_id = validate_device_id(device_id)?;
        let output = match platform {
            DevicePlatform::Android => {
                let adb = self.resolve_adb()?;
                Command::new(adb)
                    .args(["-s", valid_id, "exec-out", "screencap", "-p"])
                    .output()
                    .await?
            }
            DevicePlatform::Ios => {
                let xcrun = self.resolve_xcrun()?;
                Command::new(xcrun)
                    .args(["simctl", "io", valid_id, "screenshot", "--type=png", "-"])
                    .output()
                    .await?
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(RuntimeError::Internal(format!(
                "device screenshot capture failed ({}): {}",
                output.status,
                stderr.trim()
            )));
        }

        Ok(output.stdout)
    }
}
