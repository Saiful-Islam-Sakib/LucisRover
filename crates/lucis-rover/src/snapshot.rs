//! Self-screenshot for smoke tests: `LUCIS_ROVER_SNAPSHOT=out.bmp` captures the rendered frame a few
//! seconds after startup and exits. Needed because PrintWindow can't capture OpenGL surfaces.
//!
//! `LUCIS_ROVER_TEST_KEYS` scripts input before the capture, steps separated by `|`, e.g.
//! `ctrl+p|text:prog fi|down|enter`, `rclick:400,300|move:420,330`, `dclick:400,300` or
//! `scroll:400,300,-600`; `click-down:x,y|move:x,y|click-up:x,y` drags; `hover-file:a;b`,`move:x,y`,`drop-file`
//! imitate files dragged in from Explorer. Events are injected
//! straight into egui, so this works even when the window can't take OS focus (CI,
//! background sessions).

use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, Event, Key, Modifiers, ScreenshotCallback, ViewportCommand};

const FIRST_STEP: Duration = Duration::from_millis(1500);
const STEP_GAP: Duration = Duration::from_millis(350);

/// Input is scripted: the real mouse isn't over the window, so item drags stay inside the app.
pub fn scripted() -> bool {
    std::env::var_os("LUCIS_ROVER_TEST_KEYS").is_some()
}

pub struct Snapshot {
    out: PathBuf,
    started: Instant,
    requested: bool,
    captured: Arc<AtomicBool>,
    delay: Duration,
    steps: Vec<String>,
    next_step: usize,
    last_step: Instant,
    /// Files "dragged in from Explorer" by a `hover-file:` step.
    hovered: Vec<PathBuf>,
}

impl Snapshot {
    pub fn from_env() -> Option<Self> {
        let steps: Vec<String> = std::env::var("LUCIS_ROVER_TEST_KEYS")
            .unwrap_or_default()
            .split('|')
            .filter(|s| !s.is_empty())
            // A click is a press and a release in separate frames, as egui expects.
            .flat_map(|s| match s.split_once(':') {
                Some((k @ ("click" | "rclick"), xy)) => {
                    vec![format!("{k}-down:{xy}"), format!("{k}-up:{xy}")]
                }
                _ => vec![s.to_owned()],
            })
            .collect();
        let default_delay =
            FIRST_STEP + STEP_GAP * steps.len() as u32 + Duration::from_millis(1500);
        std::env::var_os("LUCIS_ROVER_SNAPSHOT").map(|out| Self {
            out: out.into(),
            started: Instant::now(),
            requested: false,
            captured: Arc::new(AtomicBool::new(false)),
            delay: std::env::var("LUCIS_ROVER_SNAPSHOT_DELAY")
                .ok()
                .and_then(|v| v.parse().ok())
                .map_or(
                    default_delay.max(Duration::from_secs(3)),
                    Duration::from_millis,
                ),
            steps,
            next_step: 0,
            last_step: Instant::now(),
            hovered: Vec::new(),
        })
    }

    /// Adds the next scripted step to this frame's raw input.
    pub fn inject(&mut self, raw: &mut egui::RawInput) {
        raw.hovered_files
            .extend(self.hovered.iter().map(|p| egui::HoveredFile {
                path: Some(p.clone()),
                mime: String::new(),
            }));
        let Some(step) = self.steps.get(self.next_step) else {
            return;
        };
        if self.started.elapsed() < FIRST_STEP || self.last_step.elapsed() < STEP_GAP {
            return;
        }
        self.next_step += 1;
        self.last_step = Instant::now();
        if let Some(list) = step.strip_prefix("hover-file:") {
            self.hovered = list.split(';').map(PathBuf::from).collect();
            return;
        }
        if step == "drop-file" {
            raw.hovered_files.clear();
            raw.dropped_files = std::mem::take(&mut self.hovered)
                .into_iter()
                .map(|p| std::sync::Arc::new(ScriptFile(p)) as egui::DroppedFileHandle)
                .collect();
            return;
        }
        let events = parse_step(step);
        if events.is_empty() {
            eprintln!("LUCIS_ROVER_TEST_KEYS: can't parse step {step:?}");
        }
        raw.events.extend(events);
    }

    /// Signals one managed close after the image callback; never bypasses live app owners.
    pub fn tick(&mut self, ctx: &egui::Context) -> bool {
        if self.captured.swap(false, Ordering::AcqRel) {
            return true;
        }
        if !self.requested && self.started.elapsed() >= self.delay {
            self.requested = true;
            let (out, ctx2) = (self.out.clone(), ctx.clone());
            let captured = self.captured.clone();
            let cb = ScreenshotCallback::new(move |image: Arc<ColorImage>| {
                if let Err(e) = write_bmp(&out, &image) {
                    eprintln!("snapshot failed: {e}");
                }
                captured.store(true, Ordering::Release);
                ctx2.request_repaint();
            });
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(cb));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        false
    }
}

/// A file "dropped" by a `drop-file` step.
#[derive(Debug)]
struct ScriptFile(PathBuf);

