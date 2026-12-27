//! Native storage inventory and administrator-helper adapters.
//! Inventory disk handles use zero access: their IOCTLs are FILE_ANY_ACCESS.

use std::{collections::HashMap, ffi::c_void, mem::size_of};

use lucis_rover_storage::{
    BusKind, Disk, DriveType, Extent, FsKind, Health, Mapping, MappingKind, MediaKind, Partition,
    PartitionStyle, ReadIssue, ReadIssueKind, Snapshot, Volume, parttype::PartType,
};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Parent, CM_Request_Device_EjectW, CR_SUCCESS, DIGCF_DEVICEINTERFACE,
            DIGCF_PRESENT, HDEVINFO, PNP_VETO_TYPE, SP_DEVICE_INTERFACE_DATA,
            SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
            SetupDiGetDeviceInterfaceDetailW,
        },
        Foundation::{
            CloseHandle, ERROR_GEN_FAILURE, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_FUNCTION,
            ERROR_MORE_DATA, ERROR_NO_MORE_FILES, ERROR_NO_MORE_ITEMS, ERROR_NOT_READY,
            ERROR_NOT_SUPPORTED, HANDLE,
        },
        NetworkManagement::WNet::WNetGetConnectionW,
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW,
            GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING, QueryDosDeviceW, STORAGE_BUS_TYPE,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
                RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            IO::DeviceIoControl,
            Ioctl::{
                DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_EXTENT, DISK_GEOMETRY_EX,
                DRIVE_LAYOUT_INFORMATION_EX, DRIVE_LAYOUT_INFORMATION_GPT,
                DRIVE_LAYOUT_INFORMATION_MBR, GUID_DEVINTERFACE_CDROM, GUID_DEVINTERFACE_DISK,
                IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
                IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
                PARTITION_INFORMATION_EX, PARTITION_STYLE_GPT, PARTITION_STYLE_MBR,
                PARTITION_STYLE_RAW, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
                STORAGE_DEVICE_ID_DESCRIPTOR, STORAGE_DEVICE_NUMBER, STORAGE_IDENTIFIER,
                STORAGE_PROPERTY_QUERY, StorageDeviceIdProperty, StorageDeviceProperty,
                StorageDeviceSeekPenaltyProperty, StorageIdAssocDevice, StorageIdCodeSetBinary,
                StorageIdTypeFCPHName, VOLUME_DISK_EXTENTS,
            },
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::{VARIANT, VariantClear},
            Wmi::{
                IWbemClassObject, IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT,
                WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_S_TIMEDOUT, WbemLocator,
            },
        },
    },
    core::{BSTR, PCWSTR, PWSTR, w},
};

use crate::fs::volume::dos_mapping_target;
use crate::wstr::{from_wide, from_wide_os, wide};

pub mod admin;
mod health;
pub use health::drive_health;

/// Hyper-V virtual disks answer the optional seek-penalty probe with ERROR_GEN_FAILURE rather
/// than "not supported"; the disk itself is fine, so it only means the media type is unknown.
fn seek_penalty_unsupported(error: &ProbeError) -> bool {
    error.kind == ReadIssueKind::Unsupported || error.code == Some(ERROR_GEN_FAILURE.to_hresult())
}

#[derive(Clone, Debug)]
struct ProbeError {
    kind: ReadIssueKind,
    detail: String,
    code: Option<windows::core::HRESULT>,
}

impl ProbeError {
    fn native(error: windows::core::Error) -> Self {
        let kind = if error.code() == ERROR_INVALID_FUNCTION.to_hresult()
            || error.code() == ERROR_NOT_SUPPORTED.to_hresult()
        {
            ReadIssueKind::Unsupported
        } else {
            ReadIssueKind::Unavailable
        };
        Self {
            kind,
            detail: error.to_string(),
            code: Some(error.code()),
        }
    }

    fn invalid(detail: impl Into<String>) -> Self {
        Self {
            kind: ReadIssueKind::InvalidData,
            detail: detail.into(),
            code: None,
        }
    }

    fn unavailable(detail: impl Into<String>) -> Self {
        Self {
            kind: ReadIssueKind::Unavailable,
            detail: detail.into(),
            code: None,
        }
    }

    fn issue(self, source: &str) -> ReadIssue {
        ReadIssue {
            source: source.into(),
            kind: self.kind,
            detail: self.detail,
        }
    }
}

/// Closes the handle on drop.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this guard owns one successfully opened device/process/snapshot handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Opens a device for IOCTLs only (no read/write access, so no admin needed).
fn open_device(path: &str) -> Option<Handle> {
    open_device_checked(path).ok()
}

fn open_device_checked(path: &str) -> Result<Handle, ProbeError> {
    let p = wide(path);
    // SAFETY: the terminated name remains live; a successful handle transfers to its sole guard.
    unsafe {
        CreateFileW(
            PCWSTR(p.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map(Handle)
    .map_err(ProbeError::native)
}

/// Runs an IOCTL, growing the output buffer until the result fits.
fn ioctl_checked(
    h: &Handle,
    code: u32,
    input: Option<&[u8]>,
    size: usize,
) -> Result<Vec<u8>, ProbeError> {
    let input_len = u32::try_from(input.map_or(0, <[u8]>::len))
        .map_err(|_| ProbeError::invalid("The storage query exceeds the native input limit."))?;
    ioctl_using(size, |buf, got| {
        // SAFETY: the live device and input/output buffers cover the exact supplied byte counts.
        unsafe {
            DeviceIoControl(
                h.0,
                code,
                input.map(|i| i.as_ptr() as *const c_void),
                input_len,
                Some(buf.as_mut_ptr() as *mut c_void),
                std::mem::size_of_val(buf) as u32,
                Some(got),
                None,
            )
        }
    })
}

fn ioctl_using(
    mut size: usize,
    mut call: impl FnMut(&mut [u64], &mut u32) -> windows::core::Result<()>,
) -> Result<Vec<u8>, ProbeError> {
    loop {
        // u64 storage keeps the buffer 8-byte aligned for the structs we cast it to.
        let mut buf = vec![0u64; size.div_ceil(8)];
        let mut got = 0u32;
        match call(&mut buf, &mut got) {
            Ok(()) => {
                return ioctl_output(&buf, got).map(<[u8]>::to_vec).ok_or_else(|| {
                    ProbeError::invalid(format!(
                        "The storage query returned {got} bytes beyond its {}-byte output buffer.",
                        std::mem::size_of_val(buf.as_slice())
                    ))
                });
            }
            Err(e)
                if (e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
                    || e.code() == ERROR_MORE_DATA.to_hresult())
                    && size < 1 << 20 =>
            {
                size *= 4;
            }
            Err(error) => return Err(ProbeError::native(error)),
        }
    }
}

fn ioctl_output(buffer: &[u64], used: u32) -> Option<&[u8]> {
    let length = used as usize;
    if length > buffer.len().checked_mul(size_of::<u64>())? {
        return None;
    }
    // SAFETY: u64 storage is initialized, and the checked byte range stays within its borrow.
    Some(unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), length) })
}

/// Reads a `T` from the start of an IOCTL result (copied, so alignment doesn't matter).
fn read<T: Copy>(b: &[u8], off: usize) -> Option<T> {
    let bytes = b.get(off..off.checked_add(size_of::<T>())?)?;
    // SAFETY: internal callers use numeric/native POD records; the checked slice contains all bytes.
    Some(unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) })
}

fn property_query(id: windows::Win32::System::Ioctl::STORAGE_PROPERTY_ID) -> Vec<u8> {
    let mut query = vec![0u8; size_of::<STORAGE_PROPERTY_QUERY>()];
    for (offset, value) in [
        (
            std::mem::offset_of!(STORAGE_PROPERTY_QUERY, PropertyId),
            id.0,
        ),
        (
            std::mem::offset_of!(STORAGE_PROPERTY_QUERY, QueryType),
            PropertyStandardQuery.0,
        ),
    ] {
        query[offset..offset + size_of::<i32>()].copy_from_slice(&value.to_le_bytes());
    }
    query
}

/// (device type, number) — e.g. (FILE_DEVICE_DISK = 7, 2) for `\\.\PhysicalDrive2`.
fn device_number(h: &Handle) -> Option<(u32, u32)> {
    device_number_checked(h).ok()
}

fn device_number_checked(h: &Handle) -> Result<(u32, u32), ProbeError> {
    let b = ioctl_checked(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, None, 512)?;
    let n: STORAGE_DEVICE_NUMBER =
        read(&b, 0).ok_or_else(|| ProbeError::invalid("The device-number reply is truncated."))?;
    Ok((n.DeviceType, n.DeviceNumber))
}

fn note(diagnostics: &mut Vec<ReadIssue>, source: impl AsRef<str>, error: ProbeError) {
    diagnostics.push(error.issue(source.as_ref()));
}

