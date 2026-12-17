use bevy::prelude::*;
use bevy_egui::egui;

use crate::map::camera::TacticalCamera;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavAxis {
    PosX,
    NegX,
    PosY,
    NegY,
    PosZ,
    NegZ,
}

impl NavAxis {
    const ALL: [Self; 6] = [
        Self::PosX,
        Self::NegX,
        Self::PosY,
        Self::NegY,
        Self::PosZ,
        Self::NegZ,
    ];

    fn is_positive(self) -> bool {
        matches!(self, Self::PosX | Self::PosY | Self::PosZ)
    }

    /// World direction in Bevy Y-up space matching Blender's right-handed Z-up convention:
    /// Blender +X = Bevy +X (East), Blender +Y = Bevy -Z (North), Blender +Z = Bevy +Y (Up).
    fn world_dir(self) -> Vec3 {
        match self {
            Self::PosX => Vec3::X,
            Self::NegX => Vec3::NEG_X,
            Self::PosY => Vec3::NEG_Z,
            Self::NegY => Vec3::Z,
            Self::PosZ => Vec3::Y,
            Self::NegZ => Vec3::NEG_Y,
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::PosX => Self::NegX,
            Self::NegX => Self::PosX,
            Self::PosY => Self::NegY,
            Self::NegY => Self::PosY,
            Self::PosZ => Self::NegZ,
            Self::NegZ => Self::PosZ,
        }
    }

    /// Target `(pitch_deg, bearing_deg)` for `TacticalCamera`.
    fn camera_pose(self) -> (f32, f32) {
        match self {
            Self::PosZ => (0.0, 0.0),     // Tampak Atas (+Z)
            Self::NegZ => (180.0, 0.0),   // Tampak Bawah (-Z)
            Self::PosY => (90.0, 180.0),  // Tampak Samping (+Y)
            Self::NegY => (90.0, 0.0),    // Tampak Samping Kiri / Depan (-Y)
            Self::PosX => (90.0, 270.0),  // Tampak Samping Kanan (+X)
            Self::NegX => (90.0, 90.0),   // Tampak Samping Kiri (-X)
        }
    }

    fn short_label(self) -> &'static str {
        match self {
            Self::PosX => "X",
            Self::NegX => "-X",
            Self::PosY => "Y",
            Self::NegY => "-Y",
            Self::PosZ => "Z",
            Self::NegZ => "-Z",
        }
    }

    fn badge_label(self) -> &'static str {
        match self {
            Self::PosZ => "Atas (+Z)",
            Self::NegZ => "Bawah (-Z)",
            Self::PosY => "Samping (+Y)",
            Self::NegY => "Samping Kiri (-Y)",
            Self::PosX => "Kanan (+X)",
            Self::NegX => "Kiri (-X)",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::PosZ => "Tampak Atas (+Z)\nKlik untuk tampak atas\nDrag gizmo untuk orbit kamera 3D",
            Self::NegZ => "Tampak Bawah (-Z)\nKlik untuk tampak bawah (hanya aktif lewat klik -Z)\nDrag gizmo untuk orbit kamera 3D",
            Self::PosY => "Tampak Samping (+Y)\nKlik untuk tampak samping +Y (klik lagi untuk -Y)\nDrag gizmo untuk orbit kamera 3D",
            Self::NegY => "Tampak Samping Kiri (-Y)\nKlik untuk tampak samping kiri -Y (klik lagi untuk +Y)\nDrag gizmo untuk orbit kamera 3D",
            Self::PosX => "Tampak Kanan (+X)\nKlik untuk tampak kanan +X (klik lagi untuk -X)\nDrag gizmo untuk orbit kamera 3D",
            Self::NegX => "Tampak Kiri (-X)\nKlik untuk tampak kiri -X (klik lagi untuk +X)\nDrag gizmo untuk orbit kamera 3D",
        }
    }

    /// Authentic Blender axis colors (Coral Red X, Leaf Green Y, Sky Blue Z).
    fn base_rgb(self) -> (u8, u8, u8) {
        match self {
            Self::PosX | Self::NegX => (241, 77, 99),
            Self::PosY | Self::NegY => (120, 200, 50),
            Self::PosZ | Self::NegZ => (59, 155, 255),
        }
    }
}

