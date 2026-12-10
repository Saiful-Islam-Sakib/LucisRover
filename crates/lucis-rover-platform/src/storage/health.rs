//! Read-only health probes. Each source retains its own failure beside usable facts.

use std::mem::{offset_of, size_of};

use lucis_rover_storage::{ReadReport, smart::SmartReport};
use windows::Win32::System::Ioctl::{
    DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_STORAGE_QUERY_PROPERTY,
    STORAGE_PROPERTY_QUERY, STORAGE_PROTOCOL_DATA_DESCRIPTOR, STORAGE_PROTOCOL_SPECIFIC_DATA,
    STORAGE_TEMPERATURE_DATA_DESCRIPTOR, STORAGE_TEMPERATURE_INFO,
    StorageDeviceProtocolSpecificProperty, StorageDeviceTemperatureProperty,
};

use super::{ProbeError, ioctl_checked, open_device_checked, property_query, read};

const NVME: u32 = 3;
const LOG_PAGE: u32 = 2;
const HEALTH_LOG: u32 = 2;
const LOG_BYTES: usize = 512;
const PROTOCOL_OFFSET: usize = offset_of!(STORAGE_PROTOCOL_DATA_DESCRIPTOR, ProtocolSpecificData);

#[derive(Clone, Copy, Debug)]
enum Source {
    Nvme,
    Temperature,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Nvme => "NVMe health log",
            Self::Temperature => "Drive temperature query",
        }
    }
}

/// Native health facts and explicit partial-source diagnostics, without administrator access.
pub fn drive_health(
    disk: u32,
    expected_size: u64,
    expected_device_id: &str,
) -> ReadReport<SmartReport> {
    let unavailable = |detail: &str| ReadReport {
        value: SmartReport::default(),
        diagnostics: vec![ProbeError::unavailable(detail).issue("Drive identity")],
    };
    if expected_device_id.is_empty() {
        return unavailable("The selected physical disk identity is unavailable.");
    }
    let Some(device) = super::devices().into_iter().find(|device| {
        device.kind == super::FILE_DEVICE_DISK
            && device.number == disk
            && device_identity_matches(&device.instance_id, expected_device_id)
    }) else {
        return unavailable("The selected physical disk is no longer present at this identity.");
    };
    let handle = match open_device_checked(&device.path) {
        Ok(handle) => handle,
        Err(error) => {
            return ReadReport {
                value: SmartReport::default(),
                diagnostics: vec![error.issue("Drive access")],
            };
        }
    };
    match super::device_number_checked(&handle) {
        Ok((kind, number)) if kind == super::FILE_DEVICE_DISK && number == disk => {}
        Ok(_) => return unavailable("The selected physical disk number changed."),
        Err(error) => {
            return ReadReport {
                value: SmartReport::default(),
                diagnostics: vec![error.issue("Drive identity")],
            };
        }
    }
    let geometry = match ioctl_checked(&handle, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None, 512)
        .and_then(|bytes| {
            read::<DISK_GEOMETRY_EX>(&bytes, 0)
                .ok_or_else(|| ProbeError::invalid("The disk geometry reply is truncated."))
        }) {
        Ok(geometry) => geometry,
        Err(error) => {
            return ReadReport {
                value: SmartReport::default(),
                diagnostics: vec![error.issue("Drive identity")],
            };
        }
    };
    let Ok(actual_size) = u64::try_from(geometry.DiskSize) else {
        return unavailable("The selected physical disk reported an invalid size.");
    };
    if actual_size != expected_size {
        return unavailable("The physical disk size changed since it was selected.");
    }
    health_using(|source| {
        let (query, output_size) = match source {
            Source::Nvme => (nvme_query(), 1024),
            Source::Temperature => (property_query(StorageDeviceTemperatureProperty), 512),
        };
        ioctl_checked(
            &handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query),
            output_size,
        )
    })
}

fn device_identity_matches(actual: &str, expected: &str) -> bool {
    !expected.is_empty() && actual.eq_ignore_ascii_case(expected)
}

fn health_using(
    mut query: impl FnMut(Source) -> Result<Vec<u8>, ProbeError>,
) -> ReadReport<SmartReport> {
    let mut result: ReadReport<SmartReport> = ReadReport::default();
    for source in [Source::Nvme, Source::Temperature] {
        let facts = query(source).and_then(|out| match source {
            Source::Nvme => {
                let log = nvme_log_from_output(&out)?;
                SmartReport::from_nvme_log(log)
                    .ok_or_else(|| ProbeError::invalid("The NVMe health log is incomplete."))
            }
            Source::Temperature => temperature_from_output(&out),
        });
        match facts {
            Ok(report) => result.value.merge(&report),
            Err(error) => result.diagnostics.push(error.issue(source.name())),
        }
    }
    result
}

