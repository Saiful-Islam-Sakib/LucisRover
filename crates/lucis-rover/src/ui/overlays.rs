//! Ordered overlay adapters; feature models keep their existing lifetime and ownership.

use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keyboard {
    Dialog,
    Palette,
    Terminal,
}

impl Keyboard {
    fn priority(self) -> u8 {
        match self {
            Self::Dialog => 3,
            Self::Palette => 2,
            Self::Terminal => 1,
        }
    }
}

pub(crate) struct Slot<Host, Id> {
    pub(crate) id: Id,
    pub(crate) keyboard: fn(&Host) -> Option<Keyboard>,
    pub(crate) show: Option<fn(&mut Host, &egui::Context)>,
}

pub(crate) struct Registry<Host: 'static, Id: 'static> {
    slots: &'static [Slot<Host, Id>],
}

impl<Host: 'static, Id: Copy + 'static> Registry<Host, Id> {
    pub(crate) const fn new(slots: &'static [Slot<Host, Id>]) -> Self {
        Self { slots }
    }

    pub(crate) fn keyboard_owner(&self, host: &Host) -> Option<(Id, Keyboard)> {
        self.slots
            .iter()
            .filter_map(|slot| (slot.keyboard)(host).map(|kind| (slot.id, kind)))
            .max_by_key(|(_, kind)| kind.priority())
    }

    pub(crate) fn show(&self, host: &mut Host, ctx: &egui::Context) {
        // Hidden views can still poll or finalize owned work.
        for slot in self.slots {
            if let Some(show) = slot.show {
                show(host, ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Id {
        Modeless,
        Palette,
        Dialog,
        Capture,
        Terminal,
    }

    #[derive(Default)]
    struct State {
        dialog: bool,
        palette: bool,
        capture: bool,
        terminal: bool,
        shown: Vec<Id>,
    }

    const REGISTRY: Registry<State, Id> = Registry::new(&[
        Slot {
            id: Id::Modeless,
            keyboard: |_| None,
            show: Some(|state, _| state.shown.push(Id::Modeless)),
        },
        Slot {
            id: Id::Palette,
            keyboard: |state| state.palette.then_some(Keyboard::Palette),
            show: Some(|state, _| state.shown.push(Id::Palette)),
        },
        Slot {
            id: Id::Dialog,
            keyboard: |state| state.dialog.then_some(Keyboard::Dialog),
            show: Some(|state, _| state.shown.push(Id::Dialog)),
        },
        Slot {
            id: Id::Capture,
            keyboard: |state| state.capture.then_some(Keyboard::Dialog),
            show: None,
        },
        Slot {
            id: Id::Terminal,
            keyboard: |state| state.terminal.then_some(Keyboard::Terminal),
            show: None,
        },
    ]);

    #[test]
    fn ownership_prioritizes_dialogs_over_palette_and_terminal_without_stale_flags() {
        let mut state = State::default();
        assert_eq!(REGISTRY.keyboard_owner(&state), None);
        state.terminal = true;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Terminal, Keyboard::Terminal))
        );
        state.palette = true;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Palette, Keyboard::Palette))
        );
        state.dialog = true;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Dialog, Keyboard::Dialog))
        );
        state.capture = true;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Capture, Keyboard::Dialog))
        );
        state.capture = false;
        state.dialog = false;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Palette, Keyboard::Palette))
        );
        state.palette = false;
        assert_eq!(
            REGISTRY.keyboard_owner(&state),
            Some((Id::Terminal, Keyboard::Terminal))
        );
        state.terminal = false;
        assert_eq!(REGISTRY.keyboard_owner(&state), None);
    }

    #[test]
    fn rendering_keeps_registration_order_and_polls_views_without_keyboard_ownership() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        REGISTRY.show(&mut state, &ctx);
        assert_eq!(state.shown, vec![Id::Modeless, Id::Palette, Id::Dialog]);
        state.shown.clear();
        state.dialog = true;
        state.palette = true;
        state.capture = true;
        state.terminal = true;
        REGISTRY.show(&mut state, &ctx);
        assert_eq!(state.shown, vec![Id::Modeless, Id::Palette, Id::Dialog]);
    }
}