const FILE_DEVICE_DISK: u32 = 7;
const FILE_DEVICE_CDROM: u32 = 2;

/// A present disk or CD-ROM device interface.
pub struct Device {
    pub path: String,
    pub devinst: u32,
    pub instance_id: String,
    pub kind: u32,
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EjectTarget {
    pub letter: char,
    pub number: u32,
    pub device_id: String,
}

/// Disk and optical device interfaces with their PnP device instance (for eject).
pub fn devices() -> Vec<Device> {
    devices_checked(&mut Vec::new())
}

fn devices_checked(diagnostics: &mut Vec<ReadIssue>) -> Vec<Device> {
    let mut out = Vec::new();
    for (class, label) in [
        (GUID_DEVINTERFACE_DISK, "Disk device list"),
        (GUID_DEVINTERFACE_CDROM, "Optical device list"),
    ] {
        // SAFETY: the GUID remains live; no enumerator or parent window is borrowed.
        let set = match unsafe {
            SetupDiGetClassDevsW(
                Some(&class),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        } {
            Ok(set) => set,
            Err(error) => {
                note(diagnostics, label, ProbeError::native(error));
                continue;
            }
        };
        for i in 0.. {
            let mut data = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: the live set/GUID and initialized output record belong to this enumeration.
            let next = unsafe { SetupDiEnumDeviceInterfaces(set, None, &class, i, &mut data) };
            if let Err(error) = next {
                if error.code() != ERROR_NO_MORE_ITEMS.to_hresult() {
                    note(diagnostics, label, ProbeError::native(error));
                }
                break;
            }
            let source = format!("{label} entry {i}");
            let found = interface_detail(set, &data).and_then(|(path, devinst, instance_id)| {
                let h = open_device_checked(&path)?;
                let (kind, number) = device_number_checked(&h)?;
                Ok(Device {
                    path,
                    devinst,
                    instance_id,
                    kind,
                    number,
                })
            });
            match found {
                Ok(device) => out.push(device),
                Err(error) => note(diagnostics, source, error),
            }
        }
        // SAFETY: this releases the successful SetupDi set once, after its enumeration finishes.
        if let Err(error) = unsafe { SetupDiDestroyDeviceInfoList(set) } {
            note(diagnostics, label, ProbeError::native(error));
        }
    }
    out
}

fn interface_detail(
    set: HDEVINFO,
    data: &SP_DEVICE_INTERFACE_DATA,
) -> Result<(String, u32, String), ProbeError> {
    let mut need = 0u32;
    // SAFETY: set/data are borrowed from the live enumerator; only the required count is requested.
    let sized =
        unsafe { SetupDiGetDeviceInterfaceDetailW(set, data, None, 0, Some(&mut need), None) };
    let header = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
    if need < header || need > 1 << 20 {
        return Err(match sized {
            Err(error) if error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult() => {
                ProbeError::native(error)
            }
            _ => ProbeError::invalid("The device interface path size is invalid."),
        });
    }
    let mut buf = vec![0u64; (need as usize).div_ceil(8)];
    let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
    let mut info = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    // SAFETY: native required size bounds this aligned allocation; outputs remain live and are
    // interpreted only after the successful SetupDi call has populated the record and path.
    unsafe {
        (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
        SetupDiGetDeviceInterfaceDetailW(set, data, Some(detail), need, None, Some(&mut info))
            .map_err(ProbeError::native)?;
        let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
        let max = (need as usize - 4) / 2;
        let s = std::slice::from_raw_parts(p, max);
        let mut instance_id = vec![0u16; 32_768];
        // SAFETY: the live device-info record and initialized bounded output stay valid.
        SetupDiGetDeviceInstanceIdW(set, &info, Some(&mut instance_id), None)
            .map_err(ProbeError::native)?;
        Ok((from_wide(s), info.DevInst, from_wide(&instance_id)))
    }
}

fn ascii_at(b: &[u8], off: u32) -> String {
    if off == 0 || off as usize >= b.len() {
        return String::new();
    }
    let s = &b[off as usize..];
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).trim().to_string()
}

/// The device-associated binary NAA identifier (VPD page 0x83), as lowercase hex.
/// Virtual disks report no descriptor serial; Linux exposes this same value as the
/// SCSI disk serial, so it is the stable identity WSL can verify.
fn naa_identifier(b: &[u8]) -> Option<String> {
    let header: STORAGE_DEVICE_ID_DESCRIPTOR = read(b, 0)?;
    let b = b.get(..(header.Size as usize).min(b.len()))?;
    let data = std::mem::offset_of!(STORAGE_IDENTIFIER, Identifier);
    let mut offset = std::mem::offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, Identifiers);
    for _ in 0..header.NumberOfIdentifiers.min(64) {
        let id: STORAGE_IDENTIFIER = read(b, offset)?;
        let start = offset.checked_add(data)?;
        let bytes = b.get(start..start.checked_add(usize::from(id.IdentifierSize))?)?;
        if id.CodeSet == StorageIdCodeSetBinary
            && id.Type == StorageIdTypeFCPHName
            && id.Association == StorageIdAssocDevice
            && !bytes.is_empty()
        {
            return Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect());
        }
        if id.NextOffset == 0 {
            return None;
        }
        offset = offset.checked_add(usize::from(id.NextOffset))?;
    }
    None
}

fn bus_kind(t: STORAGE_BUS_TYPE) -> BusKind {
    match t.0 {
        1 => BusKind::Scsi,
        2 | 3 => BusKind::Ata,
        7 => BusKind::Usb,
        8 => BusKind::Raid,
        10 => BusKind::Sas,
        11 => BusKind::Sata,
        12 => BusKind::Sd,
        13 => BusKind::Mmc,
        14 => BusKind::Virtual,
        15 => BusKind::FileBacked,
        16 => BusKind::Spaces,
        17 => BusKind::Nvme,
        _ => BusKind::Other,
    }
}

fn disk(dev: &Device) -> Option<Disk> {
    disk_checked(dev, &mut Vec::new())
}

/// The file behind an attached VHD/VHDX disk, from its directly attached dependency entry.
/// Strings are only read when they lie wholly inside the bytes Windows reported as used.
fn image_file(h: &Handle) -> Result<Option<String>, ProbeError> {
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Storage::Vhd::{
        GET_STORAGE_DEPENDENCY_FLAG_DISK_HANDLE, GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES,
        GetStorageDependencyInformation, STORAGE_DEPENDENCY_INFO, STORAGE_DEPENDENCY_INFO_TYPE_2,
        STORAGE_DEPENDENCY_INFO_VERSION_2,
    };
    const LIMIT: usize = 1 << 20;
    let header = std::mem::offset_of!(STORAGE_DEPENDENCY_INFO, Anonymous);
    let entry_size = size_of::<STORAGE_DEPENDENCY_INFO_TYPE_2>();
    // u64 storage keeps the native structures (which hold pointers) aligned.
    let mut buf = vec![0u64; 512];
    let used = loop {
        let bytes = buf.len() * 8;
        let info = buf.as_mut_ptr().cast::<STORAGE_DEPENDENCY_INFO>();
        // SAFETY: the aligned, zeroed buffer holds at least one header; Version is an input.
        unsafe { (*info).Version = STORAGE_DEPENDENCY_INFO_VERSION_2 };
        let mut used = 0u32;
        // SAFETY: the live disk handle and writable buffer cover the exact supplied size.
        let result = unsafe {
            GetStorageDependencyInformation(
                h.0,
                GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES | GET_STORAGE_DEPENDENCY_FLAG_DISK_HANDLE,
                bytes as u32,
                info,
                Some(&mut used),
            )
        };
        if result == ERROR_INSUFFICIENT_BUFFER
            && (used as usize) > bytes
            && (used as usize) <= LIMIT
        {
            buf = vec![0u64; (used as usize).div_ceil(8)];
            continue;
        }
        if result != ERROR_SUCCESS {
            return Err(ProbeError::native(windows::core::Error::from_hresult(
                result.to_hresult(),
            )));
        }
        break (used as usize).min(bytes);
    };
    let base = buf.as_ptr().cast::<u8>();
    // SAFETY: the header fits in the buffer and was written by the successful call.
    let count = unsafe { (*base.cast::<STORAGE_DEPENDENCY_INFO>()).NumberEntries } as usize;
    if count == 0 {
        return Ok(None);
    }
    if header + count * entry_size > used {
        return Err(ProbeError::invalid(
            "The image dependency reply is truncated.",
        ));
    }
    let text = |p: windows::core::PWSTR| -> Option<String> {
        let start = p.0 as usize;
        let (lo, hi) = (base as usize, base as usize + used);
        if start < lo || start >= hi || !(start - lo).is_multiple_of(2) {
            return None;
        }
        // SAFETY: the range lies inside the live, initialized reply.
        let units = unsafe { std::slice::from_raw_parts(p.0.cast_const(), (hi - start) / 2) };
        let end = units.iter().position(|&u| u == 0)?;
        Some(String::from_utf16_lossy(&units[..end]))
    };
    // SAFETY: `count` entries were bounds-checked against the used reply size above.
    let entries = unsafe {
        std::slice::from_raw_parts(
            base.add(header).cast::<STORAGE_DEPENDENCY_INFO_TYPE_2>(),
            count,
        )
    };
    let direct = entries
        .iter()
        .min_by_key(|e| e.AncestorLevel)
        .expect("count is nonzero");
    let (Some(host), Some(relative)) = (
        text(direct.HostVolumeName),
        text(direct.DependentVolumeRelativePath),
    ) else {
        return Err(ProbeError::invalid(
            "The image dependency names are malformed.",
        ));
    };
    Ok(Some(image_path(&host, &relative)))
}

