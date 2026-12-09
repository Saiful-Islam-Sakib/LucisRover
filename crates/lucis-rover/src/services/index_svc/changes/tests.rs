use super::*;
fn batch(path: &str) -> PendingPaths {
    let mut paths = PendingPaths::default();
    assert!(paths.insert(PathBuf::from(path)));
    paths
}

fn collected(changes: ChangedPaths) -> HashSet<PathBuf> {
    match changes {
        ChangedPaths::Paths(paths) => paths,
        ChangedPaths::All => panic!("Expected exact changed paths"),
    }
}

#[test]
fn cursors_keep_exact_paths_and_detect_gaps_or_replaced_snapshots() {
    let mut history = History::default();
    history.record((1, 1), batch(r"C:\owned\first.txt"));
    history.record((1, 2), batch(r"C:\other\second.txt"));
    assert_eq!(
        collected(history.since(Some((1, 1)), (1, 2))),
        HashSet::from([PathBuf::from(r"C:\other\second.txt")])
    );
    assert!(collected(history.since(Some((1, 2)), (1, 2))).is_empty());
    assert!(matches!(
        history.since(Some((1, 0)), (1, 3)),
        ChangedPaths::All
    ));
    assert!(matches!(
        history.since(Some((1, 2)), (2, 2)),
        ChangedPaths::All
    ));
    assert!(matches!(
        history.since(Some((1, 3)), (1, 2)),
        ChangedPaths::All
    ));
    history.record((2, 3), batch(r"C:\owned\third.txt"));
    assert_eq!(collected(history.since(None, (2, 3))).len(), 3);
}

#[test]
fn bounded_retention_requires_rechecking_only_consumers_that_missed_history() {
    let mut history = History::default();
    for sequence in 1..=MAX_BATCHES as u64 + 2 {
        history.record((1, sequence), batch(r"C:\owned\repeated.txt"));
    }
    let current = (1, MAX_BATCHES as u64 + 2);
    assert_eq!(history.batches.len(), MAX_BATCHES);
    assert!(matches!(
        history.since(Some((1, 0)), current),
        ChangedPaths::All
    ));
    assert!(matches!(history.since(None, current), ChangedPaths::All));
    assert_eq!(
        collected(history.since(Some((1, current.1 - 1)), current)),
        HashSet::from([PathBuf::from(r"C:\owned\repeated.txt")])
    );
}

#[test]
fn path_count_bytes_and_unknown_events_have_explicit_full_invalidation() {
    for bytes in [false, true] {
        let mut paths = PendingPaths::default();
        if bytes {
            assert!(!paths.insert(PathBuf::from("a".repeat(MAX_BYTES + 1))));
        } else {
            for index in 0..super::super::MAX_DIRTY {
                assert!(paths.insert(PathBuf::from(format!(r"C:\owned\{index}"))));
            }
            assert!(!paths.insert(PathBuf::from(r"C:\owned\overflow")));
        }
        assert!(paths.paths.is_empty() && paths.all && paths.bytes == 0);
        let mut history = History::default();
        history.record((1, 1), paths);
        assert!(matches!(
            history.since(Some((1, 0)), (1, 1)),
            ChangedPaths::All
        ));
    }
}
