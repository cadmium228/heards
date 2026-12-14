//! Перечисление аудиоустройств.

use cpal::traits::{DeviceTrait, HostTrait};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub default: bool,
}

fn describe(device: &cpal::Device, default_id: Option<String>) -> Option<DeviceInfo> {
    let id = device.id().ok()?.to_string();
    Some(DeviceInfo {
        default: default_id.as_deref() == Some(id.as_str()),
        name: device.to_string(),
        id,
    })
}

fn default_input_id() -> Option<String> {
    cpal::default_host()
        .default_input_device()?
        .id()
        .ok()
        .map(|id| id.to_string())
}

fn default_output_id() -> Option<String> {
    cpal::default_host()
        .default_output_device()?
        .id()
        .ok()
        .map(|id| id.to_string())
}

pub fn list_inputs() -> Vec<DeviceInfo> {
    let default_id = default_input_id();
    cpal::default_host()
        .input_devices()
        .map(|devices| {
            devices
                .filter_map(|device| describe(&device, default_id.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn list_outputs() -> Vec<DeviceInfo> {
    let default_id = default_output_id();
    cpal::default_host()
        .output_devices()
        .map(|devices| {
            devices
                .filter_map(|device| describe(&device, default_id.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Устройство по идентификатору; пустой идентификатор — устройство по умолчанию.
pub fn find(device_id: &str, input: bool) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let fallback = || {
        if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
    };
    if device_id.is_empty() {
        return fallback();
    }
    let mut devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    }
    .ok()?;
    devices
        .find(|device| device.id().map(|id| id.to_string()).ok().as_deref() == Some(device_id))
        .or_else(fallback)
}

/// Понятное имя устройства по идентификатору.
pub fn name_of(device_id: &str, input: bool) -> String {
    let list = if input { list_inputs() } else { list_outputs() };
    list.iter()
        .find(|device| device.id == device_id)
        .map(|device| device.name.clone())
        .unwrap_or_else(|| "Устройство по умолчанию".to_string())
}
