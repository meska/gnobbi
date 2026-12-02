//! Test hook GNOBBI_EGUI_A11Y_DUMP=<file.json>: the AccessKit tree of the screen, written next to the GNOBBI_EGUI_SHOT screenshot.
use eframe::egui::accesskit::{Role, TreeUpdate};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Ids are strings (u64 does not survive a JSON double); nodes are sorted by id. Rectangles are logical points (the unit of the screenshot divided by `pixels_per_point`); `parent` is null for the root.
/// Password values are never written, whatever the widget reports.
pub fn to_json(tree: &TreeUpdate, pixels_per_point: f32, window: (f32, f32)) -> Value {
    let parents: HashMap<u64, u64> = tree.nodes.iter().flat_map(|(id, n)| n.children().iter().map(move |c| (c.0, id.0))).collect();
    let mut sorted: Vec<_> = tree.nodes.iter().collect();
    sorted.sort_by_key(|(id, _)| id.0);
    let nodes: Vec<Value> = sorted.into_iter().map(|(id, n)| {
        let r = n.bounds().map(|b| json!({ "x": b.x0, "y": b.y0, "w": b.x1 - b.x0, "h": b.y1 - b.y0 }));
        let value = if n.role() == Role::PasswordInput { None } else { n.value() };
        json!({
            "id": id.0.to_string(), "role": format!("{:?}", n.role()), "label": n.label(), "value": value, "rect": r,
            "parent": parents.get(&id.0).map(|p| p.to_string()), "disabled": n.is_disabled(), "selected": n.is_selected(),
        })
    }).collect();
    json!({ "pixels_per_point": pixels_per_point, "window": { "w": window.0, "h": window.1 }, "nodes": nodes })
}
