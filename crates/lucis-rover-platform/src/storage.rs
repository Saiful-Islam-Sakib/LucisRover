//! Native storage inventory and administrator-helper adapters.
//! Inventory disk handles use zero access: their IOCTLs are FILE_ANY_ACCESS.

use std::{collections::HashMap, ffi::c_void, mem::size_of};

use lucis_rover_storage::{
    BusKind, Disk, DriveType, Extent, FsKind, Health, Mapping, MappingKind, MediaKind, Partition,
    PartitionStyle, Snapshot, Volume, parttype::PartType,
};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Parent, CM_Request_Device_EjectW, CR_SUCCESS, DIGCF_DEVICEINTERFACE,
            DIGCF_PRESENT, HDEVINFO, PNP_VETO_TYPE, SP_DEVICE_INTERFACE_DATA,
            SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
        },
        Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, HANDLE},
        NetworkManagement::WNet::WNetGetConnectionW,
        Storage::FileSystem::{
            CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW,
            GetVolumeInformationW, GetVolumePathNamesForVolumeNameW,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING, QueryDosDeviceW, STORAGE_BUS_TYPE,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            IO::DeviceIoControl,
            Ioctl::{
                DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_EXTENT, DISK_GEOMETRY_EX,
                DRIVE_LAYOUT_INFORMATION_EX, GUID_DEVINTERFACE_CDROM, GUID_DEVINTERFACE_DISK,
                IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
                IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
                PARTITION_INFORMATION_EX, PARTITION_STYLE_GPT, PARTITION_STYLE_MBR,
                PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER,
                STORAGE_PROPERTY_QUERY, STORAGE_TEMPERATURE_DATA_DESCRIPTOR, StorageDeviceProperty,
                StorageDeviceProtocolSpecificProperty, StorageDeviceSeekPenaltyProperty,
                StorageDeviceTemperatureProperty, VOLUME_DISK_EXTENTS,
            },
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            Variant::{VARIANT, VariantClear},
            Wmi::{
                IWbemClassObject, IWbemLocator, WBEM_FLAG_FORWARD_ONLY,
                WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
            },
        },
    },
    core::{BSTR, PCWSTR, PWSTR, w},
};

use crate::wstr::{from_wide, from_wide_os, wide};

pub mod admin;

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
    .ok()
    .map(Handle)
}