impl egui::DroppedFile for ScriptFile {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// `text:abc` types text; otherwise `ctrl+shift+alt+<key name>` presses a key.
fn parse_step(step: &str) -> Vec<Event> {
    if let Some(text) = step.strip_prefix("text:") {
        return vec![Event::Text(text.to_owned())];
    }
    // `dclick:x,y` double-clicks: both clicks in one frame, as steps are further apart than
    // egui's double-click time.
    if let Some(xy) = step.strip_prefix("dclick:") {
        let click = parse_step(&format!("click-down:{xy}"));
        if click.is_empty() {
            return Vec::new();
        }
        let up = parse_step(&format!("click-up:{xy}"));
        return [click.clone(), up.clone(), click, up].concat();
    }
    // `scroll:x,y,dy` wheels by `dy` points at x,y (negative scrolls down).
    if let Some(args) = step.strip_prefix("scroll:") {
        let v: Vec<f32> = args
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        let [x, y, dy] = v[..] else {
            return Vec::new();
        };
        return vec![
            Event::PointerMoved(egui::pos2(x, y)),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ];
    }
    // `click:x,y`, `rclick:x,y` and `move:x,y` use logical points.
    for (prefix, button) in [
        ("click-down:", Some((egui::PointerButton::Primary, true))),
        ("click-up:", Some((egui::PointerButton::Primary, false))),
        ("rclick-down:", Some((egui::PointerButton::Secondary, true))),
        ("rclick-up:", Some((egui::PointerButton::Secondary, false))),
        ("move:", None),
    ] {
        if let Some(xy) = step.strip_prefix(prefix) {
            let Some((x, y)) = xy.split_once(',') else {
                return Vec::new();
            };
            let (Ok(x), Ok(y)) = (x.trim().parse(), y.trim().parse()) else {
                return Vec::new();
            };
            let pos = egui::pos2(x, y);
            let mut v = vec![Event::PointerMoved(pos)];
            if let Some((button, pressed)) = button {
                v.push(Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            return v;
        }
    }
    let mut modifiers = Modifiers::NONE;
    let mut parts: Vec<&str> = step.split('+').collect();
    let Some(name) = parts.pop() else {
        return Vec::new();
    };
    for m in parts {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" => modifiers = modifiers.plus(Modifiers::CTRL).plus(Modifiers::COMMAND),
            "shift" => modifiers = modifiers.plus(Modifiers::SHIFT),
            "alt" => modifiers = modifiers.plus(Modifiers::ALT),
            _ => return Vec::new(),
        }
    }
    let mut chars = name.chars();
    let capitalized: String = chars
        .next()
        .map(|c| c.to_ascii_uppercase())
        .into_iter()
        .chain(chars)
        .collect();
    let key = Key::from_name(name).or_else(|| Key::from_name(&capitalized));
    let Some(key) = key else {
        return Vec::new();
    };
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .collect()
}
fn write_bmp(path: &PathBuf, img: &ColorImage) -> io::Result<()> {
    let [w, h] = img.resolution();
    let row = w * 4;
    let data_len = row * h;
    let mut out = Vec::with_capacity(54 + data_len);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes()); // top-down rows
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for p in img.pixels() {
        out.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
    }
    std::fs::File::create(path)?.write_all(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn completed_capture_requests_one_managed_close_without_a_direct_viewport_exit() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-managed-snapshot-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let out = root.join("owned.bmp");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let path = self.0.join("owned.bmp");
                if let Err(error) = std::fs::remove_file(path)
                    && error.kind() != io::ErrorKind::NotFound
                {
                    eprintln!("Owned snapshot cleanup failed: {error}");
                }
                if let Err(error) = std::fs::remove_dir(&self.0) {
                    eprintln!("Owned snapshot directory cleanup failed: {error}");
                }
            }
        }
        let _cleanup = Cleanup(root);
        let ctx = egui::Context::default();
        let mut snapshot = Snapshot {
            out: out.clone(),
            started: Instant::now(),
            requested: false,
            captured: Arc::new(AtomicBool::new(false)),
            delay: Duration::ZERO,
            steps: Vec::new(),
            next_step: 0,
            last_step: Instant::now(),
            hovered: Vec::new(),
        };
        let mut output = ctx.run_ui(Default::default(), |ui| assert!(!snapshot.tick(ui.ctx())));
        let callback = output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .find_map(|command| {
                if let ViewportCommand::Screenshot(callback) = command {
                    Some(callback.clone())
                } else {
                    None
                }
            })
            .expect("Capture was not requested");
        output.textures_delta.clear();
        callback.complete(Arc::new(ColorImage::filled([2, 2], egui::Color32::GREEN)));
        assert!(out.is_file());
        let mut output = ctx.run_ui(Default::default(), |ui| assert!(snapshot.tick(ui.ctx())));
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Close))
        );
        output.textures_delta.clear();
        let mut output = ctx.run_ui(Default::default(), |ui| assert!(!snapshot.tick(ui.ctx())));
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .is_empty()
        );
        output.textures_delta.clear();
    }
}
