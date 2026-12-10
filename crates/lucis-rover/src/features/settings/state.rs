//! Settings search filtering and action data, independent of rendering.

pub(crate) enum UpdateAction {
    Check,
    Install,
    Restart,
    /// Make this version the one that starts (and restore its settings?), then restart.
    Switch(String, bool),
    ResolveRestore(bool),
    /// The newest app plus every component update.
    Everything,
}

// ---- search filter --------------------------------------------------------------------

/// While the Settings search box has text, every page is drawn in turn and only the rows that
/// match are shown, each group under its page and section name.
#[derive(Default)]
struct Filter {
    words: Vec<String>,
    page: String,
    section: String,
    heading_drawn: bool,
    matches: usize,
}

thread_local! {
    static FILTER: std::cell::RefCell<Filter> = Default::default();
}

pub(super) fn filter_begin(query: &str) {
    FILTER.set(Filter {
        words: query.split_whitespace().map(str::to_lowercase).collect(),
        ..Default::default()
    });
}

pub(super) fn filter_page(page: &str) {
    FILTER.with_borrow_mut(|f| {
        f.page = page.to_owned();
        f.section.clear();
        f.heading_drawn = false;
    });
}

/// Ends filtering and returns how many items matched.
pub(super) fn filter_end() -> usize {
    FILTER.with_borrow_mut(|f| {
        f.words.clear();
        std::mem::take(&mut f.matches)
    })
}

pub(super) fn filtering() -> bool {
    FILTER.with_borrow(|f| !f.words.is_empty())
}

fn matches(words: &[String], hay: &str) -> bool {
    let hay = hay.to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

pub(super) fn filter_section(title: &str) {
    FILTER.with_borrow_mut(|f| f.section = title.to_owned());
}

pub(super) fn matching_heading(text: &str) -> Option<Option<String>> {
    FILTER.with_borrow_mut(|f| {
        if f.words.is_empty() {
            return Some(None);
        }
        let hay = format!("{} {} {text}", f.page, f.section);
        if !matches(&f.words, &hay) {
            return None;
        }
        f.matches += 1;
        let h = if f.heading_drawn {
            None
        } else {
            f.heading_drawn = true;
            Some(f.page.clone())
        };
        Some(h.map(|p| {
            if f.section.is_empty() {
                p
            } else {
                format!("{p}  ›  {}", f.section)
            }
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_matches_across_page_section_and_row_context() {
        filter_begin("  FILES  size ");
        filter_page("Files and folders");
        filter_section("Display");
        assert_eq!(
            matching_heading("SIZE units"),
            Some(Some("Files and folders  ›  Display".into()))
        );
        assert_eq!(matching_heading("Hide extensions"), None);
        assert_eq!(matching_heading("Folder sizes"), Some(None));
        filter_page("Appearance");
        filter_section("Text and icons");
        assert_eq!(matching_heading("Font size"), None);
        assert_eq!(filter_end(), 2);
        assert!(!filtering());
        assert_eq!(matching_heading("Unfiltered row"), Some(None));
    }

    #[test]
    fn a_new_query_resets_heading_and_previous_hit_count() {
        filter_begin("font");
        filter_page("Appearance");
        filter_section("Text");
        assert!(matching_heading("Font size").unwrap().is_some());

        filter_begin("index");
        filter_page("Search");
        filter_section("File names");
        assert_eq!(
            matching_heading("Instant name index"),
            Some(Some("Search  ›  File names".into()))
        );
        assert_eq!(filter_end(), 1);
    }
}
