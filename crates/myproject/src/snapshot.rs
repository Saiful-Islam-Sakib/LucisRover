//! Self-screenshot for smoke tests: `MYPROJECT_SNAPSHOT=out.bmp` captures the rendered frame a few
//! seconds after startup and exits. Needed because PrintWindow can't capture OpenGL surfaces.
//!
//! `MYPROJECT_TEST_KEYS` scripts input before the capture, steps separated by `|`, e.g.
//! `ctrl+p|text:prog fi|down|enter`. Events are injected straight into egui, so this works
//! even when the window can't take OS focus (CI, background sessions).

use std::{
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, Event, Key, Modifiers, ScreenshotCallback, ViewportCommand};

const FIRST_STEP: Duration = Duration::from_millis(1500);
const STEP_GAP: Duration = Duration::from_millis(350);

pub struct Snapshot {
    out: PathBuf,
    started: Instant,
    requested: bool,
    delay: Duration,
    steps: Vec<String>,
    next_step: usize,
    last_step: Instant,
}

impl Snapshot {
    pub fn from_env() -> Option<Self> {
        let steps: Vec<String> = std::env::var("MYPROJECT_TEST_KEYS")
            .unwrap_or_default()
            .split('|')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let default_delay =
            FIRST_STEP + STEP_GAP * steps.len() as u32 + Duration::from_millis(1500);
        std::env::var_os("MYPROJECT_SNAPSHOT").map(|out| Self {
            out: out.into(),
            started: Instant::now(),
            requested: false,
            delay: std::env::var("MYPROJECT_SNAPSHOT_DELAY")
                .ok()
                .and_then(|v| v.parse().ok())
                .map_or(
                    default_delay.max(Duration::from_secs(3)),
                    Duration::from_millis,
                ),
            steps,
            next_step: 0,
            last_step: Instant::now(),
        })
    }

    /// Call at the start of a frame, before input is handled.
    pub fn inject(&mut self, ctx: &egui::Context) {
        let Some(step) = self.steps.get(self.next_step) else {
            return;
        };
        if self.started.elapsed() < FIRST_STEP || self.last_step.elapsed() < STEP_GAP {
            return;
        }
        self.next_step += 1;
        self.last_step = Instant::now();
        let events = parse_step(step);
        if events.is_empty() {
            eprintln!("MYPROJECT_TEST_KEYS: can't parse step {step:?}");
        }
        ctx.input_mut(|i| i.events.extend(events));
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if !self.requested && self.started.elapsed() >= self.delay {
            self.requested = true;
            let (out, ctx2) = (self.out.clone(), ctx.clone());
            let cb = ScreenshotCallback::new(move |image: Arc<ColorImage>| {
                if let Err(e) = write_bmp(&out, &image) {
                    eprintln!("snapshot failed: {e}");
                }
                ctx2.send_viewport_cmd(ViewportCommand::Close);
                ctx2.request_repaint();
            });
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(cb));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// `text:abc` types text; otherwise `ctrl+shift+alt+<key name>` presses a key.
fn parse_step(step: &str) -> Vec<Event> {
    if let Some(text) = step.strip_prefix("text:") {
        return vec![Event::Text(text.to_owned())];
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