/// Joins a host volume (`\\?\Volume{…}\` or `C:\`) and a relative path, preferring the
/// volume's drive letter when it has one.
fn image_path(host: &str, relative: &str) -> String {
    let root = crate::fs::volume::volume_letter_root(host).unwrap_or_else(|| host.to_owned());
    let root = if root.ends_with('\\') {
        root
    } else {
        format!("{root}\\")
    };
    format!("{root}{}", relative.trim_start_matches('\\'))
}

fn disk_checked(dev: &Device, diagnostics: &mut Vec<ReadIssue>) -> Option<Disk> {
    let source = |part: &str| format!("Disk {} {part}", dev.number);
    let h = match open_device_checked(&dev.path) {
        Ok(handle) => handle,
        Err(error) => {
            note(diagnostics, source("access"), error);
            return None;
        }
    };
    let descriptor = ioctl_checked(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&property_query(StorageDeviceProperty)),
        512,
    )
    .and_then(|desc| {
        let d: STORAGE_DEVICE_DESCRIPTOR = read(&desc, 0)
            .ok_or_else(|| ProbeError::invalid("The device descriptor is truncated."))?;
        Ok((desc, d))
    });
    let (desc, d) = match descriptor {
        Ok(descriptor) => descriptor,
        Err(error) => {
            note(diagnostics, source("descriptor"), error);
            return None;
        }
    };
    let vendor = ascii_at(&desc, d.VendorIdOffset);
    let product = ascii_at(&desc, d.ProductIdOffset);
    let model = match (vendor.is_empty(), product.starts_with(&vendor)) {
        (false, false) => format!("{vendor} {product}"),
        _ => product,
    };
    let media = match ioctl_checked(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&property_query(StorageDeviceSeekPenaltyProperty)),
        512,
    )
    .and_then(|b| {
        read::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(&b, 0)
            .ok_or_else(|| ProbeError::invalid("The seek-penalty reply is truncated."))
    }) {
        Ok(s) if s.IncursSeekPenalty != 0 => MediaKind::Hdd,
        Ok(_) => MediaKind::Ssd,
        // Many USB and virtual disks don't implement this optional probe; Unknown says so.
        Err(error) if seek_penalty_unsupported(&error) => MediaKind::Unknown,
        Err(error) => {
            note(diagnostics, source("media type"), error);
            MediaKind::Unknown
        }
    };
    let geo = ioctl_checked(&h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None, 512).and_then(|b| {
        read::<DISK_GEOMETRY_EX>(&b, 0)
            .ok_or_else(|| ProbeError::invalid("The disk geometry reply is truncated."))
    });
    let geo = match geo {
        Ok(geo) => Some(geo),
        Err(error) => {
            note(diagnostics, source("geometry"), error);
            None
        }
    };
    let size = geo.map_or(0, |g| g.DiskSize as u64);
    let sector_size = geo.map_or(512, |g| g.Geometry.BytesPerSector.max(512));
    let mut out = Disk {
        number: dev.number,
        device_id: dev.instance_id.clone(),
        model,
        serial: ascii_at(&desc, d.SerialNumberOffset),
        bus: bus_kind(d.BusType),
        media,
        removable: d.RemovableMedia != 0,
        size,
        sector_size,
        style: PartitionStyle::Unknown,
        usable: (0, size),
        partitions: Vec::new(),
        health: Health::Unknown,
        image: None,
    };
    if out.serial.is_empty() {
        match ioctl_checked(
            &h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&property_query(StorageDeviceIdProperty)),
            1024,
        ) {
            Ok(ids) => out.serial = naa_identifier(&ids).unwrap_or_default(),
            Err(error) if error.kind == ReadIssueKind::Unsupported => {}
            Err(error) => note(diagnostics, source("device identifier"), error),
        }
    }
    if out.bus == BusKind::FileBacked {
        match image_file(&h) {
            Ok(image) => out.image = image,
            Err(error) => note(diagnostics, source("image file"), error),
        }
    }
    let layout = ioctl_checked(&h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None, 512)
        .and_then(|b| layout(&b, &mut out));
    if let Err(error) = layout {
        out.style = PartitionStyle::Unknown;
        note(diagnostics, source("partition layout"), error);
    }
    Some(out)
}

/// Unknown is retained on failure: a missing layout is not an uninitialized disk.
fn layout(b: &[u8], disk: &mut Disk) -> Result<(), ProbeError> {
    let truncated = || ProbeError::invalid("The partition layout header is truncated.");
    let entries = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    // A layout without entries may legitimately end before the first PartitionEntry.
    if b.len() < entries {
        return Err(truncated());
    }
    let style = read::<u32>(
        b,
        std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle),
    )
    .ok_or_else(truncated)?;
    let count = read::<u32>(
        b,
        std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionCount),
    )
    .ok_or_else(truncated)?;
    if style == PARTITION_STYLE_GPT.0 as u32 {
        let g = read::<DRIVE_LAYOUT_INFORMATION_GPT>(
            b,
            std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous),
        )
        .ok_or_else(truncated)?;
        let end = g.StartingUsableOffset.checked_add(g.UsableLength);
        let (Ok(start), Some(Ok(end))) = (
            u64::try_from(g.StartingUsableOffset),
            end.map(u64::try_from),
        ) else {
            return Err(ProbeError::invalid("The GPT usable range is invalid."));
        };
        disk.style = PartitionStyle::Gpt;
        disk.usable = (start, end);
    } else if style == PARTITION_STYLE_MBR.0 as u32 {
        let m = read::<DRIVE_LAYOUT_INFORMATION_MBR>(
            b,
            std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous),
        )
        .ok_or_else(truncated)?;
        // A blank disk reads as MBR with no partitions and no disk signature; Windows (Get-Disk,
        // Disk Management) calls that RAW, and so must we, or it can never be initialized.
        if m.Signature == 0 && count == 0 {
            disk.style = PartitionStyle::Raw;
            return Ok(());
        }
        disk.style = PartitionStyle::Mbr;
        disk.usable = (disk.sector_size as u64, disk.size);
    } else if style == PARTITION_STYLE_RAW.0 as u32 {
        disk.style = PartitionStyle::Raw;
        return Ok(());
    } else {
        return Err(ProbeError::invalid(format!(
            "Unknown partition style {style}."
        )));
    }
    for i in 0..count as usize {
        let Some(p) = i
            .checked_mul(size_of::<PARTITION_INFORMATION_EX>())
            .and_then(|offset| offset.checked_add(entries))
            .and_then(|offset| read::<PARTITION_INFORMATION_EX>(b, offset))
        else {
            disk.style = PartitionStyle::Unknown;
            return Err(ProbeError::invalid(format!(
                "The partition layout lists {count} entries but contains only {i}."
            )));
        };
        let (ptype, name) = if p.PartitionStyle == PARTITION_STYLE_GPT {
            // SAFETY: the bounded partition record identifies the union's GPT member.
            let g = unsafe { p.Anonymous.Gpt };
            (PartType::Gpt(g.PartitionType.to_u128()), from_wide(&g.Name))
        } else {
            // SAFETY: the MBR member is native integer POD copied from the complete bounded record.
            let m = unsafe { p.Anonymous.Mbr };
            // MBR layouts always list 4 slots per table; unused ones are type 0.
            if m.PartitionType == 0 {
                continue;
            }
            (PartType::Mbr(m.PartitionType), String::new())
        };
        if p.PartitionLength <= 0 {
            continue;
        }
        let (Ok(offset), Ok(length)) = (
            u64::try_from(p.StartingOffset),
            u64::try_from(p.PartitionLength),
        ) else {
            disk.style = PartitionStyle::Unknown;
            return Err(ProbeError::invalid(format!(
                "Partition {} has a negative offset.",
                p.PartitionNumber
            )));
        };
        disk.partitions.push(Partition {
            number: p.PartitionNumber,
            offset,
            length,
            ptype,
            name,
            probed: None,
        });
    }
    Ok(())
}

