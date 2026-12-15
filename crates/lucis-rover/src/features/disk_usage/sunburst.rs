//! Sunburst slice layout, hit-testing, colours and painting.

use super::{
    state::{CATS, Cat, ColorBy, Summary},
    view::{Act, DiskUsage, context_menu},
};
use crate::theme::{self, Theme};
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_ops::du::Node;
use std::time::SystemTime;

/// Folders this many levels below the zoomed-in one fill the sunburst; deeper ones aren't drawn.
pub(super) const RINGS: usize = 6;

/// Slices thinner than this (radians) are left out, with everything inside them.
pub(super) const MIN_SWEEP: f32 = 0.004;

/// One slice of the sunburst: the node at `path`, in ring `depth` (1 = innermost), from angle
/// `a0` to `a1` (radians clockwise from 12 o'clock).
pub(super) struct Seg {
    pub(super) path: Vec<usize>,
    pub(super) depth: usize,
    pub(super) a0: f32,
    pub(super) a1: f32,
    /// Main file category below this slice and its share of the bytes.
    pub(super) cat: Cat,
    pub(super) cat_share: f32,
    /// Newest modification time below this slice.
    pub(super) newest: Option<SystemTime>,
    /// Share of the zoomed-in folder's size.
    pub(super) share: f32,
}

pub(super) fn segs(
    node: &Node,
    path: &[usize],
    a0: f32,
    a1: f32,
    depth: usize,
    total: u64,
    out: &mut Vec<Seg>,
) {
    if node.size == 0 {
        return;
    }
    let mut a = a0;
    for (i, c) in node.children.iter().enumerate() {
        let sweep = (a1 - a0) * (c.size as f64 / node.size as f64) as f32;
        if sweep >= MIN_SWEEP {
            let p = [path, &[i]].concat();
            if c.is_dir() && depth < RINGS {
                segs(c, &p, a, a + sweep, depth + 1, total, out);
            }
            let mut sum = Summary::default();
            sum.add(c);
            let (cat, cat_share) = sum.main();
            out.push(Seg {
                path: p,
                depth,
                a0: a,
                a1: a + sweep,
                cat,
                cat_share,
                newest: sum.newest,
                share: (c.size as f64 / total.max(1) as f64) as f32,
            });
        }
        a += sweep;
    }
}

