//! Безопасное извлечение тома iPod через Windows PnP.
//!
//! Порядок совпадает с `src/engine/windows_eject.py`: том открывается через
//! `CreateFileW`, `IOCTL_STORAGE_GET_DEVICE_NUMBER` находит физический диск,
//! SetupAPI находит его интерфейс, а `CM_Request_Device_EjectW` запрашивает
//! безопасное извлечение. При отказе диска повторяется запрос для USB-родителя.

#[cfg(not(windows))]
pub fn eject(_root: &std::path::Path) -> Result<(), String> {
    Err("Безопасное извлечение тома поддерживается только в Windows.".to_string())
}

#[cfg(windows)]
pub fn eject(root: &std::path::Path) -> Result<(), String> {
    windows::eject(root)
}

fn wide_len(value: &[u16]) -> usize {
    value.iter().position(|&ch| ch == 0).unwrap_or(value.len())
}

fn wide_text(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..wide_len(value)]).to_string()
}

fn ascii_lower(value: u16) -> u16 {
    if (0x41..=0x5a).contains(&value) {
        value + 0x20
    } else {
        value
    }
}

fn wide_equal_ignore_ascii_case(left: &[u16], right: &[u16]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(&a, &b)| ascii_lower(a) == ascii_lower(b))
}

fn wide_starts_with_ascii_ignore_case(value: &[u16], prefix: &str) -> bool {
    let mut expected = prefix.encode_utf16();
    for &ch in value {
        let Some(wanted) = expected.next() else {
            return true;
        };
        if ascii_lower(ch) != ascii_lower(wanted) {
            return false;
        }
    }
    expected.next().is_none()
}

