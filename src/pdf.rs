//! PDF packaging (JPEG pages, split long webtoon strips), CBZ packaging with ComicInfo.xml,
//! Unicode metadata and crash-safe atomic writes.

use anyhow::{Context, Result};
use image::RgbaImage;
use std::io::Write;
use std::path::Path;

use crate::util::{commit_tmp, temp_sibling, xml_escape};

#[derive(Clone)]
pub struct JpegPage {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

pub fn encode_jpeg(img: &RgbaImage, quality: u8) -> Result<JpegPage> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut out = Vec::new();
    let mut enc =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(40, 100));
    enc.encode(
        &rgb,
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .context("encoding JPEG")?;
    Ok(JpegPage {
        width: rgb.width(),
        height: rgb.height(),
        jpeg: out,
    })
}

/// UTF-16BE hex string for PDF text strings (supports Persian titles).
pub fn pdf_hex_string(s: &str) -> String {
    let mut hex = String::from("<FEFF");
    for u in s.encode_utf16() {
        hex.push_str(&format!("{u:04X}"));
    }
    hex.push('>');
    hex
}

/// Write a JPEG-page PDF. Long pages are split across multiple PDF pages (webtoon-friendly).
#[allow(dead_code)]
pub fn write_pdf(path: &Path, pages: &[JpegPage], title: &str) -> Result<()> {
    let refs: Vec<&JpegPage> = pages.iter().collect();
    write_pdf_refs(path, &refs, title, 1100.0)
}

/// Borrowing variant so the pipeline does not have to duplicate every page buffer.
/// `max_width` is the maximum PDF page width in points (cfg.render.max_width).
pub fn write_pdf_refs(path: &Path, pages: &[&JpegPage], title: &str, max_width: f32) -> Result<()> {
    write_pdf_refs_bookmarks(path, pages, title, max_width, &[])
}

