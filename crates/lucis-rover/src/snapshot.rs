//! Self-screenshot for smoke tests: `LUCIS_ROVER_SNAPSHOT=out.bmp` captures the rendered frame
//! after startup and exits. Needed because PrintWindow can't capture OpenGL surfaces.
//!
//! `LUCIS_ROVER_TEST_KEYS` scripts input before the capture, steps separated by `|`, e.g.
//! `ctrl+p|text:prog fi|down|enter`, `rclick:400,300|move:420,330`, `dclick:400,300` or
//! `scroll:400,300,-600`; `click-down:x,y|move:x,y|click-up:x,y` drags; `hover-file:a;b`,`move:x,y`,`drop-file`
//! imitate files dragged in from Explorer; after `window`, input goes to the newest extra
//! window (opened with `ctrl+n`) instead of the main one. Events are injected
//! straight into egui, so this works even when the window can't take OS focus (CI,
//! background sessions).
//!
//! For deterministic CI runs the harness asserts its own readiness:
//! - every step is parsed before the first frame; an unknown step aborts without a capture;
//! - clicks first move the pointer in a separate frame, so hover state settles before the press;
//! - the capture waits until every step was injected and the UI had time to react;
//! - captures wait until the app reports no listing or icon work in flight (bounded), and one is
//!   accepted only when two consecutive idle frames are pixel-identical, up to a bounded number
//!   of attempts.
//!
//! `LUCIS_ROVER_TEST_SCENE`, `LUCIS_ROVER_TEST_ENTRIES` and
//! `LUCIS_ROVER_TEST_VIEWPORT` optionally assert the resulting UI.
//! `LUCIS_ROVER_SNAPSHOT_EMBED` draws tool windows inside the main window, so the single
//! captured frame shows them (website pictures).
//! `<out>.report.txt` records the actual renderer, scene, viewport, listing count, capture
//! readiness and the window drawing dialogs (`dialogs=main|window`).

use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, Event, Key, Modifiers, ScreenshotCallback, ViewportCommand};

const FIRST_STEP: Duration = Duration::from_millis(1500);
const STEP_GAP: Duration = Duration::from_millis(350);
/// Frames that must complete after a step before the next one: work a step requests (such as
/// a new tab's listing) starts at the beginning of the following frame, so the busy state is
/// only meaningful once that frame has finished. Slow software renderers can take longer than
/// `STEP_GAP` for a single frame.
const STEP_FRAMES: u32 = 2;
/// Time the UI gets after the last step before the first capture.
const SETTLE: Duration = Duration::from_millis(700);
/// Spacing between stability captures.
const RECAPTURE: Duration = Duration::from_millis(300);
const MAX_ATTEMPTS: u32 = 12;
/// How long the harness waits for listings and icons to finish once the script is done.
const BUSY_LIMIT: Duration = Duration::from_secs(20);

/// Input is scripted: the real mouse isn't over the window, so item drags stay inside the app.
pub fn scripted() -> bool {
    std::env::var_os("LUCIS_ROVER_TEST_KEYS").is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scene {
    Main,
    Palette,
    Settings,
    About,
    Dual,
    GoTo,
    Markdown,
    Table,
    Archive,
}

impl Scene {
    fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Palette => "palette",
            Self::Settings => "settings",
            Self::About => "about",
            Self::Dual => "dual",
            Self::GoTo => "goto",
            Self::Markdown => "markdown",
            Self::Table => "table",
            Self::Archive => "archive",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "main" => Ok(Self::Main),
            "palette" => Ok(Self::Palette),
            "settings" => Ok(Self::Settings),
            "about" => Ok(Self::About),
            "dual" => Ok(Self::Dual),
            "goto" => Ok(Self::GoTo),
            "markdown" => Ok(Self::Markdown),
            "table" => Ok(Self::Table),
            "archive" => Ok(Self::Archive),
            _ => Err(format!("unknown expected scene {value:?}")),
        }
    }
}

pub(crate) fn about_scene_requested() -> bool {
    std::env::var("LUCIS_ROVER_TEST_SCENE").as_deref() == Ok("about")
}

