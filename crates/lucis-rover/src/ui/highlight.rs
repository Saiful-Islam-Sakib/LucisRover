//! Renderer adapter for syntax spans.

use eframe::egui::{
    Color32, FontId,
    text::{LayoutJob, TextFormat},
};

pub(crate) use crate::services::highlight::{Span, line_spans, spans};

/// A layout job for `text` coloured by `spans`; anything past the last span is `plain`.
pub(crate) fn job(text: &str, spans: &[Span], font: FontId, plain: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let format = |color, italics| TextFormat {
        font_id: font.clone(),
        color,
        italics,
        ..Default::default()
    };
    let mut end = 0;
    for span in spans {
        if let Some(piece) = text.get(span.range.clone()) {
            let [r, g, b] = span.color;
            job.append(piece, 0.0, format(Color32::from_rgb(r, g, b), span.italic));
            end = span.range.end;
        }
    }
    if end < text.len() {
        job.append(&text[end..], 0.0, format(plain, false));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_preserves_span_style_and_unhighlighted_tail() {
        let plain = Color32::GRAY;
        let spans = [Span {
            range: 0..4,
            color: [17, 44, 81],
            italic: true,
        }];
        let job = job("code tail", &spans, FontId::monospace(12.0), plain);
        assert_eq!(job.sections.len(), 2);
        assert_eq!(job.sections[0].format.color, Color32::from_rgb(17, 44, 81));
        assert!(job.sections[0].format.italics);
        assert_eq!(job.sections[1].format.color, plain);
        assert!(!job.sections[1].format.italics);
    }
}
