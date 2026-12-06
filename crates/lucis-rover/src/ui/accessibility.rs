use eframe::egui::{self, accesskit::Role};

pub(crate) fn set_node(
    ui: &egui::Ui,
    id: egui::Id,
    role: Role,
    label: impl Into<String>,
    selected: Option<bool>,
    expanded: Option<bool>,
) {
    let label = label.into();
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(role);
        node.set_label(label);
        if let Some(selected) = selected {
            node.set_selected(selected);
        } else {
            node.clear_selected();
        }
        if let Some(expanded) = expanded {
            node.set_expanded(expanded);
        } else {
            node.clear_expanded();
        }
    });
}
