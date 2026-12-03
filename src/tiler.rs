//! Tiling: Rune script decides the grid, Rust crops pixels and writes the PDF.
use crate::pdf;
use anyhow::{Context as _, Result, bail};
use image::{ImageEncoder, RgbImage, codecs::jpeg::JpegEncoder, imageops};
use rune::{Context, Diagnostics, Source, Sources, Vm};
use std::{path::Path, sync::Arc};

const SCRIPT: &str = include_str!("tile.rn");

#[derive(Clone, PartialEq)]
pub struct Params {
    pub poster_w_in: f64,
    pub paper_w_in: f64,
    pub paper_h_in: f64,
    pub margin_in: f64,
    pub overlap_in: f64,
    /// Smart mode: fit on at most this many sheets (scales poster down if needed).
    pub max_sheets: Option<i64>,
}

/// Poster region per sheet, in inches: (col, row, x, y, w, h).
impl Params {
    pub fn validate(&self) -> Result<()> {
        let printable =
            (self.paper_w_in - 2.0 * self.margin_in).min(self.paper_h_in - 2.0 * self.margin_in);
        if self.poster_w_in <= 0.0 {
            bail!("poster width must be > 0");
        }
        if self.margin_in < 0.0 || self.overlap_in < 0.0 || self.overlap_in >= printable {
            bail!("margin/overlap too large for the paper size");
        }
        Ok(())
    }
}

pub type Tile = (u32, u32, f64, f64, f64, f64);

fn vm() -> Result<Vm> {
    let context = Context::with_default_modules()?;
    let mut sources = Sources::new();
    sources.insert(Source::memory(SCRIPT)?)?;
    let mut diagnostics = Diagnostics::new();
    let unit = rune::prepare(&mut sources)
        .with_context(&context)
        .with_diagnostics(&mut diagnostics)
        .build()
        .context("tile.rn failed to compile")?;
    Ok(Vm::new(Arc::new(context.runtime()?), Arc::new(unit)))
}

/// Smart mode: pick poster width and paper orientation for `max_sheets`.
/// Without smart mode, returns `p` unchanged.
pub fn resolve(p: &Params, aspect: f64) -> Result<Params> {
    let Some(n) = p.max_sheets else {
        return Ok(p.clone());
    };
    if n < 1 {
        bail!("sheet limit must be >= 1");
    }
    p.validate()?;
    let out = vm()?.call(
        ["fit"],
        (
            aspect,
            p.paper_w_in,
            p.paper_h_in,
            p.margin_in,
            p.overlap_in,
            n,
            p.poster_w_in,
        ),
    )?;
    let r: Vec<f64> = rune::from_value(out)?;
    let mut q = Params {
        max_sheets: None,
        poster_w_in: r[0],
        ..p.clone()
    };
    if r[1] == 1.0 {
        std::mem::swap(&mut q.paper_w_in, &mut q.paper_h_in);
    }
    Ok(q)
}

pub fn plan(p: &Params, poster_h_in: f64) -> Result<Vec<Tile>> {
    let out = vm()?.call(
        ["plan"],
        (
            p.poster_w_in,
            poster_h_in,
            p.paper_w_in,
            p.paper_h_in,
            p.margin_in,
            p.overlap_in,
        ),
    )?;
    let rows: Vec<Vec<f64>> = rune::from_value(out)?;
    Ok(rows
        .into_iter()
        .map(|r| (r[0] as u32, r[1] as u32, r[2], r[3], r[4], r[5]))
        .collect())
}

const PDF_DPI: f32 = 300.0;
const MAX_PIXELS: f32 = 150e6;

