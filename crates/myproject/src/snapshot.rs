//! Self-screenshot for smoke tests: `MYPROJECT_SNAPSHOT=out.bmp` captures the rendered frame a few
//! seconds after startup and exits. Needed because PrintWindow can't capture OpenGL surfaces.

use std::{
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, ScreenshotCallback, ViewportCommand};

const DELAY: Duration = Duration::from_secs(3);

pub struct Snapshot {
    out: PathBuf,
    started: Instant,
    requested: bool,
}

impl Snapshot {
    pub fn from_env() -> Option<Self> {
        std::env::var_os("MYPROJECT_SNAPSHOT").map(|out| Self {
            out: out.into(),
            started: Instant::now(),
            requested: false,
        })
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if !self.requested && self.started.elapsed() >= DELAY {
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
