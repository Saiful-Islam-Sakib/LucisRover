//! Checksums: CRC32, MD5, SHA-1, SHA-256, SHA-512 and BLAKE3 of a file in one read, plus
//! reading and writing checksum lists (`sha256sum`/`b3sum` style, BSD style and SFV).

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lucis_rover_ops::osfs;
use sha2::Digest;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Algo {
    Crc32,
    Md5,
    Sha1,
    Sha256,
    Sha512,
    Blake3,
}

impl Algo {
    pub(crate) const ALL: [Algo; 6] = [
        Algo::Crc32,
        Algo::Md5,
        Algo::Sha1,
        Algo::Sha256,
        Algo::Sha512,
        Algo::Blake3,
    ];

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Algo::Crc32 => "CRC32",
            Algo::Md5 => "MD5",
            Algo::Sha1 => "SHA-1",
            Algo::Sha256 => "SHA-256",
            Algo::Sha512 => "SHA-512",
            Algo::Blake3 => "BLAKE3",
        }
    }

    /// Extension of a checksum list written with this algorithm.
    pub(crate) fn ext(self) -> &'static str {
        match self {
            Algo::Crc32 => "sfv",
            Algo::Md5 => "md5",
            Algo::Sha1 => "sha1",
            Algo::Sha256 => "sha256",
            Algo::Sha512 => "sha512",
            Algo::Blake3 => "b3",
        }
    }

    fn hex_len(self) -> usize {
        match self {
            Algo::Crc32 => 8,
            Algo::Md5 => 32,
            Algo::Sha1 => 40,
            Algo::Sha256 | Algo::Blake3 => 64,
            Algo::Sha512 => 128,
        }
    }

    /// Algorithms whose digest has this many hex digits (SHA-256 before BLAKE3).
    pub(crate) fn by_len(len: usize) -> Vec<Algo> {
        Algo::ALL
            .into_iter()
            .filter(|a| a.hex_len() == len)
            .collect()
    }

    fn from_label(s: &str) -> Option<Algo> {
        let s = s.to_ascii_lowercase().replace(['-', '_'], "");
        Some(match s.as_str() {
            "crc32" | "crc" | "sfv" => Algo::Crc32,
            "md5" => Algo::Md5,
            "sha1" => Algo::Sha1,
            "sha256" => Algo::Sha256,
            "sha512" => Algo::Sha512,
            "blake3" | "b3" => Algo::Blake3,
            _ => return None,
        })
    }
}

enum State {
    Crc32(crc32fast::Hasher),
    Md5(md5::Md5),
    Sha1(sha1::Sha1),
    Sha256(sha2::Sha256),
    Sha512(sha2::Sha512),
    Blake3(Box<blake3::Hasher>),
}

impl State {
    fn new(a: Algo) -> State {
        match a {
            Algo::Crc32 => State::Crc32(crc32fast::Hasher::new()),
            Algo::Md5 => State::Md5(md5::Md5::new()),
            Algo::Sha1 => State::Sha1(sha1::Sha1::new()),
            Algo::Sha256 => State::Sha256(sha2::Sha256::new()),
            Algo::Sha512 => State::Sha512(sha2::Sha512::new()),
            Algo::Blake3 => State::Blake3(Box::new(blake3::Hasher::new())),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            State::Crc32(h) => h.update(data),
            State::Md5(h) => h.update(data),
            State::Sha1(h) => h.update(data),
            State::Sha256(h) => h.update(data),
            State::Sha512(h) => h.update(data),
            State::Blake3(h) => {
                h.update(data);
            }
        }
    }

