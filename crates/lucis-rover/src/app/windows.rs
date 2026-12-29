//! Several file-manager windows in one copy, like Explorer: "Open folders in: A new window",
//! and opening Lucis Rover again with Settings › Startup › "Opening Lucis Rover again: New
//! window". The first window is eframe's root viewport. Each further window is an immediate
//! viewport whose tabs are swapped into `App.navigation` while it draws, so every view and
//! command works in it unchanged. Settings, bookmarks, undo history, transfers and dialogs are
//! shared; [`Routing`] picks the window that shows dialogs and notices.

use eframe::egui::{self, Rect, Ui, Vec2, ViewportBuilder, ViewportClass, ViewportId};
use lucis_rover_platform::window_input::WindowInput;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use windows::Win32::Foundation::HWND;

use super::{App, Navigation, Side, WindowNav};
use crate::ui::routing::{Routing, Window};

/// Where a new window opens relative to the one it came from.
const CASCADE: f32 = 32.0;

pub(crate) struct ExtraWindow {
    id: ViewportId,
    nav: WindowNav,
    /// This window's last title (the main window's is in `presentation.title`).
    title: String,
    builder: ViewportBuilder,
    /// The unique title the window is created with, until its HWND has been found.
    first_title: String,
    hwnd: Option<HWND>,
    /// Frames left to settle: it repaints and looks for its HWND until then.
    searches: u8,
    /// Keeps Ctrl+C/X/V and Shift+Delete working on files in this window.
    input: Option<WindowInput>,
    outer: Option<Rect>,
    inner: Option<Rect>,
    maximized: bool,
    close: bool,
}

/// Feeds extra windows the pointer and Ctrl/Shift state while files from another app hover over
/// them (Windows sends them no mouse moves then). The main window does this in
/// `raw_input_hook`, which eframe calls only for the main window; egui plugins see every window.
struct ExternalDrag(Handles);

/// Each extra window's HWND (as `isize`, which is `Send`) by viewport.
type Handles = Arc<Mutex<Vec<(ViewportId, isize)>>>;

impl egui::Plugin for ExternalDrag {
    fn debug_name(&self) -> &'static str {
        "file-manager windows: external drag"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let hwnd = self.0.lock().ok().and_then(|windows| {
            windows
                .iter()
                .find(|(id, _)| *id == input.viewport_id)
                .map(|(_, hwnd)| *hwnd)
        });
        if let Some(hwnd) = hwnd {
            crate::dragdrop::track_external_drag_in(ctx, input, HWND(hwnd as *mut _));
        }
    }
}

#[derive(Default)]
pub(crate) struct Windows {
    list: Vec<ExtraWindow>,
    /// Each extra window's HWND by viewport, for [`ExternalDrag`]; `None` until it's registered.
    drag: Option<Handles>,
    /// Which window shows dialogs, Settings and notices.
    pub(crate) routing: Routing,
    /// Where an item drag from another window would drop, as the window under the pointer saw
    /// it last frame.
    pub(crate) foreign_drop: Option<std::path::PathBuf>,
    /// When an item drag left the app's windows, if it's outside them now.
    pub(crate) outside_since: Option<std::time::Instant>,
    /// Where the main window is, for the session: left, top (outer), width, height (inner).
    pub(crate) main_place: Option<[f32; 4]>,
    pub(crate) main_maximized: bool,
    next: u64,
}

/// Left, top (outer, screen points), width, height (inner), as tool windows save theirs.
fn place(outer: Option<Rect>, inner: Option<Rect>) -> Option<[f32; 4]> {
    let (outer, inner) = (outer?, inner?);
    Some([outer.min.x, outer.min.y, inner.width(), inner.height()])
}

impl Windows {
    /// The native windows found so far, for theme changes.
    pub(crate) fn hwnds(&self) -> Vec<HWND> {
        self.list.iter().filter_map(|window| window.hwnd).collect()
    }

