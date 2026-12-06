use crate::services::wake::Wake;

pub(crate) fn wake(ctx: &egui::Context) -> Wake {
    let ctx = ctx.clone();
    Wake::new(move |delay| ctx.request_repaint_after(delay))
}
