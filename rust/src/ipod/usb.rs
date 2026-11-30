use std::process::Stdio;

use serde_json::Value;

use crate::env;

#[derive(Debug, Clone)]
pub struct UsbInfo {
    pub serial: String,
    pub product_id: u16,
    pub capacity_gb: Option<f64>,
}

pub fn for_mountpoint(root: &std::path::Path) -> Option<UsbInfo> {
    use std::os::windows::ffi::OsStrExt;

    let letter = match root.as_os_str().encode_wide().next()? {
        value @ (0x41..=0x5a) => value,
        value @ (0x61..=0x7a) => value - 32,
        _ => return None,
    };
    let letter = char::from_u32(letter as u32)?;
    let script = format!(
        "$disk = Get-Partition -DriveLetter {letter} -ErrorAction Stop | Get-Disk | Select-Object Path,SerialNumber,Size; \
         $usb = Get-PnpDevice -PresentOnly | Where-Object {{ $_.InstanceId -like 'USB\\VID_05AC&PID_*' }} | Select-Object InstanceId,FriendlyName; \
         @{{ Disk=$disk; Usb=$usb }} | ConvertTo-Json -Compress -Depth 4"
    );
    let output = env::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let json: Value = serde_json::from_str(&text).ok()?;
    let disk = &json["Disk"];
    let disk_path = disk["Path"].as_str().unwrap_or_default();
    let disk_serial = disk["SerialNumber"]
        .as_str()
        .map(str::trim)
        .filter(|serial| !serial.is_empty() && !is_guid_like(serial))
        .unwrap_or_default()
        .to_string();
    let capacity_gb = disk["Size"]
        .as_i64()
        .map(|size| ((size as f64 / 1_000_000_000.0) * 10.0).round() / 10.0);
    let usbstor_serial = usbstor_serial(disk_path).unwrap_or_default();
    let mut devices = Vec::new();
    for value in object_list(&json["Usb"]) {
        let Some(instance) = value["InstanceId"].as_str() else {
            continue;
        };
        if let Some((product_id, serial)) = parse_instance(instance) {
            devices.push((product_id, serial));
        }
    }
    let mut selected = if !usbstor_serial.is_empty() {
        devices
            .iter()
            .find(|(_, serial)| serial.eq_ignore_ascii_case(&usbstor_serial))
            .cloned()
    } else {
        None
    };
    if selected.is_none() && devices.len() == 1 {
        selected = devices.first().cloned();
    }
    selected.map(|(product_id, usb_serial)| UsbInfo {
        serial: if disk_serial.is_empty() {
            usb_serial
        } else {
            disk_serial
        },
        product_id,
        capacity_gb,
    })
}

fn object_list(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(values) => values.iter().collect(),
        Value::Object(_) => vec![value],
        _ => Vec::new(),
    }
}

fn is_guid_like(value: &str) -> bool {
    value.len() >= 8 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn usbstor_serial(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('#').collect();
    if parts.len() < 3 || !parts[0].to_ascii_lowercase().ends_with("usbstor") {
        return None;
    }
    let serial = parts[2].split('&').next()?.trim();
    (!serial.is_empty()).then(|| serial.to_string())
}

fn parse_instance(instance: &str) -> Option<(u16, String)> {
    let mut parts = instance.split('\\');
    if !parts.next()?.eq_ignore_ascii_case("USB") {
        return None;
    }
    let hardware = parts.next()?.to_ascii_uppercase();
    let vendor = hardware
        .split('&')
        .find_map(|part| part.strip_prefix("VID_"))?;
    let product = hardware
        .split('&')
        .find_map(|part| part.strip_prefix("PID_"))?;
    if u16::from_str_radix(vendor, 16).ok()? != 0x05ac {
        return None;
    }
    let product_id = u16::from_str_radix(product, 16).ok()?;
    let serial = parts.next().unwrap_or_default().trim().to_string();
    Some((product_id, serial))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn detects_connected_ipod_usb() {
        let Some(root) = std::env::var_os("MUSICTOOLS_IPOD_ROOT") else {
            return;
        };
        let info = for_mountpoint(std::path::Path::new(&root)).expect("USB iPod определён");
        assert_ne!(info.product_id, 0);
        println!("{info:?}");
    }

    #[test]
    fn parses_apple_usb_instance_and_usbstor_serial() {
        let instance = r"USB\VID_05AC&PID_1260\000A2700188B533D";
        assert_eq!(
            parse_instance(instance),
            Some((0x1260, "000A2700188B533D".into()))
        );
        assert_eq!(parse_instance(r"USB\VID_1234&PID_1260\SERIAL"), None);
        let path = r"\\?\usbstor#disk&ven_apple&prod_ipod&rev_1.62#000a2700188b533d&0#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}";
        assert_eq!(usbstor_serial(path).as_deref(), Some("000a2700188b533d"));
    }

    #[test]
    fn guid_like_disk_serials_are_not_used_as_model_serials() {
        assert!(is_guid_like("000A2700188B533D"));
        assert!(!is_guid_like("7M636BTMVQT"));
    }
}
