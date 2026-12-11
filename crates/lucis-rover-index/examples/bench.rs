//! Indexes the given folders (default: all fixed drives) and times a few searches.
//! `cargo run --release -p lucis-rover-index --example bench -- C:\ "*.dll" "ext:pdf dm:lastyear"`

use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicUsize},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use lucis_rover_index::{
    query::Query,
    store::{SortBy, Visibility},
    walk,
};

struct CacheDirectory(PathBuf);

impl CacheDirectory {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("lucis-index-bench-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).expect("Could not exclusively create the benchmark cache directory");
        Self(path)
    }
}

impl Drop for CacheDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(self.0.join("index.bin"))
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("Benchmark cache cleanup failed: {error}");
        }
        if let Err(error) = fs::remove_dir(&self.0) {
            eprintln!("Benchmark cache directory cleanup failed: {error}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (roots, queries): (Vec<_>, Vec<_>) = args.iter().partition(|a| a.ends_with('\\'));
    let roots: Vec<PathBuf> = if roots.is_empty() {
        walk::fixed_drives()
            .into_iter()
            .map(|d| PathBuf::from(format!("{d}:\\")))
            .collect()
    } else {
        roots.into_iter().map(PathBuf::from).collect()
    };
    let t = Instant::now();
    let built = walk::build(&roots, &AtomicUsize::new(0), &AtomicBool::new(false))
        .unwrap()
        .expect("Benchmark traversal was cancelled");
    if let Some(note) = built.issues.note() {
        eprintln!("{note}");
    }
    let ix = built.index;
    println!("indexed {} items in {:.1?}", ix.live(), t.elapsed());
    let temporary = CacheDirectory::new();
    let cache = temporary.0.join("index.bin");
    let t = Instant::now();
    lucis_rover_index::cache::save(&ix, &cache).unwrap();
    let size = std::fs::metadata(&cache).map(|m| m.len()).unwrap_or(0);
    println!(
        "saved cache ({} MB) in {:.1?}",
        size / 1_000_000,
        t.elapsed()
    );
    let t = Instant::now();
    let back = lucis_rover_index::cache::load(&cache).unwrap();
    println!(
        "loaded cache ({} items) in {:.1?}",
        back.live(),
        t.elapsed()
    );
    let vis = Visibility {
        hidden: true,
        protected: true,
    };
    for q in queries {
        let query = Query::parse(q).unwrap();
        let t = Instant::now();
        let mut ids = ix
            .search(&query, None, vis, &AtomicBool::new(false))
            .unwrap();
        let found = t.elapsed();
        ix.sort(&mut ids, SortBy::Name, true);
        println!(
            "{q:?}: {} results, search {:.1?}, +sort {:.1?}",
            ids.len(),
            found,
            t.elapsed()
        );
    }
}
