# Poster Tiler

A free poster tiler: split a poster (PNG, JPEG or PDF, for example a Canva export) into Letter or A4 sheets at full size, so you can print a big poster on a regular home printer. The output is one PDF with one page per sheet. Print it at 100% / Actual size, trim, and tape the sheets together.

Written in Rust with [Rune](https://rune-rs.github.io/) scripting. The layout math lives in `src/tile.rn`. Rust handles the window (native or web) ([egui](https://github.com/emilk/egui)), image and PDF decoding, and PDF output.

**Try it in the browser: https://joelmanuel.me/poster-tiler/**

![Poster Tiler: sheet grid drawn over the poster, 12 sheets](docs/done.png)

![Saving the finished PDF in the browser](docs/saving.png)

## Features

- Input: PNG, JPEG, or PDF (page 1 is used; PDFs are rendered at about 300 DPI with [hayro](https://crates.io/crates/hayro), no external tools needed).
- Live preview of the poster with the sheet grid drawn over it, plus the sheet count.
- Letter or A4, portrait or landscape, adjustable margin and overlap.
- Each page is labelled "Row r Col c" for assembly.
- Transparent backgrounds print white.
- **Smart mode:** choose the maximum number of sheets. It tries every grid and both paper orientations and scales the poster down only as much as needed. It never enlarges past the width you set.

Tip: set Overlap to 0 to use the fewest sheets. Trim the printer margins to join sheets with no gap.

## Build and run

Needs a recent stable Rust toolchain.

```sh
cargo run --release
```

## Web version

The same code compiles to WebAssembly and runs entirely in the browser. Files never leave your machine.

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk   # or: brew install trunk
trunk serve --release # http://127.0.0.1:8080
```

`.github/workflows/pages.yml` builds it with `trunk build --release` and deploys to GitHub Pages on every push to `master`. Enable it once under Settings > Pages > Source: GitHub Actions.

In the browser the page freezes briefly while tiling, and Save shows a download link instead of a file dialog.

## Test

```sh
cargo test --release
```

## Notes

- Print at 100% / Actual size, never "Fit to page".
- Sheets are embedded as JPEG (quality 95).
- The whole poster is held in memory. Very large posters can be slow.
- PDF rendering covers page 1 only; complex effects in some PDFs may render differently from the original.