    /// Whether the pointer is over one of the app's windows other than the one drawing now.
    pub(crate) fn under_cursor(&self) -> bool {
        let current = crate::keyhook::current_window();
        std::iter::once(crate::keyhook::main_window())
            .chain(self.hwnds())
            .filter(|hwnd| *hwnd != current)
            .any(lucis_rover_platform::dragdrop::window_under_cursor)
    }

    /// The sides of every window other than the one swapped in.
    pub(crate) fn sides(&self) -> impl Iterator<Item = &Side> {
        self.list
            .iter()
            .flat_map(|window| Navigation::window_sides(&window.nav).iter())
    }

    /// The visible sides of every window other than the one swapped in.
    pub(crate) fn visible_sides_mut(&mut self) -> impl Iterator<Item = &mut Side> {
        self.list
            .iter_mut()
            .flat_map(|window| window.nav.visible_sides_mut())
    }
}

impl App {
    /// Opens `path` in a new window of this copy.
    pub(crate) fn open_window(&mut self, path: PathBuf) {
        let left = Side::new(self.make_tab(path.clone(), true));
        let right = Side::new(self.make_tab(path, true));
        let (at, size, maximized) = self.ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect.map(|r| r.min + Vec2::splat(CASCADE)),
                v.inner_rect.map(|r| r.size()),
                v.maximized.unwrap_or(false),
            )
        });
        self.push_window(WindowNav::new(left, right), at, size, maximized);
        if let Some(window) = self.windows.list.last() {
            self.windows.routing.used(Window::Extra(window.id));
        }
    }

    /// Opens the windows a session saved besides the main one, where they were.
    pub(super) fn restore_windows(
        &mut self,
        saved: &[crate::session::WindowState],
        home: &std::path::Path,
    ) {
        for state in saved {
            let mut side = |i: usize| {
                let mut side = Side::new(self.make_tab(home.to_path_buf(), true));
                if let Some(tabs) =
                    self.restored_tabs(state.sides.get(i).cloned().unwrap_or_default())
                {
                    side.tabs = tabs;
                }
                side
            };
            let (left, right) = (side(0), side(1));
            let nav = WindowNav::restored(
                left,
                right,
                state.split,
                state.split_ratio,
                state.active_side,
            );
            let place = state
                .place
                .filter(|p| crate::ui::widgets::on_screen(&self.ctx, *p));
            self.push_window(
                nav,
                place.map(|p| egui::pos2(p[0], p[1])),
                place.map(|p| Vec2::new(p[2], p[3])),
                state.maximized,
            );
        }
    }

    fn push_window(
        &mut self,
        nav: WindowNav,
        at: Option<egui::Pos2>,
        size: Option<Vec2>,
        maximized: bool,
    ) {
        self.windows.next += 1;
        let first_title = format!("Lucis Rover \u{2060}{}", self.windows.next);
        let mut builder = ViewportBuilder::default()
            .with_title(first_title.clone())
            .with_decorations(false)
            .with_transparent(true)
            .with_min_inner_size([640.0, 400.0])
            .with_inner_size(size.unwrap_or(Vec2::new(1200.0, 760.0)))
            .with_maximized(maximized)
            .with_active(true);
        if let Some(at) = at {
            builder = builder.with_position(at);
        }
        if let Some(icon) = crate::ui::app_icon::app_icon() {
            builder = builder.with_icon(icon);
        }
        let id = ViewportId::from_hash_of(("file-manager-window", self.windows.next));
        if self.windows.drag.is_none() {
            let shared = Arc::new(Mutex::new(Vec::new()));
            self.ctx.add_plugin(ExternalDrag(shared.clone()));
            self.windows.drag = Some(shared);
        }
        self.windows.list.push(ExtraWindow {
            id,
            nav,
            title: String::new(),
            builder,
            first_title,
            hwnd: None,
            searches: 30,
            input: None,
            outer: None,
            inner: None,
            maximized,
            close: false,
        });
    }

    /// Every window besides the main one, for the session.
    pub(super) fn window_states(&self) -> Vec<crate::session::WindowState> {
        self.windows
            .list
            .iter()
            .map(|w| {
                let (split, split_ratio, active_side) = w.nav.layout();
                crate::session::WindowState {
                    sides: Navigation::window_sides(&w.nav)
                        .iter()
                        .map(super::persistence::side_state)
                        .collect(),
                    split,
                    split_ratio,
                    active_side,
                    place: place(w.outer, w.inner),
                    maximized: w.maximized,
                }
            })
            .collect()
    }

    /// Notes where the main window is; call while drawing it.
    pub(super) fn track_main_window(&mut self, ctx: &egui::Context) {
        ctx.input(|i| {
            let v = i.viewport();
            if let Some(p) = place(v.outer_rect, v.inner_rect) {
                self.windows.main_place = Some(p);
            }
            self.windows.main_maximized = v.maximized.unwrap_or(self.windows.main_maximized);
        });
    }

    /// Opens `path` in a new tab of the window used last and brings that window forward.
    pub(super) fn open_tab_in_last_used(&mut self, path: PathBuf) {
        let at = match self.windows.routing.last_used() {
            Window::Main => None,
            Window::Extra(id) => self.windows.list.iter().position(|w| w.id == id),
        };
        let Some(i) = at else {
            let side = self.navigation.active;
            self.open_tab(side, path, true);
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            return;
        };
        let mut window = self.windows.list.remove(i);
        self.navigation.swap_window(&mut window.nav);
        let side = self.navigation.active;
        self.open_tab(side, path, true);
        self.navigation.swap_window(&mut window.nav);
        let id = window.id;
        self.windows.list.insert(i, window);
        self.ctx
            .send_viewport_cmd_to(id, egui::ViewportCommand::Minimized(false));
        self.ctx
            .send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
    }

    /// Runs `work` once in each window other than the main one, with its tabs swapped in.
    pub(super) fn each_extra_window(&mut self, mut work: impl FnMut(&mut Self)) {
        let mut list = std::mem::take(&mut self.windows.list);
        for window in &mut list {
            self.navigation.swap_window(&mut window.nav);
            work(self);
            self.navigation.swap_window(&mut window.nav);
        }
        list.append(&mut self.windows.list);
        self.windows.list = list;
    }

    /// The main window is the one last used again.
    pub(super) fn main_window_focused(&mut self) {
        self.windows.routing.used(Window::Main);
    }

    /// Whether dialogs and Settings draw in `window`.
    pub(super) fn draws_shared(&self, window: Option<ViewportId>) -> bool {
        self.windows.routing.dialogs_window() == Window::from(window)
    }

    /// Whether the finished-operation toast draws in `window`: the one that started it.
    pub(super) fn draws_toast(&self, window: Option<ViewportId>) -> bool {
        self.features
            .ops
            .toast
            .as_ref()
            .is_some_and(|toast| self.windows.routing.target(toast.window) == Window::from(window))
    }

    /// Whether the status-bar notice shows in the window drawing now: the one that raised it.
    pub(crate) fn draws_notice(&self) -> bool {
        let routing = &self.windows.routing;
        Some(routing.target(self.presentation.notice_window)) == routing.origin()
    }

    /// `from` closed or became `to`; its dialogs, jobs, toast and notice move there (`None`: to the
    /// window used last).
    fn window_gone(&mut self, from: Window, to: Option<Window>) {
        self.windows.routing.moved(from, to);
        let ops = &mut self.features.ops;
        for window in ops
            .jobs
            .iter_mut()
            .map(|job| &mut job.window)
            .chain(ops.toast.as_mut().map(|toast| &mut toast.window))
            .chain(std::iter::once(&mut self.presentation.notice_window))
        {
            if *window == Some(from) {
                *window = to;
            }
        }
    }

    /// Draws every window but the main one.
    pub(super) fn draw_windows(&mut self, ctx: &egui::Context) {
        let mut list = std::mem::take(&mut self.windows.list);
        let newest = list.last().map(|w| w.id);
        for window in &mut list {
            ctx.show_viewport_immediate(window.id, window.builder.clone(), |ui, class| {
                if class == ViewportClass::EmbeddedWindow {
                    return;
                }
                if Some(window.id) == newest
                    && let Some(snapshot) = &mut self.snapshot
                {
                    // Smoke-test input after a `window` step.
                    let events = snapshot.take_window_events();
                    ui.ctx().input_mut(|i| i.events.extend(events));
                }
                self.draw_window(ui, window);
            });
        }
        let closed: Vec<_> = list.iter().filter(|w| w.close).map(|w| w.id).collect();
        list.retain(|window| !window.close);
        // Windows opened while drawing (a folder opened in a new window) come after.
        list.append(&mut self.windows.list);
        self.windows.list = list;
        if let Some(drag) = &self.windows.drag
            && let Ok(mut known) = drag.lock()
        {
            *known = self
                .windows
                .list
                .iter()
                .filter_map(|w| w.hwnd.map(|hwnd| (w.id, hwnd.0 as isize)))
                .collect();
        }
        for id in closed {
            self.window_gone(Window::Extra(id), None);
        }
    }

    fn draw_window(&mut self, ui: &mut Ui, window: &mut ExtraWindow) {
        let ctx = ui.ctx().clone();
        if window.searches > 0 {
            window.searches -= 1;
            // A new window gets sized after its first frame; draw again so it fills at once.
            ctx.request_repaint();
        }
        if window.hwnd.is_none()
            && window.searches > 0
            && let Some(hwnd) = lucis_rover_platform::appearance::window_titled(&window.first_title)
        {
            window.hwnd = Some(hwnd);
            crate::chrome::style_window(hwnd);
            if let Some((backdrop, dark, _)) = self.preferences.backdrop {
                crate::chrome::apply_backdrop(hwnd, backdrop, dark);
            }
            match crate::keyhook::install_secondary(hwnd, &ctx) {
                Ok(input) => window.input = Some(input),
                Err(error) => self.notify(error),
            }
        }
        if ctx.input(|i| i.viewport().focused.unwrap_or(false)) {
            self.windows.routing.used(Window::Extra(window.id));
        }
        if let Some(hwnd) = window.hwnd {
            let wants = ctx.egui_wants_keyboard_input();
            ctx.input_mut(|i| crate::keyhook::inject_keys(hwnd, wants, &mut i.events));
        }
        crate::keyhook::set_current_window(window.hwnd);
        self.navigation.swap_window(&mut window.nav);
        std::mem::swap(&mut self.presentation.title, &mut window.title);
        self.window_frame(ui, Some(window.id));
        std::mem::swap(&mut self.presentation.title, &mut window.title);
        if window.hwnd.is_none() && window.searches > 0 {
            // Keep the unique title until the window has been found and styled.
            window.title.clear();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(window.first_title.clone()));
        }
        self.navigation.swap_window(&mut window.nav);
        crate::keyhook::set_current_window(None);
        ctx.input(|i| {
            let v = i.viewport();
            window.close = v.close_requested();
            window.outer = v.outer_rect.or(window.outer);
            window.inner = v.inner_rect.or(window.inner);
            window.maximized = v.maximized.unwrap_or(window.maximized);
        });
    }

    /// Closing the main window while others are open: the next window takes its place (the
    /// main window moves to where that one was and shows its tabs), so the app keeps running.
    /// Returns whether that happened.
    pub(super) fn hand_main_window_over(&mut self, ctx: &egui::Context) -> bool {
        if self.windows.list.is_empty() {
            return false;
        }
        let mut next = self.windows.list.remove(0);
        self.navigation.swap_window(&mut next.nav);
        self.presentation.title.clear();
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if next.maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else if let Some(outer) = next.outer {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(outer.min));
            let inner = ctx.input(|i| {
                let v = i.viewport();
                v.outer_rect.zip(v.inner_rect)
            });
            // Keep the frame difference so the window ends up exactly where the other was.
            let frame = inner.map_or(Vec2::ZERO, |(o, i)| o.size() - i.size());
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(outer.size() - frame));
        }
        self.window_gone(Window::Extra(next.id), Some(Window::Main));
        // Dropping `next` ends its viewport; its old tabs (now the closed window's) go with it.
        true
    }
}
