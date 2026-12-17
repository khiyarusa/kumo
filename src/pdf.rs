//! PDF packaging (JPEG pages, split long webtoon strips) and CBZ packaging.

use anyhow::{Context, Result};
use image::RgbaImage;
use std::io::Write;
use std::path::Path;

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

pub fn write_pdf(path: &Path, pages: &[JpegPage], title: &str) -> Result<()> {
    let enc = |s: &str| s.as_bytes().to_vec();
    let mut parts: Vec<Vec<u8>> = Vec::new();
    parts.push(b"%PDF-1.4\n".to_vec());
    parts.push(vec![b'%', 0xe2, 0xe3, 0xcf, 0xd3, b'\n']);
    let mut offset: u64 = parts.iter().map(|p| p.len() as u64).sum();
    let mut offsets: Vec<(usize, u64)> = Vec::new();
    let mut next_obj = 4usize;
    let mut obj_bufs: Vec<(usize, Vec<u8>)> = Vec::new();

    let make_obj =
        |no: usize, dict: &str, stream: Option<&[u8]>, out: &mut Vec<(usize, Vec<u8>)>| {
            let mut b = Vec::new();
            b.extend_from_slice(format!("{no} 0 obj\n{dict}\n").as_bytes());
            if let Some(s) = stream {
                b.extend_from_slice(b"stream\n");
                b.extend_from_slice(s);
                b.extend_from_slice(b"\nendstream\n");
            }
            b.extend_from_slice(b"endobj\n");
            out.push((no, b));
        };

    let mut kids: Vec<usize> = Vec::new();
    const MAX_H: f32 = 12000.0;
    for p in pages {
        let img_no = next_obj;
        next_obj += 1;
        let dict = format!("<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>", p.width, p.height, p.jpeg.len());
        make_obj(img_no, &dict, Some(&p.jpeg), &mut obj_bufs);
        let s = (0.75f32).min(1100.0 / p.width as f32);
        let pw = p.width as f32 * s;
        let ph = p.height as f32 * s;
        let mut off = 0.0f32;
        loop {
            let sh = MAX_H.min(ph - off);
            let page_no = next_obj;
            next_obj += 1;
            let cont_no = next_obj;
            next_obj += 1;
            let cs = format!("q {pw:.2} 0 0 {ph:.2} 0 {:.2} cm /Im0 Do Q", sh + off - ph);
            make_obj(
                cont_no,
                &format!("<< /Length {} >>", cs.len()),
                Some(cs.as_bytes()),
                &mut obj_bufs,
            );
            make_obj(page_no, &format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {sh:.2}] /Resources << /XObject << /Im0 {img_no} 0 R >> >> /Contents {cont_no} 0 R >>"), None, &mut obj_bufs);
            kids.push(page_no);
            off += sh;
            if off >= ph - 0.5 {
                break;
            }
        }
    }
    let kids_str = kids
        .iter()
        .map(|k| format!("{k} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    make_obj(
        2,
        &format!(
            "<< /Type /Pages /Kids [{kids_str}] /Count {} >>",
            kids.len()
        ),
        None,
        &mut obj_bufs,
    );
    make_obj(
        1,
        "<< /Type /Catalog /Pages 2 0 R /PageLayout /OneColumn >>",
        None,
        &mut obj_bufs,
    );
    let mut hex = String::from("FEFF");
    for ch in title.chars() {
        for u in ch
            .encode_utf16(&mut [0u16; 2])
            .iter()
            .take_while(|&&x| x != 0)
        {
            hex.push_str(&format!("{:04X}", u));
        }
    }
    let _ = hex; // keep title safely ASCII in Info
    let safe_title: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .collect();
    make_obj(
        3,
        &format!(
            "<< /Title ({}) /Creator (KUMO) /Producer (KUMO Studio) >>",
            safe_title.replace('(', "\\(").replace(')', "\\)")
        ),
        None,
        &mut obj_bufs,
    );
    let _ = enc;

    obj_bufs.sort_by_key(|(n, _)| *n);
    for (no, buf) in obj_bufs {
        offsets.push((no, offset));
        offset += buf.len() as u64;
        parts.push(buf);
    }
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
    parts.push(x.into_bytes());
    parts.push(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            max_obj + 1
        )
        .into_bytes(),
    );
    let mut f =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    for p in parts {
        f.write_all(&p)?;
    }
    Ok(())
}

pub fn write_cbz(path: &Path, files: &[(String, Vec<u8>)]) -> Result<()> {
    let f = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut zip = zip::ZipWriter::new(f);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in files {
        zip.start_file(name.as_str(), opts)?;
        zip.write_all(data)?;
    }
    zip.finish()?;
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
            "Test",
        )
        .unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let cbz = dir.join("t.cbz");
        write_cbz(&cbz, &[("001.jpg".into(), jp.jpeg)]).unwrap();
        assert!(cbz.metadata().unwrap().len() > 100);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
