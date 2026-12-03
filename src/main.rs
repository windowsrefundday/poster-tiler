mod pdf;
mod tiler;

use eframe::egui;
use std::{
    future::Future,
    path::Path,
    sync::{Arc, mpsc},
};
use tiler::Params;

/// Results from async work (file pick, tiling) back to the UI.
enum Msg {
    Picked { name: String, bytes: Arc<Vec<u8>> },
    Done(String),
}

/// Native: a worker thread. Web: the browser's single thread.
#[cfg(not(target_arch = "wasm32"))]
fn spawn(fut: impl Future<Output = ()> + Send + 'static) {
    std::thread::spawn(move || pollster::block_on(fut));
}

#[cfg(target_arch = "wasm32")]
fn spawn(fut: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(fut);
}

/// On the web the tiling blocks the page, so let "Working..." paint first.
async fn let_ui_paint() {
    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::TimeoutFuture::new(50).await;
}

/// Native: save dialog. Web: rfd offers a download link.
async fn save_pdf(source_name: &str, pdf: &[u8]) -> Result<Option<String>, String> {
    let stem = Path::new(source_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("poster");
    let Some(dest) = rfd::AsyncFileDialog::new()
        .set_file_name(format!("{stem}-tiles.pdf"))
        .add_filter("PDF", &["pdf"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    dest.write(pdf).await.map_err(|e| e.to_string())?;
    Ok(Some(dest.file_name()))
}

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
    src: Option<(String, Arc<Vec<u8>>)>,
    poster_w: f64,
    paper: Paper,
    landscape: bool,
    margin: f64,
    overlap: f64,
    smart: bool,
    sheets: i64,
    status: String,
    busy: bool,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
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

    fn start(&mut self, ctx: &egui::Context) {
        let Some((name, bytes)) = self.src.clone() else {
            return;
        };
        let params = self.params();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        spawn(async move {
            let_ui_paint().await;
            let msg = match tiler::run(&bytes, &params) {
                Ok((n, pdf, note)) => match save_pdf(&name, &pdf).await {
                    Ok(Some(saved)) => format!(
                        "Done: {n} sheets -> {saved}\nPrint at 100% / Actual size.{}",
                        note.map(|n| format!("\n{n}")).unwrap_or_default()
                    ),
                    Ok(None) => "Not saved.".into(),
                    Err(e) => format!("Error: {e}"),
                },
                Err(e) => format!("Error: {e:#}"),
            };
            let _ = tx.send(Msg::Done(msg));
            ctx.request_repaint();
        });
        self.busy = true;
        self.status = "Working...".into();
    }

    fn load(&mut self, ctx: &egui::Context, name: String, bytes: Arc<Vec<u8>>) {
        self.preview = match tiler::thumbnail(&bytes) {
            Ok(img) => Some(Preview {
                tex: ctx.load_texture(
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
        self.src = Some((name, bytes));
    }

    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        App {
            preview: None,
            src: None,
            poster_w: 24.0,
            paper: Paper::Letter,
            landscape: false,
            margin: 0.25,
            overlap: 0.5,
            smart: false,
            sheets: 9,
            status: String::new(),
            busy: false,
            tx,
            rx,
        }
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
        let avail = egui::vec2(ui.available_width(), (ui.available_height() - 12.0).max(100.0));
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
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Picked { name, bytes } => self.load(ui.ctx(), name, bytes),
                Msg::Done(status) => {
                    self.status = status;
                    self.busy = false;
                }
            }
        }
        egui::Panel::left("controls").default_size(340.0).show(ui, |ui| {
            ui.heading("Poster Tiler");
            ui.label("Split a PNG, JPEG or PDF into printable sheets at full size.");
            ui.hyperlink_to(
                "github.com/windowsrefundday/poster-tiler",
                "https://github.com/windowsrefundday/poster-tiler",
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Choose PNG or PDF...").clicked() {
                    let (tx, ctx) = (self.tx.clone(), ui.ctx().clone());
                    spawn(async move {
                        let Some(f) = rfd::AsyncFileDialog::new()
                            .add_filter("Image", &["png", "jpg", "jpeg", "pdf"])
                            .pick_file()
                            .await
                        else {
                            return;
                        };
                        let bytes = Arc::new(f.read().await);
                        let _ = tx.send(Msg::Picked {
                            name: f.file_name(),
                            bytes,
                        });
                        ctx.request_repaint();
                    });
                }
                ui.label(self.src.as_ref().map_or("no file", |(n, _)| n));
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
            if ui
                .add_enabled(self.src.is_some() && !self.busy, egui::Button::new("Make PDF"))
                .clicked()
            {
                self.start(ui.ctx());
            }
            ui.add_space(6.0);
            ui.label(&self.status);
        });
        egui::CentralPanel::default().show(ui, |ui| self.show_preview(ui));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([900.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native("Poster Tiler", opts, Box::new(|_| Ok(Box::new(App::new()))))
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;
    wasm_bindgen_futures::spawn_local(async {
        let canvas = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("poster_tiler_canvas"))
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .expect("index.html needs <canvas id=\"poster_tiler_canvas\">");
        eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| {
                    // the page canvas is much larger than the native window
                    cc.egui_ctx.set_zoom_factor(1.4);
                    Ok(Box::new(App::new()))
                }),
            )
            .await
            .expect("failed to start eframe");
    });
}