/// Runs an IOCTL, growing the output buffer until the result fits.
fn ioctl(h: &Handle, code: u32, input: Option<&[u8]>) -> Option<Vec<u8>> {
    let mut size = 512usize;
    loop {
        // u64 storage keeps the buffer 8-byte aligned for the structs we cast it to.
        let mut buf = vec![0u64; size.div_ceil(8)];
        let mut got = 0u32;
        // SAFETY: the live device and input/output buffers cover the exact supplied byte counts.
        let r = unsafe {
            DeviceIoControl(
                h.0,
                code,
                input.map(|i| i.as_ptr() as *const c_void),
                input.map_or(0, |i| i.len() as u32),
                Some(buf.as_mut_ptr() as *mut c_void),
                (buf.len() * 8) as u32,
                Some(&mut got),
                None,
            )
        };
        match r {
            Ok(()) => {
                return ioctl_output(&buf, got).map(<[u8]>::to_vec);
            }
            Err(e)
                if (e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
                    || e.code() == ERROR_MORE_DATA.to_hresult())
                    && size < 1 << 20 =>
            {
                size *= 4;
            }
            Err(_) => return None,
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
    let b = ioctl(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, None)?;
    let n: STORAGE_DEVICE_NUMBER = read(&b, 0)?;
    Some((n.DeviceType, n.DeviceNumber))
}

const FILE_DEVICE_DISK: u32 = 7;
const FILE_DEVICE_CDROM: u32 = 2;

/// A present disk or CD-ROM device interface.
pub struct Device {
    pub path: String,
    pub devinst: u32,
    pub kind: u32,
    pub number: u32,
}

/// Disk and optical device interfaces with their PnP device instance (for eject).
pub fn devices() -> Vec<Device> {
    let mut out = Vec::new();
    for class in [GUID_DEVINTERFACE_DISK, GUID_DEVINTERFACE_CDROM] {
        // SAFETY: the GUID remains live; no enumerator or parent window is borrowed.
        let Ok(set) = (unsafe {
            SetupDiGetClassDevsW(
                Some(&class),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        }) else {
            continue;
        };
        for i in 0.. {
            let mut data = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: the live set/GUID and initialized output record belong to this enumeration.
            if unsafe { SetupDiEnumDeviceInterfaces(set, None, &class, i, &mut data) }.is_err() {
                break;
            }
            if let Some((path, devinst)) = interface_detail(set, &data)
                && let Some(h) = open_device(&path)
                && let Some((kind, number)) = device_number(&h)
            {
                out.push(Device {
                    path,
                    devinst,
                    kind,
                    number,
                });
            }
        }
        // SAFETY: this releases the successful SetupDi set once, after its enumeration finishes.
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(set);
        }
    }
    out
}

fn interface_detail(set: HDEVINFO, data: &SP_DEVICE_INTERFACE_DATA) -> Option<(String, u32)> {
    let mut need = 0u32;
    // SAFETY: set/data are borrowed from the live enumerator; only the required count is requested.
    unsafe {
        let _ = SetupDiGetDeviceInterfaceDetailW(set, data, None, 0, Some(&mut need), None);
    }
    if need == 0 {
        return None;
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
            .ok()?;
        let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
        let max = (need as usize - 4) / 2;
        let s = std::slice::from_raw_parts(p, max);
        Some((from_wide(s), info.DevInst))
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
    let h = open_device(&dev.path)?;
    let desc = ioctl(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&property_query(StorageDeviceProperty)),
    )?;
    let d: STORAGE_DEVICE_DESCRIPTOR = read(&desc, 0)?;
    let vendor = ascii_at(&desc, d.VendorIdOffset);
    let product = ascii_at(&desc, d.ProductIdOffset);
    let model = match (vendor.is_empty(), product.starts_with(&vendor)) {
        (false, false) => format!("{vendor} {product}"),
        _ => product,
    };
    let media = ioctl(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        Some(&property_query(StorageDeviceSeekPenaltyProperty)),
    )
    .and_then(|b| read::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(&b, 0))
    .map_or(MediaKind::Unknown, |s| {
        if s.IncursSeekPenalty != 0 {
            MediaKind::Hdd
        } else {
            MediaKind::Ssd
        }
    });
    let geo = ioctl(&h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None)
        .and_then(|b| read::<DISK_GEOMETRY_EX>(&b, 0));
    let size = geo.map_or(0, |g| g.DiskSize as u64);
    let sector_size = geo.map_or(512, |g| g.Geometry.BytesPerSector.max(512));
    let mut out = Disk {
        number: dev.number,
        model,
        serial: ascii_at(&desc, d.SerialNumberOffset),
        bus: bus_kind(d.BusType),
        media,
        removable: d.RemovableMedia != 0,
        size,
        sector_size,
        style: PartitionStyle::Raw,
        usable: (0, size),
        partitions: Vec::new(),
        health: Health::Unknown,
        image: None,
    };
    if let Some(b) = ioctl(&h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, None) {
        layout(&b, &mut out);
    }
    Some(out)
}

fn layout(b: &[u8], disk: &mut Disk) {
    let Some(l) = read::<DRIVE_LAYOUT_INFORMATION_EX>(b, 0) else {
        return;
    };
    let entries = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    if l.PartitionStyle == PARTITION_STYLE_GPT.0 as u32 {
        // SAFETY: the bounded native record identifies the union's GPT member.
        let g = unsafe { l.Anonymous.Gpt };
        disk.style = PartitionStyle::Gpt;
        disk.usable = (
            g.StartingUsableOffset as u64,
            (g.StartingUsableOffset + g.UsableLength) as u64,
        );
    } else if l.PartitionStyle == PARTITION_STYLE_MBR.0 as u32 {
        disk.style = PartitionStyle::Mbr;
        disk.usable = (disk.sector_size as u64, disk.size);
    } else {
        return;
    }
    for i in 0..l.PartitionCount as usize {
        let Some(p) = read::<PARTITION_INFORMATION_EX>(
            b,
            entries + i * size_of::<PARTITION_INFORMATION_EX>(),
        ) else {
            break;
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
        disk.partitions.push(Partition {
            number: p.PartitionNumber,
            offset: p.StartingOffset as u64,
            length: p.PartitionLength as u64,
            ptype,
            name,
            probed: None,
        });
    }
}

fn volume_extents(volume: &str) -> Vec<Extent> {
    let Some(h) = open_device(volume.trim_end_matches('\\')) else {
        return Vec::new();
    };
    let Some(b) = ioctl(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None) else {
        return Vec::new();
    };
    let Some(n) = read::<u32>(&b, 0) else {
        return Vec::new();
    };
    let first = std::mem::offset_of!(VOLUME_DISK_EXTENTS, Extents);
    (0..n as usize)
        .filter_map(|i| read::<DISK_EXTENT>(&b, first + i * size_of::<DISK_EXTENT>()))
        .map(|e| Extent {
            disk: e.DiskNumber,
            offset: e.StartingOffset as u64,
            length: e.ExtentLength as u64,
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

fn volume(name: &str) -> Volume {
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
            Err(_) => break Vec::new(),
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
        extents: volume_extents(name),
        drive_type: drive_type(root),
    }
}

fn volumes() -> Vec<Volume> {
    let mut buf = [0u16; 64];
    // SAFETY: the native slice bounds the initialized output; success owns the enumeration handle.
    let Ok(find) = (unsafe { FindFirstVolumeW(&mut buf) }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    loop {
        out.push(volume(&from_wide(&buf)));
        // SAFETY: the enumeration is live and the output slice remains correctly bounded.
        if unsafe { FindNextVolumeW(find, &mut buf) }.is_err() {
            break;
        }
    }
    // SAFETY: this enumeration handle is closed exactly once, after its final query.
    unsafe {
        let _ = FindVolumeClose(find);
    }
    out
}

/// Drive letters that point at folders (`subst`) or network shares.
fn mappings() -> Vec<Mapping> {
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
        if n > 0
            && let Some(target) = dos_mapping_target(&target)
        {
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
            let target = if r.0 == 0 {
                from_wide_os(&remote).into()
            } else {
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

fn dos_mapping_target(buffer: &[u16]) -> Option<std::path::PathBuf> {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    let prefix = wide(r"\??\");
    let target = buffer[..end].strip_prefix(&prefix[..prefix.len() - 1])?;
    let prefix = wide(r"UNC\");
    let target = if let Some(unc) = target.strip_prefix(&prefix[..prefix.len() - 1]) {
        let mut path = std::ffi::OsString::from(r"\\");
        path.push(from_wide_os(unc));
        path
    } else {
        from_wide_os(target)
    };
    Some(target.into())
}

/// Health and media type per disk number from `MSFT_PhysicalDisk` (Storage Management API).
fn wmi_disks() -> HashMap<u32, (Health, MediaKind)> {
    let mut out = HashMap::new();
    let _ = (|| -> windows::core::Result<()> {
        // SAFETY: all COM interfaces, BSTR arguments and initialized outputs stay on this thread
        // and remain live through each synchronous WMI call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let services = locator.ConnectServer(
                &BSTR::from(r"ROOT\Microsoft\Windows\Storage"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
            let rows = services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT DeviceId, HealthStatus, MediaType FROM MSFT_PhysicalDisk"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            loop {
                let mut row = [None];
                let mut got = 0;
                let _ = rows.Next(WBEM_INFINITE, &mut row, &mut got);
                let Some(row) = row[0].take().filter(|_| got == 1) else {
                    break;
                };
                let id = prop(&row, w!("DeviceId")).and_then(|v| v.parse::<u32>().ok());
                let health = match prop(&row, w!("HealthStatus")).as_deref() {
                    Some("0") => Health::Healthy,
                    Some("1") => Health::Warning,
                    Some("2") => Health::Unhealthy,
                    _ => Health::Unknown,
                };
                let media = match prop(&row, w!("MediaType")).as_deref() {
                    Some("3") => MediaKind::Hdd,
                    Some("4") => MediaKind::Ssd,
                    _ => MediaKind::Unknown,
                };
                if let Some(id) = id {
                    out.insert(id, (health, media));
                }
            }
        }
        Ok(())
    })();
    out
}

/// A WMI property as text (strings and integers only).
fn prop(obj: &IWbemClassObject, name: PCWSTR) -> Option<String> {
    let mut v = VARIANT::default();
    // SAFETY: the caller retains the interface/name; Get fills a valid VARIANT, whose tag selects
    // the accessed native member before the allocation is cleared.
    unsafe {
        obj.Get(name, 0, &mut v, None, None).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let s = match inner.vt.0 {
            8 => Some(inner.Anonymous.bstrVal.display().to_string()),
            2 => Some(inner.Anonymous.iVal.to_string()),
            3 => Some(inner.Anonymous.lVal.to_string()),
            17 => Some(inner.Anonymous.bVal.to_string()),
            18 => Some(inner.Anonymous.uiVal.to_string()),
            19 => Some(inner.Anonymous.ulVal.to_string()),
            _ => None,
        };
        let _ = VariantClear(&mut v);
        s
    }
}

/// Full storage snapshot. Slow-ish (WMI, device probing): call from a worker thread.
pub fn snapshot() -> Snapshot {
    let health = wmi_disks();
    let mut disks: Vec<Disk> = devices()
        .iter()
        .filter(|d| d.kind == FILE_DEVICE_DISK)
        .filter_map(disk)
        .collect();
    for d in &mut disks {
        if let Some(&(h, m)) = health.get(&d.number) {
            d.health = h;
            if m != MediaKind::Unknown {
                d.media = m;
            }
        }
    }
    disks.sort_by_key(|d| d.number);
    disks.dedup_by_key(|d| d.number);
    let mut volumes = volumes();
    volumes.sort_by(|a, b| {
        (a.letter().is_none(), a.letter(), &a.path).cmp(&(
            b.letter().is_none(),
            b.letter(),
            &b.path,
        ))
    });
    Snapshot {
        disks,
        volumes,
        mappings: mappings(),
    }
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

/// Safely removes the device behind a drive letter (USB stick, card, mounted disc image) or
/// opens an optical drive's tray. Returns a user-facing explanation on failure.
pub fn eject(letter: char) -> Result<(), String> {
    let h = open_device(&format!(r"\\.\{letter}:"))
        .ok_or_else(|| format!("{letter}: is no longer available."))?;
    let (kind, number) =
        device_number(&h).ok_or_else(|| format!("{letter}: isn't a removable device."))?;
    drop(h);
    let dev = devices()
        .into_iter()
        .find(|d| d.kind == kind && d.number == number)
        .ok_or_else(|| format!("Couldn't find the device behind {letter}:."))?;
    let ejectable = if dev.kind == FILE_DEVICE_DISK {
        disk(&dev).is_some_and(|d| {
            d.removable
                || matches!(
                    d.bus,
                    BusKind::Usb | BusKind::FileBacked | BusKind::Sd | BusKind::Mmc
                )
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

/// Drive health readable without admin rights: the NVMe health log, plus the temperature and its
/// limits from the storage stack (most SATA and USB drives report at least that).
pub fn drive_health(disk: u32) -> lucis_rover_storage::smart::SmartReport {
    use lucis_rover_storage::smart::SmartReport;
    let mut report = nvme_health_log(disk)
        .and_then(|log| SmartReport::from_nvme_log(&log))
        .unwrap_or_default();
    if let Some(h) = open_device(&format!(r"\\.\PhysicalDrive{disk}"))
        && let Some(out) = ioctl(
            &h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&property_query(StorageDeviceTemperatureProperty)),
        )
        && let Some(d) = read::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>(&out, 0)
    {
        let sane = |t: i16| (t > 0 && t < 200).then_some(i32::from(t));
        if d.InfoCount > 0 {
            report.temperature_c = report
                .temperature_c
                .or_else(|| sane(d.TemperatureInfo[0].Temperature));
        }
        report.temperature_warning_c = sane(d.WarningTemperature);
        report.temperature_critical_c = sane(d.CriticalTemperature);
    }
    report
}

/// The NVMe SMART / health log (log page 2), read through the storage stack without admin rights.
fn nvme_health_log(disk: u32) -> Option<Vec<u8>> {
    const PROTOCOL_TYPE_NVME: u32 = 3;
    const NVME_DATA_TYPE_LOG_PAGE: u32 = 2;
    const HEALTH_LOG: u32 = 2;
    const DATA_OFFSET: u32 = 40; // size of STORAGE_PROTOCOL_SPECIFIC_DATA
    const LEN: u32 = 512;
    let h = open_device(&format!(r"\\.\PhysicalDrive{disk}"))?;
    // STORAGE_PROPERTY_QUERY whose AdditionalParameters hold STORAGE_PROTOCOL_SPECIFIC_DATA.
    let mut q = vec![0u8; 8 + DATA_OFFSET as usize + LEN as usize];
    let fields = [
        StorageDeviceProtocolSpecificProperty.0 as u32,
        PropertyStandardQuery.0 as u32,
        PROTOCOL_TYPE_NVME,
        NVME_DATA_TYPE_LOG_PAGE,
        HEALTH_LOG,
        0,
        DATA_OFFSET,
        LEN,
    ];
    for (i, v) in fields.iter().enumerate() {
        q[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    // The output must be at least as large as the request, or the driver says "invalid parameter".
    let mut buf = vec![0u64; 1024 / 8];
    let mut got = 0u32;
    // SAFETY: the device, initialized request and aligned output cover the supplied byte counts.
    unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(q.as_ptr() as *const c_void),
            q.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            (buf.len() * 8) as u32,
            Some(&mut got),
            None,
        )
        .ok()?;
    }
    let out = ioctl_output(&buf, got)?;
    // STORAGE_PROTOCOL_DATA_DESCRIPTOR: Version, Size, then the protocol data header again.
    let offset: u32 = read(out, 8 + 16)?;
    let len: u32 = read(out, 8 + 20)?;
    let start = 8 + offset as usize;
    out.get(start..start + len as usize).map(<[u8]>::to_vec)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
