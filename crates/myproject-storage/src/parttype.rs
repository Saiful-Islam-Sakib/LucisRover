//! Human names for GPT partition type GUIDs and MBR partition ids.

use serde::{Deserialize, Serialize};

/// A partition's type as recorded in the partition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartType {
    /// GPT type GUID, in the numeric form `0xAAAAAAAA_BBBB_CCCC_DDDD_EEEEEEEEEEEE`
    /// (same layout as `windows::core::GUID::to_u128`).
    Gpt(u128),
    Mbr(u8),
}

pub const GPT_EFI_SYSTEM: u128 = 0xC12A7328_F81F_11D2_BA4B_00A0C93EC93B;
pub const GPT_MS_RESERVED: u128 = 0xE3C9E316_0B5C_4DB8_817D_F92DF00215AE;
pub const GPT_BASIC_DATA: u128 = 0xEBD0A0A2_B9E5_4433_87C0_68B6B72699C7;
pub const GPT_WIN_RECOVERY: u128 = 0xDE94BBA4_06D1_4D40_A16A_BFD50179D6AC;
pub const GPT_LINUX_FS: u128 = 0x0FC63DAF_8483_4772_8E79_3D69D8477DE4;
pub const GPT_LINUX_SWAP: u128 = 0x0657FD6D_A4AB_43C4_84E5_0933C84B4F4F;
pub const GPT_LINUX_LVM: u128 = 0xE6D6D379_F507_44C2_A23C_238F2A3DF928;
pub const GPT_LINUX_RAID: u128 = 0xA19D880F_05FC_4D3B_A006_743F0F84911E;
pub const GPT_LINUX_LUKS: u128 = 0xCA7D7CCB_63ED_4C53_861C_1742536059CC;
pub const GPT_LINUX_HOME: u128 = 0x933AC7E1_2EB4_4F13_B844_0E14E2AEF915;
pub const GPT_LINUX_ROOT_X64: u128 = 0x4F68BCE3_E8CD_4DB1_96E7_FBCAF984B709;
pub const GPT_LINUX_ROOT_ARM64: u128 = 0xB921B045_1DF0_41C3_AF44_4C6F280D3FAE;
pub const GPT_LINUX_BOOT: u128 = 0xBC13C2FF_59E6_4262_A352_B275FD6F7172;
pub const GPT_LINUX_SRV: u128 = 0x3B8F8425_20E0_4F3B_907F_1A25A76F98E8;
pub const GPT_LINUX_VAR: u128 = 0x4D21B016_B534_45C2_A9FB_5C16E091FD2D;

const GPT_NAMES: &[(u128, &str)] = &[
    (GPT_EFI_SYSTEM, "EFI system"),
    (GPT_MS_RESERVED, "Microsoft reserved"),
    (GPT_BASIC_DATA, "Basic data"),
    (GPT_WIN_RECOVERY, "Windows recovery"),
    (0x5808C8AA_7E8F_42E0_85D2_E1E90434CFB3, "LDM metadata"),
    (0xAF9B60A0_1431_4F62_BC68_3311714A69AD, "LDM data"),
    (0xE75CAF8F_F680_4CEE_AFA3_B001E56EFC2D, "Storage Spaces"),
    (GPT_LINUX_FS, "Linux filesystem"),
    (GPT_LINUX_SWAP, "Linux swap"),
    (GPT_LINUX_LVM, "Linux LVM"),
    (GPT_LINUX_RAID, "Linux RAID"),
    (GPT_LINUX_LUKS, "Linux LUKS"),
    (GPT_LINUX_HOME, "Linux /home"),
    (GPT_LINUX_ROOT_X64, "Linux root (x86-64)"),
    (GPT_LINUX_ROOT_ARM64, "Linux root (ARM64)"),
    (GPT_LINUX_BOOT, "Linux /boot"),
    (GPT_LINUX_SRV, "Linux /srv"),
    (GPT_LINUX_VAR, "Linux /var"),
    (0x21686148_6449_6E6F_744E_656564454649, "BIOS boot"),
    (0x7C3457EF_0000_11AA_AA11_00306543ECAC, "Apple APFS"),
    (0x48465300_0000_11AA_AA11_00306543ECAC, "Apple HFS+"),
    (0x516E7CB6_6ECF_11D6_8FF8_00022D09712B, "FreeBSD UFS"),
];

