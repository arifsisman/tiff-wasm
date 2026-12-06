//! Features beyond LibTIFF's RGBA reading: exact samples of formats LibTIFF does not render (floats, 12-bit,
//! signed, ICCLab, WebP), SubIFDs, real Orientation, regions, the pixel limit, and robustness on damaged files.

use std::fs;
use std::path::PathBuf;

use tiff_wasm::{DecodeOptions, Orientation, Rect, Samples, TiffFile};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn bytes(s: &Samples) -> Vec<u8> {
    match s {
        Samples::U8(v) => v.clone(),
        Samples::U16(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::U32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::U64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::I8(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::I16(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::I32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::I64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::F32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::F64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
    }
}

fn open(path: PathBuf) -> TiffFile {
    TiffFile::new(fs::read(&path).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn extra_formats_give_exact_samples() {
    let extra = dir().join("extra");
    let mut names: Vec<String> = fs::read_dir(&extra)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tif"))
        .collect();
    names.sort();
    assert!(names.len() >= 7);
    for name in names {
        let mut file = open(extra.join(&name));
        let raster = file.decode_samples(0, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = fs::read(extra.join(name.replace(".tif", ".raw"))).unwrap();
        assert!(bytes(&raster.data) == want, "{name}: samples differ");
        // And it renders.
        file.decode(0).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[test]
fn sub_ifds() {
    let mut file = open(dir().join("subifd.tif"));
    assert_eq!(file.page_count(), 2);
    let subs = file.sub_pages(0).unwrap();
    assert_eq!(subs.len(), 2);
    assert!(file.sub_pages(1).unwrap().is_empty());
    for (i, &handle) in subs.iter().enumerate() {
        let raster = file.decode_samples(handle, None).unwrap();
        let want = fs::read(dir().join(format!("extra/subifd.sub{i}.raw"))).unwrap();
        assert_eq!(bytes(&raster.data), want, "sub image {i}");
    }
    assert_eq!(file.page_size(subs[0]).unwrap(), (102, 66));
    // Handles stay valid next to the main pages.
    assert_eq!(file.page_size(1).unwrap(), (203, 131));
}

/// Pixel (x, y) of an RGBA page.
fn px(p: &tiff_wasm::Page, x: u32, y: u32) -> &[u8] {
    let i = ((y * p.width + x) * 4) as usize;
    &p.rgba[i..i + 4]
}

#[test]
fn orientation_is_applied() {
    let base = open(dir().join("rgb8-none.tif")).decode(0).unwrap();
    let (w, h) = (base.width, base.height);
    for o in 2..=8u32 {
        let page = open(dir().join(format!("rgb8-orientation{o}.tif"))).decode(0).unwrap();
        let transposed = o >= 5;
        assert_eq!((page.width, page.height), if transposed { (h, w) } else { (w, h) }, "orientation {o}");
        // The stored image is `base`; displayed pixel (x, y) comes from stored (sx, sy).
        for (x, y) in [(0, 0), (5, 9), (page.width - 1, 0), (0, page.height - 1), (page.width / 2, page.height / 3)] {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            assert_eq!(px(&page, x, y), px(&base, sx, sy), "orientation {o} at ({x}, {y})");
        }
    }
}

#[test]
fn regions_match_the_whole_page() {
    let names = [
        "rgb8-tiled-lzw.tif",
        "rgb8-tiled-jpeg.tif",
        "bilevel-tiled-g4.tif",
        "palette8-tiled-lzw.tif",
        "rgba8-planar-tiled-zstd.tif",
        "gray8-deflate-predictor.tif",
        "rgb8-planar-deflate.tif",
        "rgb8-orientation6.tif",
        "rgb8-orientation7.tif",
        "ycbcr-subsampled.tif",
        "ojpeg-jif.tif",
    ];
    for name in names {
        let mut file = open(dir().join(name));
        let full = file.decode(0).unwrap();
        for r in [Rect { x: 0, y: 0, width: 1, height: 1 }, Rect { x: 17, y: 33, width: 70, height: 41 }, Rect { x: full.width - 9, y: full.height - 5, width: 9, height: 5 }] {
            let part = file.decode_with(0, &DecodeOptions { region: Some(r), orientation: Orientation::Apply }).unwrap();
            assert_eq!((part.width, part.height), (r.width, r.height), "{name}");
            for y in 0..r.height {
                for x in 0..r.width {
                    assert_eq!(px(&part, x, y), px(&full, r.x + x, r.y + y), "{name}: region {r:?} at ({x}, {y})");
                }
            }
        }
        assert!(file.decode_with(0, &DecodeOptions { region: Some(Rect { x: 1, y: 0, width: full.width, height: 1 }), ..Default::default() }).is_err());
    }
    // Samples of a region.
    let mut file = open(dir().join("extra/float32-deflate-predictor.tif"));
    let all = file.decode_samples(0, None).unwrap();
    let part = file.decode_samples(0, Some(Rect { x: 10, y: 20, width: 5, height: 3 })).unwrap();
    let (Samples::F32(all), Samples::F32(part)) = (all.data, part.data) else { panic!("floats expected") };
    for y in 0..3 {
        for x in 0..5 {
            assert_eq!(part[y * 5 + x], all[(20 + y) * 203 + 10 + x]);
        }
    }
}

#[test]
fn pixel_limit() {
    let mut file = open(dir().join("rgb8-none.tif"));
    file.set_max_pixels(1000);
    assert!(file.decode(0).unwrap_err().contains("limit"));
    assert!(file.decode_with(0, &DecodeOptions { region: Some(Rect { x: 0, y: 0, width: 20, height: 20 }), ..Default::default() }).is_ok());
}

/// Damaged files must fail or decode, never panic or allocate without bound.
#[test]
fn survives_damaged_files() {
    let mut names: Vec<PathBuf> = fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "tif"))
        .collect();
    names.sort();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for path in &names {
        let original = fs::read(path).unwrap();
        for round in 0..40 {
            let mut data = original.clone();
            match round % 4 {
                // A few random bytes anywhere (directories included).
                0 | 1 => {
                    for _ in 0..1 + next() % 8 {
                        let i = (next() % data.len() as u64) as usize;
                        data[i] = next() as u8;
                    }
                }
                // Bytes in the header and first directory.
                2 => {
                    for _ in 0..1 + next() % 4 {
                        let i = (next() % data.len().min(400) as u64) as usize;
                        data[i] = next() as u8;
                    }
                }
                // Truncated.
                _ => data.truncate((next() % data.len() as u64) as usize),
            }
            let Ok(mut file) = TiffFile::new(data) else { continue };
            file.set_max_pixels(1 << 22);
            for page in 0..file.page_count().min(4) {
                let _ = file.decode(page);
                let _ = file.decode_samples(page, None);
                if let Ok(subs) = file.sub_pages(page) {
                    for s in subs.into_iter().take(2) {
                        let _ = file.decode(s);
                    }
                }
            }
        }
    }
}