pub(crate) fn test_viewport_size() -> Result<Option<[f32; 2]>, String> {
    let value = match std::env::var("LUCIS_ROVER_TEST_VIEWPORT") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let Some((width, height)) = value.split_once('x') else {
        return Err(format!(
            "invalid test viewport {value:?}; expected WIDTHxHEIGHT"
        ));
    };
    let width = width
        .parse::<u32>()
        .map_err(|error| format!("invalid test viewport width {width:?}: {error}"))?;
    let height = height
        .parse::<u32>()
        .map_err(|error| format!("invalid test viewport height {height:?}: {error}"))?;
    if !(640..=7680).contains(&width) || !(400..=4320).contains(&height) {
        return Err(format!(
            "test viewport {width}x{height} is outside supported bounds"
        ));
    }
    Ok(Some([width as f32, height as f32]))
}

#[derive(Debug)]
enum Step {
    Events(Vec<Event>),
    HoverFiles(Vec<PathBuf>),
    DropFiles,
    /// Later input goes to the newest extra window.
    ToWindow,
}

/// Parses a script; clicks expand to move, press and release in separate frames.
fn parse_script(script: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for raw in script.split('|').filter(|s| !s.is_empty()) {
        let expanded = match raw.split_once(':') {
            Some((k @ ("click" | "rclick"), xy)) => {
                vec![
                    format!("move:{xy}"),
                    format!("{k}-down:{xy}"),
                    format!("{k}-up:{xy}"),
                ]
            }
            Some(("dclick", xy)) => vec![format!("move:{xy}"), raw.to_owned()],
            _ => vec![raw.to_owned()],
        };
        for step in expanded {
            if let Some(list) = step.strip_prefix("hover-file:") {
                steps.push(Step::HoverFiles(
                    list.split(';').map(PathBuf::from).collect(),
                ));
            } else if step == "drop-file" {
                steps.push(Step::DropFiles);
            } else if step == "window" {
                steps.push(Step::ToWindow);
            } else {
                let events = parse_step(&step);
                if events.is_empty() {
                    return Err(format!("can't parse step {step:?}"));
                }
                steps.push(Step::Events(events));
            }
        }
    }
    Ok(steps)
}

pub struct Snapshot {
    out: PathBuf,
    started: Instant,
    delay: Duration,
    steps: Vec<Step>,
    next_step: usize,
    last_step: Instant,
    /// Files "dragged in from Explorer" by a `hover-file:` step.
    hovered: Vec<PathBuf>,
    error: Option<String>,
    /// When the next capture may be requested; `None` while one is in flight.
    next_capture: Option<Instant>,
    arrived: Arc<Mutex<Option<Arc<ColorImage>>>>,
    previous: Option<Arc<ColorImage>>,
    attempts: u32,
    /// When the script finished and the app first could have been captured.
    ready_since: Option<Instant>,
    /// The app was still busy at `BUSY_LIMIT`; the capture went ahead anyway.
    busy_timeout: bool,
    /// Since when the app has reported listing or icon work in flight; `None` when idle.
    busy_since: Option<Instant>,
    /// Frames completed since the last injected step.
    frames_since_step: u32,
    done: bool,
    renderer: &'static str,
    expected_scene: Option<Scene>,
    expected_entries: Option<usize>,
    expected_viewport: Option<[u32; 2]>,
    scene: Option<Scene>,
    entries: Option<usize>,
    viewport: Option<[u32; 2]>,
    /// Input after a `window` step, for the newest extra window to take.
    window_events: Option<Vec<Event>>,
    /// Whether dialogs draw in the main window, once observed.
    dialogs_in_main: Option<bool>,
}