/// Flatten onto white so transparent areas print white, not black.
fn flatten(img: image::RgbaImage) -> RgbImage {
    let mut out = RgbImage::from_pixel(img.width(), img.height(), image::Rgb([255, 255, 255]));
    for (o, px) in out.pixels_mut().zip(img.pixels()) {
        let a = px[3] as u32;
        for c in 0..3 {
            o[c] = ((px[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

/// Rasterize page 1 of a PDF so the poster is ~300 DPI at `poster_w_in`.
/// Returns the image and the PDF's page count.
fn render_pdf(path: &Path, poster_w_in: f64) -> Result<(RgbImage, usize)> {
    use hayro::{
        PixmapSettings, RenderCache, RenderSettings, hayro_interpret::InterpreterSettings,
        hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE,
    };
    let pdf = Pdf::new(std::fs::read(path).context("cannot read PDF")?)
        .map_err(|e| anyhow::anyhow!("bad PDF: {e:?}"))?;
    let pages = pdf.pages();
    let page = pages.first().context("PDF has no pages")?;
    let (w_pt, h_pt) = page.render_dimensions();
    let mut px_w = poster_w_in as f32 * PDF_DPI;
    let aspect = h_pt / w_pt;
    px_w = px_w
        .min((MAX_PIXELS / aspect).sqrt())
        .min(65000.0 / aspect.max(1.0));
    let scale = px_w / w_pt;
    let pix = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let rgb = RgbImage::from_fn(pix.width() as u32, pix.height() as u32, |x, y| {
        let d = pix.data_as_u8_slice();
        let i = (y as usize * pix.width() as usize + x as usize) * 4;
        image::Rgb([d[i], d[i + 1], d[i + 2]]) // opaque: bg is white
    });
    Ok((rgb, pages.len()))
}

/// Small RGB preview of the poster (PDF: page 1).
pub fn thumbnail(path: &Path) -> Result<RgbImage> {
    if is_pdf(path) {
        return Ok(render_pdf(path, 2.0)?.0);
    }
    Ok(flatten(
        image::open(path)
            .context("cannot open image")?
            .thumbnail(800, 800)
            .to_rgba8(),
    ))
}

fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// Returns (sheet count, output path, optional note).
pub fn run(png: &Path, p: &Params) -> Result<(usize, std::path::PathBuf, Option<String>)> {
    p.validate()?;
    let (img, mut note) = if is_pdf(png) {
        let (img, n) = render_pdf(png, p.poster_w_in)?;
        (
            img,
            (n > 1).then(|| format!("PDF has {n} pages; only page 1 used.")),
        )
    } else {
        (
            flatten(image::open(png).context("cannot open image")?.to_rgba8()),
            None,
        )
    };
    let aspect = img.height() as f64 / img.width() as f64;
    let wanted = p.poster_w_in;
    let p = &resolve(p, aspect)?;
    if p.poster_w_in < wanted - 0.01 {
        let msg = format!(
            "Scaled to {:.0}% ({:.1} in wide) to fit the sheet limit.",
            p.poster_w_in / wanted * 100.0,
            p.poster_w_in
        );
        note = Some(note.map_or(msg.clone(), |n| format!("{n}\n{msg}")));
    }
    let ppi = img.width() as f64 / p.poster_w_in;
    let poster_h_in = img.height() as f64 / ppi;
    let tiles = plan(p, poster_h_in)?;

    let mut pages = Vec::with_capacity(tiles.len());
    for (col, row, x, y, w, h) in &tiles {
        let (tw, th) = ((w * ppi).round() as u32, (h * ppi).round() as u32);
        let (sx, sy) = ((x * ppi).round() as u32, (y * ppi).round() as u32);
        // white canvas so edge tiles pad with white, not black
        let mut tile = RgbImage::from_pixel(tw, th, image::Rgb([255, 255, 255]));
        let (cw, ch) = (
            tw.min(img.width().saturating_sub(sx)),
            th.min(img.height().saturating_sub(sy)),
        );
        if cw > 0 && ch > 0 {
            imageops::overlay(
                &mut tile,
                &imageops::crop_imm(&img, sx, sy, cw, ch).to_image(),
                0,
                0,
            );
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 95).write_image(
            tile.as_raw(),
            tw,
            th,
            image::ExtendedColorType::Rgb8,
        )?;
        let (m, ph) = (p.margin_in as f32 * 72.0, p.paper_h_in as f32 * 72.0);
        pages.push(pdf::Page {
            jpeg,
            px: (tw, th),
            rect: (
                m,
                ph - m - *h as f32 * 72.0,
                *w as f32 * 72.0,
                *h as f32 * 72.0,
            ),
            label: format!("Row {} Col {}", row + 1, col + 1),
        });
    }

    let bytes = pdf::write(
        (p.paper_w_in as f32 * 72.0, p.paper_h_in as f32 * 72.0),
        &pages,
    );
    let stem = png.file_stem().and_then(|s| s.to_str()).unwrap_or("poster");
    let out = png.with_file_name(format!("{stem}-tiles.pdf"));
    std::fs::write(&out, bytes).context("cannot write PDF")?;
    Ok((pages.len(), out, note))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_24in_poster_onto_letter() {
        let dir = std::env::temp_dir().join("poster-tiler-test");
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("p.png");
        RgbImage::from_pixel(1200, 1800, image::Rgb([200, 30, 30]))
            .save(&png)
            .unwrap();
        let p = Params {
            poster_w_in: 24.0,
            paper_w_in: 8.5,
            paper_h_in: 11.0,
            margin_in: 0.25,
            overlap_in: 0.5,
            max_sheets: None,
        };
        // printable 8x10.5, step 7.5x10; 24in wide -> ceil(23.5/7.5)=4; 36in tall -> ceil(35.5/10)=4
        let (n, out, _) = run(&png, &p).unwrap();
        assert_eq!(n, 16);
        assert!(std::fs::read(out).unwrap().starts_with(b"%PDF"));
    }

    #[test]
    fn pdf_input_renders_and_tiles() {
        let dir = std::env::temp_dir().join("poster-tiler-test");
        std::fs::create_dir_all(&dir).unwrap();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 95)
            .write_image(
                &vec![200u8, 30, 30].repeat(40 * 60),
                40,
                60,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        // 24x36 in page, image fills it
        let page = pdf::Page {
            jpeg,
            px: (40, 60),
            rect: (0.0, 0.0, 1728.0, 2592.0),
            label: String::new(),
        };
        let src = dir.join("in.pdf");
        std::fs::write(&src, pdf::write((1728.0, 2592.0), &[page])).unwrap();

        let (img, pages) = render_pdf(&src, 24.0).unwrap();
        assert_eq!(pages, 1);
        assert!(
            img.width() >= 7000,
            "~300 DPI expected, got {}",
            img.width()
        );
        let c = img.get_pixel(img.width() / 2, img.height() / 2);
        assert!(c[0] > 180 && c[1] < 60, "centre should be red, got {c:?}");

        let p = Params {
            poster_w_in: 24.0,
            paper_w_in: 8.5,
            paper_h_in: 11.0,
            margin_in: 0.25,
            overlap_in: 0.5,
            max_sheets: None,
        };
        assert_eq!(run(&src, &p).unwrap().0, 16);
    }

    #[test]
    fn transparent_png_prints_white() {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        assert_eq!(flatten(img).get_pixel(0, 0).0, [255, 255, 255]);
    }

    #[test]
    fn smart_mode_fits_sheet_limit() {
        let base = Params {
            poster_w_in: 24.0,
            paper_w_in: 8.5,
            paper_h_in: 11.0,
            margin_in: 0.25,
            overlap_in: 0.0,
            max_sheets: None,
        };
        let count = |p: &Params, aspect: f64| plan(p, p.poster_w_in * aspect).unwrap().len();
        // 24x30.5 on Letter: 9 sheets is full size
        let r = resolve(
            &Params {
                max_sheets: Some(9),
                ..base.clone()
            },
            30.5 / 24.0,
        )
        .unwrap();
        assert!((r.poster_w_in - 24.0).abs() < 1e-9);
        assert_eq!(count(&r, 30.5 / 24.0), 9);
        // 4 sheets: must scale down, never exceed the limit
        let r = resolve(
            &Params {
                max_sheets: Some(4),
                ..base.clone()
            },
            30.5 / 24.0,
        )
        .unwrap();
        assert!(r.poster_w_in < 24.0);
        assert!(count(&r, 30.5 / 24.0) <= 4);
        // wide poster on 2 sheets: sideways paper gives 21 in vs 16 in portrait
        let r = resolve(
            &Params {
                max_sheets: Some(2),
                poster_w_in: 100.0,
                ..base.clone()
            },
            0.3,
        )
        .unwrap();
        assert_eq!(r.paper_w_in, 11.0);
        assert!((r.poster_w_in - 21.0).abs() < 1e-9);
        assert!(count(&r, 0.3) <= 2);
        // plenty of paper: never enlarge beyond the requested width
        let r = resolve(
            &Params {
                max_sheets: Some(50),
                ..base
            },
            1.0,
        )
        .unwrap();
        assert!((r.poster_w_in - 24.0).abs() < 1e-9);
    }
}
