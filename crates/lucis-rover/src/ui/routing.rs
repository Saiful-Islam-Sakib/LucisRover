//! Which file-manager window shows shared dialogs, Settings and notices (renderer-free).

use eframe::egui::ViewportId;

/// A file-manager window: the main one (eframe's root viewport) or an extra one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Window {
    #[default]
    Main,
    Extra(ViewportId),
}

impl From<Option<ViewportId>> for Window {
    fn from(id: Option<ViewportId>) -> Self {
        id.map_or(Self::Main, Self::Extra)
    }
}

/// Dialogs and Settings show in the window whose action opened them, background work's dialogs
/// and notices in the window that started it, and anything without a window in the window used
/// last.
#[derive(Debug, Default)]
pub(crate) struct Routing {
    last_used: Window,
    /// The window whose frame is running, if any.
    drawing: Option<Window>,
    /// Where the open dialogs show, until all of them close.
    dialogs: Option<Window>,
    /// The window whose background work is being handled now (a job's results), if any.
    working_for: Option<Window>,
}

impl Routing {
    pub(crate) fn used(&mut self, window: Window) {
        self.last_used = window;
    }

    pub(crate) fn last_used(&self) -> Window {
        self.last_used
    }

    /// `window`'s frame starts (`Some`) or ends (`None`).
    pub(crate) fn drawing(&mut self, window: Option<Window>) {
        self.drawing = window;
    }

    /// Background work started in `window` is being handled (`None`: done, or no window).
    pub(crate) fn working_for(&mut self, window: Option<Window>) {
        self.working_for = window;
    }

    /// The window an action or work happening now belongs to: the one drawing, else the one
    /// whose work is being handled, else none.
    pub(crate) fn origin(&self) -> Option<Window> {
        self.drawing.or(self.working_for)
    }

    /// The window that shows something started in `origin`.
    pub(crate) fn target(&self, origin: Option<Window>) -> Window {
        origin.unwrap_or(self.last_used)
    }

    /// Notes whether any dialog is open. One that just opened stays in the window drawing now,
    /// else in `background` (the window that started the work asking), else the one used last.
    pub(crate) fn dialogs_open(&mut self, open: bool, background: Option<Window>) {
        if !open {
            self.dialogs = None;
        } else if self.dialogs.is_none() {
            self.dialogs = Some(self.drawing.or(background).unwrap_or(self.last_used));
        }
    }

    /// The window that draws the open dialogs (and would draw the next one).
    pub(crate) fn dialogs_window(&self) -> Window {
        self.dialogs.unwrap_or(self.last_used)
    }

    /// `from` closed or became `to`; what showed in it moves there (`None`: the main window
    /// if it was the one used last, else the window used last).
    pub(crate) fn moved(&mut self, from: Window, to: Option<Window>) {
        if self.last_used == from {
            self.last_used = to.unwrap_or(Window::Main);
        }
        if self.dialogs == Some(from) {
            self.dialogs = Some(to.unwrap_or(self.last_used));
        }
        if self.working_for == Some(from) {
            self.working_for = to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extra(n: u64) -> Window {
        Window::Extra(ViewportId::from_hash_of(n))
    }

    #[test]
    fn a_dialog_opened_by_an_action_stays_in_that_window_when_focus_moves() {
        let (a, b) = (Window::Main, extra(2));
        let mut routing = Routing::default();
        routing.used(b);
        // Window B's frame: its action opens a dialog.
        routing.drawing(Some(b));
        routing.dialogs_open(true, None);
        routing.drawing(None);
        assert_eq!(routing.dialogs_window(), b);
        // The user clicks window A; the dialog stays in B.
        routing.used(a);
        routing.drawing(Some(a));
        routing.dialogs_open(true, None);
        assert_eq!(routing.dialogs_window(), b);
        // Closed: the next dialog follows the window used last again.
        routing.dialogs_open(false, None);
        routing.drawing(None);
        assert_eq!(routing.dialogs_window(), a);
    }

    #[test]
    fn an_action_in_a_window_not_used_last_opens_its_dialog_there() {
        let (a, b) = (Window::Main, extra(2));
        let mut routing = Routing::default();
        routing.used(a);
        routing.drawing(Some(b));
        routing.dialogs_open(true, None);
        assert_eq!(routing.dialogs_window(), b);
    }

    #[test]
    fn background_work_goes_to_the_window_that_started_it() {
        let (a, b) = (Window::Main, extra(2));
        let mut routing = Routing::default();
        routing.drawing(Some(b));
        let origin = routing.origin();
        routing.drawing(None);
        routing.used(a);
        // A copy started in B finishes or asks while A is used.
        assert_eq!(routing.target(origin), b);
        routing.dialogs_open(true, origin);
        assert_eq!(routing.dialogs_window(), b);
    }

    #[test]
    fn notices_from_handling_a_windows_work_go_to_that_window() {
        let (a, b) = (Window::Main, extra(2));
        let mut routing = Routing::default();
        routing.used(a);
        routing.working_for(Some(b));
        let notice = routing.origin();
        routing.working_for(None);
        assert_eq!(routing.target(notice), b);
        assert_eq!(routing.origin(), None);
    }

    #[test]
    fn work_with_no_window_uses_the_window_used_last() {
        let b = extra(2);
        let mut routing = Routing::default();
        assert_eq!(routing.origin(), None);
        routing.used(b);
        assert_eq!(routing.target(None), b);
        routing.dialogs_open(true, None);
        assert_eq!(routing.dialogs_window(), b);
    }

    #[test]
    fn a_closed_windows_dialog_moves_to_another_window() {
        let (a, b, c) = (Window::Main, extra(2), extra(3));
        let mut routing = Routing::default();
        routing.used(c);
        routing.drawing(Some(b));
        routing.dialogs_open(true, None);
        routing.drawing(None);
        routing.moved(b, None);
        assert_eq!(routing.dialogs_window(), c);
        // Closing the window used last too falls back to the main window.
        routing.moved(c, None);
        assert_eq!(routing.last_used(), a);
        // The main window closing hands its place to B: B's dialog stays on screen as Main.
        routing.drawing(Some(b));
        routing.dialogs_open(false, None);
        routing.dialogs_open(true, None);
        routing.drawing(None);
        routing.moved(b, Some(a));
        assert_eq!(routing.dialogs_window(), a);
    }
}
