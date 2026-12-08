//! File/folder/content-result tooltip composition.

use super::{
    context::{ItemPaint, ListEnv, NameLayout},
    entry::file_tip,
    menus::Outcome,
};
use crate::services::snippets::Snippet;
use egui::Response;
use lucis_rover_core::format::format_time;

pub(super) fn tooltip(
    resp: Response,
    item: &ItemPaint<'_>,
    name: NameLayout,
    env: &mut ListEnv<'_>,
    out: &mut Outcome,
) -> Response {
    let content_terms = env.content_terms;
    let tips_on = env.settings.folder_tips;
    let ItemPaint {
        e,
        renaming,
        hovered,
        ..
    } = *item;
    let elided = name.elided;
    if hovered && !renaming && !e.is_dir && !content_terms.is_empty() {
        let line = match env.snippets.request(&e.path, content_terms) {
            None => "Reading…".to_owned(),
            Some(Snippet::NoMatch) => "No matching line (the match may be in metadata).".to_owned(),
            Some(Snippet::Line(line) | Snippet::Error(line)) => line.clone(),
        };
        resp.on_hover_text(format!("{}\n\n{line}", e.display_name))
    } else if tips_on && hovered && !renaming {
        if e.is_dir {
            out.tip = Some(e.path.clone());
            let tip = env.tips.get(&e.path);
            let text = match tip {
                Some(Some(t)) => t.to_owned(),
                _ => "Calculating size…".to_owned(),
            };
            let mut full_text = String::new();
            if elided {
                full_text.push_str(&e.display_name);
                full_text.push('\n');
            }
            if let Some(m) = e.modified {
                full_text.push_str(&format!("Date modified: {}\n", format_time(m)));
            }
            full_text.push_str(&text);
            resp.on_hover_text(full_text)
        } else {
            let tip = file_tip(e);
            resp.on_hover_text(if elided {
                format!("{}\n{tip}", e.display_name)
            } else {
                tip
            })
        }
    } else if elided {
        resp.on_hover_text(&e.display_name)
    } else {
        resp
    }
}