fn nvme_query() -> Vec<u8> {
    let header = size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>();
    let prefix = offset_of!(STORAGE_PROPERTY_QUERY, AdditionalParameters);
    let mut query = vec![0; prefix + header + LOG_BYTES];
    let property = property_query(StorageDeviceProtocolSpecificProperty);
    query[..prefix].copy_from_slice(&property[..prefix]);
    for (index, value) in [
        NVME,
        LOG_PAGE,
        HEALTH_LOG,
        0,
        header as u32,
        LOG_BYTES as u32,
    ]
    .into_iter()
    .enumerate()
    {
        let offset = prefix + index * 4;
        query[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    query
}

fn nvme_log_from_output(out: &[u8]) -> Result<&[u8], ProbeError> {
    let descriptor: STORAGE_PROTOCOL_DATA_DESCRIPTOR =
        read(out, 0).ok_or_else(|| ProbeError::invalid("The NVMe descriptor is truncated."))?;
    let header = size_of::<STORAGE_PROTOCOL_DATA_DESCRIPTOR>();
    if descriptor.Version as usize != header {
        return Err(ProbeError::invalid(
            "The NVMe descriptor version is unexpected.",
        ));
    }
    let protocol = descriptor.ProtocolSpecificData;
    if protocol.ProtocolType.0 as u32 != NVME || protocol.DataType != LOG_PAGE {
        return Err(ProbeError::invalid(
            "The response isn't an NVMe log-page descriptor.",
        ));
    }
    if (protocol.ProtocolDataOffset as usize) < size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>()
        || (protocol.ProtocolDataLength as usize) < LOG_BYTES
    {
        return Err(ProbeError::invalid(
            "The NVMe log overlaps its header or is incomplete.",
        ));
    }
    let start = PROTOCOL_OFFSET
        .checked_add(protocol.ProtocolDataOffset as usize)
        .ok_or_else(|| ProbeError::invalid("The NVMe log offset overflows."))?;
    let end = start
        .checked_add(protocol.ProtocolDataLength as usize)
        .ok_or_else(|| ProbeError::invalid("The NVMe log length overflows."))?;
    let size = descriptor.Size as usize;
    // The Microsoft sample uses the fixed header size; the member documentation also
    // permits total descriptor size. Neither form may advertise a partially covered log.
    if size != header && (size < end || size > out.len()) {
        return Err(ProbeError::invalid(
            "The NVMe descriptor size doesn't cover its log.",
        ));
    }
    out.get(start..end)
        .ok_or_else(|| ProbeError::invalid("The NVMe log exceeds the returned data."))
}

fn temperature_from_output(out: &[u8]) -> Result<SmartReport, ProbeError> {
    let base = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo);
    let invalid =
        || ProbeError::invalid("The temperature descriptor is truncated or inconsistent.");
    if out.len() < base {
        return Err(invalid());
    }
    let version = read::<u32>(out, 0).ok_or_else(invalid)? as usize;
    let size = read::<u32>(out, 4).ok_or_else(invalid)? as usize;
    let count = read::<u16>(
        out,
        offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount),
    )
    .ok_or_else(invalid)? as usize;
    let required = count
        .checked_mul(size_of::<STORAGE_TEMPERATURE_INFO>())
        .and_then(|length| base.checked_add(length))
        .ok_or_else(invalid)?;
    if version != size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>()
        || size < required
        || size > out.len()
    {
        return Err(invalid());
    }
    let sane =
        |temperature: i16| (temperature > 0 && temperature < 200).then_some(i32::from(temperature));
    let temperature_c = if count == 0 {
        None
    } else {
        sane(
            read::<i16>(
                out,
                base + offset_of!(STORAGE_TEMPERATURE_INFO, Temperature),
            )
            .ok_or_else(invalid)?,
        )
    };
    Ok(SmartReport {
        temperature_c,
        temperature_warning_c: sane(
            read(
                out,
                offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, WarningTemperature),
            )
            .ok_or_else(invalid)?,
        ),
        temperature_critical_c: sane(
            read(
                out,
                offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, CriticalTemperature),
            )
            .ok_or_else(invalid)?,
        ),
        ..SmartReport::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_storage::ReadIssueKind;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
    };

    #[test]
    fn delayed_health_reads_require_the_same_physical_device_identity() {
        assert!(device_identity_matches(
            r"SCSI\Disk&Ven_Test",
            r"scsi\disk&ven_test"
        ));
        assert!(!device_identity_matches(
            r"SCSI\Disk&Ven_Other",
            r"SCSI\Disk&Ven_Test"
        ));
        assert!(!device_identity_matches(r"SCSI\Disk&Ven_Test", ""));
    }

    fn nvme_reply() -> Vec<u8> {
        let mut reply = vec![0; 48 + 512];
        for (index, value) in [48u32, 48, 3, 2, 2, 0, 40, 512].into_iter().enumerate() {
            reply[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        reply[49..51].copy_from_slice(&308u16.to_le_bytes());
        reply
    }

    #[test]
    fn malformed_nvme_descriptors_cannot_become_health_logs() {
        assert_eq!(nvme_log_from_output(&nvme_reply()).unwrap().len(), 512);
        for (offset, value) in [
            (0, 0u32),
            (4, 0),
            (4, 49),
            (8, 1),
            (12, 1),
            (24, 0),
            (24, 39),
            (24, u32::MAX),
            (28, 200),
            (28, 511),
            (28, u32::MAX),
        ] {
            let mut reply = nvme_reply();
            reply[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(
                nvme_log_from_output(&reply).is_err(),
                "accepted invalid descriptor field at {offset}"
            );
        }
    }

    fn temperature_reply(temperature: i16, count: u16) -> Vec<u8> {
        let base = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo);
        let mut reply = vec![0; base + count as usize * size_of::<STORAGE_TEMPERATURE_INFO>()];
        let size = reply.len() as u32;
        reply[..4].copy_from_slice(
            &(size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() as u32).to_le_bytes(),
        );
        reply[4..8].copy_from_slice(&size.to_le_bytes());
        for (offset, value) in [
            (
                offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, WarningTemperature),
                70i16,
            ),
            (
                offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, CriticalTemperature),
                85,
            ),
        ] {
            reply[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        let offset = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount);
        reply[offset..offset + 2].copy_from_slice(&count.to_le_bytes());
        if count > 0 {
            let offset = base + offset_of!(STORAGE_TEMPERATURE_INFO, Temperature);
            reply[offset..offset + 2].copy_from_slice(&temperature.to_le_bytes());
        }
        reply
    }

    #[test]
    fn protocol_logs_respect_returned_bytes_and_both_documented_size_forms() {
        let mut reply = nvme_reply();
        let expected = reply[48..].to_vec();
        for size in [48u32, reply.len() as u32] {
            reply[4..8].copy_from_slice(&size.to_le_bytes());
            assert_eq!(nvme_log_from_output(&reply).unwrap(), expected);
        }
        for length in [0, 47, reply.len() - 1] {
            assert!(nvme_log_from_output(&reply[..length]).is_err());
        }
        reply.extend([0xab; 32]);
        assert_eq!(nvme_log_from_output(&reply).unwrap(), expected);
    }

    #[test]
    fn temperature_descriptors_require_all_advertised_sensor_bytes() {
        for count in [0, 1, 2] {
            let reply = temperature_reply(36, count);
            let report = temperature_from_output(&reply).unwrap();
            assert_eq!(report.temperature_c, (count > 0).then_some(36));
            assert_eq!(report.temperature_warning_c, Some(70));
            assert_eq!(report.temperature_critical_c, Some(85));
        }
        let reply = temperature_reply(36, 1);
        let sensor_count = offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount);
        for mode in 0..4 {
            let mut bad = reply.clone();
            match mode {
                0 => bad[..4].copy_from_slice(&0u32.to_le_bytes()),
                1 => bad[4..8].copy_from_slice(&(reply.len() as u32 + 1).to_le_bytes()),
                2 => bad[sensor_count..sensor_count + 2].copy_from_slice(&2u16.to_le_bytes()),
                _ => {
                    bad.pop();
                }
            }
            assert_eq!(
                temperature_from_output(&bad).unwrap_err().kind,
                ReadIssueKind::InvalidData
            );
        }
    }

    #[test]
    fn partial_health_sources_keep_metrics_precedence_and_independent_diagnostics() {
        let complete = health_using(|source| {
            Ok(match source {
                Source::Nvme => nvme_reply(),
                Source::Temperature => temperature_reply(80, 1),
            })
        });
        assert!(complete.diagnostics.is_empty());
        assert_eq!(complete.value.temperature_c, Some(35));
        assert_eq!(complete.value.temperature_warning_c, Some(70));
        let mut malformed = nvme_reply();
        malformed[..4].fill(0);
        let partial = health_using(|source| match source {
            Source::Nvme => Ok(malformed.clone()),
            Source::Temperature => Ok(temperature_reply(36, 1)),
        });
        assert_eq!(partial.value.critical_warning, None);
        assert_eq!(partial.value.temperature_c, Some(36));
        assert_eq!(partial.diagnostics[0].kind, ReadIssueKind::InvalidData);
        for code in [
            ERROR_INVALID_FUNCTION,
            ERROR_NOT_SUPPORTED,
            ERROR_ACCESS_DENIED,
        ] {
            let partial = health_using(|source| match source {
                Source::Nvme => Err(ProbeError::native(windows::core::Error::from_hresult(
                    code.to_hresult(),
                ))),
                Source::Temperature => Ok(temperature_reply(36, 1)),
            });
            assert_eq!(partial.value.temperature_c, Some(36));
            assert_eq!(partial.diagnostics.len(), 1);
            assert_eq!(
                partial.diagnostics[0].kind,
                if code == ERROR_ACCESS_DENIED {
                    ReadIssueKind::Unavailable
                } else {
                    ReadIssueKind::Unsupported
                }
            );
        }
        let partial = health_using(|source| match source {
            Source::Nvme => Ok(nvme_reply()),
            Source::Temperature => Ok(vec![0; 24]),
        });
        assert_eq!(partial.value.temperature_c, Some(35));
        assert_eq!(partial.diagnostics[0].kind, ReadIssueKind::InvalidData);
        let failed = health_using(|_| Err(ProbeError::invalid("bad supplied reply")));
        assert!(failed.value.is_empty());
        assert_eq!(failed.diagnostics.len(), 2);
    }
}
