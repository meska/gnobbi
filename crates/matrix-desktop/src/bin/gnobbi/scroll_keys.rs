//! PageUp, PageDown, Home and End for every vertical list, in one place. The vendored `ScrollArea` lists itself each
//! pass and applies the request made here; this module only picks which list the key is for:
//! the topmost layer with an uncovered list, then the column of a text field being written in, else the list under the pointer, else the largest.
use eframe::egui::{self, Context, Id, Key, LayerId, Rect};
use egui::containers::scroll_area::{key_scroll_request, key_scroll_targets};

/// Once per `Context`: every viewport (chat windows, viewer window) is served.
pub fn install(ctx: &Context) {
    ctx.on_begin_pass("scroll keys", std::sync::Arc::new(|ui: &mut egui::Ui| handle(ui.ctx())));
}

/// A key moved the list `area` this pass: what follows the end of that list must let go, as for the wheel.
pub fn used(ctx: &Context, area: Option<Id>) -> bool {
    ctx.data(|d| d.get_temp::<(Id, f32)>(key_scroll_request(ctx.viewport_id()))).is_some_and(|(id, _)| Some(id) == area)
}

fn handle(ctx: &Context) {
    let viewport = ctx.viewport_id();
    let areas = ctx.data_mut(|d| {
        d.remove::<(Id, f32)>(key_scroll_request(viewport));
        d.remove_temp::<Vec<(Id, LayerId, Rect)>>(key_scroll_targets(viewport)).unwrap_or_default()
    });
    let Some(key) = ctx.input(|i| {
        [Key::PageUp, Key::PageDown, Key::Home, Key::End].into_iter().find(|k| i.modifiers.is_none() && i.key_pressed(*k))
    }) else { return };
    // The field being written in, from the last pass; one left focused under a drawer or a dialog keeps no key.
    let writing = ctx.memory(|m| m.focused())
        .filter(|f| ctx.data(|d| d.get_temp::<(Id, bool)>(Id::new("focused_text_written"))) == Some((*f, true)))
        .filter(|f| ctx.read_response(*f).is_none_or(|r| ctx.layer_id_at(r.rect.center()).is_none_or(|top| top == r.layer_id)));
    if writing.is_some() && matches!(key, Key::Home | Key::End) {
        return;
    }
    let Some((id, _, rect)) = pick(ctx, areas, writing) else { return };
    let delta = match key {
        Key::PageUp => -rect.height(),
        Key::PageDown => rect.height(),
        Key::Home => f32::NEG_INFINITY,
        _ => f32::INFINITY,
    };
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    ctx.data_mut(|d| d.insert_temp(key_scroll_request(viewport), (id, delta)));
}

fn pick(ctx: &Context, mut areas: Vec<(Id, LayerId, Rect)>, writing: Option<Id>) -> Option<(Id, LayerId, Rect)> {
    let pointer = ctx.pointer_latest_pos();
    // In view where the reader points, else at its middle.
    let open = |a: &(Id, LayerId, Rect)| {
        let at = pointer.filter(|p| a.2.contains(*p)).unwrap_or(a.2.center());
        ctx.layer_id_at(at).is_none_or(|top| top == a.1)
    };
    // Nothing under a viewer, a dialog or a drawer: the highest level with a list in view. The choice is made among all
    // of its lists, so a menu over the chosen one does not hand the key to another.
    let order = areas.iter().filter(|a| open(a)).map(|a| a.1.order).max()?;
    areas.retain(|a| a.1.order == order);
    let size = |a: &(Id, LayerId, Rect)| a.2.area();
    let column = writing.and_then(|f| ctx.read_response(f)).map(|r| r.rect.center().x);
    let chosen = match column {
        Some(x) => areas.iter().filter(|a| a.2.x_range().contains(x)).max_by(|a, b| size(a).total_cmp(&size(b))),
        None => pointer.and_then(|p| areas.iter().filter(|a| a.2.contains(p)).min_by(|a, b| size(a).total_cmp(&size(b)))),
    };
    chosen.or_else(|| areas.iter().max_by(|a, b| size(a).total_cmp(&size(b)))).copied().filter(open)
}

#[cfg(test)]
mod tests;
