//! What Activity remembers between frames.

/// How many ended rows Activity keeps.
const KEEP: usize = 8;

#[derive(Default)]
pub(crate) struct Activity {
    /// The Activity window is open.
    pub(crate) open: bool,
    /// Where the toolbar button is, to place the panel under it.
    pub(crate) anchor: Option<eframe::egui::Rect>,
    /// "Close when done" was chosen: close as soon as no work is running.
    pub(crate) close_when_done: bool,
    /// Work that ended, newest first, until cleared.
    pub(crate) ended: Vec<Ended>,
    last: Vec<&'static str>,
}

/// One ended row: what it was, and how it went.
#[derive(Debug, PartialEq)]
pub(crate) struct Ended {
    pub(crate) text: String,
    pub(crate) severity: crate::ui::widgets::Severity,
}

impl Activity {
    /// Notes work that was running last frame and isn't now.
    pub(crate) fn track(&mut self, running: &[&'static str]) {
        let stopped: Vec<&'static str> = self
            .last
            .iter()
            .copied()
            .filter(|label| !running.contains(label))
            .collect();
        for label in stopped {
            self.push(
                format!("{label}: ended"),
                crate::ui::widgets::Severity::Info,
            );
        }
        self.last.clear();
        self.last.extend_from_slice(running);
    }

    /// Adds an ended row, replacing an older row with the same text.
    pub(crate) fn push(&mut self, text: String, severity: crate::ui::widgets::Severity) {
        self.ended.retain(|e| e.text != text);
        self.ended.insert(0, Ended { text, severity });
        self.ended.truncate(KEEP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_stops_is_listed_once_newest_first_and_bounded() {
        let mut a = Activity::default();
        a.track(&["Scanning disk usage", "Indexing names for search"]);
        assert!(a.ended.is_empty());
        a.track(&["Indexing names for search"]);
        let texts = |a: &Activity| a.ended.iter().map(|e| e.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&a), ["Scanning disk usage: ended"]);
        a.track(&[]);
        a.track(&["Scanning disk usage"]);
        a.track(&[]);
        assert_eq!(
            texts(&a),
            [
                "Scanning disk usage: ended",
                "Indexing names for search: ended"
            ]
        );
        let labels: Vec<&'static str> = (0..20)
            .map(|i| &*Box::leak(format!("work {i}").into_boxed_str()))
            .collect();
        a.track(&labels);
        a.track(&[]);
        assert_eq!(a.ended.len(), KEEP);
    }
}
