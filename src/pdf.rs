//! Minimal PDF writer: one JPEG image per page plus a small text label.
use std::fmt::Write as _;

pub struct Page {
    pub jpeg: Vec<u8>,
    pub px: (u32, u32),
    /// Image rectangle in points: x, y (from bottom-left), width, height.
    pub rect: (f32, f32, f32, f32),
    pub label: String,
}

pub fn write(page_pt: (f32, f32), pages: &[Page]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    let mut obj = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", offsets.len()).bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    };

    let kids: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", 4 + i * 3))
        .collect();
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(
        &mut out,
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()).as_bytes(),
    );
    obj(
        &mut out,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    );

    for (i, p) in pages.iter().enumerate() {
        let n = 4 + i * 3;
        let (x, y, w, h) = p.rect;
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R \
             /Resources << /XObject << /Im {} 0 R >> /Font << /F1 3 0 R >> >> >>",
            page_pt.0,
            page_pt.1,
            n + 1,
            n + 2
        );
        let mut content = String::new();
        let _ = write!(
            content,
            "q {w} 0 0 {h} {x} {y} cm /Im Do Q BT /F1 9 Tf 12 {} Td ({}) Tj ET",
            page_pt.1 - 14.0,
            p.label
        );
        obj(&mut out, page.as_bytes());
        obj(
            &mut out,
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            )
            .as_bytes(),
        );
        let mut img = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            p.px.0,
            p.px.1,
            p.jpeg.len()
        )
        .into_bytes();
        img.extend(&p.jpeg);
        img.extend(b"\nendstream");
        obj(&mut out, &img);
    }

    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .bytes(),
    );
    out
}