fn angle_diff_deg(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d.abs()
}

fn is_aligned_to_axis(tcam: &TacticalCamera, axis: NavAxis) -> bool {
    let (tp, tb) = axis.camera_pose();
    if (tcam.pitch_deg - tp).abs() > 2.5 {
        return false;
    }
    match axis {
        // Top & Bottom are aligned at pitch 0° / 180° regardless of small bearing drift,
        // though we still snap bearing to 0° when clicking from another angle.
        NavAxis::PosZ | NavAxis::NegZ => true,
        _ => angle_diff_deg(tcam.bearing_deg, tb) <= 2.5,
    }
}

fn detect_aligned_axis(tcam: &TacticalCamera) -> Option<NavAxis> {
    NavAxis::ALL
        .into_iter()
        .find(|&ax| is_aligned_to_axis(tcam, ax))
}

fn shade_rgb((r, g, b): (u8, u8, u8), factor: f32, alpha: u8) -> egui::Color32 {
    let scale = |v: u8| ((v as f32) * factor).clamp(0.0, 255.0).round() as u8;
    egui::Color32::from_rgba_unmultiplied(scale(r), scale(g), scale(b), alpha)
}

#[derive(Clone, Copy)]
struct ProjectedHandle {
    axis: NavAxis,
    pos: egui::Pos2,
    depth: f32,
    radius: f32,
}