fn volume_extents(volume: &str) -> Result<Vec<Extent>, ProbeError> {
    let no_media = |error: &ProbeError| {
        error.kind == ReadIssueKind::Unsupported || error.code == Some(ERROR_NOT_READY.to_hresult())
    };
    let h = match open_device_checked(volume.trim_end_matches('\\')) {
        Ok(handle) => handle,
        Err(error) if no_media(&error) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    match ioctl_checked(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, 512) {
        Ok(reply) => extents_from(&reply),
        // Optical, RAM and media-less volumes have no physical disk extents to report.
        Err(error) if no_media(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn extents_from(b: &[u8]) -> Result<Vec<Extent>, ProbeError> {
    let n = read::<u32>(b, 0)
        .ok_or_else(|| ProbeError::invalid("The volume-extent reply is truncated."))?;
    let first = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
    (0..n as usize)
        .map(|i| {
            i.checked_mul(size_of::<DISK_EXTENT>())
                .and_then(|offset| offset.checked_add(first))
                .and_then(|offset| read::<DISK_EXTENT>(b, offset))
                .ok_or_else(|| {
                    ProbeError::invalid(format!(
                        "The volume lists {n} disk extents but contains only {i}."
                    ))
                })
                .and_then(|e| {
                    let (Ok(offset), Ok(length)) = (
                        u64::try_from(e.StartingOffset),
                        u64::try_from(e.ExtentLength),
                    ) else {
                        return Err(ProbeError::invalid("A volume extent is negative."));
                    };
                    Ok(Extent {
                        disk: e.DiskNumber,
                        offset,
                        length,
                    })
                })
        })
        .collect()
}

fn drive_type(root: PCWSTR) -> DriveType {
    // SAFETY: internal callers retain the terminated root buffer for the duration of this query.
    match unsafe { GetDriveTypeW(root) } {
        2 => DriveType::Removable,
        3 => DriveType::Fixed,
        4 => DriveType::Network,
        5 => DriveType::Optical,
        6 => DriveType::Ram,
        _ => DriveType::Unknown,
    }
}

/// Volume mount points and disk extents decide whether a partition looks unused. Failures there
/// mark the whole map incomplete; label, filesystem and free space stay optional display facts.
fn volume(name: &str, diagnostics: &mut Vec<ReadIssue>, incomplete: &mut bool) -> Volume {
    let w = wide(name);
    let root = PCWSTR(w.as_ptr());
    let mut paths = vec![0u16; 1024];
    let mut len = 0u32;
    let mount_points = loop {
        // SAFETY: the terminated root, initialized output slice and count remain live for this call.
        match unsafe { GetVolumePathNamesForVolumeNameW(root, Some(&mut paths), &mut len) } {
            Ok(()) => {
                break paths[..(len as usize).min(paths.len())]
                    .split(|&c| c == 0)
                    .filter(|s| !s.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect();
            }
            Err(error)
                if error.code() == ERROR_MORE_DATA.to_hresult()
                    && len as usize > paths.len()
                    && len < 1 << 20 =>
            {
                paths.resize(len as usize, 0);
            }
            Err(error) => {
                *incomplete = true;
                note(
                    diagnostics,
                    format!("Volume {name} mount points"),
                    ProbeError::native(error),
                );
                break Vec::new();
            }
        }
    };
    let mut label = [0u16; 261];
    let mut fs = [0u16; 261];
    // SAFETY: the root and both correctly bounded native string outputs remain live.
    let ok = unsafe {
        GetVolumeInformationW(root, Some(&mut label), None, None, None, Some(&mut fs)).is_ok()
    };
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: the terminated root and distinct initialized counters remain live for the query.
    let space = unsafe { GetDiskFreeSpaceExW(root, Some(&mut free), Some(&mut total), None) }
        .ok()
        .map(|_| (free, total));
    Volume {
        path: name.to_string(),
        mount_points,
        label: if ok { from_wide(&label) } else { String::new() },
        fs: if ok {
            FsKind::from_windows_name(&from_wide(&fs))
        } else {
            None
        },
        space,
        extents: match volume_extents(name) {
            Ok(extents) => extents,
            Err(error) => {
                *incomplete = true;
                note(diagnostics, format!("Volume {name} disk extents"), error);
                Vec::new()
            }
        },
        drive_type: drive_type(root),
    }
}

fn volumes(diagnostics: &mut Vec<ReadIssue>, incomplete: &mut bool) -> Vec<Volume> {
    let mut buf = [0u16; 64];
    // SAFETY: the native slice bounds the initialized output; success owns the enumeration handle.
    let find = match unsafe { FindFirstVolumeW(&mut buf) } {
        Ok(find) => find,
        Err(error) => {
            *incomplete = true;
            note(diagnostics, "Volume list", ProbeError::native(error));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    loop {
        out.push(volume(&from_wide(&buf), diagnostics, incomplete));
        // SAFETY: the enumeration is live and the output slice remains correctly bounded.
        if let Err(error) = unsafe { FindNextVolumeW(find, &mut buf) } {
            if error.code() != ERROR_NO_MORE_FILES.to_hresult() {
                *incomplete = true;
                note(diagnostics, "Volume list", ProbeError::native(error));
            }
            break;
        }
    }
    // SAFETY: this enumeration handle is closed exactly once, after its final query.
    if let Err(error) = unsafe { FindVolumeClose(find) } {
        note(diagnostics, "Volume list", ProbeError::native(error));
    }
    out
}

/// Drive letters that point at folders (`subst`) or network shares.
fn mappings(diagnostics: &mut Vec<ReadIssue>) -> Vec<Mapping> {
    // A disconnected persistent share still reports its remembered remote name.
    const ERROR_CONNECTION_UNAVAIL: u32 = 1201;
    let mask = crate::fs::volume::logical_drive_mask();
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let dev = wide(format!("{letter}:"));
        let mut target = [0u16; 1024];
        // SAFETY: the terminated device name and initialized output slice remain live.
        let n = unsafe { QueryDosDeviceW(PCWSTR(dev.as_ptr()), Some(&mut target)) };
        if n == 0 {
            note(
                diagnostics,
                format!("Drive {letter}: mapping"),
                ProbeError::native(windows::core::Error::from_thread()),
            );
        } else if let Some(target) = dos_mapping_target(&target) {
            out.push(Mapping {
                letter,
                target,
                kind: MappingKind::Subst,
            });
            continue;
        }
        let root = wide(format!("{letter}:\\"));
        if drive_type(PCWSTR(root.as_ptr())) == DriveType::Network {
            let mut remote = [0u16; 1024];
            let mut len = remote.len() as u32;
            // SAFETY: the terminated device name and output/count storage cover the supplied size.
            let r = unsafe {
                WNetGetConnectionW(
                    PCWSTR(dev.as_ptr()),
                    Some(PWSTR(remote.as_mut_ptr())),
                    &mut len,
                )
            };
            let target = if r.0 == 0 || r.0 == ERROR_CONNECTION_UNAVAIL {
                from_wide_os(&remote).into()
            } else {
                note(
                    diagnostics,
                    format!("Drive {letter}: network target"),
                    ProbeError::native(windows::core::Error::from_hresult(r.to_hresult())),
                );
                std::path::PathBuf::new()
            };
            out.push(Mapping {
                letter,
                target,
                kind: MappingKind::Network,
            });
        }
    }
    out
}

/// Health and media type per disk number from `MSFT_PhysicalDisk` (Storage Management API).
fn wmi_disks(
    stop: &dyn Fn() -> bool,
) -> lucis_rover_storage::ReadReport<HashMap<u32, (Health, MediaKind)>> {
    let mut out = HashMap::new();
    let mut diagnostics = Vec::new();
    let apartment = crate::com::Apartment::mta();
    let _apartment = match apartment {
        Ok(apartment) => apartment,
        Err(error) => {
            return lucis_rover_storage::ReadReport {
                value: out,
                diagnostics: vec![ReadIssue {
                    source: "WMI disk inventory".into(),
                    kind: ReadIssueKind::Unavailable,
                    detail: format!("Couldn't initialize COM: {error}"),
                }],
            };
        }
    };
    let result = (|| -> Result<(), ProbeError> {
        // SAFETY: all COM interfaces, BSTR arguments and initialized outputs stay on this thread
        // and remain live through each synchronous WMI call.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                .map_err(ProbeError::native)?;
            // Windows bounds an unresponsive connection to two minutes with this flag.
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\Microsoft\Windows\Storage"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &BSTR::new(),
                    None,
                )
                .map_err(ProbeError::native)?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(ProbeError::native)?;
            let rows = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT DeviceId, HealthStatus, MediaType FROM MSFT_PhysicalDisk"),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .map_err(ProbeError::native)?;
            let deadline = std::time::Instant::now() + WMI_LIMIT;
            drain_wmi(
                |row, got| {
                    let mut rows_out = [None];
                    let status = rows.Next(WMI_WAIT_MS, &mut rows_out, got);
                    *row = rows_out[0].take();
                    status
                },
                |row: IWbemClassObject| {
                    let mut property = |name, label: &str| match prop(&row, name) {
                        Ok(value) => value,
                        Err(error) => {
                            diagnostics.push(error.issue(&format!("WMI {label}")));
                            None
                        }
                    };
                    let id =
                        property(w!("DeviceId"), "DeviceId").and_then(|v| v.parse::<u32>().ok());
                    let health = match property(w!("HealthStatus"), "HealthStatus").as_deref() {
                        Some("0") => Health::Healthy,
                        Some("1") => Health::Warning,
                        Some("2") => Health::Unhealthy,
                        _ => Health::Unknown,
                    };
                    let media = match property(w!("MediaType"), "MediaType").as_deref() {
                        Some("3") => MediaKind::Hdd,
                        Some("4") => MediaKind::Ssd,
                        _ => MediaKind::Unknown,
                    };
                    if let Some(id) = id {
                        out.insert(id, (health, media));
                    } else {
                        diagnostics.push(
                            ProbeError::invalid("A WMI disk row has no valid device number.")
                                .issue("WMI DeviceId"),
                        );
                    }
                },
                stop,
                || std::time::Instant::now() >= deadline,
            )?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        diagnostics.push(error.issue("WMI disk inventory"));
    }
    lucis_rover_storage::ReadReport {
        value: out,
        diagnostics,
    }
}

fn wmi_row(status: windows::core::HRESULT, got: u32, has_row: bool) -> Result<WmiStep, ProbeError> {
    status.ok().map_err(ProbeError::native)?;
    match (status.0, got, has_row) {
        (0 | 1, 1, true) => Ok(WmiStep::Row),
        (1, 0, false) => Ok(WmiStep::End),
        (WBEM_S_TIMEDOUT_CODE, 0, false) => Ok(WmiStep::Pending),
        _ => Err(ProbeError::invalid(
            "WMI returned an unexpected enumeration status or row count.",
        )),
    }
}

const WBEM_S_TIMEDOUT_CODE: i32 = WBEM_S_TIMEDOUT.0;
/// Short waits keep cancellation responsive; the total limit bounds a stalled provider.
const WMI_WAIT_MS: i32 = 250;
const WMI_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
enum WmiStep {
    Row,
    End,
    Pending,
}

/// Drains semisynchronous WMI rows. `Ok(false)` means the caller cancelled.
fn drain_wmi<R>(
    mut next: impl FnMut(&mut Option<R>, &mut u32) -> windows::core::HRESULT,
    mut accept: impl FnMut(R),
    stop: &dyn Fn() -> bool,
    mut expired: impl FnMut() -> bool,
) -> Result<bool, ProbeError> {
    loop {
        if stop() {
            return Ok(false);
        }
        let mut row = None;
        let mut got = 0;
        let status = next(&mut row, &mut got);
        match wmi_row(status, got, row.is_some())? {
            WmiStep::Row => {
                if let Some(row) = row {
                    accept(row);
                }
            }
            WmiStep::End => return Ok(true),
            WmiStep::Pending if expired() => {
                return Err(ProbeError::unavailable(format!(
                    "The WMI disk query didn't finish within {} seconds.",
                    WMI_LIMIT.as_secs()
                )));
            }
            WmiStep::Pending => {}
        }
    }
}

/// A WMI property as text (strings and integers only).
fn prop(obj: &IWbemClassObject, name: PCWSTR) -> Result<Option<String>, ProbeError> {
    property_using(|value| {
        // SAFETY: the live WMI object/name and initialized output remain borrowed for Get.
        unsafe { obj.Get(name, 0, value, None, None) }
    })
}

struct OwnedVariant(VARIANT);

impl Drop for OwnedVariant {
    fn drop(&mut self) {
        // SAFETY: this guard exclusively owns the initialized VARIANT, including on early exits.
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

fn property_using(
    get: impl FnOnce(&mut VARIANT) -> windows::core::Result<()>,
) -> Result<Option<String>, ProbeError> {
    let mut value = OwnedVariant(VARIANT::default());
    let result = get(&mut value.0).map_err(ProbeError::native);
    // SAFETY: the caller retains the interface/name; Get fills a valid VARIANT, whose tag selects
    // the accessed native member before the allocation is cleared.
    unsafe {
        let parsed = result.and_then(|()| {
            let inner = &value.0.Anonymous.Anonymous;
            match inner.vt.0 {
                0 | 1 => Ok(None),
                8 => Ok(Some(inner.Anonymous.bstrVal.display().to_string())),
                2 => Ok(Some(inner.Anonymous.iVal.to_string())),
                3 => Ok(Some(inner.Anonymous.lVal.to_string())),
                17 => Ok(Some(inner.Anonymous.bVal.to_string())),
                18 => Ok(Some(inner.Anonymous.uiVal.to_string())),
                19 => Ok(Some(inner.Anonymous.ulVal.to_string())),
                tag => Err(ProbeError::invalid(format!(
                    "Unsupported WMI property type {tag}."
                ))),
            }
        });
        let cleanup = VariantClear(&mut value.0).map_err(ProbeError::native);
        match (parsed, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(mut error), Err(cleanup)) => {
                error
                    .detail
                    .push_str(&format!("; VARIANT cleanup failed: {}", cleanup.detail));
                Err(error)
            }
        }
    }
}

/// Full storage snapshot. Slow-ish (WMI, device probing): call from a worker thread.
pub fn snapshot() -> Snapshot {
    snapshot_until(&|| false).unwrap_or_default()
}

/// Like [`snapshot`], but returns `None` once `stop` reports cancellation. WMI waits are
/// polled in short slices and bounded overall; other native probes are checked between calls.
pub fn snapshot_until(stop: &dyn Fn() -> bool) -> Option<Snapshot> {
    let health = wmi_disks(stop);
    if stop() {
        return None;
    }
    let mut diagnostics = health.diagnostics;
    let devices = devices_checked(&mut diagnostics);
    let mut disks: Vec<Disk> = devices
        .iter()
        .filter(|d| d.kind == FILE_DEVICE_DISK)
        .filter_map(|device| disk_checked(device, &mut diagnostics))
        .collect();
    for d in &mut disks {
        if let Some(&(h, m)) = health.value.get(&d.number) {
            d.health = h;
            if m != MediaKind::Unknown {
                d.media = m;
            }
        }
    }
    disks.sort_by_key(|d| d.number);
    disks.dedup_by_key(|d| d.number);
    let mut volume_map_incomplete = false;
    let mut volumes = volumes(&mut diagnostics, &mut volume_map_incomplete);
    volumes.sort_by(|a, b| {
        (a.letter().is_none(), a.letter(), &a.path).cmp(&(
            b.letter().is_none(),
            b.letter(),
            &b.path,
        ))
    });
    let mappings = mappings(&mut diagnostics);
    Some(Snapshot {
        disks,
        volumes,
        mappings,
        diagnostics,
        volume_map_incomplete,
    })
}

fn try_eject(devinst: u32) -> Result<(), (i32, String)> {
    let mut veto = PNP_VETO_TYPE(0);
    let mut name = [0u16; 512];
    // SAFETY: the native device instance is a value; both bounded output buffers stay live.
    let r = unsafe { CM_Request_Device_EjectW(devinst, Some(&mut veto), Some(&mut name), 0) };
    if r == CR_SUCCESS && veto.0 == 0 {
        Ok(())
    } else {
        Err((
            if veto.0 == 0 { -(r.0 as i32) } else { veto.0 },
            from_wide(&name),
        ))
    }
}

fn veto_text(code: i32, name: &str) -> String {
    match code {
        5 | 2 => "a program or window still has files open on it".into(),
        3 => format!("an application is using it ({name})"),
        4 => format!("a Windows service is using it ({name})"),
        10 => "Windows doesn't allow this device to be removed".into(),
        12 => "you don't have permission".into(),
        13 => "it's already removed".into(),
        6 | 7 | 11 => format!("the device driver refused ({name})"),
        c if c < 0 => format!("Windows refused (configuration error {})", -c),
        c => format!("Windows refused (veto type {c})"),
    }
}

/// Processes whose executable lives on `letter:` — the usual reason an eject is refused.
pub fn programs_on_drive(letter: char) -> Vec<(u32, String)> {
    let prefix = format!("{}:\\", letter.to_ascii_uppercase());
    let mut out = Vec::new();
    // SAFETY: read-only system enumeration; success transfers its handle to the local guard.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return out;
    };
    let snap = Handle(snap);
    let mut e = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the live snapshot and correctly initialized output record remain borrowed.
    let mut ok = unsafe { Process32FirstW(snap.0, &mut e) }.is_ok();
    while ok {
        if let Ok(h) =
            // SAFETY: opens only a limited-query process handle, owned locally on success.
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) }
        {
            let h = Handle(h);
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: the process handle and output/count storage remain live and correctly sized.
            if unsafe {
                QueryFullProcessImageNameW(
                    h.0,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
            }
            .is_ok()
            {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                if path.to_ascii_uppercase().starts_with(&prefix) {
                    out.push((e.th32ProcessID, path));
                }
            }
        }
        // SAFETY: the original snapshot and initialized output record remain live.
        ok = unsafe { Process32NextW(snap.0, &mut e) }.is_ok();
    }
    out
}

/// Captures the present physical device behind a drive letter before an asynchronous eject.
pub fn eject_target(letter: char) -> Result<EjectTarget, String> {
    let h = open_device(&format!(r"\\.\{letter}:"))
        .ok_or_else(|| format!("{letter}: is no longer available."))?;
    let (kind, number) =
        device_number(&h).ok_or_else(|| format!("{letter}: isn't a removable device."))?;
    drop(h);
    let dev = devices()
        .into_iter()
        .find(|d| d.kind == kind && d.number == number)
        .ok_or_else(|| format!("Couldn't find the device behind {letter}:."))?;
    if dev.instance_id.is_empty() {
        return Err(format!(
            "Windows couldn't identify the physical device behind {letter}:; eject was not started."
        ));
    }
    Ok(EjectTarget {
        letter,
        number,
        device_id: dev.instance_id,
    })
}

fn eject_target_matches(current: &EjectTarget, expected: &EjectTarget) -> bool {
    current.letter.eq_ignore_ascii_case(&expected.letter)
        && current.number == expected.number
        && !expected.device_id.is_empty()
        && current.device_id.eq_ignore_ascii_case(&expected.device_id)
}

/// Safely removes the captured device behind a drive letter or opens an optical drive's tray.
/// The current mapping and PnP identity must still match the pre-dispatch target.
pub fn eject(expected: &EjectTarget) -> Result<(), String> {
    let letter = expected.letter;
    let current = eject_target(letter)?;
    if !eject_target_matches(&current, expected) {
        return Err(format!(
            "The device behind {letter}: changed since eject was requested. Rescan and try again."
        ));
    }
    let dev = devices()
        .into_iter()
        .find(|d| {
            matches!(d.kind, FILE_DEVICE_DISK | FILE_DEVICE_CDROM)
                && d.number == expected.number
                && d.instance_id.eq_ignore_ascii_case(&expected.device_id)
        })
        .ok_or_else(|| format!("The device behind {letter}: is no longer present."))?;
    let info = (dev.kind == FILE_DEVICE_DISK).then(|| disk(&dev)).flatten();
    if let Some(d) = info.as_ref().filter(|d| d.bus == BusKind::FileBacked) {
        // The virtual-disk driver vetoes a device eject; Explorer detaches the image instead.
        let image = d.image.as_deref().ok_or_else(|| {
            format!("Windows couldn't name the image file behind {letter}:; it was not detached.")
        })?;
        return detach_image(image).map_err(|e| format!("Couldn't detach {image}: {e}"));
    }
    let ejectable = if dev.kind == FILE_DEVICE_DISK {
        info.is_some_and(|d| {
            d.removable || matches!(d.bus, BusKind::Usb | BusKind::Sd | BusKind::Mmc)
        })
    } else {
        dev.kind == FILE_DEVICE_CDROM
    };
    if !ejectable {
        return Err(format!("{letter}: isn't a removable or ejectable device."));
    }
    let mut parent = 0u32;
    // SAFETY: the live enumeration supplies the instance value; parent is initialized output.
    let has_parent = unsafe { CM_Get_Parent(&mut parent, dev.devinst, 0) } == CR_SUCCESS;
    // The disk node itself works for disc images and card readers; USB sticks need the parent
    // (the USB mass-storage device). Retry once: a just-closed handle can still be in flight.
    let mut first_err = None;
    for attempt in 0..2 {
        for node in std::iter::once(dev.devinst).chain(has_parent.then_some(parent)) {
            match try_eject(node) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        if attempt == 0 {
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }
    let (code, name) = first_err.unwrap_or((0, String::new()));
    let mut msg = format!("Couldn't eject {letter}: — {}.", veto_text(code, &name));
    let progs = programs_on_drive(letter);
    if !progs.is_empty() {
        let names: Vec<_> = progs
            .iter()
            .map(|(pid, p)| {
                let exe = p.rsplit('\\').next().unwrap_or(p);
                format!("{exe} (PID {pid})")
            })
            .collect();
        msg.push_str(&format!(
            " Programs running from the drive: {}.",
            names.join(", ")
        ));
    } else if matches!(code, 2 | 5) {
        msg.push_str(" Close files and windows that use the drive, then try again.");
    }
    Err(msg)
}

/// Detaches an attached VHD/VHDX image, the way Explorer ejects one.
fn detach_image(image: &str) -> Result<(), String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Storage::Vhd::{
        DETACH_VIRTUAL_DISK_FLAG_NONE, DetachVirtualDisk, OPEN_VIRTUAL_DISK_FLAG_NONE,
        OpenVirtualDisk, VIRTUAL_DISK_ACCESS_DETACH, VIRTUAL_STORAGE_TYPE,
        VIRTUAL_STORAGE_TYPE_DEVICE_UNKNOWN, VIRTUAL_STORAGE_TYPE_VENDOR_UNKNOWN,
    };
    let failed = |r: windows::Win32::Foundation::WIN32_ERROR| {
        windows::core::Error::from_hresult(r.to_hresult()).message()
    };
    let kind = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_UNKNOWN,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_UNKNOWN,
    };
    let path = wide(image);
    let mut raw = HANDLE::default();
    // SAFETY: the type, terminated path and output handle remain live for the call.
    let r = unsafe {
        OpenVirtualDisk(
            &kind,
            PCWSTR(path.as_ptr()),
            VIRTUAL_DISK_ACCESS_DETACH,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            None,
            &mut raw,
        )
    };
    if r != ERROR_SUCCESS {
        return Err(failed(r));
    }
    let handle = Handle(raw);
    // SAFETY: the handle was opened above with detach access and is owned by its guard.
    let r = unsafe { DetachVirtualDisk(handle.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
    if r == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(failed(r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id_record(code_set: i32, kind: i32, association: i32, data: &[u8], last: bool) -> Vec<u8> {
        let header = std::mem::offset_of!(STORAGE_IDENTIFIER, Identifier);
        let next = (header + data.len()).next_multiple_of(4);
        let mut record = vec![0u8; next];
        record[0..4].copy_from_slice(&code_set.to_le_bytes());
        record[4..8].copy_from_slice(&kind.to_le_bytes());
        record[8..10].copy_from_slice(&(data.len() as u16).to_le_bytes());
        let next_offset = if last { 0 } else { next as u16 };
        record[10..12].copy_from_slice(&next_offset.to_le_bytes());
        record[12..16].copy_from_slice(&association.to_le_bytes());
        record[header..header + data.len()].copy_from_slice(data);
        record
    }

    fn id_descriptor(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0u8; std::mem::offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, Identifiers)];
        for record in records {
            out.extend_from_slice(record);
        }
        let size = out.len() as u32;
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out[8..12].copy_from_slice(&(records.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn a_seek_penalty_general_failure_means_unknown_media_not_an_inventory_error() {
        let native = |code: windows::core::HRESULT| {
            ProbeError::native(windows::core::Error::from_hresult(code))
        };
        assert!(seek_penalty_unsupported(&native(
            ERROR_GEN_FAILURE.to_hresult()
        )));
        assert!(seek_penalty_unsupported(&native(
            ERROR_NOT_SUPPORTED.to_hresult()
        )));
        assert!(!seek_penalty_unsupported(&native(
            ERROR_NOT_READY.to_hresult()
        )));
        assert!(!seek_penalty_unsupported(&ProbeError::invalid("truncated")));
    }

    #[test]
    fn device_naa_identifier_is_selected_as_lowercase_hex() {
        let naa = [0x60, 0x02, 0x24, 0x80, 0x9d, 0x69, 0x51, 0x0b];
        let b = id_descriptor(&[
            id_record(2, 1, 0, b"MSFT", false),
            id_record(1, 3, 1, &[0xaa; 8], false),
            id_record(1, 3, 0, &naa, true),
        ]);
        assert_eq!(naa_identifier(&b).as_deref(), Some("600224809d69510b"));

        let truncated = &b[..b.len() - 4];
        assert_eq!(naa_identifier(truncated), None);
        let vendor_only = id_descriptor(&[id_record(2, 1, 0, b"MSFT", true)]);
        assert_eq!(naa_identifier(&vendor_only), None);
        assert_eq!(naa_identifier(&[0u8; 4]), None);
    }

    #[test]
    fn delayed_eject_requires_the_same_letter_disk_and_pnp_identity() {
        let expected = EjectTarget {
            letter: 'E',
            number: 4,
            device_id: r"USB\DISK&VEN_TEST".into(),
        };
        assert!(eject_target_matches(
            &EjectTarget {
                letter: 'e',
                number: 4,
                device_id: r"usb\disk&ven_test".into(),
            },
            &expected
        ));
        assert!(!eject_target_matches(
            &EjectTarget {
                letter: 'E',
                number: 4,
                device_id: r"USB\DISK&VEN_OTHER".into(),
            },
            &expected
        ));
        assert!(!eject_target_matches(
            &EjectTarget {
                letter: 'E',
                number: 5,
                device_id: r"USB\DISK&VEN_TEST".into(),
            },
            &expected
        ));
    }
    use windows::Win32::System::Ioctl::StorageDeviceTemperatureProperty;

    #[test]
    fn wmi_iteration_distinguishes_end_of_data_failure_and_inconsistent_rows() {
        use windows::Win32::Foundation::{E_ACCESSDENIED, S_FALSE, S_OK};
        let timed_out = windows::core::HRESULT(WBEM_S_TIMEDOUT.0);
        assert_eq!(wmi_row(S_OK, 1, true).unwrap(), WmiStep::Row);
        assert_eq!(wmi_row(S_FALSE, 1, true).unwrap(), WmiStep::Row);
        assert_eq!(wmi_row(S_FALSE, 0, false).unwrap(), WmiStep::End);
        assert_eq!(wmi_row(timed_out, 0, false).unwrap(), WmiStep::Pending);
        assert_eq!(
            wmi_row(E_ACCESSDENIED, 0, false).unwrap_err().kind,
            ReadIssueKind::Unavailable
        );
        for (status, count, present) in [
            (S_OK, 0, false),
            (S_FALSE, 0, true),
            (S_OK, 1, false),
            (S_OK, 2, true),
            (timed_out, 1, true),
        ] {
            assert_eq!(
                wmi_row(status, count, present).unwrap_err().kind,
                ReadIssueKind::InvalidData
            );
        }
    }

    #[test]
    fn wmi_waits_are_sliced_cancellable_and_bounded() {
        use std::cell::Cell;
        use windows::Win32::Foundation::{S_FALSE, S_OK};
        let timed_out = windows::core::HRESULT(WBEM_S_TIMEDOUT.0);
        let replies = |script: Vec<(windows::core::HRESULT, Option<u8>)>| {
            let mut script = script.into_iter();
            move |row: &mut Option<u8>, got: &mut u32| {
                let (status, value) = script.next().expect("unexpected WMI wait");
                *got = u32::from(value.is_some());
                *row = value;
                status
            }
        };

        // Slow providers keep their rows across timed-out slices.
        let mut rows = Vec::new();
        let done = drain_wmi(
            replies(vec![
                (timed_out, None),
                (S_OK, Some(1)),
                (timed_out, None),
                (S_OK, Some(2)),
                (S_FALSE, None),
            ]),
            |row| rows.push(row),
            &|| false,
            || false,
        );
        assert!(done.unwrap());
        assert_eq!(rows, [1, 2]);

        // Cancellation is observed between slices, retaining rows already returned.
        let calls = Cell::new(0);
        let mut rows = Vec::new();
        let mut next = replies(vec![(S_OK, Some(7)), (timed_out, None)]);
        let done = drain_wmi(
            |row, got| {
                calls.set(calls.get() + 1);
                next(row, got)
            },
            |row| rows.push(row),
            &|| calls.get() >= 2,
            || false,
        );
        assert!(!done.unwrap());
        assert_eq!((calls.get(), rows.as_slice()), (2, &[7][..]));

        // A provider that never finishes becomes an explicit diagnostic, not an endless wait.
        let mut rows = Vec::new();
        let error = drain_wmi(
            replies(vec![(S_OK, Some(3)), (timed_out, None)]),
            |row| rows.push(row),
            &|| false,
            || true,
        )
        .unwrap_err();
        assert_eq!(error.kind, ReadIssueKind::Unavailable);
        assert!(error.detail.contains("20 seconds"), "{}", error.detail);
        assert_eq!(rows, [3]);
    }

    fn layout_reply(style: u32, count: u32, entries: usize) -> Vec<u8> {
        let first = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
        let width = size_of::<PARTITION_INFORMATION_EX>();
        let mut reply = vec![0; first + entries * width];
        reply[..4].copy_from_slice(&style.to_le_bytes());
        reply[4..8].copy_from_slice(&count.to_le_bytes());
        for i in 0..entries {
            // SAFETY: every zero-initialized PARTITION_INFORMATION_EX field is valid POD.
            let mut p: PARTITION_INFORMATION_EX = unsafe { std::mem::zeroed() };
            p.PartitionStyle = windows::Win32::System::Ioctl::PARTITION_STYLE(style as i32);
            p.StartingOffset = ((i + 1) as i64) << 20;
            p.PartitionLength = 1 << 20;
            p.PartitionNumber = i as u32 + 1;
            p.Anonymous.Mbr.PartitionType = 7;
            // SAFETY: the copied range covers this one initialized local native record.
            let bytes =
                unsafe { std::slice::from_raw_parts(std::ptr::addr_of!(p).cast::<u8>(), width) };
            reply[first + i * width..first + (i + 1) * width].copy_from_slice(bytes);
        }
        reply
    }

    fn unread_disk() -> Disk {
        Disk {
            number: 3,
            device_id: String::new(),
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Sata,
            media: MediaKind::Unknown,
            removable: false,
            size: 8 << 20,
            sector_size: 512,
            style: PartitionStyle::Unknown,
            usable: (0, 8 << 20),
            partitions: Vec::new(),
            health: Health::Unknown,
            image: None,
        }
    }

    #[test]
    fn partition_layouts_distinguish_raw_from_unreadable_or_truncated_layouts() {
        let mbr = PARTITION_STYLE_MBR.0 as u32;
        let mut disk = unread_disk();
        // RAW and empty layouts can end at the first entry offset.
        layout(&layout_reply(PARTITION_STYLE_RAW.0 as u32, 0, 0), &mut disk).unwrap();
        assert_eq!(disk.style, PartitionStyle::Raw);
        let mut disk = unread_disk();
        layout(&layout_reply(mbr, 2, 2), &mut disk).unwrap();
        assert_eq!(disk.style, PartitionStyle::Mbr);
        assert_eq!(disk.partitions.len(), 2);
        // A brand-new blank disk: Windows answers MBR, no entries, signature 0 (seen live on a
        // fresh VHDX that Get-Disk reports as RAW).
        let mut disk = unread_disk();
        layout(&layout_reply(mbr, 0, 0), &mut disk).unwrap();
        assert_eq!(disk.style, PartitionStyle::Raw);
        assert!(disk.partitions.is_empty());
        // An initialized but empty MBR disk has a signature and stays MBR.
        let mut signed = layout_reply(mbr, 0, 0);
        let signature = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous);
        signed[signature..signature + 4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let mut disk = unread_disk();
        layout(&signed, &mut disk).unwrap();
        assert_eq!(disk.style, PartitionStyle::Mbr);
        for reply in [
            layout_reply(mbr, 3, 2),
            layout_reply(99, 0, 0),
            layout_reply(mbr, 0, 0)[..7].to_vec(),
        ] {
            let mut disk = unread_disk();
            let error = layout(&reply, &mut disk).unwrap_err();
            assert_eq!(error.kind, ReadIssueKind::InvalidData);
            assert_eq!(disk.style, PartitionStyle::Unknown);
            assert!(
                disk.segments()
                    .iter()
                    .all(|s| matches!(s, lucis_rover_storage::Segment::Partition(_)))
            );
        }
        let mut negative = layout_reply(mbr, 1, 1);
        let first = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry)
            + std::mem::offset_of!(PARTITION_INFORMATION_EX, StartingOffset);
        negative[first..first + 8].copy_from_slice(&(-1i64).to_le_bytes());
        let mut disk = unread_disk();
        assert!(layout(&negative, &mut disk).is_err());
        assert_eq!(disk.style, PartitionStyle::Unknown);
    }

    #[test]
    fn volume_extents_reject_truncated_or_negative_native_locations() {
        let width = size_of::<DISK_EXTENT>();
        let first = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
        let reply = |count: u32, entries: &[(u32, i64, i64)]| {
            let mut bytes = vec![0; first + entries.len() * width];
            bytes[..4].copy_from_slice(&count.to_le_bytes());
            for (i, &(disk, offset, length)) in entries.iter().enumerate() {
                let at = first + i * width;
                bytes[at..at + 4].copy_from_slice(&disk.to_le_bytes());
                let field = at + std::mem::offset_of!(DISK_EXTENT, StartingOffset);
                bytes[field..field + 8].copy_from_slice(&offset.to_le_bytes());
                let field = at + std::mem::offset_of!(DISK_EXTENT, ExtentLength);
                bytes[field..field + 8].copy_from_slice(&length.to_le_bytes());
            }
            bytes
        };
        let extents = extents_from(&reply(2, &[(1, 1 << 20, 4096), (2, 0, 512)])).unwrap();
        assert_eq!(
            extents,
            [
                Extent {
                    disk: 1,
                    offset: 1 << 20,
                    length: 4096
                },
                Extent {
                    disk: 2,
                    offset: 0,
                    length: 512
                }
            ]
        );
        assert!(extents_from(&reply(0, &[])).unwrap().is_empty());
        for bytes in [
            reply(2, &[(1, 0, 512)]),
            reply(u32::MAX, &[]),
            reply(1, &[(1, -1, 512)]),
            reply(1, &[(1, 0, -1)]),
            vec![1, 0],
        ] {
            assert_eq!(
                extents_from(&bytes).unwrap_err().kind,
                ReadIssueKind::InvalidData
            );
        }
    }

    #[test]
    fn wmi_property_reads_retain_failures_and_distinguish_absence_from_invalid_types() {
        assert_eq!(property_using(|_| Ok(())).unwrap(), None);
        let value = property_using(|value| {
            // SAFETY: this test initializes the matching scalar union tag and member.
            unsafe {
                let inner = &mut *value.Anonymous.Anonymous;
                inner.vt = windows::Win32::System::Variant::VT_UI4;
                inner.Anonymous.ulVal = 17;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(value.as_deref(), Some("17"));
        let error = property_using(|_| {
            Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_ACCESSDENIED,
            ))
        })
        .unwrap_err();
        assert_eq!(error.kind, ReadIssueKind::Unavailable);
        let error = property_using(|value| {
            // SAFETY: VT_BOOL is a valid initialized scalar, but not a supported disk property.
            unsafe {
                (*value.Anonymous.Anonymous).vt = windows::Win32::System::Variant::VT_BOOL;
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind, ReadIssueKind::InvalidData);
    }

    #[test]
    fn ioctl_probes_retain_failures_and_reject_impossible_output_counts() {
        let error = ioctl_using(512, |_, got| {
            *got = u32::MAX;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind, ReadIssueKind::InvalidData);
        let mut calls = 0;
        let bytes = ioctl_using(512, |buffer, got| {
            calls += 1;
            if calls == 1 {
                return Err(windows::core::Error::from_hresult(
                    ERROR_MORE_DATA.to_hresult(),
                ));
            }
            buffer[0] = u64::from_ne_bytes([1, 2, 3, 0, 0, 0, 0, 0]);
            *got = 3;
            Ok(())
        })
        .unwrap();
        assert_eq!(bytes, [1, 2, 3]);
        assert_eq!(calls, 2);
        let mut calls = 0;
        let error = ioctl_using(512, |_, _| {
            calls += 1;
            assert!(calls <= 8, "storage output growth didn't stop");
            Err(windows::core::Error::from_hresult(
                ERROR_MORE_DATA.to_hresult(),
            ))
        })
        .unwrap_err();
        assert_eq!(error.kind, ReadIssueKind::Unavailable);
    }

    #[test]
    fn dos_mapping_names_preserve_native_units_and_only_the_current_target() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
        for (prefix, expected) in [
            (r"\??\C:\owned\", r"C:\owned\"),
            (r"\??\UNC\owned\", r"\\owned\"),
        ] {
            let source: Vec<_> = prefix
                .encode_utf16()
                .chain([0xd800, 46, 32, 0])
                .chain("old mapping\0".encode_utf16())
                .collect();
            let expected: Vec<_> = expected.encode_utf16().chain([0xd800, 46, 32]).collect();
            let expected = PathBuf::from(OsString::from_wide(&expected));
            let target = dos_mapping_target(&source).unwrap();
            assert_eq!(target, expected);
            assert_ne!(target, PathBuf::from(target.to_string_lossy().as_ref()));
        }
        assert!(dos_mapping_target(&wide(r"\Device\HarddiskVolume1")).is_none());
        assert!(dos_mapping_target(&[]).is_none());
    }

    #[test]
    fn native_reads_reject_overflowing_and_truncated_ranges() {
        let bytes = [1u8, 2, 3, 4, 5];
        assert_eq!(
            read::<u32>(&bytes, 1),
            Some(u32::from_ne_bytes([2, 3, 4, 5]))
        );
        for offset in [2, bytes.len(), usize::MAX - 1, usize::MAX] {
            assert!(read::<u32>(&bytes, offset).is_none());
        }
    }

    #[test]
    fn native_output_lengths_cannot_expose_bytes_outside_the_allocation() {
        let bytes = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let buffer = [u64::from_ne_bytes(bytes)];
        assert_eq!(ioctl_output(&buffer, 3), Some(bytes[..3].as_ref()));
        assert_eq!(ioctl_output(&buffer, 8), Some(bytes.as_ref()));
        assert!(ioctl_output(&buffer, 9).is_none());
        assert!(ioctl_output(&buffer, u32::MAX).is_none());
        assert_eq!(ioctl_output(&[], 0), Some([].as_ref()));
    }

    #[test]
    fn property_queries_initialize_the_complete_native_record() {
        for id in [StorageDeviceProperty, StorageDeviceTemperatureProperty] {
            let query = property_query(id);
            assert_eq!(query.len(), size_of::<STORAGE_PROPERTY_QUERY>());
            assert_eq!(&query[..4], &id.0.to_le_bytes());
            assert_eq!(&query[4..8], &PropertyStandardQuery.0.to_le_bytes());
            assert!(query[8..].iter().all(|byte| *byte == 0));
        }
    }

    /// Needs an attached, disposable VHDX (`LUCIS_ROVER_STORAGE_TEST_VHD`) holding one lettered
    /// NTFS volume with `lucis-storage-probe.txt` (`storage probe`). The test mounts that volume
    /// at an owned folder, removes the mount point and finally ejects (detaches) the image.
    #[test]
    #[ignore = "remaps and ejects a disposable VHDX; requires elevation and LUCIS_ROVER_STORAGE_TEST_VHD"]
    fn live_disposable_vhd_is_listed_mounted_at_a_folder_and_ejected() {
        let image = std::env::var("LUCIS_ROVER_STORAGE_TEST_VHD")
            .expect("Set LUCIS_ROVER_STORAGE_TEST_VHD to an attached, disposable VHDX");
        let snap = snapshot();
        let disk = snap
            .disks
            .iter()
            .find(|d| {
                d.image
                    .as_deref()
                    .is_some_and(|i| i.eq_ignore_ascii_case(&image))
            })
            .unwrap_or_else(|| {
                panic!(
                    "{image} not listed; images: {:?}",
                    snap.disks.iter().map(|d| &d.image).collect::<Vec<_>>()
                )
            });
        assert_eq!(disk.bus, BusKind::FileBacked);
        assert!(!disk.device_id.is_empty());
        let volume = snap
            .volumes
            .iter()
            .find(|v| v.extents.iter().any(|e| e.disk == disk.number))
            .expect("the image's volume");
        assert_eq!(volume.fs, Some(FsKind::Ntfs));
        let letter = volume
            .letter()
            .expect("the image volume has a drive letter");
        let probe = |root: &str| std::fs::read(format!("{root}lucis-storage-probe.txt"));
        assert_eq!(probe(&format!("{letter}:\\")).unwrap(), b"storage probe");

        let folder = std::path::Path::new(&image).with_extension("mnt");
        std::fs::create_dir(&folder).unwrap();
        let mount = format!("{}\\", folder.display());
        admin::set_mount_point(&volume.path, &mount).unwrap();
        let read = probe(&mount);
        let listed = snapshot().volumes.iter().any(|v| {
            v.path == volume.path && v.folder_mounts().any(|m| m.eq_ignore_ascii_case(&mount))
        });
        let removed = admin::remove_mount_point(&volume.path, &mount);
        assert_eq!(read.unwrap(), b"storage probe");
        assert!(listed, "folder mount point missing from the snapshot");
        removed.unwrap();
        assert!(probe(&mount).is_err());
        std::fs::remove_dir(&folder).unwrap();

        let target = eject_target(letter).unwrap();
        eject(&target).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::path::Path::new(&format!("{letter}:\\")).exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "{letter}: still present after eject"
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        // The dashboard's "mount image" action uses the shell's mount verb.
        crate::desktop::shell_verb(std::path::Path::new(&image), "mount").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let letter = loop {
            let snap = snapshot();
            let mounted = snap.disks.iter().find(|d| {
                d.image
                    .as_deref()
                    .is_some_and(|i| i.eq_ignore_ascii_case(&image))
            });
            let letter = mounted.and_then(|disk| {
                snap.volumes
                    .iter()
                    .filter(|v| v.extents.iter().any(|e| e.disk == disk.number))
                    .find_map(|v| v.letter())
            });
            if let Some(letter) = letter {
                break letter;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the mount verb never attached {image}"
            );
            std::thread::sleep(std::time::Duration::from_millis(300));
        };
        assert_eq!(probe(&format!("{letter}:\\")).unwrap(), b"storage probe");
        eject(&eject_target(letter).unwrap()).unwrap();
    }
}
