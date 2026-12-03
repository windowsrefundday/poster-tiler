mod pdf;
mod tiler;

use eframe::egui;
use std::{path::PathBuf, sync::mpsc};
use tiler::Params;

#[derive(PartialEq, Clone, Copy)]
enum Paper {
    Letter,
    A4,
}

struct Preview {
    tex: egui::TextureHandle,
    aspect: f64, // poster height / width
    plan: Option<(Params, Params, Vec<tiler::Tile>)>,
}

struct App {
    preview: Option<Preview>,
    png: Option<PathBuf>,
    poster_w: f64,
    paper: Paper,
    landscape: bool,
    margin: f64,
    overlap: f64,
    smart: bool,
    sheets: i64,
    status: String,
    rx: Option<mpsc::Receiver<String>>,
}

impl App {
    fn params(&self) -> Params {
        let (w, h) = match self.paper {
            Paper::Letter => (8.5, 11.0),
            Paper::A4 => (8.2677, 11.6929),
        };
        let (paper_w_in, paper_h_in) = if self.landscape { (h, w) } else { (w, h) };
        Params {
            poster_w_in: self.poster_w,
            paper_w_in,
            paper_h_in,
            margin_in: self.margin,
            overlap_in: self.overlap,
            max_sheets: self.smart.then_some(self.sheets),
        }
    }

    fn start(&mut self, png: PathBuf) {
        let params = self.params();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let msg = match tiler::run(&png, &params) {
                Ok((n, out, note)) => format!(
                    "Done: {n} sheets -> {}\nPrint at 100% / Actual size.{}",
                    out.display(),
                    note.map(|n| format!("\n{n}")).unwrap_or_default()
                ),
                Err(e) => format!("Error: {e:#}"),
            };
            let _ = tx.send(msg);
        });
        self.rx = Some(rx);
        self.status = "Working...".into();
    }
}

impl App {
    /// Poster thumbnail with the sheet grid drawn over it.
    fn show_preview(&mut self, ui: &mut egui::Ui) {
        let params = self.params();
        let Some(pv) = &mut self.preview else { return };
        if params.validate().is_err() {
            ui.colored_label(
                egui::Color32::LIGHT_RED,
                "margin/overlap too large for the paper size",
            );
            return;
        }
        if pv.plan.as_ref().is_none_or(|(p, _, _)| *p != params) {
            pv.plan = tiler::resolve(&params, pv.aspect)
                .and_then(|r| {
                    tiler::plan(&r, r.poster_w_in * pv.aspect).map(|t| (params.clone(), r, t))
                })
                .ok();
        }
        let Some((_, r, tiles)) = &pv.plan else {
            return;
        };
        let (cols, rows) = tiles
            .iter()
            .fold((0, 0), |(c, r), t| (c.max(t.0 + 1), r.max(t.1 + 1)));
        ui.label(format!(
            "{} sheets ({cols} x {rows}), poster {:.1} x {:.1} in{}{}",
            tiles.len(),
            r.poster_w_in,
            r.poster_w_in * pv.aspect,
            if r.poster_w_in < params.poster_w_in - 0.01 {
                format!(
                    " ({:.0}% of full size)",
                    r.poster_w_in / params.poster_w_in * 100.0
                )
            } else {
                String::new()
            },
            if r.paper_w_in != params.paper_w_in {
                ", paper turned sideways"
            } else {
                ""
            },
        ));
        let avail = egui::vec2(ui.available_width(), 300.0);
        let fit = (avail.x / 1.0).min(avail.y / pv.aspect as f32);
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(fit, fit * pv.aspect as f32),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.image(
            pv.tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        let k = rect.width() / r.poster_w_in as f32; // screen px per inch
        for (col, row, x, y, w, h) in tiles {
            let r = egui::Rect::from_min_size(
                rect.min + egui::vec2(*x as f32, *y as f32) * k,
                egui::vec2(*w as f32, *h as f32) * k,
            );
            let hue = if (col + row) % 2 == 0 {
                egui::Color32::from_rgb(0, 120, 255)
            } else {
                egui::Color32::from_rgb(255, 120, 0)
            };
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.5, hue),
                egui::StrokeKind::Inside,
            );
            painter.text(
                r.min + egui::vec2(4.0, 2.0),
                egui::Align2::LEFT_TOP,
                format!("{},{}", row + 1, col + 1),
                egui::FontId::proportional(11.0),
                hue,
            );
        }
        ui.add_space(6.0);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(rx) = &self.rx {
            if let Ok(msg) = rx.try_recv() {
                self.status = msg;
                self.rx = None;
            } else {
                ui.request_repaint();
            }
        }
        let busy = self.rx.is_some();
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Poster Tiler");
            ui.label("Split a PNG into printable sheets at full size.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Choose PNG or PDF...").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg", "pdf"])
                        .pick_file()
                    {
                        self.preview = match tiler::thumbnail(&p) {
                            Ok(img) => Some(Preview {
                                tex: ui.ctx().load_texture(
                                    "poster",
                                    egui::ColorImage::from_rgb(
                                        [img.width() as usize, img.height() as usize],
                                        img.as_raw(),
                                    ),
                                    Default::default(),
                                ),
                                aspect: img.height() as f64 / img.width() as f64,
                                plan: None,
                            }),
                            Err(e) => {
                                self.status = format!("Error: {e:#}");
                                None
                            }
                        };
                        self.png = Some(p);
                    }
                }
                ui.label(
                    self.png
                        .as_ref()
                        .map_or("no file".into(), |p| p.display().to_string()),
                );
            });
            ui.add_space(8.0);
            egui::Grid::new("opts")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Poster width (in)");
                    ui.add(
                        egui::DragValue::new(&mut self.poster_w)
                            .range(1.0..=500.0)
                            .speed(0.5),
                    );
                    ui.end_row();
                    ui.label("Paper");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.paper, Paper::Letter, "Letter");
                        ui.selectable_value(&mut self.paper, Paper::A4, "A4");
                        ui.checkbox(&mut self.landscape, "Landscape");
                    });
                    ui.end_row();
                    ui.label("Smart mode");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.smart, "Fit on at most");
                        ui.add_enabled(
                            self.smart,
                            egui::DragValue::new(&mut self.sheets)
                                .range(1..=100)
                                .suffix(" sheets"),
                        );
                    });
                    ui.end_row();
                    ui.label("Margin (in)");
                    ui.add(
                        egui::DragValue::new(&mut self.margin)
                            .range(0.0..=1.0)
                            .speed(0.01),
                    );
                    ui.end_row();
                    ui.label("Overlap (in)");
                    ui.add(
                        egui::DragValue::new(&mut self.overlap)
                            .range(0.0..=2.0)
                            .speed(0.01),
                    );
                    ui.end_row();
                });
            ui.add_space(8.0);
            self.show_preview(ui);
            let png = self.png.clone();
            if ui
                .add_enabled(png.is_some() && !busy, egui::Button::new("Make PDF"))
                .clicked()
            {
                if let Some(p) = png {
                    self.start(p);
                }
            }
            ui.add_space(6.0);
            ui.label(&self.status);
        });
    }
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([520.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Poster Tiler",
        opts,
        Box::new(|_| {
            Ok(Box::new(App {
                preview: None,
                png: None,
                poster_w: 24.0,
                paper: Paper::Letter,
                landscape: false,
                margin: 0.25,
                overlap: 0.5,
                smart: false,
                sheets: 9,
                status: String::new(),
                rx: None,
            }))
        }),
    )
}