impl Snapshot {
    pub fn from_env(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let out: PathBuf = std::env::var_os("LUCIS_ROVER_SNAPSHOT")?.into();
        let script = std::env::var("LUCIS_ROVER_TEST_KEYS").unwrap_or_default();
        let delay = std::env::var("LUCIS_ROVER_SNAPSHOT_DELAY")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_secs(3));
        // Website pictures capture one frame, so tool windows draw inside the main window.
        if std::env::var_os("LUCIS_ROVER_SNAPSHOT_EMBED").is_some() {
            cc.egui_ctx.set_embed_viewports(true);
        }
        let mut snapshot = Self::new(out, &script, delay);
        snapshot.renderer = if cc.gl.is_some() {
            "glow"
        } else if cc.wgpu_render_state.is_some() {
            "wgpu"
        } else {
            snapshot.error = Some("no native renderer was initialized".into());
            "none"
        };
        let expected = || {
            let scene = std::env::var("LUCIS_ROVER_TEST_SCENE")
                .map(Some)
                .or_else(|error| match error {
                    std::env::VarError::NotPresent => Ok(None),
                    error => Err(error.to_string()),
                })?
                .map(|value| Scene::parse(&value))
                .transpose()?;
            let entries = std::env::var("LUCIS_ROVER_TEST_ENTRIES")
                .map(Some)
                .or_else(|error| match error {
                    std::env::VarError::NotPresent => Ok(None),
                    error => Err(error.to_string()),
                })?
                .map(|value| {
                    value
                        .parse::<usize>()
                        .map_err(|error| format!("invalid expected entry count {value:?}: {error}"))
                })
                .transpose()?;
            let viewport = test_viewport_size()?
                .map(|[width, height]| [width.round() as u32, height.round() as u32]);
            Ok::<_, String>((scene, entries, viewport))
        };
        match expected() {
            Ok((scene, entries, viewport)) => {
                snapshot.expected_scene = scene;
                snapshot.expected_entries = entries;
                snapshot.expected_viewport = viewport;
            }
            Err(error) => snapshot.error = Some(error),
        }
        Some(snapshot)
    }

    fn new(out: PathBuf, script: &str, delay: Duration) -> Self {
        let (steps, error) = match parse_script(script) {
            Ok(steps) => (steps, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let now = Instant::now();
        Self {
            out,
            started: now,
            delay,
            steps,
            next_step: 0,
            last_step: now,
            hovered: Vec::new(),
            error,
            next_capture: Some(now),
            arrived: Arc::default(),
            previous: None,
            attempts: 0,
            ready_since: None,
            busy_timeout: false,
            busy_since: None,
            frames_since_step: STEP_FRAMES,
            done: false,
            renderer: "headless",
            expected_scene: None,
            expected_entries: None,
            expected_viewport: None,
            scene: None,
            entries: None,
            viewport: None,
            window_events: None,
            dialogs_in_main: None,
        }
    }

    pub(crate) fn observe(
        &mut self,
        scene: Scene,
        entries: Option<usize>,
        viewport: Option<[f32; 2]>,
    ) {
        self.scene = Some(scene);
        self.entries = entries;
        self.viewport =
            viewport.map(|[width, height]| [width.round() as u32, height.round() as u32]);
    }

    fn verify_scene(&self) -> Result<(), String> {
        if let Some(expected) = self.expected_scene
            && self.scene != Some(expected)
        {
            return Err(format!(
                "expected scene {}, observed {}",
                expected.name(),
                self.scene.map_or("unobserved", Scene::name)
            ));
        }
        if let Some(expected) = self.expected_entries
            && self.entries != Some(expected)
        {
            return Err(format!(
                "expected {expected} listed entries, observed {:?}",
                self.entries
            ));
        }
        if let Some(expected) = self.expected_viewport
            && self.viewport != Some(expected)
        {
            return Err(format!(
                "expected viewport {}x{}, observed {:?}",
                expected[0], expected[1], self.viewport
            ));
        }
        Ok(())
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
        if self.started.elapsed() < FIRST_STEP
            || self.last_step.elapsed() < STEP_GAP
            || self.frames_since_step < STEP_FRAMES
        {
            return;
        }
        // Like a user, the script waits for work started by the previous step (bounded), so
        // slow machines don't drop input that targets a listing that hasn't arrived yet.
        if self
            .busy_since
            .is_some_and(|since| since.elapsed() < BUSY_LIMIT)
        {
            return;
        }
        self.next_step += 1;
        self.last_step = Instant::now();
        self.frames_since_step = 0;
        match step {
            Step::HoverFiles(files) => self.hovered = files.clone(),
            Step::DropFiles => {
                raw.hovered_files.clear();
                raw.dropped_files = std::mem::take(&mut self.hovered)
                    .into_iter()
                    .map(|p| Arc::new(ScriptFile(p)) as egui::DroppedFileHandle)
                    .collect();
            }
            Step::Events(events) => match &mut self.window_events {
                Some(queued) => queued.extend(events.iter().cloned()),
                None => raw.events.extend(events.iter().cloned()),
            },
            Step::ToWindow => self.window_events = Some(Vec::new()),
        }
    }

    /// Input a `window` step sent to the newest extra window, for it to take while drawing.
    pub fn take_window_events(&mut self) -> Vec<Event> {
        self.window_events
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Notes whether dialogs draw in the main window.
    pub(crate) fn observe_dialogs(&mut self, in_main: bool) {
        self.dialogs_in_main = Some(in_main);
    }

    fn ready(&self) -> bool {
        self.next_step == self.steps.len()
            && self.started.elapsed() >= self.delay
            && self.frames_since_step >= STEP_FRAMES
            && (self.steps.is_empty() || self.last_step.elapsed() >= SETTLE)
    }

    /// Signals one managed close after the accepted image; never bypasses live app owners.
    pub fn tick(&mut self, ctx: &egui::Context, busy: bool) -> bool {
        if self.done {
            return false;
        }
        self.busy_since = busy.then(|| self.busy_since.unwrap_or_else(Instant::now));
        self.frames_since_step = self.frames_since_step.saturating_add(1);
        if self.error.is_some() {
            return self.finish(None, false);
        }
        // A blinking caret would make otherwise identical scenes differ between runs.
        ctx.all_styles_mut(|style| style.visuals.text_cursor.blink = false);
        let arrived = self
            .arrived
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let ready = self.ready();
        if ready && self.ready_since.is_none() {
            self.ready_since = Some(Instant::now());
        }
        if busy
            && self
                .ready_since
                .is_some_and(|at| at.elapsed() >= BUSY_LIMIT)
        {
            self.busy_timeout = true;
        }
        let waiting = busy && !self.busy_timeout;
        if ready
            && !waiting
            && let Err(error) = self.verify_scene()
        {
            self.error = Some(error);
            return self.finish(None, false);
        }
        if waiting {
            // Frames drawn while work is in flight never count towards stability.
            self.previous = None;
        }
        if let Some(image) = arrived.filter(|_| !waiting) {
            let stable = self.previous.as_ref().is_some_and(|prev| **prev == *image);
            if stable || self.attempts >= MAX_ATTEMPTS {
                return self.finish(Some(&image), stable);
            }
            self.previous = Some(image);
            self.next_capture = Some(Instant::now() + RECAPTURE);
        }
        if waiting && self.next_capture.is_none() && self.attempts > 0 {
            self.next_capture = Some(Instant::now() + RECAPTURE);
        }
        if ready
            && !waiting
            && let Some(at) = self.next_capture
            && Instant::now() >= at
        {
            self.next_capture = None;
            self.attempts += 1;
            let (slot, ctx2) = (self.arrived.clone(), ctx.clone());
            let cb = ScreenshotCallback::new(move |image: Arc<ColorImage>| {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(image);
                ctx2.request_repaint();
            });
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(cb));
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        false
    }

    fn finish(&mut self, image: Option<&ColorImage>, stable: bool) -> bool {
        self.done = true;
        if let Some(image) = image
            && let Err(e) = write_bmp(&self.out, image)
        {
            self.error = Some(format!("snapshot write failed: {e}"));
        }
        let mut report = format!(
            "steps={}\ninjected={}\nattempts={}\nidle={}\nstable={stable}\nrenderer={}\nscene={}\nentries={}\nviewport={}\ndialogs={}\n",
            self.steps.len(),
            self.next_step,
            self.attempts,
            !self.busy_timeout,
            self.renderer,
            self.scene.map_or("unobserved", Scene::name),
            self.entries
                .map_or_else(|| "unavailable".into(), |count| count.to_string()),
            self.viewport.map_or_else(
                || "unavailable".into(),
                |[width, height]| format!("{width}x{height}")
            ),
            match self.dialogs_in_main {
                Some(true) => "main",
                Some(false) => "window",
                None => "unobserved",
            },
        );
        if let Some(error) = &self.error {
            eprintln!("LUCIS_ROVER_TEST_KEYS: {error}");
            report.push_str(&format!("error={error}\n"));
        }
        if let Err(e) = std::fs::write(self.out.with_extension("report.txt"), report) {
            eprintln!("snapshot report failed: {e}");
        }
        true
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

    struct Root(PathBuf);
    impl Root {
        fn new(tag: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "lucis-snapshot-{tag}-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Root {
        fn drop(&mut self) {
            for name in ["owned.bmp", "owned.report.txt"] {
                if let Err(error) = std::fs::remove_file(self.0.join(name))
                    && error.kind() != io::ErrorKind::NotFound
                {
                    eprintln!("Owned snapshot cleanup failed: {error}");
                }
            }
            if let Err(error) = std::fs::remove_dir(&self.0) {
                eprintln!("Owned snapshot directory cleanup failed: {error}");
            }
        }
    }

    fn requested(output: &egui::FullOutput) -> Option<ScreenshotCallback> {
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .find_map(|command| match command {
                ViewportCommand::Screenshot(callback) => Some(callback.clone()),
                _ => None,
            })
    }

    fn frame(ctx: &egui::Context, snapshot: &mut Snapshot) -> (bool, egui::FullOutput) {
        let mut closed = false;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            closed = snapshot.tick(ui.ctx(), false)
        });
        output.textures_delta.clear();
        (closed, output)
    }

    #[test]
    fn clicks_settle_the_pointer_first_and_bad_steps_are_rejected() {
        let steps = parse_script("click:10,20|ctrl+p|text:x").unwrap();
        assert_eq!(steps.len(), 5);
        let Step::Events(first) = &steps[0] else {
            panic!("expected events")
        };
        assert!(matches!(first[..], [Event::PointerMoved(_)]));
        let Step::Events(press) = &steps[1] else {
            panic!("expected events")
        };
        assert!(
            press
                .iter()
                .any(|e| matches!(e, Event::PointerButton { pressed: true, .. }))
        );
        assert!(parse_script("ctrl+nokey").is_err());
        assert!(parse_script("click:1").is_err());
    }

    #[test]
    fn input_after_a_window_step_waits_for_the_extra_window() {
        let mut snapshot = Snapshot::new(
            PathBuf::from("unused.bmp"),
            "window|ctrl+comma",
            Duration::ZERO,
        );
        snapshot.started -= FIRST_STEP;
        for _ in 0..2 {
            snapshot.last_step -= STEP_GAP;
            snapshot.frames_since_step = STEP_FRAMES;
            let mut raw = egui::RawInput::default();
            snapshot.inject(&mut raw);
            assert!(raw.events.is_empty());
        }
        assert!(!snapshot.take_window_events().is_empty());
        assert!(snapshot.take_window_events().is_empty());
    }

    #[test]
    fn a_bad_script_closes_without_capturing_and_reports_the_error() {
        let root = Root::new("bad");
        let out = root.0.join("owned.bmp");
        let mut snapshot = Snapshot::new(out.clone(), "bogus+key", Duration::ZERO);
        let ctx = egui::Context::default();
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(closed && requested(&output).is_none() && !out.exists());
        let report = std::fs::read_to_string(root.0.join("owned.report.txt")).unwrap();
        assert!(report.contains("error=can't parse step"), "{report}");
    }

    #[test]
    fn captures_wait_while_the_app_reports_listing_or_icon_work() {
        let root = Root::new("busy");
        let mut snapshot = Snapshot::new(root.0.join("owned.bmp"), "", Duration::ZERO);
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                assert!(!snapshot.tick(ui.ctx(), true));
            });
            output.textures_delta.clear();
            assert!(
                requested(&output).is_none(),
                "captured while work was in flight"
            );
        }
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(!closed && requested(&output).is_some());
    }

    #[test]
    fn scripted_steps_wait_for_work_started_by_the_previous_step() {
        let root = Root::new("pacing");
        let mut snapshot = Snapshot::new(
            root.0.join("owned.bmp"),
            "enter|enter|enter",
            Duration::ZERO,
        );
        let ctx = egui::Context::default();
        let elapsed = |snapshot: &mut Snapshot| {
            let past = Instant::now() - FIRST_STEP - STEP_GAP;
            snapshot.started = past;
            snapshot.last_step = past;
        };
        let inject = |snapshot: &mut Snapshot| {
            let mut raw = egui::RawInput::default();
            snapshot.inject(&mut raw);
            !raw.events.is_empty()
        };
        let tick = |snapshot: &mut Snapshot, busy| {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                assert!(!snapshot.tick(ui.ctx(), busy));
            });
            output.textures_delta.clear();
        };
        elapsed(&mut snapshot);
        assert!(inject(&mut snapshot), "the first step was held while idle");
        // Slow frame: the step's own frame ends before the work it requested has started.
        tick(&mut snapshot, false);
        elapsed(&mut snapshot);
        assert!(
            !inject(&mut snapshot),
            "a step was injected before the previous step's work could be observed"
        );
        tick(&mut snapshot, true);
        elapsed(&mut snapshot);
        assert!(
            !inject(&mut snapshot),
            "a step was injected while work was in flight"
        );
        assert_eq!(snapshot.next_step, 1);
        tick(&mut snapshot, false);
        assert!(
            inject(&mut snapshot),
            "the step was not resumed after the work finished"
        );

        let mut stuck = Snapshot::new(root.0.join("owned.bmp"), "enter", Duration::ZERO);
        tick(&mut stuck, true);
        stuck.busy_since = Some(Instant::now() - BUSY_LIMIT);
        elapsed(&mut stuck);
        assert!(
            inject(&mut stuck),
            "permanently busy work blocked the script forever"
        );
    }

    #[test]
    fn valid_keys_cannot_pass_with_the_wrong_scene_or_a_failed_listing() {
        let root = Root::new("assertions");
        let out = root.0.join("owned.bmp");
        let mut snapshot = Snapshot::new(out.clone(), "", Duration::ZERO);
        snapshot.expected_scene = Some(Scene::Settings);
        snapshot.observe(Scene::Main, Some(3), None);
        let ctx = egui::Context::default();
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(closed && requested(&output).is_none() && !out.exists());
        let report = std::fs::read_to_string(out.with_extension("report.txt")).unwrap();
        assert!(report.contains("error=expected scene settings, observed main"));

        let mut snapshot = Snapshot::new(out.clone(), "", Duration::ZERO);
        snapshot.expected_scene = Some(Scene::Main);
        snapshot.expected_entries = Some(3);
        snapshot.observe(Scene::Main, None, None);
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(closed && requested(&output).is_none() && !out.exists());
        snapshot.observe(Scene::Main, Some(2), None);
        assert!(snapshot.verify_scene().is_err());
        snapshot.observe(Scene::Main, Some(3), None);
        assert!(snapshot.verify_scene().is_ok());
        assert!(Scene::parse("unknown").is_err());
    }

    #[test]
    fn narrow_viewport_is_verified_from_the_observed_window() {
        let mut snapshot = Snapshot::new(PathBuf::from("unused.bmp"), "", Duration::ZERO);
        snapshot.expected_scene = Some(Scene::About);
        snapshot.expected_viewport = Some([640, 400]);
        snapshot.observe(Scene::About, Some(3), Some([640.0, 400.0]));
        assert!(snapshot.verify_scene().is_ok());
        snapshot.observe(Scene::About, Some(3), Some([1200.0, 760.0]));
        assert!(snapshot.verify_scene().is_err());
    }

    #[test]
    fn a_capture_is_accepted_only_after_two_identical_frames_and_closes_once() {
        let root = Root::new("stable");
        let out = root.0.join("owned.bmp");
        let mut snapshot = Snapshot::new(out.clone(), "", Duration::ZERO);
        let ctx = egui::Context::default();
        let deliver = |snapshot: &mut Snapshot, color| loop {
            let (closed, output) = frame(&ctx, snapshot);
            assert!(!closed);
            if let Some(callback) = requested(&output) {
                callback.complete(Arc::new(ColorImage::filled([2, 2], color)));
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        deliver(&mut snapshot, egui::Color32::RED);
        deliver(&mut snapshot, egui::Color32::GREEN);
        assert!(!out.exists(), "an unstable frame was accepted");
        deliver(&mut snapshot, egui::Color32::GREEN);
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(closed && out.is_file());
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Close))
        );
        let report = std::fs::read_to_string(root.0.join("owned.report.txt")).unwrap();
        assert!(
            report.contains("attempts=3") && report.contains("stable=true"),
            "{report}"
        );
        let (closed, output) = frame(&ctx, &mut snapshot);
        assert!(!closed && requested(&output).is_none());
    }
}
