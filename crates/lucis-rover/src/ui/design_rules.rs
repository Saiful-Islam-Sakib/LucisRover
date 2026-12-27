//! Keeps hard-coded colours and font sizes from spreading outside `ui/`
//! (see `docs/DESIGN_SYSTEM.md`).

use std::{collections::BTreeMap, fs, path::Path};

/// Existing `(file, colours, font sizes)` outside `ui/`. Lower a number when you clean a file up;
/// raise one only for a colour that is data (a tag, a chart, a terminal cell), not styling.
const KNOWN: &[(&str, usize, usize)] = &[
    ("features/activity/view.rs", 0, 2),
    ("features/bookmarks/view.rs", 1, 1),
    ("features/checksum/view.rs", 0, 1),
    ("features/cloud/view.rs", 1, 0),
    ("features/compare/view.rs", 0, 8),
    ("features/diff/view.rs", 2, 7),
    ("features/disk_usage/sunburst.rs", 6, 0),
    ("features/disk_usage/treemap.rs", 5, 0),
    ("features/health/view.rs", 2, 0),
    ("features/jobs/view.rs", 2, 0),
    ("features/network/view.rs", 2, 1),
    ("features/preview/table/view.rs", 1, 0),
    ("features/search/view.rs", 0, 2),
    ("features/settings/pages/updates.rs", 0, 1),
    ("features/settings/view.rs", 2, 2),
    ("features/settings/widgets.rs", 1, 0),
    ("features/storage/view.rs", 12, 1),
    ("features/tags/view.rs", 1, 1),
    ("views/columns.rs", 0, 2),
    ("views/details.rs", 1, 3),
    ("views/filelist/details.rs", 0, 1),
    ("views/filelist/entry.rs", 1, 0),
    ("views/filelist/grid.rs", 0, 2),
    ("views/navtree.rs", 0, 1),
    ("views/pane_view.rs", 0, 2),
    ("views/terminal.rs", 4, 0),
    ("views/thispc.rs", 1, 1),
    ("views/topbar.rs", 0, 3),
];

/// Hard-coded `(colours, font sizes)` in non-test source text.
// shortcut: text matching misses sizes held in a variable, parse with `syn` if that gets abused
fn count(source: &str) -> (usize, usize) {
    let source = source.replace("\r\n", "\n");
    let code: String = source
        .split("#[cfg(test)]\nmod ")
        .next()
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| [line, "\n"])
        .collect();
    let after = |pattern: &str, hit: fn(&str) -> bool| {
        code.split(pattern)
            .skip(1)
            .filter(|rest| hit(rest.trim_start()))
            .count()
    };
    let digit = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
    let colours = after("Color32::", |rest| {
        rest.starts_with("from_")
            || (rest.starts_with(|c: char| c.is_ascii_uppercase())
                && !rest.starts_with("TRANSPARENT")
                && !rest.starts_with("PLACEHOLDER"))
    }) + after("hex(0x", |_| true);
    let fonts = [
        "FontId::proportional(",
        "FontId::monospace(",
        "FontId::new(",
        ".size(",
    ]
    .into_iter()
    .map(|pattern| after(pattern, digit))
    .sum::<usize>()
        + after("t.font", |rest| {
            rest.strip_prefix(['+', '-', '*', '/'])
                .is_some_and(|n| n.trim_start().starts_with(|c: char| c.is_ascii_digit()))
        });
    (colours, fonts)
}

fn scan(root: &Path, dir: &Path, found: &mut BTreeMap<String, (usize, usize)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let test_only = path.file_stem().is_some_and(|name| name == "tests");
        if test_only {
            continue;
        }
        if path.is_dir() {
            scan(root, &path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let counts = count(&fs::read_to_string(&path).unwrap());
            if counts != (0, 0) {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                found.insert(name.replace('\\', "/"), counts);
            }
        }
    }
}

#[test]
fn counts_literals_but_not_tokens_comments_or_tests() {
    assert_eq!(
        count("Color32::from_rgb(1, 2, 3); Color32::WHITE; hex(0x112233)"),
        (3, 0)
    );
    assert_eq!(
        count("FontId::new(\n    17.0, x); a.size(15.0); t.font - 2.5"),
        (0, 3)
    );
    assert_eq!(
        count("t.accent; Color32::TRANSPARENT; FontId::proportional(t.small()); g.size().x"),
        (0, 0)
    );
    assert_eq!(
        count("// Color32::RED\n#[cfg(test)]\r\nmod tests { Color32::RED }"),
        (0, 0)
    );
}

#[test]
fn views_use_theme_colours_and_font_sizes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeMap::new();
    for dir in ["app", "features", "views"] {
        scan(&root, &root.join(dir), &mut found);
    }
    let known: BTreeMap<_, _> = KNOWN
        .iter()
        .map(|&(file, colours, fonts)| (file.to_owned(), (colours, fonts)))
        .collect();
    let mut changed = String::new();
    for file in found
        .keys()
        .chain(known.keys().filter(|f| !found.contains_key(*f)))
    {
        let now = found.get(file).copied().unwrap_or_default();
        let was = known.get(file).copied().unwrap_or_default();
        if now != was {
            changed += &format!("    (\"{file}\", {}, {}), // was {was:?}\n", now.0, now.1);
        }
    }
    assert!(
        changed.is_empty(),
        "Hard-coded (colours, font sizes) changed. If a number went up, use the theme instead \
         (docs/DESIGN_SYSTEM.md). If it went down, update KNOWN in ui/design_rules.rs:\n{changed}"
    );
}