impl Cat {
    pub(super) fn color(self) -> Color32 {
        let v = match self {
            Cat::Video => 0xE5534B,
            Cat::Images => 0x3FB950,
            Cat::Audio => 0xDB61A2,
            Cat::Documents => 0x4C9AFF,
            Cat::Archives => 0xA371F7,
            Cat::DiskImages => 0xF0883E,
            Cat::Code => 0x2DB5A8,
            Cat::Apps => 0xD4A72C,
            Cat::Other => 0x8B949E,
        };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
}

pub(super) fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Blue (a sliver of this folder) → red (a fifth or more), on a log scale.
pub(super) fn heat(share: f32) -> Color32 {
    const STOPS: [u32; 5] = [0x388BFD, 0x2DB5A8, 0xD4A72C, 0xF0883E, 0xE5534B];
    let pc = (share * 100.0).max(0.1);
    let x = ((pc.log10() + 1.0) / (20f32.log10() + 1.0)).clamp(0.0, 1.0);
    let f = x * (STOPS.len() - 1) as f32;
    let i = (f as usize).min(STOPS.len() - 2);
    theme::mix(rgb(STOPS[i]), rgb(STOPS[i + 1]), f - i as f32)
}

pub(super) const AGES: [(u64, &str, u32); 5] = [
    (7, "Changed this week", 0x3FB950),
    (31, "Changed this month", 0x8DD06A),
    (365, "Changed this year", 0xD4A72C),
    (3 * 365, "Changed 1–3 years ago", 0xF0883E),
    (u64::MAX, "Untouched for 3+ years", 0xE5534B),
];

pub(super) fn age_days(t: Option<SystemTime>) -> Option<u64> {
    let t = t?;
    Some(
        SystemTime::now()
            .duration_since(t)
            .map_or(0, |d| d.as_secs() / 86_400),
    )
}

pub(super) fn age_color(t: Option<SystemTime>) -> Color32 {
    match age_days(t) {
        Some(d) => rgb(AGES
            .iter()
            .find(|(max, ..)| d < *max)
            .map_or(0xE5534B, |a| a.2)),
        None => rgb(0x8B949E),
    }
}

pub(super) fn age_text(t: Option<SystemTime>) -> String {
    match age_days(t) {
        None => "unknown".into(),
        Some(0) => "today".into(),
        Some(1) => "yesterday".into(),
        Some(d) if d < 60 => format!("{d} days ago"),
        Some(d) if d < 730 => format!("{} months ago", d / 30),
        Some(d) => format!("{} years ago", d / 365),
    }
}

/// Darker towards the outside so the rings stay apart.
pub(super) fn shade(c: Color32, depth: usize) -> Color32 {
    let f = (1.0 - 0.07 * (depth as f32 - 1.0)).max(0.62);
    let m = |v: u8| (v as f32 * f) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

pub(super) fn seg_color(s: &Seg, by: ColorBy, t: &Theme) -> Color32 {
    let c = match by {
        ColorBy::Type => {
            let c = s.cat.color();
            // Mixed folders fade towards grey: the stronger the colour, the purer the content.
            let mixed = ((0.6 - s.cat_share) / 0.6).clamp(0.0, 1.0) * 0.75;
            theme::mix(c, t.muted, mixed)
        }
        ColorBy::Size => heat(s.share),
        ColorBy::Age => age_color(s.newest),
    };
    shade(c, s.depth)
}

/// Swatches explaining the colours, top-left of the chart.
pub(super) fn legend(p: &egui::Painter, area: Rect, d: &DiskUsage, t: &Theme) {
    let rows: Vec<(Color32, String)> = match d.color_by {
        ColorBy::Type => {
            let total: u64 = d.legend.bytes.iter().sum::<u64>().max(1);
            let mut v: Vec<(u64, Cat)> = CATS
                .iter()
                .enumerate()
                .map(|(i, c)| (d.legend.bytes[i], *c))
                .filter(|(b, _)| *b > 0)
                .collect();
            v.sort_by_key(|a| std::cmp::Reverse(a.0));
            v.into_iter()
                .take(8)
                .map(|(b, c)| {
                    let pc = b as f64 * 100.0 / total as f64;
                    (
                        c.color(),
                        format!("{}  {pc:.0}%  {}", c.label(), format_size(b)),
                    )
                })
                .collect()
        }
        ColorBy::Size => [
            (0.002, "under 1% of this folder"),
            (0.02, "1–5%"),
            (0.08, "5–15%"),
            (0.25, "over 15%"),
        ]
        .into_iter()
        .map(|(s, l)| (heat(s), l.to_owned()))
        .collect(),
        ColorBy::Age => AGES
            .iter()
            .map(|(_, l, c)| (rgb(*c), (*l).to_owned()))
            .collect(),
    };
    let font = FontId::proportional(t.small());
    let line = t.small() + 6.0;
    let width = rows
        .iter()
        .map(|(_, l)| p.layout_no_wrap(l.clone(), font.clone(), t.text).size().x)
        .fold(0.0, f32::max);
    let panel = Rect::from_min_size(
        area.min + Vec2::splat(4.0),
        Vec2::new(width + 28.0, rows.len() as f32 * line + 10.0),
    );
    p.rect_filled(panel, 6.0, t.surface_bg.gamma_multiply(0.85));
    let mut y = area.top() + 10.0;
    let x = area.left() + 10.0;
    for (c, label) in rows {
        let sw = Rect::from_min_size(Pos2::new(x, y + 2.0), Vec2::splat(10.0));
        p.rect_filled(sw, 2.0, c);
        p.text(
            Pos2::new(x + 16.0, y),
            Align2::LEFT_TOP,
            label,
            font.clone(),
            t.text,
        );
        y += line;
    }
}

/// Point at `radius` and `angle` (clockwise from 12 o'clock) around `c`.
pub(super) fn polar(c: Pos2, radius: f32, angle: f32) -> Pos2 {
    let a = angle - std::f32::consts::FRAC_PI_2;
    c + Vec2::new(a.cos(), a.sin()) * radius
}

/// The outline of a ring slice, for filling and for outlines.
pub(super) fn sector(c: Pos2, ri: f32, ro: f32, a0: f32, a1: f32) -> (Vec<Pos2>, Vec<Pos2>) {
    let n = ((a1 - a0) * ro / 4.0).ceil().clamp(1.0, 256.0) as usize;
    let at = |k: usize| a0 + (a1 - a0) * k as f32 / n as f32;
    let outer = (0..=n).map(|k| polar(c, ro, at(k))).collect();
    let inner = (0..=n).map(|k| polar(c, ri, at(k))).collect();
    (inner, outer)
}

pub(super) fn fill_sector(mesh: &mut egui::Mesh, inner: &[Pos2], outer: &[Pos2], color: Color32) {
    let base = mesh.vertices.len() as u32;
    for (i, o) in inner.iter().zip(outer) {
        mesh.colored_vertex(*i, color);
        mesh.colored_vertex(*o, color);
    }
    for k in 0..inner.len().saturating_sub(1) as u32 {
        let i = base + 2 * k;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
}

pub(super) fn outline(inner: &[Pos2], outer: &[Pos2]) -> Vec<Pos2> {
    outer
        .iter()
        .copied()
        .chain(inner.iter().rev().copied())
        .collect()
}

/// What the pointer is over: `None` outside, `Some(None)` the centre, `Some(Some(i))` a slice.
pub(super) fn sun_hit(
    segs: &[Seg],
    c: Pos2,
    r0: f32,
    ring: f32,
    pos: Pos2,
) -> Option<Option<usize>> {
    let v = pos - c;
    let d = v.length();
    if d < r0 {
        return Some(None);
    }
    let depth = ((d - r0) / ring) as usize + 1;
    let angle = (v.y.atan2(v.x) + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
    segs.iter()
        .position(|s| s.depth == depth && angle >= s.a0 && angle < s.a1)
        .map(Some)
}

pub(super) fn sunburst(
    ui: &mut Ui,
    d: &mut DiskUsage,
    t: &Theme,
    show_recycle_bin_controls: bool,
    act: &mut Option<Act>,
    height: f32,
) {
    let (area, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
    let key = (d.state.focus.clone(), d.state.version);
    if d.segs_for.as_ref() != Some(&key) {
        d.segs.clear();
        if let Some(node) = d.state.focus_node() {
            let mut out = Vec::new();
            segs(
                node,
                &d.state.focus,
                0.0,
                std::f32::consts::TAU,
                1,
                node.size,
                &mut out,
            );
            let mut legend = Summary::default();
            legend.add(node);
            d.segs = out;
            d.legend = legend;
        }
        d.segs_for = Some(key);
    }
    let Some(tree) = &d.state.tree else { return };
    let p = ui.painter_at(area);
    p.rect_filled(area, 4.0, t.surface_bg);
    let c = area.center();
    let radius = (area.width().min(area.height()) / 2.0 - 10.0).max(40.0);
    let rings = d.segs.iter().map(|s| s.depth).max().unwrap_or(1);
    let r0 = radius * 0.2;
    let ring = (radius - r0) / rings as f32;
    let hover = r
        .hover_pos()
        .and_then(|pos| sun_hit(&d.segs, c, r0, ring, pos));
    let name_of = |path: &[usize]| tree.at(path).map(|n| n.name.as_str()).unwrap_or("");

    let mut mesh = egui::Mesh::default();
    let mut marks = Vec::new();
    for (i, s) in d.segs.iter().enumerate() {
        let ri = r0 + ring * (s.depth - 1) as f32 + 0.5;
        let ro = r0 + ring * s.depth as f32 - 0.5;
        // A hairline gap between neighbours.
        let gap = (0.6 / ro).min((s.a1 - s.a0) * 0.2);
        let (inner, outer) = sector(c, ri, ro, s.a0 + gap / 2.0, s.a1 - gap / 2.0);
        let mut color = seg_color(s, d.color_by, t);
        let hovered = hover == Some(Some(i));
        if hovered {
            color = color.gamma_multiply(1.25);
        }
        fill_sector(&mut mesh, &inner, &outer, color);
        if hovered || d.state.selected.as_deref() == Some(&s.path) {
            let stroke = if hovered {
                Stroke::new(1.5, Color32::WHITE)
            } else {
                Stroke::new(2.0, t.accent)
            };
            marks.push(egui::Shape::closed_line(outline(&inner, &outer), stroke));
        }
    }
    p.add(egui::Shape::mesh(mesh));
    p.extend(marks);
    legend(&p, area, d, t);

    // Names on slices with room for them.
    let font = FontId::proportional(t.small());
    for s in &d.segs {
        let mid_r = r0 + ring * (s.depth as f32 - 0.5);
        let arc = mid_r * (s.a1 - s.a0);
        if ring < t.small() + 4.0 || arc < 40.0 {
            continue;
        }
        let bg = seg_color(s, d.color_by, t);
        let ink = if 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32 > 150.0 {
            Color32::from_gray(20)
        } else {
            Color32::WHITE
        };
        let galley = p.layout_no_wrap(name_of(&s.path).to_owned(), font.clone(), ink);
        if galley.size().x + 8.0 > arc.min(ring * 2.5) {
            continue;
        }
        let at = polar(c, mid_r, (s.a0 + s.a1) / 2.0) - galley.size() / 2.0;
        p.galley(at, galley, ink);
    }

    // The zoomed-in folder in the middle; clicking it goes up.
    let center_hover = hover == Some(None);
    let fill = if center_hover && !d.state.focus.is_empty() {
        t.hover
    } else {
        t.surface
    };
    p.circle(c, r0 - 1.0, fill, Stroke::new(1.0, t.line));
    if let Some(node) = d.state.focus_node() {
        let title = if d.state.focus.is_empty() {
            d.state.root.display().to_string()
        } else {
            node.name.clone()
        };
        let w = r0 * 1.8;
        let g1 = p.layout(
            title,
            FontId::new(t.small(), crate::fonts::semibold()),
            t.text,
            w,
        );
        let g2 = p.layout_no_wrap(
            format_size(node.size),
            FontId::proportional(t.small()),
            t.muted,
        );
        let h = g1.size().y + g2.size().y;
        let top = c.y - h / 2.0;
        let x1 = c.x - g1.size().x / 2.0;
        let x2 = c.x - g2.size().x / 2.0;
        let y2 = top + g1.size().y;
        p.galley(Pos2::new(x1, top), g1, t.text);
        p.galley(Pos2::new(x2, y2), g2, t.muted);
    }

    match hover {
        Some(None) => {
            if !d.state.focus.is_empty() {
                r.clone().on_hover_text_at_pointer("Up one folder");
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if r.clicked() {
                    *act = Some(Act::Up);
                }
            }
        }
        Some(Some(i)) => {
            let path = d.segs[i].path.clone();
            let (cat, cat_share, newest) = (d.segs[i].cat, d.segs[i].cat_share, d.segs[i].newest);
            if let Some(n) = tree.at(&path) {
                let (name, size, files, is_dir) = (n.name.clone(), n.size, n.files, n.is_dir());
                let full = d.state.path_of(&path);
                let share = d
                    .state
                    .focus_node()
                    .filter(|f| f.size > 0)
                    .map(|f| size as f64 * 100.0 / f.size as f64);
                r.clone().on_hover_ui_at_pointer(|ui| {
                    ui.label(RichText::new(name).strong());
                    if let Some(full) = &full {
                        ui.label(RichText::new(full.display().to_string()).small());
                    }
                    let mut line = format!(
                        "{} · {files} file{}",
                        format_size(size),
                        if files == 1 { "" } else { "s" }
                    );
                    if let Some(pc) = share {
                        line.push_str(&format!(" · {pc:.1}%"));
                    }
                    ui.label(line);
                    let kind = if is_dir {
                        format!(
                            "Mostly {} ({:.0}%)",
                            cat.label().to_lowercase(),
                            cat_share * 100.0
                        )
                    } else {
                        cat.label().to_owned()
                    };
                    ui.label(format!("{kind} · newest change {}", age_text(newest)));
                });
                if r.double_clicked() && is_dir {
                    *act = Some(Act::Zoom(path));
                } else if r.clicked() {
                    *act = Some(Act::Select(path));
                } else if r.secondary_clicked() {
                    d.state.menu = Some(path.clone());
                    *act = Some(Act::Select(path));
                }
            }
        }
        None => {}
    }
    if let Some(path) = d.state.menu.clone()
        && let Some(n) = d.state.tree.as_ref().and_then(|tr| tr.at(&path))
    {
        context_menu(&r, d, &path, n, show_recycle_bin_controls, act);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_ops::du::Kind;
    use std::f32::consts::TAU;

    fn node(name: &str, kind: Kind, size: u64, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            kind,
            size,
            files: 1,
            modified: None,
            children,
        }
    }

    #[test]
    fn sunburst_slices_share_the_circle_by_size() {
        let root = node(
            "root",
            Kind::Dir,
            100,
            vec![
                node(
                    "a",
                    Kind::Dir,
                    75,
                    vec![node("x.mp4", Kind::File, 75, vec![])],
                ),
                node("b.zip", Kind::File, 25, vec![]),
                node("tiny", Kind::File, 0, vec![]),
            ],
        );
        let mut out = Vec::new();
        segs(&root, &[], 0.0, TAU, 1, 100, &mut out);
        let find = |p: &[usize]| out.iter().find(|s| s.path == p).unwrap();
        let (a, b, x) = (find(&[0]), find(&[1]), find(&[0, 0]));
        assert!((a.a1 - a.a0 - TAU * 0.75).abs() < 1e-4);
        assert!((b.a0 - a.a1).abs() < 1e-4 && (b.a1 - TAU).abs() < 1e-4);
        assert_eq!((x.depth, x.a0, x.a1), (2, a.a0, a.a1));
        // Colours come from what's inside: the folder is all video, the file an archive.
        assert_eq!((a.cat, a.cat_share, a.share), (Cat::Video, 1.0, 0.75));
        assert_eq!(b.cat, Cat::Archives);
        assert!(heat(0.001) != heat(0.5));
        let mut mixed = Summary::default();
        mixed.add(&node(
            "m",
            Kind::Dir,
            10,
            vec![
                node("p.jpg", Kind::File, 6, vec![]),
                node("q.pdf", Kind::File, 4, vec![]),
            ],
        ));
        assert_eq!(mixed.main(), (Cat::Images, 0.6));
        assert!(!out.iter().any(|s| s.path == [2]));

        let c = Pos2::new(100.0, 100.0);
        // Straight down (6 o'clock) is half way round: inside "a", first ring.
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(100.0, 125.0)),
            Some(Some(out.iter().position(|s| s.path == [0]).unwrap()))
        );
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(101.0, 101.0)),
            Some(None)
        );
        // 10 o'clock is in "b" (the last quarter).
        assert_eq!(
            sun_hit(&out, c, 10.0, 20.0, Pos2::new(85.0, 92.0)),
            Some(Some(out.iter().position(|s| s.path == [1]).unwrap()))
        );
    }
}
