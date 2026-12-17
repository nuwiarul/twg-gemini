use bevy_egui::egui;

pub const TABLE_COL_GAP: f32 = 12.0;
pub const TABLE_PAD_LEFT: f32 = 14.0;
pub const TABLE_PAD_RIGHT: f32 = 14.0;
pub const TABLE_SCROLLBAR_RESERVE: f32 = 14.0;

/// Computes the exact usable inner width shared by BOTH the table header and every row
/// inside the ScrollArea, ensuring 100% pixel-identical column alignment across full width.
pub fn table_content_width(table_outer_w: f32) -> f32 {
    (table_outer_w - TABLE_PAD_LEFT - TABLE_PAD_RIGHT - TABLE_SCROLLBAR_RESERVE).max(640.0)
}

/// Computes the exact horizontal span occupied by `widths` plus standard inter-column gaps.
pub fn table_row_total_width(widths: &[f32]) -> f32 {
    widths.iter().sum::<f32>() + TABLE_COL_GAP * widths.len().saturating_sub(1) as f32
}

/// Renders a framed table with a sticky header and bidirectional scrolling (`ScrollArea::both()`).
///
/// On desktop widths where all columns fit within `table_outer_w`, no horizontal scrollbar appears.
/// On narrower screens / tablets where columns exceed `table_outer_w`, touch-dragging or dragging
/// the horizontal scrollbar pans both the header and body rows together in lockstep.
#[allow(clippy::too_many_arguments)]
pub fn draw_scrollable_table(
    ui: &mut egui::Ui,
    id_salt: &str,
    table_outer_w: f32,
    table_height: f32,
    col_widths: &[f32],
    draw_header: impl FnMut(&mut egui::Ui, usize, f32),
    draw_body: impl FnOnce(&mut egui::Ui, f32),
) {
    let row_content_w = table_row_total_width(col_widths).max(table_content_width(table_outer_w));
    let h_offset_key = egui::Id::new(id_salt).with("h_scroll_offset");
    let prev_h_offset = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(h_offset_key).unwrap_or(0.0));

    egui::Frame::new()
        .fill(egui::Color32::from_rgb(15, 23, 42))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(36, 49, 71)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(0))
        .show(ui, |ui| {
            ui.set_min_width(table_outer_w);
            ui.set_max_width(table_outer_w);
            ui.set_min_height(table_height);
            ui.set_max_height(table_height);
            ui.spacing_mut().item_spacing.y = 0.0;

            // Sticky Header synced horizontally to the body ScrollArea
            let header_out = egui::ScrollArea::horizontal()
                .id_salt((id_salt, "header_h_scroll"))
                .max_width(table_outer_w)
                .horizontal_scroll_offset(prev_h_offset)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .scroll_source(egui::scroll_area::ScrollSource::NONE)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(24, 34, 53))
                        .inner_margin(egui::Margin {
                            left: TABLE_PAD_LEFT as i8,
                            right: (TABLE_PAD_RIGHT + TABLE_SCROLLBAR_RESERVE) as i8,
                            top: 10,
                            bottom: 10,
                        })
                        .show(ui, |ui| {
                            ui.set_min_width(row_content_w);
                            draw_aligned_row(
                                ui,
                                (id_salt, "header_row"),
                                col_widths,
                                20.0,
                                draw_header,
                            );
                        });
                });
            let header_h = header_out.content_size.y.max(32.0);

            // Crisp divider line below header
            let (sep_rect, _) =
                ui.allocate_exact_size(egui::vec2(table_outer_w, 1.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(sep_rect, 0.0, egui::Color32::from_rgb(45, 60, 86));

            // Bidirectional ScrollArea so touch-drag pans smoothly in both X and Y and fills full table height
            let body_h = (table_height - header_h - 1.0).max(80.0);
            let body_out = egui::ScrollArea::both()
                .id_salt((id_salt, "body_scroll"))
                .min_scrolled_width(table_outer_w)
                .max_width(table_outer_w)
                .min_scrolled_height(body_h)
                .max_height(body_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    draw_body(ui, row_content_w);
                });

            ui.ctx()
                .data_mut(|d| d.insert_temp(h_offset_key, body_out.state.offset.x));
        });
}

/// Renders a single table row (header or data row) where every column `i` is placed at the
/// exact deterministic X coordinate `start.x + sum_{k < i}(widths[k] + gap)` and constrained
/// to `widths[i]` so wrapped text expands the row vertically without ever shifting sibling columns.
pub fn draw_aligned_row(
    ui: &mut egui::Ui,
    row_id: impl egui::AsIdSalt,
    widths: &[f32],
    min_height: f32,
    mut draw_col: impl FnMut(&mut egui::Ui, usize, f32),
) {
    let start = ui.cursor().min;
    let total_w: f32 =
        widths.iter().sum::<f32>() + TABLE_COL_GAP * widths.len().saturating_sub(1) as f32;
    let clip = ui.clip_rect();
    let mut max_h = min_height;
    let mut x = start.x;

    ui.push_id(row_id, |ui| {
        for (idx, &w) in widths.iter().enumerate() {
            let cell_max =
                egui::Rect::from_min_size(egui::pos2(x, start.y), egui::vec2(w, 10_000.0));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(idx)
                    .max_rect(cell_max)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(clip.intersect(cell_max));
            child.set_min_width(w);
            child.set_max_width(w);

            draw_col(&mut child, idx, w);

            let used_h = child.min_rect().height();
            if used_h > max_h {
                max_h = used_h;
            }
            x += w + TABLE_COL_GAP;
        }
    });

    ui.advance_cursor_after_rect(egui::Rect::from_min_size(start, egui::vec2(total_w, max_h)));
}

pub fn draw_header_label(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(11.5)
                .strong()
                .color(egui::Color32::from_rgb(148, 163, 184)),
        )
        .wrap(),
    );
}