/// Write a PDF with optional Unicode bookmarks (title, 0-based index into `pages`).
/// Emits PDF `/Outlines` and `/PageMode /UseOutlines` when bookmarks are given.
pub fn write_pdf_refs_bookmarks(
    path: &Path,
    pages: &[&JpegPage],
    title: &str,
    max_width: f32,
    bookmarks: &[(String, usize)],
) -> Result<()> {
    let tmp = temp_sibling(path);
    if let Some(parent) = tmp.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut f =
        std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    let mut offset: u64 = 0;
    let write = |f: &mut std::fs::File, offset: &mut u64, b: &[u8]| -> Result<()> {
        f.write_all(b)?;
        *offset += b.len() as u64;
        Ok(())
    };
    write(&mut f, &mut offset, b"%PDF-1.4\n")?;
    write(&mut f, &mut offset, &[b'%', 0xe2, 0xe3, 0xcf, 0xd3, b'\n'])?;
    let mut offsets: Vec<(usize, u64)> = Vec::new();
    let mut next_obj = 4usize;
    let mut kids: Vec<usize> = Vec::new();
    let mut page_first_sheet: Vec<usize> = Vec::with_capacity(pages.len());
    const MAX_H: f32 = 12000.0;

    let emit = |f: &mut std::fs::File,
                offset: &mut u64,
                no: usize,
                dict: &str,
                stream: Option<&[u8]>,
                offsets: &mut Vec<(usize, u64)>|
     -> Result<()> {
        offsets.push((no, *offset));
        write(f, offset, format!("{no} 0 obj\n{dict}\n").as_bytes())?;
        if let Some(s) = stream {
            write(f, offset, b"stream\n")?;
            write(f, offset, s)?;
            write(f, offset, b"\nendstream\n")?;
        }
        write(f, offset, b"endobj\n")?;
        Ok(())
    };

    for p in pages {
        let img_no = next_obj;
        next_obj += 1;
        let dict = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>", p.width, p.height, p.jpeg.len());
        emit(
            &mut f,
            &mut offset,
            img_no,
            &dict,
            Some(&p.jpeg),
            &mut offsets,
        )?;
        let s = (0.75f32).min(max_width.clamp(200.0, 4000.0) / p.width as f32);
        let pw = p.width as f32 * s;
        let ph = p.height as f32 * s;
        // Pages taller than the PDF sheet limit are split into equal-height sheets so no
        // tiny leftover strip page is ever produced.
        let sheets = ((ph / MAX_H).ceil() as usize).max(1);
        let base_h = ph / sheets as f32;
        let mut off = 0.0f32;
        let mut first_sheet: Option<usize> = None;
        for k in 0..sheets {
            let sh = if k + 1 == sheets { ph - off } else { base_h };
            let page_no = next_obj;
            next_obj += 1;
            if first_sheet.is_none() {
                first_sheet = Some(page_no);
            }
            let cont_no = next_obj;
            next_obj += 1;
            let cs = format!("q {pw:.2} 0 0 {ph:.2} 0 {:.2} cm /Im0 Do Q", sh + off - ph);
            emit(
                &mut f,
                &mut offset,
                cont_no,
                &format!("<< /Length {} >>", cs.len()),
                Some(cs.as_bytes()),
                &mut offsets,
            )?;
            emit(&mut f, &mut offset, page_no, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {sh:.2}] /Resources << /XObject << /Im0 {img_no} 0 R >> >> /Contents {cont_no} 0 R >>"), None, &mut offsets)?;
            kids.push(page_no);
            off += sh;
        }
        page_first_sheet.push(first_sheet.unwrap_or(0));
    }
    // --- optional PDF outline/bookmarks (Unicode titles via UTF-16BE hex strings) ---
    let valid_marks: Vec<&(String, usize)> = bookmarks
        .iter()
        .filter(|(_, pg)| page_first_sheet.get(*pg).copied().unwrap_or(0) != 0)
        .collect();
    let mut outlines_ref = String::new();
    if !valid_marks.is_empty() {
        let root_obj = next_obj;
        next_obj += 1;
        let first_item = next_obj;
        let n = valid_marks.len();
        let item_objs: Vec<usize> = (0..n).map(|i| first_item + i).collect();
        for (i, (bm_title, pg)) in valid_marks.iter().enumerate() {
            let mut dict = format!(
                "<< /Title {} /Parent {root_obj} 0 R /Dest [{} 0 R /Fit]",
                pdf_hex_string(bm_title),
                page_first_sheet[*pg]
            );
            if i > 0 {
                dict.push_str(&format!(" /Prev {} 0 R", item_objs[i - 1]));
            }
            if i + 1 < n {
                dict.push_str(&format!(" /Next {} 0 R", item_objs[i + 1]));
            }
            dict.push_str(" >>");
            emit(&mut f, &mut offset, item_objs[i], &dict, None, &mut offsets)?;
        }
        emit(
            &mut f,
            &mut offset,
            root_obj,
            &format!(
                "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
                item_objs[0],
                item_objs[n - 1],
                n
            ),
            None,
            &mut offsets,
        )?;
        outlines_ref = format!(" /Outlines {root_obj} 0 R /PageMode /UseOutlines");
    }
    let kids_str = kids
        .iter()
        .map(|k| format!("{k} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    emit(
        &mut f,
        &mut offset,
        2,
        &format!(
            "<< /Type /Pages /Kids [{kids_str}] /Count {} >>",
            kids.len()
        ),
        None,
        &mut offsets,
    )?;
    emit(
        &mut f,
        &mut offset,
        1,
        &format!(
            "<< /Type /Catalog /Pages 2 0 R /PageLayout /OneColumn{} >>",
            outlines_ref
        ),
        None,
        &mut offsets,
    )?;
    emit(
        &mut f,
        &mut offset,
        3,
        &format!(
            "<< /Title {} /Creator (KUMO) /Producer (KUMO Studio {}) /Subject {} >>",
            pdf_hex_string(title),
            env!("CARGO_PKG_VERSION"),
            pdf_hex_string("Manga / manhwa translation")
        ),
        None,
        &mut offsets,
    )?;

    offsets.sort_by_key(|(n, _)| *n);
    let xref = offset;
    let max_obj = offsets.iter().map(|(n, _)| *n).max().unwrap_or(3);
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", max_obj + 1);
    let map: std::collections::HashMap<usize, u64> = offsets.into_iter().collect();
    for i in 1..=max_obj {
        match map.get(&i) {
            Some(o) => x.push_str(&format!("{o:010} 00000 n \n")),
            None => x.push_str("0000000000 65535 f \n"),
        }
    }
    write(&mut f, &mut offset, x.as_bytes())?;
    write(
        &mut f,
        &mut offset,
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            max_obj + 1
        )
        .as_bytes(),
    )?;
    drop(f);
    commit_tmp(&tmp, path)?;
    Ok(())
}

/// Comic metadata for CBZ readers (Komga, Kavita, Tachiyomi, Paperback, ...).
#[derive(Debug, Clone, Default)]
pub struct ComicInfo {
    pub title: String,
    pub series: String,
    pub number: Option<String>,
    pub language: String,
    pub writer: Option<String>,
    pub page_count: usize,
}

impl ComicInfo {
    pub fn to_xml(&self) -> String {
        let mut x = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\n");
        let tags: [(&str, String); 7] = [
            ("Title", self.title.clone()),
            ("Series", self.series.clone()),
            ("Number", self.number.clone().unwrap_or_default()),
            ("Summary", "Translated and typeset with KUMO Studio".into()),
            ("LanguageISO", self.language.clone()),
            ("PageCount", self.page_count.to_string()),
            ("Manga", "YesAndRightToLeft".into()),
        ];
        for (tag, val) in tags {
            if !val.is_empty() {
                x.push_str(&format!("  <{tag}>{}</{tag}>\n", xml_escape(&val)));
            }
        }
        if let Some(w) = &self.writer {
            if !w.trim().is_empty() {
                x.push_str(&format!("  <Writer>{}</Writer>\n", xml_escape(w)));
            }
        }
        x.push_str("</ComicInfo>\n");
        x
    }
}