const LINUX_GPT: &[u128] = &[
    GPT_LINUX_FS,
    GPT_LINUX_SWAP,
    GPT_LINUX_LVM,
    GPT_LINUX_RAID,
    GPT_LINUX_LUKS,
    GPT_LINUX_HOME,
    GPT_LINUX_ROOT_X64,
    GPT_LINUX_ROOT_ARM64,
    GPT_LINUX_BOOT,
    GPT_LINUX_SRV,
    GPT_LINUX_VAR,
];

impl PartType {
    pub fn name(&self) -> String {
        match *self {
            PartType::Gpt(g) => GPT_NAMES
                .iter()
                .find(|(id, _)| *id == g)
                .map_or_else(|| format_guid(g), |(_, n)| n.to_string()),
            PartType::Mbr(id) => match id {
                0x00 => "Empty".into(),
                0x01 => "FAT12".into(),
                0x04 | 0x06 | 0x0E => "FAT16".into(),
                0x05 | 0x0F | 0x85 => "Extended".into(),
                0x07 => "NTFS / exFAT".into(),
                0x0B | 0x0C => "FAT32".into(),
                0x11 | 0x14 | 0x16 | 0x1B | 0x1C | 0x1E => "Hidden FAT".into(),
                0x17 => "Hidden NTFS".into(),
                0x27 => "Windows recovery".into(),
                0x42 => "Windows dynamic".into(),
                0x82 => "Linux swap".into(),
                0x83 => "Linux".into(),
                0x8E => "Linux LVM".into(),
                0xA5 => "FreeBSD".into(),
                0xAF => "Apple HFS".into(),
                0xEE => "GPT protective".into(),
                0xEF => "EFI system".into(),
                0xFD => "Linux RAID".into(),
                id => format!("Type 0x{id:02X}"),
            },
        }
    }

    /// Partitions Linux created for itself; Windows won't give these a drive letter.
    pub fn is_linux(&self) -> bool {
        match *self {
            PartType::Gpt(g) => LINUX_GPT.contains(&g),
            PartType::Mbr(id) => matches!(id, 0x82 | 0x83 | 0x8E | 0xFD),
        }
    }

    pub fn is_efi_system(&self) -> bool {
        *self == PartType::Gpt(GPT_EFI_SYSTEM) || *self == PartType::Mbr(0xEF)
    }

    /// Partitions the user normally shouldn't touch (boot/reserved/recovery).
    pub fn is_system(&self) -> bool {
        matches!(
            *self,
            PartType::Gpt(GPT_EFI_SYSTEM | GPT_MS_RESERVED | GPT_WIN_RECOVERY)
                | PartType::Mbr(0x27 | 0xEF)
        )
    }

    pub fn is_extended(&self) -> bool {
        matches!(*self, PartType::Mbr(0x05 | 0x0F | 0x85))
    }
}

/// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` without braces, upper case.
pub fn format_guid(g: u128) -> String {
    format!(
        "{:08X}-{:04X}-{:04X}-{:04X}-{:012X}",
        (g >> 96) as u32,
        (g >> 80) as u16,
        (g >> 64) as u16,
        (g >> 48) as u16,
        g & 0xFFFF_FFFF_FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_roles() {
        assert_eq!(PartType::Gpt(GPT_LINUX_FS).name(), "Linux filesystem");
        assert!(PartType::Gpt(GPT_LINUX_HOME).is_linux());
        assert!(!PartType::Gpt(GPT_BASIC_DATA).is_linux());
        assert!(PartType::Gpt(GPT_MS_RESERVED).is_system());
        assert!(PartType::Mbr(0x83).is_linux());
        assert!(PartType::Mbr(0x0F).is_extended());
        assert_eq!(PartType::Mbr(0x99).name(), "Type 0x99");
        assert_eq!(
            PartType::Gpt(0x01234567_89AB_CDEF_0011_223344556677).name(),
            "01234567-89AB-CDEF-0011-223344556677"
        );
    }
}
