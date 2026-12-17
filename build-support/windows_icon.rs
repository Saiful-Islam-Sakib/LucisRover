//! Embeds `assets/brand/lucis-rover.ico` as the executable's icon (resource group 1, which Explorer,
//! shortcuts, the taskbar and the UAC prompt use). Shared by the build scripts of every shipped
//! executable through `#[path]`.
//!
//! The icon is written as a compiled resource file (`.res`) and converted to an object with binutils'
//! `windres`, which this toolchain already requires (see docs/BUILDING.md). Feeding `windres` a
//! `.res` instead of an `.rc` script avoids its C preprocessor, which binutils alone doesn't provide.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const GROUP_ID: u16 = 1;

pub fn embed() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico = manifest.join("../../assets/brand/lucis-rover.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=The application icon is only embedded for the GNU toolchain.");
        return;
    }
    let bytes = fs::read(&ico).unwrap_or_else(|e| panic!("read {}: {e}", ico.display()));
    let res = icon_resources(&bytes).unwrap_or_else(|e| panic!("{}: {e}", ico.display()));

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let res_path = out.join("lucis-rover-icon.res");
    let obj_path = out.join("lucis-rover-icon.o");
    fs::write(&res_path, res).expect("write the icon resource file");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let mut cmd = Command::new(&windres);
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        cmd.arg("--target=pe-x86-64");
    }
    let status = cmd
        .args(["--input-format=res", "--output-format=coff"])
        .arg(input_arg(&res_path))
        .arg(output_arg(&obj_path))
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "run {}: {e}. Install MinGW binutils as described in docs/BUILDING.md, or set WINDRES.",
                Path::new(&windres).display()
            )
        });
    assert!(
        status.success(),
        "windres failed to compile the icon resource"
    );
    println!("cargo:rustc-link-arg-bins={}", obj_path.display());
}

fn input_arg(path: &Path) -> String {
    format!("--input={}", path.display())
}

fn output_arg(path: &Path) -> String {
    format!("--output={}", path.display())
}

/// Converts an `.ico` file into a `.res` file holding one `RT_ICON` per image and the
/// `RT_GROUP_ICON` directory that points at them.
fn icon_resources(ico: &[u8]) -> Result<Vec<u8>, String> {
    let u16_at = |at: usize| -> Result<u16, String> {
        ico.get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated icon".to_owned())
    };
    let u32_at = |at: usize| -> Result<u32, String> {
        ico.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "truncated icon".to_owned())
    };
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return Err("not an icon file".into());
    }
    let count = u16_at(4)?;
    if count == 0 {
        return Err("icon has no images".into());
    }

    let mut res = Vec::new();
    // A .res file starts with an empty entry.
    push_resource(&mut res, 0, 0, 0, &[]);
    let mut group = Vec::with_capacity(6 + 14 * usize::from(count));
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&count.to_le_bytes());
    for i in 0..count {
        let entry = 6 + 16 * usize::from(i);
        let head = ico
            .get(entry..entry + 8)
            .ok_or_else(|| "truncated icon directory".to_owned())?;
        let size = u32_at(entry + 8)? as usize;
        let offset = u32_at(entry + 12)? as usize;
        let image = offset
            .checked_add(size)
            .and_then(|end| ico.get(offset..end))
            .ok_or_else(|| format!("image {i} lies outside the file"))?;
        let id = i + 1;
        push_resource(&mut res, RT_ICON, id, 0x1010, image);
        group.extend_from_slice(head);
        group.extend_from_slice(&(size as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    push_resource(&mut res, RT_GROUP_ICON, GROUP_ID, 0x1030, &group);
    Ok(res)
}

fn push_resource(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    for ordinal in [kind, name] {
        res.extend_from_slice(&0xFFFFu16.to_le_bytes());
        res.extend_from_slice(&ordinal.to_le_bytes());
    }
    res.extend_from_slice(&0u32.to_le_bytes()); // data version
    res.extend_from_slice(&flags.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes()); // language neutral
    res.extend_from_slice(&0u32.to_le_bytes()); // version
    res.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
