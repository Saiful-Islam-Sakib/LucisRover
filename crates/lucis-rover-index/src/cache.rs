//! Saves and loads the index so it's searchable the moment the app starts.

use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};

use crate::store::{Index, NONE, Rec};

const MAGIC: &[u8; 4] = b"MPIX";
const VERSION: u32 = 1;

pub fn save(index: &Index, path: &Path) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&(index.roots.len() as u32).to_le_bytes())?;
        for r in &index.roots {
            w.write_all(&r.to_le_bytes())?;
        }
        w.write_all(&(index.names.len() as u64).to_le_bytes())?;
        w.write_all(index.names.as_bytes())?;
        w.write_all(&(index.recs.len() as u64).to_le_bytes())?;
        for r in &index.recs {
            w.write_all(&r.to_bytes())?;
        }
        w.flush()?;
    }
    std::fs::rename(tmp, path)
}

pub fn load(path: &Path) -> io::Result<Index> {
    let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a Lucis Rover index");
    let mut magic = [0; 4];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC || read_u32(&mut r)? != VERSION {
        return Err(bad());
    }
    let roots = (0..read_u32(&mut r)?)
        .map(|_| read_u32(&mut r))
        .collect::<io::Result<Vec<u32>>>()?;
    let names_len = read_u64(&mut r)? as usize;
    let mut names = vec![0; names_len];
    r.read_exact(&mut names)?;
    let names = String::from_utf8(names).map_err(|_| bad())?;
    let n = read_u64(&mut r)? as usize;
    let mut recs = Vec::with_capacity(n);
    let mut buf = [0; Rec::BYTES];
    for _ in 0..n {
        r.read_exact(&mut buf)?;
        let rec = Rec::from_bytes(&buf);
        let end = rec.name_end();
        if end > names.len()
            || !names.is_char_boundary(end)
            || rec.parent != NONE && rec.parent as usize >= n
        {
            return Err(bad());
        }
        recs.push(rec);
    }
    if roots.iter().any(|&x| x as usize >= n) {
        return Err(bad());
    }
    Ok(Index::from_parts(recs, names, roots))
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{F_DIR, FsEntry};

    #[test]
    fn round_trips() {
        let mut ix = Index::new();
        let c = ix.add_root("C:");
        let d = ix.add(
            c,
            &FsEntry {
                name: "Dokumente – ü".into(),
                flags: F_DIR,
                size: 0,
                mtime: 5,
                ctime: 6,
            },
        );
        let path = std::env::temp_dir().join(format!("mpix-cache-{}.bin", std::process::id()));
        save(&ix, &path).unwrap();
        let back = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(back.path(d), r"C:\Dokumente – ü");
        assert_eq!(back.lookup(r"c:\dokumente – ü"), Some(d));
        assert_eq!(back.rec(d).ctime, 6);
    }
}