    fn finish(self) -> String {
        match self {
            State::Crc32(h) => format!("{:08x}", h.finalize()),
            State::Md5(h) => hex(&h.finalize()),
            State::Sha1(h) => hex(&h.finalize()),
            State::Sha256(h) => hex(&h.finalize()),
            State::Sha512(h) => hex(&h.finalize()),
            State::Blake3(h) => h.finalize().to_hex().to_string(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase hex digests of `path` for each of `algos`, reading the file once. Bytes read are
/// added to `done`; setting `cancel` stops with `ErrorKind::Interrupted`.
pub(crate) fn hash_file(
    path: &Path,
    algos: &[Algo],
    done: &AtomicU64,
    cancel: &AtomicBool,
) -> io::Result<Vec<String>> {
    let mut file = osfs::open(path)?;
    let mut states: Vec<State> = algos.iter().map(|&a| State::new(a)).collect();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for s in &mut states {
            s.update(&buf[..n]);
        }
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(states.into_iter().map(State::finish).collect())
}

/// A pasted or listed digest reduced to bare lowercase hex, or `None` if it isn't hex.
pub(crate) fn normalize(s: &str) -> Option<String> {
    let s: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .collect();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(&s);
    (!s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// Whether the file looks like a checksum list (`*.sha256`, `SHA256SUMS`, `*.sfv`, …).
pub(crate) fn is_list(path: &Path) -> bool {
    list_algo(path).is_some()
}

/// The algorithm implied by a checksum list's name.
fn list_algo(path: &Path) -> Option<Algo> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if let Some(stem) = name.strip_suffix("sums") {
        return Algo::from_label(stem.trim_end_matches(['.', '-', '_']));
    }
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    Algo::from_label(ext.strip_suffix("sum").unwrap_or(&ext))
}

#[derive(Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) algo: Algo,
    pub(crate) hex: String,
}

/// Entries of a checksum list. `hint` is the algorithm implied by the list's file name; without
/// one it is guessed from the digest length.
pub(crate) fn parse_list(text: &str, hint: Option<Algo>) -> Vec<Listed> {
    let guess = |hex: &str| hint.or_else(|| Algo::by_len(hex.len()).first().copied());
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        // BSD: "SHA256 (name) = hex"
        if let Some((head, hex)) = line.rsplit_once(") = ")
            && let Some((label, name)) = head.split_once(" (")
            && let (Some(algo), Some(hex)) = (Algo::from_label(label.trim()), normalize(hex))
        {
            out.push(Listed {
                name: name.to_owned(),
                algo,
                hex,
            });
            continue;
        }
        // GNU: "hex  name" or "hex *name"
        if let Some((hex, name)) = line.split_once(char::is_whitespace)
            && let Some(hex) = normalize(hex)
            && hint != Some(Algo::Crc32)
            && let Some(algo) = guess(&hex)
        {
            let name = name.trim_start();
            let name = name.strip_prefix('*').unwrap_or(name);
            out.push(Listed {
                name: name.to_owned(),
                algo,
                hex,
            });
            continue;
        }
        // SFV: "name crc32"
        if let Some((name, hex)) = line.rsplit_once(char::is_whitespace)
            && let Some(hex) = normalize(hex).filter(|h| h.len() == 8)
        {
            out.push(Listed {
                name: name.trim_end().to_owned(),
                algo: Algo::Crc32,
                hex,
            });
        }
    }
    out
}

/// Reads a checksum list and resolves its names against the list's folder.
pub(crate) fn read_list(path: &Path) -> io::Result<Vec<(PathBuf, Algo, String)>> {
    let bytes = osfs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let base = path.parent().unwrap_or(Path::new(""));
    Ok(parse_list(&text, list_algo(path))
        .into_iter()
        .map(|l| {
            let rel = l.name.replace('/', "\\");
            (base.join(rel), l.algo, l.hex)
        })
        .collect())
}

/// Text of a checksum list for `(path, hex)` pairs, names relative to `base`.
pub(crate) fn list_text(algo: Algo, base: &Path, items: &[(&Path, &str)]) -> String {
    let mut out = String::new();
    for (path, hex) in items {
        let name = path.strip_prefix(base).unwrap_or(path).to_string_lossy();
        let name = name.replace('\\', "/");
        if algo == Algo::Crc32 {
            out.push_str(&format!("{name} {hex}\n"));
        } else {
            out.push_str(&format!("{hex} *{name}\n"));
        }
    }
    out
}

/// Deepest folder containing every path.
pub(crate) fn common_folder(paths: &[&Path]) -> Option<PathBuf> {
    let mut base = paths.first()?.parent()?.to_path_buf();
    for p in &paths[1..] {
        while !p.starts_with(&base) {
            base = base.parent()?.to_path_buf();
        }
    }
    Some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digests(data: &[u8]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("lr_sum_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("x.bin");
        std::fs::write(&f, data).unwrap();
        let done = AtomicU64::new(0);
        let r = hash_file(&f, &Algo::ALL, &done, &AtomicBool::new(false)).unwrap();
        assert_eq!(done.load(Ordering::Relaxed), data.len() as u64);
        std::fs::remove_dir_all(&dir).unwrap();
        r
    }

    #[test]
    fn known_digests() {
        let d = digests(b"abc");
        assert_eq!(d[0], "352441c2");
        assert_eq!(d[1], "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(d[2], "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            d[3],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(d[4].starts_with("ddaf35a193617aba"));
        assert_eq!(
            d[5],
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
    }

    #[test]
    fn normalizes_pasted_digests() {
        assert_eq!(normalize(" 0xAB:cd ef\n").as_deref(), Some("abcdef"));
        assert_eq!(normalize("not hex"), None);
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn parses_list_styles() {
        let h = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let text = format!(
            "# comment\n{h}  a.txt\n{h} *sub/b c.txt\nMD5 (d.iso) = 900150983CD24FB0D6963F7D28E17F72\n"
        );
        let l = parse_list(&text, None);
        assert_eq!(l.len(), 3);
        assert_eq!((l[0].name.as_str(), l[0].algo), ("a.txt", Algo::Sha256));
        assert_eq!(l[1].name, "sub/b c.txt");
        assert_eq!((l[2].name.as_str(), l[2].algo), ("d.iso", Algo::Md5));
        assert_eq!(l[2].hex, "900150983cd24fb0d6963f7d28e17f72");
        // The file name decides between same-length algorithms.
        assert_eq!(
            parse_list(&format!("{h}  a"), Some(Algo::Blake3))[0].algo,
            Algo::Blake3
        );
        let sfv = parse_list("; made by x\nmy file.bin 352441C2\n", Some(Algo::Crc32));
        assert_eq!(sfv[0].name, "my file.bin");
        assert_eq!(sfv[0].algo, Algo::Crc32);
    }

    #[test]
    fn recognizes_list_names() {
        for (n, a) in [
            ("x.sha256", Some(Algo::Sha256)),
            ("SHA256SUMS", Some(Algo::Sha256)),
            ("b.md5sum", Some(Algo::Md5)),
            ("c.b3", Some(Algo::Blake3)),
            ("d.sfv", Some(Algo::Crc32)),
            ("e.txt", None),
        ] {
            assert_eq!(list_algo(Path::new(n)), a, "{n}");
        }
    }

    #[test]
    fn writes_relative_lists() {
        let base = Path::new(r"C:\r");
        let a = PathBuf::from(r"C:\r\a.txt");
        let b = PathBuf::from(r"C:\r\s\b.txt");
        assert_eq!(common_folder(&[&a, &b]).unwrap(), base);
        let t = list_text(Algo::Sha256, base, &[(&a, "11"), (&b, "22")]);
        assert_eq!(t, "11 *a.txt\n22 *s/b.txt\n");
        let back = parse_list(&t, Some(Algo::Sha256));
        assert_eq!(back[1].name, "s/b.txt");
    }
}