/// Draws an interactive Blender-style 3D View Navigation Gizmo in the top-right corner
/// of the Plot Editor viewport.
/// - Click `Z`, `-Z`, `Y`, `-Y`, `X`, `-X` to smoothly snap camera to Top, Bottom, Side, Left, Right views.
/// - Click an already-aligned axis handle again to toggle to its opposite side.
/// - Drag anywhere on the gizmo to orbit the 3D camera smoothly.
pub fn draw_viewport_nav_gizmo(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    tcam: &mut TacticalCamera,
    cam_gtf: &GlobalTransform,
) -> Option<egui::Rect> {
    if clip_rect.width() < 160.0 || clip_rect.height() < 160.0 {
        return None;
    }

    let widget_w = 114.0_f32;
    let sphere_h = 108.0_f32;
    let badge_h = 20.0_f32;
    let total_h = sphere_h + badge_h;
    let hud_pos = egui::pos2(
        clip_rect.right() - widget_w - 14.0,
        clip_rect.top() + 14.0,
    );

    let cam_right = cam_gtf.right().as_vec3();
    let cam_up = cam_gtf.up().as_vec3();
    let cam_back = cam_gtf.back().as_vec3();

    let area_resp = egui::Area::new(egui::Id::new("twg_blender_view_gizmo"))
        .order(egui::Order::Foreground)
        .fixed_pos(hud_pos)
        .show(ctx, |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(widget_w, total_h), egui::Sense::click_and_drag());
            let painter = ui.painter();

            let center = egui::pos2(rect.center().x, rect.top() + sphere_h * 0.5);
            let bg_radius = 48.0_f32;
            let arm_len = 34.0_f32;

            // Project all 6 Blender-convention axes into 2D screen space + depth
            let mut handles: [ProjectedHandle; 6] = NavAxis::ALL.map(|axis| {
                let dir = axis.world_dir();
                let sx = dir.dot(cam_right);
                let sy = -dir.dot(cam_up);
                let sz = dir.dot(cam_back); // +1 = pointing at viewer, -1 = away
                let pos = center + egui::vec2(sx * arm_len, sy * arm_len);
                let base_r = if axis.is_positive() { 9.4 } else { 8.0 };
                let radius = (base_r + sz * 1.3).clamp(6.8, 11.2);
                ProjectedHandle {
                    axis,
                    pos,
                    depth: sz,
                    radius,
                }
            });

            // Painter's algorithm: draw back-to-front
            handles.sort_by(|a, b| a.depth.total_cmp(&b.depth));

            let pointer_pos = ctx.pointer_latest_pos();
            let in_sphere_bg = pointer_pos.is_some_and(|p| p.distance(center) <= bg_radius + 4.0);

            // Hit-test front-to-back so the front-most handle wins when axes overlap
            let hovered_axis = if resp.hovered() && !resp.dragged() {
                pointer_pos.and_then(|p| {
                    handles
                        .iter()
                        .rev()
                        .find(|h| p.distance(h.pos) <= h.radius + 2.5)
                        .map(|h| h.axis)
                })
            } else {
                None
            };

            // Dragging anywhere on the gizmo smoothly orbits the 3D camera (clamped above ground;
            // pitch 180° / -Z is only entered by explicitly clicking the -Z handle).
            let drag_delta = resp.drag_delta();
            if resp.dragged() && drag_delta.length_sq() > 0.0 {
                tcam.bearing_deg = (tcam.bearing_deg - drag_delta.x * 0.65).rem_euclid(360.0);
                tcam.pitch_deg = (tcam.pitch_deg - drag_delta.y * 0.55).clamp(0.0, 85.0);
                tcam.user_interrupted_this_frame = true;
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if hovered_axis.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            } else if resp.hovered() && in_sphere_bg {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }

            // Clicking an axis handle snaps the camera to that orthogonal view.
            // Clicking +Z never flips into -Z so pitch 180° (-Z) is only reachable via explicit -Z click.
            if resp.clicked()
                && let Some(click_pos) = resp.interact_pointer_pos()
                && let Some(hit) = handles
                    .iter()
                    .rev()
                    .find(|h| click_pos.distance(h.pos) <= h.radius + 3.0)
            {
                let target_axis = if hit.axis == NavAxis::PosZ {
                    NavAxis::PosZ
                } else if is_aligned_to_axis(tcam, hit.axis) {
                    hit.axis.opposite()
                } else {
                    hit.axis
                };
                let (pitch, bearing) = target_axis.camera_pose();
                tcam.pitch_deg = pitch;
                tcam.bearing_deg = bearing;
                tcam.user_interrupted_this_frame = true;
            }

            // 1. Subtle circular translucent backdrop (brightens on hover like Blender)
            let is_active_hover = resp.hovered() || resp.dragged();
            let bg_fill = if is_active_hover {
                egui::Color32::from_rgba_unmultiplied(15, 23, 42, 198)
            } else {
                egui::Color32::from_rgba_unmultiplied(10, 16, 28, 138)
            };
            let bg_stroke = if is_active_hover {
                egui::Color32::from_rgba_unmultiplied(100, 116, 139, 195)
            } else {
                egui::Color32::from_rgba_unmultiplied(71, 85, 105, 115)
            };
            painter.circle_filled(center, bg_radius, bg_fill);
            painter.circle_stroke(center, bg_radius, egui::Stroke::new(1.1, bg_stroke));

            // 2. Draw depth-sorted axis shafts & handle balls
            for h in &handles {
                let is_hovered = hovered_axis == Some(h.axis);
                let rgb = h.axis.base_rgb();
                // Smooth depth attenuation: back handles are slightly dimmer, front handles pop
                let depth_t = ((h.depth + 1.0) * 0.5).clamp(0.0, 1.0);
                let brightness = if is_hovered {
                    1.12
                } else {
                    0.58 + depth_t * 0.42
                };

                let vec_from_center = h.pos - center;
                let dist = vec_from_center.length();

                if h.axis.is_positive() {
                    // Solid colored shaft from center to handle rim
                    if dist > h.radius + 1.0 {
                        let rim = center + vec_from_center.normalized() * (dist - h.radius + 1.0);
                        let shaft_col = shade_rgb(rgb, brightness * 0.92, 235);
                        painter.line_segment(
                            [center, rim],
                            egui::Stroke::new(if is_hovered { 2.8 } else { 2.2 }, shaft_col),
                        );
                    }

                    let draw_r = if is_hovered { h.radius + 1.2 } else { h.radius };
                    let fill = shade_rgb(rgb, brightness, 248);
                    painter.circle_filled(h.pos, draw_r, fill);
                    if is_hovered {
                        painter.circle_stroke(
                            h.pos,
                            draw_r + 0.8,
                            egui::Stroke::new(1.6, egui::Color32::WHITE),
                        );
                    } else {
                        painter.circle_stroke(
                            h.pos,
                            draw_r,
                            egui::Stroke::new(
                                0.9,
                                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 75),
                            ),
                        );
                    }

                    let txt_col = if is_hovered {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(10, 14, 22)
                    };
                    painter.text(
                        h.pos,
                        egui::Align2::CENTER_CENTER,
                        h.axis.short_label(),
                        egui::FontId::proportional(10.5),
                        txt_col,
                    );
                } else {
                    // Subtle negative-axis guide shaft + Blender-style dark bordered circle
                    if dist > h.radius + 2.0 {
                        let rim = center + vec_from_center.normalized() * (dist - h.radius);
                        let shaft_alpha = if is_hovered { 160 } else { (45.0 + depth_t * 55.0) as u8 };
                        painter.line_segment(
                            [center, rim],
                            egui::Stroke::new(1.2, shade_rgb(rgb, brightness, shaft_alpha)),
                        );
                    }

                    let draw_r = if is_hovered { h.radius + 1.2 } else { h.radius };
                    let fill_alpha = if is_hovered { 235 } else { (150.0 + depth_t * 75.0) as u8 };
                    let fill = if is_hovered {
                        shade_rgb(rgb, 0.95, 245)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(15, 22, 36, fill_alpha)
                    };
                    let ring_col = if is_hovered {
                        egui::Color32::WHITE
                    } else {
                        shade_rgb(rgb, brightness, (145.0 + depth_t * 105.0) as u8)
                    };
                    painter.circle_filled(h.pos, draw_r, fill);
                    painter.circle_stroke(
                        h.pos,
                        draw_r,
                        egui::Stroke::new(if is_hovered { 1.7 } else { 1.5 }, ring_col),
                    );

                    // Show `-X` / `-Y` / `-Z` label whenever hovered or clearly visible
                    if is_hovered || h.depth > -0.35 {
                        let txt_col = if is_hovered {
                            egui::Color32::WHITE
                        } else {
                            shade_rgb(rgb, 1.05, (155.0 + depth_t * 100.0) as u8)
                        };
                        painter.text(
                            h.pos,
                            egui::Align2::CENTER_CENTER,
                            h.axis.short_label(),
                            egui::FontId::proportional(8.5),
                            txt_col,
                        );
                    }
                }
            }

            // Tiny neutral origin dot at sphere center
            painter.circle_filled(
                center,
                2.0,
                egui::Color32::from_rgba_unmultiplied(203, 213, 225, 160),
            );

            // 3. Compact active-view status pill below the gizmo sphere
            let view_text = match detect_aligned_axis(tcam) {
                Some(ax) => ax.badge_label(),
                None => "3D View",
            };
            let pill_center = egui::pos2(rect.center().x, rect.bottom() - badge_h * 0.5 + 1.0);
            let font = egui::FontId::proportional(9.5);
            let txt_col = if detect_aligned_axis(tcam).is_some() {
                egui::Color32::from_rgb(186, 230, 253)
            } else {
                egui::Color32::from_rgb(148, 163, 184)
            };
            let galley = painter.layout_no_wrap(view_text.to_string(), font, txt_col);
            let pill_rect =
                egui::Rect::from_center_size(pill_center, galley.size() + egui::vec2(10.0, 4.0));
            painter.rect_filled(
                pill_rect,
                6.0,
                egui::Color32::from_rgba_unmultiplied(10, 16, 28, 195),
            );
            painter.rect_stroke(
                pill_rect,
                6.0,
                egui::Stroke::new(
                    0.9,
                    egui::Color32::from_rgba_unmultiplied(56, 189, 248, 105),
                ),
                egui::StrokeKind::Inside,
            );
            painter.galley(pill_rect.min + egui::vec2(5.0, 2.0), galley, txt_col);

            // 4. Contextual tooltip on hover
            let tip = match hovered_axis {
                Some(ax) => ax.tooltip(),
                None => {
                    "3D View Gizmo (Blender)\n• Klik Z / -Z: Tampak Atas / Bawah\n• Klik Y / -Y: Tampak Samping / Samping Kiri\n• Klik X / -X: Tampak Kanan / Kiri\n• Drag gizmo: Orbit kamera 3D"
                }
            };
            let _ = resp.on_hover_text(tip);
        });
    Some(area_resp.response.rect)
}
