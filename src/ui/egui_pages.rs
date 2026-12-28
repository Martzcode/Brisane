//! List of pages, used by the suggestions and by the panel of the favorites and history.

use eframe::egui;

use crate::library::{Page, Suggestion};

pub(super) const ROW_HEIGHT: f32 = 38.0;
const PADDING: f32 = 8.0;
const DETAIL_WIDTH: f32 = 44.0;
const STAR_SIZE: f32 = 14.0;

/// Title of a page with its address below. The site chooses its title, and could make it look like
/// the address of another one: the real address is always there.
pub(super) fn row(
    ui: &mut egui::Ui,
    page: &Page,
    detail: &str,
    highlighted: bool,
    width: f32,
) -> egui::Response {
    let size = egui::vec2(width, ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let title = if page.title.is_empty() {
        &page.url
    } else {
        &page.title
    };
    response.widget_info(|| {
        let label = format!("{title} {}", page.url);
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if highlighted || response.hovered() {
        let fill = if highlighted {
            ui.visuals().selection.bg_fill
        } else {
            ui.visuals().widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect, 4.0, fill);
    }
    let strong = ui.visuals().strong_text_color();
    let weak = if highlighted {
        strong
    } else {
        ui.visuals().weak_text_color()
    };
    let detail_width = if detail.is_empty() { 0.0 } else { DETAIL_WIDTH };
    let text_width = (width - 2.0 * PADDING - detail_width).max(0.0);
    let line = |text: &str, size: f32, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            egui::FontId::proportional(size),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        ui.painter().layout_job(job)
    };
    let left = rect.left() + PADDING;
    let title = line(title, 13.0, strong);
    ui.painter()
        .galley(egui::pos2(left, rect.top() + 4.0), title, strong);
    let address = line(&page.url, 11.0, weak);
    ui.painter()
        .galley(egui::pos2(left, rect.top() + 21.0), address, weak);
    if !detail.is_empty() {
        ui.painter().text(
            egui::pos2(rect.right() - PADDING, rect.top() + 11.0),
            egui::Align2::RIGHT_CENTER,
            detail,
            egui::FontId::proportional(11.0),
            weak,
        );
    }
    response
}

/// None of the bundled fonts has a star.
pub(super) fn star_button(ui: &mut egui::Ui, filled: bool, enabled: bool) -> egui::Response {
    let button = egui::Button::new("").min_size(egui::vec2(24.0, 0.0));
    let response = ui.add_enabled(enabled, button);
    let color = ui.style().interact(&response).text_color();
    let color = if enabled {
        color
    } else {
        color.gamma_multiply(0.4)
    };
    draw_star(ui.painter(), response.rect.center(), color, filled);
    response
}

fn draw_star(painter: &egui::Painter, center: egui::Pos2, color: egui::Color32, filled: bool) {
    let points: Vec<egui::Pos2> = (0..10)
        .map(|index| {
            let radius = STAR_SIZE / 2.0 * if index % 2 == 0 { 1.0 } else { 0.45 };
            let angle = std::f32::consts::TAU * (index as f32 / 10.0 - 0.25);
            center + radius * egui::Vec2::angled(angle)
        })
        .collect();
    if filled {
        // egui only fills convex shapes: draw the middle, then each branch.
        let inside = points.iter().copied().skip(1).step_by(2).collect();
        painter.add(egui::Shape::convex_polygon(
            inside,
            color,
            egui::Stroke::NONE,
        ));
        for index in (0..10).step_by(2) {
            let branch = vec![points[(index + 9) % 10], points[index], points[index + 1]];
            painter.add(egui::Shape::convex_polygon(
                branch,
                color,
                egui::Stroke::NONE,
            ));
        }
    }
    painter.add(egui::Shape::closed_line(
        points,
        egui::Stroke::new(1.0, color),
    ));
}

/// Pages offered below the address bar while the user types.
pub(super) struct Suggestions {
    pages: Vec<Suggestion>,
    /// Page reached with the arrow keys.
    highlighted: Option<usize>,
    /// Where the pages were drawn.
    rows: Vec<egui::Rect>,
    rect: egui::Rect,
}

impl Suggestions {
    /// `None` if there is nothing to offer.
    pub fn new(pages: Vec<Suggestion>) -> Option<Self> {
        (!pages.is_empty()).then_some(Self {
            pages,
            highlighted: None,
            rows: Vec::new(),
            rect: egui::Rect::NOTHING,
        })
    }

    pub fn rect(&self) -> egui::Rect {
        self.rect
    }

    /// Has to come before the text field, which also uses the arrows.
    pub fn handle_keys(&mut self, ctx: &egui::Context) {
        let count = self.pages.len();
        ctx.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                let next = self.highlighted.map_or(0, |index| index + 1);
                // Past the last one, back to what was typed.
                self.highlighted = (next < count).then_some(next);
            }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                self.highlighted = match self.highlighted {
                    None => Some(count - 1),
                    Some(index) => index.checked_sub(1),
                };
            }
        });
    }

    pub fn highlighted(&self) -> Option<&str> {
        let index = self.highlighted?;
        Some(&self.pages.get(index)?.page.url)
    }

    /// Reacts to the press rather than to the click: the address bar loses the focus in between,
    /// which closes the list.
    pub fn pressed(&self, ctx: &egui::Context) -> Option<&str> {
        let position = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        })?;
        let index = self.rows.iter().position(|row| row.contains(position))?;
        Some(&self.pages[index].page.url)
    }

    /// Displays the list under `bar`, the address bar.
    pub fn show(&mut self, ctx: &egui::Context, bar: egui::Rect) {
        self.rows.clear();
        let area = egui::Area::new(egui::Id::unique("suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(bar.left_bottom() + egui::vec2(0.0, 4.0))
            .constrain(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (index, suggestion) in self.pages.iter().enumerate() {
                            let detail = if suggestion.is_favorite {
                                "Favorite"
                            } else {
                                ""
                            };
                            let highlighted = self.highlighted == Some(index);
                            let width = (bar.width() - 10.0).max(80.0);
                            let row = row(ui, &suggestion.page, detail, highlighted, width);
                            self.rows.push(row.rect);
                        }
                    });
            });
        self.rect = area.response.rect;
    }
}
