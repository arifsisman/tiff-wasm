//! Every fixture is decoded page by page and compared with libtiff's RGBA reading of it (tests/fixtures/*.ref.tiff,
//! written by tiff2rgba, i.e. what tiff.js shows). Lossless pages must match exactly; JPEG pages within a small
//! tolerance (libjpeg and zune-jpeg round differently).
//!
//! Regenerate the fixtures with `node scripts/make-fixtures.mjs`.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

use tiff::decoder::{Decoder, DecodingResult};
use tiff_wasm::{DecodeOptions, Orientation, TiffFile};

const LIBTIFF: DecodeOptions = DecodeOptions { region: None, orientation: Orientation::Libtiff };

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Pages of a tiff2rgba output as RGBA8.
fn reference(name: &str) -> Vec<(u32, u32, Vec<u8>)> {
    let data = fs::read(fixtures().join(name.replace(".tif", ".ref.tiff"))).unwrap();
    let mut decoder = Decoder::new(Cursor::new(data)).unwrap();
    let mut pages = Vec::new();
    loop {
        let (w, h) = decoder.dimensions().unwrap();
        let DecodingResult::U8(rgba) = decoder.read_image().unwrap() else { panic!("8-bit reference expected") };
        assert_eq!(rgba.len(), (w * h * 4) as usize, "{name}: reference is not RGBA");
        pages.push((w, h, rgba));
        if !decoder.more_images() {
            break;
        }
        decoder.next_image().unwrap();
    }
    pages
}

fn check(name: &str) -> Result<(), String> {
    let data = fs::read(fixtures().join(name)).unwrap();
    let mut file = TiffFile::new(data).map_err(|e| format!("open: {e}"))?;
    let expected = reference(name);
    if file.page_count() as usize != expected.len() {
        return Err(format!("{} pages, expected {}", file.page_count(), expected.len()));
    }
    // Decode the pages out of order: seeking must not depend on the previous page.
    let mut order: Vec<u32> = (0..file.page_count()).rev().collect();
    order.push(0);
    for page in order {
        let (w, h, want) = &expected[page as usize];
        let got = file.decode_with(page, &LIBTIFF).map_err(|e| format!("page {page}: {e}"))?;
        if (got.width, got.height) != (*w, *h) {
            return Err(format!("page {page}: size {}x{}, expected {w}x{h}", got.width, got.height));
        }
        let mut rgba = got.rgba;
        if name.starts_with("rgba8") {
            // libtiff premultiplies unassociated alpha; we keep it straight (what ImageData wants).
            for px in rgba.chunks_exact_mut(4) {
                let a = px[3] as u32;
                for c in &mut px[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
        }
        // JPEG pages: tolerance for the IDCT and colour conversion rounding of the two JPEG decoders.
        let lossy = name.contains("jpeg") || (name == "multipage.tif" && page == 2);
        // Colour conversions LibTIFF computes with lookup tables: our float arithmetic rounds a few pixels apart.
        let converted = ["cielab", "logluv", "ycbcr-subsampled"].iter().any(|p| name.starts_with(p));
        let old_jpeg = name.starts_with("ojpeg");
        let premultiplied = name.starts_with("rgba8");
        let (mut max, mut sum) = (0u32, 0u64);
        for (a, b) in rgba.iter().zip(want) {
            let d = (*a as i32 - *b as i32).unsigned_abs();
            max = max.max(d);
            sum += d as u64;
        }
        let mean = sum as f64 / rgba.len() as f64;
        let ok = if old_jpeg {
            // libjpeg's fancy chroma upsampling against zune-jpeg's, on sharp colour edges.
            mean < 1.5 && max <= 96
        } else if converted {
            mean < 0.05 && max <= 16
        } else if lossy {
            mean < 1.5 && max <= 48
        } else if premultiplied { max <= 1 } else { max == 0 };
        if !ok {
            let first = rgba.iter().zip(want).position(|(a, b)| a != b).unwrap_or(0);
            return Err(format!(
                "page {page}: max diff {max}, mean {mean:.3}; first at pixel {} (x {}, y {}): got {:?}, want {:?}",
                first / 4,
                (first / 4) as u32 % w,
                (first / 4) as u32 / w,
                &rgba[first / 4 * 4..first / 4 * 4 + 4],
                &want[first / 4 * 4..first / 4 * 4 + 4]
            ));
        }
    }
    Ok(())
}

#[test]
fn fixtures_match_libtiff() {
    let mut names: Vec<String> = fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tif"))
        .collect();
    names.sort();
    assert!(names.len() > 40, "fixtures missing: run node scripts/make-fixtures.mjs");

    let failures: Vec<String> =
        names.iter().filter_map(|n| check(n).err().map(|e| format!("{n}: {e}"))).collect();
    for n in &names {
        if !failures.iter().any(|f| f.starts_with(&format!("{n}:"))) {
            println!("ok   {n}");
        }
    }
    assert!(failures.is_empty(), "{} of {} fixtures failed:\n{}", failures.len(), names.len(), failures.join("\n"));
}

#[test]
fn rejects_garbage_and_bad_pages() {
    assert!(TiffFile::new(b"not a tiff".to_vec()).is_err());
    let data = fs::read(fixtures().join("gray8-lzw.tif")).unwrap();
    let mut file = TiffFile::new(data).unwrap();
    assert_eq!(file.page_count(), 1);
    assert!(file.decode(1).is_err());
    assert_eq!(file.page_size(0).unwrap(), (203, 131));
}

#[test]
fn truncated_fax_keeps_decoded_rows() {
    // libtiff (stoponerr = 0) shows the rows decoded before the data ends; so do we.
    let mut data = fs::read(fixtures().join("bilevel-g4.tif")).unwrap();
    let mut probe = Decoder::new(Cursor::new(data.clone())).unwrap();
    let offset = probe.get_tag_u64_vec(tiff::tags::Tag::StripOffsets).unwrap()[0] as usize;
    let count = probe.get_tag_u64_vec(tiff::tags::Tag::StripByteCounts).unwrap()[0] as usize;
    for b in &mut data[offset + count / 2..offset + count] {
        *b = 0xff;
    }
    let page = TiffFile::new(data).unwrap().decode(0).unwrap();
    let want = &reference("bilevel-g4.tif")[0].2;
    let row = 203 * 4;
    assert_eq!(&page.rgba[..row * 10], &want[..row * 10], "first rows must survive");
}