fn is_nt_namespace(path: &[u16]) -> bool {
    wide_starts_with_ascii_ignore_case(path, r"\Device\")
        || wide_starts_with_ascii_ignore_case(path, r"\DosDevices\")
        || wide_starts_with_ascii_ignore_case(path, r"\??\")
}

/// `cbSize` у SetupAPI отличается на 32- и 64-разрядных системах, но
/// `DevicePath` начинается сразу после первого `DWORD`.
fn detail_header_size() -> usize {
    if std::mem::size_of::<usize>() == 8 {
        8
    } else {
        6
    }
}

/// Извлекает завершённый NUL путь устройства из буфера SetupAPI.
fn device_path_from_detail(buffer: &[usize], byte_len: usize) -> Option<Vec<u16>> {
    let path_offset = std::mem::size_of::<u32>();
    let path_bytes = path_len_checked(buffer, byte_len, path_offset)?;
    if path_bytes < std::mem::size_of::<u16>() {
        return None;
    }

    // SAFETY: `path_len_checked` проверил, что диапазон целиком лежит в буфере.
    // Выравнивание `usize` также подходит для `u16`.
    let bytes = unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>().add(path_offset), path_bytes)
    };
    let end = bytes
        .as_chunks::<{ std::mem::size_of::<u16>() }>()
        .0
        .iter()
        .position(|unit| u16::from_le_bytes([unit[0], unit[1]]) == 0)?;
    if end == 0 {
        return None;
    }

    let mut path: Vec<u16> = bytes[..end * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    path.push(0);
    Some(path)
}

fn path_len_checked(buffer: &[usize], byte_len: usize, offset: usize) -> Option<usize> {
    let allocation_len = buffer.len().checked_mul(std::mem::size_of::<usize>())?;
    if byte_len <= allocation_len && byte_len >= offset {
        Some(byte_len - offset)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_helpers_are_bounded_and_case_insensitive() {
        assert_eq!(wide_len(&[b'U' as u16, b'S' as u16, b'B' as u16, 0, 99]), 3);
        assert_eq!(wide_text(&[0x0410, 0x3b, 0x0411, 0]), "А;Б");
        assert!(wide_starts_with_ascii_ignore_case(
            &[
                b'u' as u16,
                b's' as u16,
                b'b' as u16,
                b'\\' as u16,
                b'v' as u16,
                b'i' as u16,
                b'd' as u16,
                b'_' as u16,
                b'1' as u16,
                b'2' as u16,
            ],
            r"USB\VID_",
        ));
        assert!(!wide_starts_with_ascii_ignore_case(&[b'U' as u16], "USB"));
        assert!(wide_starts_with_ascii_ignore_case(
            &[
                b'U' as u16,
                b'S' as u16,
                b'B' as u16,
                b'\\' as u16,
                b'V' as u16,
                b'I' as u16,
                b'D' as u16,
                b'_' as u16,
                b'1' as u16,
                b'2' as u16,
                0,
                0,
            ],
            r"USB\VID_",
        ));
        assert!(wide_equal_ignore_ascii_case(
            &[b'A' as u16, 0],
            &[b'a' as u16, 0]
        ));
    }

    #[test]
    fn nt_namespace_is_not_mistaken_for_a_dos_volume() {
        for prefix in [r"\Device\", r"\DosDevices\", r"\??\"] {
            let mut path: Vec<u16> = prefix.encode_utf16().collect();
            path.push(0);
            assert!(is_nt_namespace(&path), "{prefix}");
        }
        assert!(!is_nt_namespace(&[
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0
        ]));
        assert!(!is_nt_namespace(&[
            b'\\' as u16,
            b'\\' as u16,
            b'?' as u16,
            b'\\' as u16,
            b'C' as u16,
            b':' as u16,
            b'\\' as u16,
            0,
        ]));
    }

    #[test]
    fn interface_detail_header_matches_pointer_width() {
        let expected = if std::mem::size_of::<usize>() == 8 {
            8
        } else {
            6
        };
        assert_eq!(detail_header_size(), expected);
    }

    #[test]
    fn reads_interface_path_after_fixed_header() {
        let path = [
            b'\\' as u16,
            b'\\' as u16,
            b'?' as u16,
            b'\\' as u16,
            b'd' as u16,
            b'i' as u16,
            b's' as u16,
            b'k' as u16,
            b'0' as u16,
            0,
        ];
        let byte_len = 4 + path.len() * 2;
        let mut words = vec![0usize; byte_len.div_ceil(std::mem::size_of::<usize>())];
        words[0] = detail_header_size();

        // SAFETY: запись выполняется только внутри выделенного буфера.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                words.as_mut_ptr().cast::<u8>(),
                words.len() * std::mem::size_of::<usize>(),
            )
        };
        for (index, unit) in path.iter().enumerate() {
            let offset = 4 + index * 2;
            bytes[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
        }

        assert_eq!(
            device_path_from_detail(&words, byte_len),
            Some(path.to_vec())
        );
        assert_eq!(device_path_from_detail(&words, 3), None);
    }
}

#[cfg(windows)]
mod windows {
    use super::{
        detail_header_size, device_path_from_detail, is_nt_namespace, wide_equal_ignore_ascii_case,
        wide_len, wide_starts_with_ascii_ignore_case, wide_text,
    };
    use std::ffi::c_void;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::{Duration, Instant};

    type NativeHandle = *mut c_void;

    const INVALID_HANDLE_VALUE: NativeHandle = usize::MAX as *mut c_void;
    const DISK_INTERFACE_CLASS: Guid = Guid {
        data1: 0x53f5_6307,
        data2: 0xb6bf,
        data3: 0x11d0,
        data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
    };
    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002d_1080;
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_PATH_NOT_FOUND: u32 = 3;
    const ERROR_NOT_READY: u32 = 21;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INVALID_NAME: u32 = 123;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
    const ERROR_CONNECTION_INVALID: u32 = 2250;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const DIGCF_PRESENT: u32 = 0x0000_0002;
    const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
    const CR_SUCCESS: u32 = 0;
    const MAX_VOLUME_PATH_CHARS: usize = 32_768;
    const VOLUME_GUID_PATH_CHARS: usize = 50;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct DeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct DeviceInfoData {
        cb_size: u32,
        class_guid: Guid,
        dev_inst: u32,
        reserved: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct StorageDeviceNumber {
        _device_type: u32,
        device_number: u32,
        _partition_number: u32,
    }

    impl DeviceInterfaceData {
        fn new() -> Self {
            Self {
                cb_size: std::mem::size_of::<Self>() as u32,
                interface_class_guid: Guid {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                },
                flags: 0,
                reserved: 0,
            }
        }
    }

    impl DeviceInfoData {
        fn new() -> Self {
            Self {
                cb_size: std::mem::size_of::<Self>() as u32,
                class_guid: Guid {
                    data1: 0,
                    data2: 0,
                    data3: 0,
                    data4: [0; 8],
                },
                dev_inst: 0,
                reserved: 0,
            }
        }
    }

    struct Handle(NativeHandle);

    impl Handle {
        fn open(path: &[u16]) -> Result<Self, u32> {
            // SAFETY: путь завершён NUL; все аргументы имеют сигнатуры CreateFileW.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null_mut(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(unsafe { GetLastError() })
            } else {
                Ok(Self(handle))
            }
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: дескриптор получен из CreateFileW и ещё не закрыт.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct DeviceInfoSet(NativeHandle);

    impl DeviceInfoSet {
        fn new() -> Result<Self, u32> {
            // SAFETY: класс Guids указан, остальные необязательные аргументы — NULL.
            let handle = unsafe {
                SetupDiGetClassDevsW(
                    &DISK_INTERFACE_CLASS,
                    null(),
                    null_mut(),
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(unsafe { GetLastError() })
            } else {
                Ok(Self(handle))
            }
        }
    }

    impl Drop for DeviceInfoSet {
        fn drop(&mut self) {
            // SAFETY: набор создан SetupDiGetClassDevsW и ещё не уничтожен.
            unsafe {
                SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }

    struct ResolvedVolume {
        mount_point: PathBuf,
        mount_point_wide: Vec<u16>,
        device_path: Vec<u16>,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: NativeHandle,
        ) -> NativeHandle;
        fn DeviceIoControl(
            device: NativeHandle,
            control_code: u32,
            input: *mut c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: NativeHandle) -> i32;
        fn GetLastError() -> u32;
        fn GetVolumePathNameW(file_name: *const u16, volume_path: *mut u16, length: u32) -> i32;
        fn GetVolumeNameForVolumeMountPointW(
            mount_point: *const u16,
            volume_name: *mut u16,
            length: u32,
        ) -> i32;
    }

    #[link(name = "setupapi")]
    unsafe extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: *mut c_void,
            flags: u32,
        ) -> NativeHandle;
        fn SetupDiEnumDeviceInterfaces(
            device_info_set: NativeHandle,
            device_info_data: *mut c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            device_interface_data: *mut DeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            device_info_set: NativeHandle,
            device_interface_data: *mut DeviceInterfaceData,
            device_interface_detail_data: *mut c_void,
            device_interface_detail_data_size: u32,
            required_size: *mut u32,
            device_info_data: *mut DeviceInfoData,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(device_info_set: NativeHandle) -> i32;
    }

    #[link(name = "cfgmgr32")]
    unsafe extern "system" {
        fn CM_Request_Device_EjectW(
            dev_inst: u32,
            veto_type: *mut i32,
            veto_name: *mut u16,
            name_length: u32,
            flags: u32,
        ) -> u32;
        fn CM_Get_Parent(parent: *mut u32, dev_inst: u32, flags: u32) -> u32;
        fn CM_Get_Device_IDW(
            dev_inst: u32,
            buffer: *mut u16,
            buffer_length: u32,
            flags: u32,
        ) -> u32;
    }

    pub(super) fn eject(root: &Path) -> Result<(), String> {
        if !root.exists() {
            return Ok(());
        }
        let volume = resolve_volume(root)?;
        let disk_number = storage_number(&volume.device_path).map_err(|error| {
            format!(
                "Не удалось определить физический диск для тома {}: {error}.",
                volume.mount_point.display()
            )
        })?;
        eject_disk(disk_number, &volume)
    }

    fn resolve_volume(root: &Path) -> Result<ResolvedVolume, String> {
        if root.as_os_str().is_empty() {
            return Err("Не указан путь к тому iPod.".to_string());
        }
        let mut root_wide: Vec<u16> = root.as_os_str().encode_wide().collect();
        if root_wide.contains(&0) {
            return Err("Путь к тому iPod содержит недопустимый символ NUL.".to_string());
        }
        if is_nt_namespace(&root_wide) {
            return Err(
                "Для извлечения нужен путь тома Windows, а не путь устройства NT.".to_string(),
            );
        }
        root_wide.push(0);

        let mut mount_buffer = vec![0u16; MAX_VOLUME_PATH_CHARS];
        // SAFETY: вход и выход — корректные буферы UTF-16 указанного размера.
        let ok = unsafe {
            GetVolumePathNameW(
                root_wide.as_ptr(),
                mount_buffer.as_mut_ptr(),
                mount_buffer.len() as u32,
            )
        };
        if ok == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!(
                "Windows не смогла определить том для {} (ошибка {error}).",
                root.display()
            ));
        }
        let mut mount_point_wide = terminated_output(&mount_buffer).map_err(|error| {
            format!(
                "Windows вернула некорректный путь тома для {} (ошибка {error}).",
                root.display()
            )
        })?;
        let last = mount_point_wide.len() - 2;
        if mount_point_wide[last] == b'/' as u16 {
            mount_point_wide[last] = b'\\' as u16;
        } else if mount_point_wide[last] != b'\\' as u16 {
            mount_point_wide.insert(last, b'\\' as u16);
        }

        let mount_point = PathBuf::from(std::ffi::OsString::from_wide(
            &mount_point_wide[..mount_point_wide.len() - 1],
        ));
        let device_path = volume_guid_path(&mount_point_wide).map_err(|error| {
            if is_network_mount(&mount_point_wide) {
                format!(
                    "Сетевой том {} нельзя извлечь через локальное USB-устройство (ошибка {error}).",
                    mount_point.display()
                )
            } else {
                format!(
                    "Windows не смогла получить путь устройства для тома {} (ошибка {error}).",
                    mount_point.display()
                )
            }
        })?;

        Ok(ResolvedVolume {
            mount_point,
            mount_point_wide,
            device_path,
        })
    }

    fn terminated_output(buffer: &[u16]) -> Result<Vec<u16>, u32> {
        let len = wide_len(buffer);
        if len == 0 {
            Err(ERROR_INVALID_PARAMETER)
        } else if len == buffer.len() {
            Err(ERROR_INSUFFICIENT_BUFFER)
        } else {
            Ok(buffer[..=len].to_vec())
        }
    }

    fn is_network_mount(path: &[u16]) -> bool {
        wide_starts_with_ascii_ignore_case(path, r"\\?\UNC\")
            || (path.len() >= 2
                && path[0] == b'\\' as u16
                && path[1] == b'\\' as u16
                && path.get(2) != Some(&(b'?' as u16))
                && path.get(2) != Some(&(b'.' as u16)))
    }

    fn volume_guid_path(mount_point: &[u16]) -> Result<Vec<u16>, u32> {
        let mut buffer = [0u16; VOLUME_GUID_PATH_CHARS];
        // SAFETY: mount_point завершён NUL, buffer имеет capacity VOLUME_GUID_PATH_CHARS.
        let ok = unsafe {
            GetVolumeNameForVolumeMountPointW(
                mount_point.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
            )
        };
        if ok == 0 {
            Err(unsafe { GetLastError() })
        } else {
            let mut path = terminated_output(&buffer)?;
            trim_trailing_separator(&mut path);
            Ok(path)
        }
    }

    fn trim_trailing_separator(path: &mut Vec<u16>) {
        if path.len() >= 2 && path[path.len() - 2] == b'\\' as u16 {
            path.remove(path.len() - 2);
        }
    }

    fn storage_number(path: &[u16]) -> Result<u32, String> {
        let handle = Handle::open(path)
            .map_err(|error| format!("не удалось открыть том (ошибка Windows {error})"))?;
        let mut number = StorageDeviceNumber::default();
        let mut returned = 0u32;
        // SAFETY: выходной буфер и счётчик имеют корректные размеры и время жизни.
        let ok = unsafe {
            DeviceIoControl(
                handle.0,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                null_mut(),
                0,
                std::ptr::from_mut(&mut number).cast(),
                std::mem::size_of::<StorageDeviceNumber>() as u32,
                std::ptr::from_mut(&mut returned),
                null_mut(),
            )
        };
        if ok == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!(
                "не удалось определить номер физического диска (ошибка Windows {error})"
            ));
        }
        if (returned as usize) < std::mem::size_of::<StorageDeviceNumber>() {
            return Err("Windows вернула неполные данные о физическом диске.".to_string());
        }
        Ok(number.device_number)
    }

    fn eject_disk(disk_number: u32, volume: &ResolvedVolume) -> Result<(), String> {
        let info_set = DeviceInfoSet::new().map_err(|error| {
            format!("Windows не смогла перечислить дисковые устройства (ошибка {error}).")
        })?;

        let mut index = 0u32;
        loop {
            let mut interface = DeviceInterfaceData::new();
            // SAFETY: info_set действует, class_guid указывает на константу,
            // interface заполняется только внутри диапазона member_index.
            let found = unsafe {
                SetupDiEnumDeviceInterfaces(
                    info_set.0,
                    null_mut(),
                    &DISK_INTERFACE_CLASS,
                    index,
                    &mut interface,
                )
            };
            if found == 0 {
                let error = unsafe { GetLastError() };
                if error == ERROR_NO_MORE_ITEMS {
                    return Err(format!(
                        "Не удалось найти физический диск для тома {}.",
                        volume.mount_point.display()
                    ));
                }
                return Err(format!(
                    "Ошибка поиска дискового устройства Windows ({error})."
                ));
            }
            index = index.wrapping_add(1);

            let mut required = 0u32;
            // SAFETY: NULL-буфер допустим при нулевом размере; required получает размер.
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    info_set.0,
                    &mut interface,
                    null_mut(),
                    0,
                    &mut required,
                    null_mut(),
                );
            }
            if required < 6 {
                continue;
            }

            let buffer_size = required;
            // Vec<usize> обеспечивает выравнивание cbSize на обеих архитектурах.
            let mut detail =
                vec![0usize; (required as usize).div_ceil(std::mem::size_of::<usize>())];
            detail[0] = detail_header_size();
            let mut device_info = DeviceInfoData::new();
            // SAFETY: detail вмещает buffer_size байт и имеет требуемый cbSize.
            let detailed = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    info_set.0,
                    &mut interface,
                    detail.as_mut_ptr().cast(),
                    buffer_size,
                    &mut required,
                    &mut device_info,
                )
            };
            if detailed == 0 {
                continue;
            }
            let Some(device_path) = device_path_from_detail(&detail, buffer_size as usize) else {
                continue;
            };
            let matches = match storage_number(&device_path) {
                Ok(number) => number == disk_number,
                Err(_) => false,
            };
            if !matches {
                continue;
            }

            request_eject(device_info.dev_inst)?;
            return wait_for_volume(volume);
        }
    }

    fn request_eject(dev_inst: u32) -> Result<(), String> {
        let mut veto_type = 0i32;
        let mut veto_name = [0u16; 256];
        // SAFETY: veto_type и veto_name — выходные буферы соответствующего размера.
        let result = unsafe {
            CM_Request_Device_EjectW(
                dev_inst,
                &mut veto_type,
                veto_name.as_mut_ptr(),
                veto_name.len() as u32,
                0,
            )
        };
        if result == CR_SUCCESS {
            return Ok(());
        }

        let veto = wide_text(&veto_name);
        let mut failure = format!("код {result}, тип отказа {veto_type}");
        if !veto.is_empty() {
            failure.push_str(", устройство ");
            failure.push_str(&veto);
        }

        let mut parent = 0u32;
        // SAFETY: parent — корректный выходной DEVINST, flags не используются.
        if unsafe { CM_Get_Parent(&mut parent, dev_inst, 0) } == CR_SUCCESS {
            let mut parent_id = [0u16; 512];
            // SAFETY: parent_id — выходной буфер указанного размера.
            if unsafe {
                CM_Get_Device_IDW(parent, parent_id.as_mut_ptr(), parent_id.len() as u32, 0)
            } == CR_SUCCESS
                && wide_starts_with_ascii_ignore_case(&parent_id, r"USB\VID_")
            {
                let mut parent_veto_type = 0i32;
                let mut parent_veto_name = [0u16; 256];
                // SAFETY: выходные буферы соответствуют сигнатуре CM_Request_Device_EjectW.
                let parent_result = unsafe {
                    CM_Request_Device_EjectW(
                        parent,
                        &mut parent_veto_type,
                        parent_veto_name.as_mut_ptr(),
                        parent_veto_name.len() as u32,
                        0,
                    )
                };
                if parent_result == CR_SUCCESS {
                    return Ok(());
                }
                failure.push_str(&format!(
                    "; отказ USB-устройства: код {parent_result}, тип {parent_veto_type}"
                ));
                let parent_veto = wide_text(&parent_veto_name);
                if !parent_veto.is_empty() {
                    failure.push_str(", ");
                    failure.push_str(&parent_veto);
                }
            }
        }

        Err(format!(
            "Windows отказала в системном извлечении: {failure}. \
             Закройте MusicTools, iTunes и окна Проводника, затем повторите."
        ))
    }

    fn wait_for_volume(volume: &ResolvedVolume) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if !volume.mount_point.exists() {
                return Ok(());
            }
            // Для mounted folder после извлечения каталог может остаться пустым,
            // поэтому успехом считается и потеря связи каталога с этим томом.
            match volume_guid_path(&volume.mount_point_wide) {
                Ok(current) if !wide_equal_ignore_ascii_case(&current, &volume.device_path) => {
                    return Ok(());
                }
                Ok(_) => {}
                Err(
                    ERROR_FILE_NOT_FOUND
                    | ERROR_PATH_NOT_FOUND
                    | ERROR_NOT_READY
                    | ERROR_INVALID_PARAMETER
                    | ERROR_INVALID_NAME
                    | ERROR_DEVICE_NOT_CONNECTED
                    | ERROR_CONNECTION_INVALID,
                ) => {
                    return Ok(());
                }
                Err(_) => {}
            }

            let now = Instant::now();
            if now >= deadline {
                break;
            }
            thread::sleep(
                deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(250)),
            );
        }
        Err(format!(
            "Windows приняла запрос, но том {} не исчез за 15 секунд.",
            volume.mount_point.display()
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn volume_guid_device_path_has_no_trailing_separator() {
            let mut path = "\\\\?\\Volume{6f4bb0de-d43c-11f1-82e5-010101010000}\\"
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            trim_trailing_separator(&mut path);
            assert_eq!(path.last(), Some(&0));
            assert_ne!(path[path.len() - 2], b'\\' as u16);
        }

        #[test]
        #[ignore]
        fn ejects_connected_ipod_when_explicitly_requested() {
            if std::env::var_os("MT_TEST_EJECT").is_none() {
                return;
            }
            let Some(root) = std::env::var_os("MUSICTOOLS_IPOD_ROOT") else {
                return;
            };
            eject(Path::new(&root)).expect("iPod извлечён");
        }

        #[test]
        #[ignore]
        fn resolves_connected_ipod_without_ejecting() {
            let Some(root) = std::env::var_os("MUSICTOOLS_IPOD_ROOT") else {
                return;
            };
            let volume = resolve_volume(Path::new(&root)).expect("том разрешён");
            let disk = storage_number(&volume.device_path).expect("физический диск определён");
            println!(
                "{} -> disk {disk}, device {}",
                volume.mount_point.display(),
                wide_text(&volume.device_path)
            );
        }
    }
}