#[allow(dead_code)]
pub fn write_cbz_with_info(
    path: &Path,
    files: &[(String, Vec<u8>)],
    info: Option<&ComicInfo>,
) -> Result<()> {
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    write_cbz_refs(path, &refs, info)
}

/// Zero-copy CBZ writer: pages are borrowed instead of cloned into a second buffer table.
pub fn write_cbz_refs(
    path: &Path,
    files: &[(&str, &[u8])],
    info: Option<&ComicInfo>,
) -> Result<()> {
    let tmp = temp_sibling(path);
    if let Some(parent) = tmp.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let f = std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    let mut zip = zip::ZipWriter::new(f);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    if let Some(ci) = info {
        zip.start_file("ComicInfo.xml", opts)?;
        zip.write_all(ci.to_xml().as_bytes())?;
    }
    for (name, data) in files {
        // never let callers inject archive paths
        let safe = name.rsplit(['/', '\\']).next().unwrap_or(name);
        zip.start_file(safe, opts)?;
        zip.write_all(data)?;
    }
    zip.finish()?;
    commit_tmp(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_valid_pdf_and_cbz() {
        let img = RgbaImage::from_pixel(32, 64, image::Rgba([10, 20, 30, 255]));
        let jp = encode_jpeg(&img, 80).unwrap();
        let dir = std::env::temp_dir().join(format!("kumo-pdf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("t.pdf");
        write_pdf(
            &pdf,
            &[JpegPage {
                width: jp.width,
                height: jp.height,
                jpeg: jp.jpeg.clone(),
            }],
            "تست کومو",
        )
        .unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Title <FEFF")); // unicode title preserved
        let cbz = dir.join("t.cbz");
        let info = ComicInfo {
            title: "Ch 1".into(),
            series: "Test & Series".into(),
            number: Some("1".into()),
            language: "fa".into(),
            writer: None,
            page_count: 1,
        };
        write_cbz_with_info(&cbz, &[("001.jpg".into(), jp.jpeg.clone())], Some(&info)).unwrap();
        let f = std::fs::File::open(&cbz).unwrap();
        let mut z = zip::ZipArchive::new(f).unwrap();
        let mut xml = String::new();
        use std::io::Read;
        z.by_name("ComicInfo.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("<Series>Test &amp; Series</Series>"));
        assert!(xml.contains("<LanguageISO>fa</LanguageISO>"));
        assert!(xml.contains("<Manga>YesAndRightToLeft</Manga>"));
        // custom page width changes the MediaBox width
        let narrow = dir.join("narrow.pdf");
        write_pdf_refs(
            &narrow,
            &[&JpegPage {
                // a wide page must be capped at max_width (512 * 0.625 = 320 pt)
                width: 512,
                height: jp.height,
                jpeg: jp.jpeg.clone(),
            }],
            "x",
            320.0,
        )
        .unwrap();
        let bm = dir.join("bm.pdf");
        write_pdf_refs_bookmarks(
            &bm,
            &[&JpegPage {
                width: jp.width,
                height: jp.height,
                jpeg: jp.jpeg.clone(),
            }],
            "book",
            500.0,
            &[("بخش اول".to_string(), 0), ("Missing".to_string(), 99)],
        )
        .unwrap();
        let bt = String::from_utf8_lossy(&std::fs::read(&bm).unwrap()).to_string();
        assert!(bt.contains("/Type /Outlines"));
        assert!(bt.contains("/PageMode /UseOutlines"));
        assert!(bt.contains("/Dest [5 0 R /Fit]")); // image obj 4, page obj 5; missing bookmark skipped
        let nt = String::from_utf8_lossy(&std::fs::read(&narrow).unwrap()).to_string();
        assert!(
            nt.contains("/MediaBox [0 0 320.00"),
            "max width must be honoured: {nt}"
        );
        // a very tall page splits into balanced sheets (no tiny leftover strip page)
        let tall = dir.join("tall.pdf");
        write_pdf_refs(
            &tall,
            &[&JpegPage {
                width: 520,
                height: 30000,
                jpeg: jp.jpeg.clone(),
            }],
            "tall",
            540.0,
        )
        .unwrap();
        let tt = String::from_utf8_lossy(&std::fs::read(&tall).unwrap()).to_string();
        assert_eq!(tt.matches("/MediaBox").count(), 2);
        assert!(tt.contains("/Count 2"));
        assert!(tt.contains(" 11250.00]"));
        assert!(!tt.contains(" 12000.00]"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
