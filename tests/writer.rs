//! Merging, splitting and encoding: the output is read back by tiff-wasm and, when libtiff's tools are installed,
//! checked by libtiff itself (tiffinfo -D reads every strip; tiff2rgba decodes every page).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tiff_wasm::ifd::{Entry, Header};
use tiff_wasm::{EncodeOptions, Mode, RasterInput, Samples, TiffFile, TiffWriter};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(name: &str) -> Vec<u8> {
    fs::read(fixtures().join(name)).unwrap()
}

fn pages(data: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut file = TiffFile::new(data.to_vec()).unwrap();
    (0..file.page_count())
        .map(|i| {
            let p = file.decode_with(i, &tiff_wasm::DecodeOptions { region: None, orientation: tiff_wasm::Orientation::Libtiff }).unwrap();
            (p.width, p.height, p.rgba)
        })
        .collect()
}

/// libtiff must read the whole file without errors (skipped when libtiff's tools are not installed).
fn libtiff_accepts(data: &[u8], name: &str) {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::write(&path, data).unwrap();
    let Ok(info) = Command::new("tiffinfo").arg("-D").arg(&path).output() else { return };
    let stderr = String::from_utf8_lossy(&info.stderr);
    // tiffinfo -D also complains about some valid files it reads raw (old-style JPEG, JPEG tiles): only errors count.
    assert!(!stderr.contains("rror"), "tiffinfo rejects {name}: {stderr}");
    let rgba = path.with_extension("rgba.tif");
    let out = Command::new("tiff2rgba").arg(&path).arg(&rgba).output().unwrap();
    assert!(out.status.success(), "tiff2rgba rejects {name}: {}", String::from_utf8_lossy(&out.stderr));
}

fn sources() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".tif"))
        .collect();
    names.sort();
    names
}

#[test]
fn merging_every_fixture_keeps_every_page() {
    let mut writer = TiffWriter::new();
    let mut expected = Vec::new();
    for name in sources() {
        let data = read(&name);
        writer.add_pages(&data, None).unwrap_or_else(|e| panic!("{name}: {e}"));
        expected.extend(pages(&data).into_iter().map(|p| (name.clone(), p)));
    }
    let merged = writer.finish().unwrap();
    let got = pages(&merged);
    assert_eq!(got.len(), expected.len());
    for (i, ((name, want), got)) in expected.iter().zip(&got).enumerate() {
        assert!(want == got, "merged page {i} (from {name}) differs");
    }
    libtiff_accepts(&merged, "merged-all.tif");
}

#[test]
fn split_and_reorder() {
    let data = read("multipage.tif");
    let source = pages(&data);
    let mut writer = TiffWriter::new();
    assert_eq!(writer.add_pages(&data, Some(&[4, 0, 2])).unwrap(), 3);
    let out = writer.finish().unwrap();
    let got = pages(&out);
    assert!(got[0] == source[4] && got[1] == source[0] && got[2] == source[2]);
    assert!(writer.add_pages(&data, Some(&[5])).is_err());
    assert!(writer.finish().is_err(), "the writer is empty after finish");
    libtiff_accepts(&out, "split.tif");
}

fn encode(rgba: &[u8], width: u32, height: u32, mode: Mode, compression: u32) -> Vec<u8> {
    let mut writer = TiffWriter::new();
    let options = EncodeOptions { mode, compression, threshold: 128, dpi: 300.0, ..Default::default() };
    writer.add_rgba(rgba, width, height, &options).unwrap_or_else(|e| panic!("{mode:?} {compression}: {e}"));
    writer.finish().unwrap()
}

#[test]
fn encoding_round_trips() {
    // (fixture, modes that keep it exactly)
    let cases = [
        ("bilevel-none.tif", vec![Mode::Bilevel, Mode::Gray, Mode::Rgb, Mode::Rgba, Mode::Auto]),
        ("gray8-none.tif", vec![Mode::Gray, Mode::Rgb, Mode::Rgba, Mode::Auto]),
        ("rgb8-none.tif", vec![Mode::Rgb, Mode::Rgba, Mode::Auto]),
        ("rgba8-lzw.tif", vec![Mode::Rgba, Mode::Auto]),
    ];
    for (name, modes) in cases {
        let (w, h, rgba) = pages(&read(name)).remove(0);
        for mode in modes {
            let compressions: &[u32] = if mode == Mode::Bilevel { &[0, 1, 4, 5, 8, 32773, 50000] } else { &[0, 1, 5, 8, 32773, 50000] };
            for &compression in compressions {
                let out = encode(&rgba, w, h, mode, compression);
                let (gw, gh, got) = pages(&out).remove(0);
                assert_eq!((gw, gh), (w, h));
                assert!(got == rgba, "{name} {mode:?} compression {compression}: pixels differ");
                libtiff_accepts(&out, &format!("enc-{name}-{mode:?}-{compression}.tif"));
            }
        }
    }
}

#[test]
fn auto_mode_picks_the_smallest_fitting_kind() {
    use tiff::{decoder::Decoder, tags::Tag, ColorType};
    let auto = |name: &str| {
        let (w, h, rgba) = pages(&read(name)).remove(0);
        let mut decoder = Decoder::new(std::io::Cursor::new(encode(&rgba, w, h, Mode::Auto, 0))).unwrap();
        let compression = decoder.get_tag_u32(Tag::Compression).unwrap();
        (decoder.colortype().unwrap(), compression)
    };
    assert_eq!(auto("bilevel-none.tif"), (ColorType::Gray(1), 4), "black and white: 1 bit, CCITT G4");
    assert_eq!(auto("gray8-none.tif"), (ColorType::Gray(8), 5), "neutral: 8-bit gray, LZW");
    assert_eq!(auto("rgb8-none.tif"), (ColorType::RGB(8), 5));
    assert_eq!(auto("rgba8-lzw.tif"), (ColorType::RGBA(8), 5));
}

#[test]
fn encoding_rejects_bad_input() {
    let mut writer = TiffWriter::new();
    let options = EncodeOptions { mode: Mode::Gray, compression: 4, threshold: 128, dpi: 0.0, ..Default::default() };
    assert!(writer.add_rgba(&[0; 16], 2, 2, &options).is_err(), "G4 needs bilevel");
    let options = EncodeOptions { mode: Mode::Auto, compression: 0, threshold: 128, dpi: 0.0, ..Default::default() };
    assert!(writer.add_rgba(&[0; 15], 2, 2, &options).is_err(), "wrong length");
    assert!(writer.add_rgba(&[], 0, 0, &options).is_err(), "empty page");
}

/// LibTIFF's RGBA rendering of a file (None when libtiff's tools are not installed).
fn libtiff_rgba(data: &[u8], name: &str) -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::write(&path, data).unwrap();
    let rgba = path.with_extension("rgba.tif");
    let out = Command::new("tiff2rgba").args(["-c", "none"]).arg(&path).arg(&rgba).output().ok()?;
    assert!(out.status.success(), "tiff2rgba rejects {name}: {}", String::from_utf8_lossy(&out.stderr));
    let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(fs::read(&rgba).unwrap())).unwrap();
    let tiff::decoder::DecodingResult::U8(v) = decoder.read_image().unwrap() else { panic!() };
    Some(v)
}

fn sample_bytes(s: &Samples) -> Vec<u8> {
    match s {
        Samples::U8(v) => v.clone(),
        Samples::U16(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::U32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::I16(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        Samples::F32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn tiled_and_zstd_encoding() {
    let (w, h, rgba) = pages(&read("rgb8-none.tif")).remove(0);
    for compression in [1, 5, 8, 32773, 50000] {
        let mut writer = TiffWriter::new();
        let options = EncodeOptions { mode: Mode::Rgb, compression, tile: Some((64, 48)), ..Default::default() };
        writer.add_rgba(&rgba, w, h, &options).unwrap();
        let out = writer.finish().unwrap();
        assert!(pages(&out)[0].2 == rgba, "tiled compression {compression}");
        libtiff_accepts(&out, &format!("tiled-{compression}.tif"));
    }
}

#[test]
fn jpeg_encoding() {
    for (name, mode) in [("rgb8-none.tif", Mode::Rgb), ("gray8-none.tif", Mode::Gray)] {
        let (w, h, rgba) = pages(&read(name)).remove(0);
        for tile in [None, Some((64, 64))] {
            let mut writer = TiffWriter::new();
            let options = EncodeOptions { mode, compression: 7, quality: 92, tile, ..Default::default() };
            writer.add_rgba(&rgba, w, h, &options).unwrap();
            let out = writer.finish().unwrap();
            let ours = pages(&out).remove(0).2;
            let mean = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum::<u64>() as f64 / a.len() as f64;
            assert!(mean(&ours, &rgba) < 4.0, "{name} {tile:?}: JPEG too far from the source ({})", mean(&ours, &rgba));
            if let Some(libtiff) = libtiff_rgba(&out, &format!("jpeg-{name}-{}.tif", tile.is_some())) {
                assert!(mean(&ours, &libtiff) < 2.0, "{name} {tile:?}: LibTIFF reads it differently ({})", mean(&ours, &libtiff));
            }
        }
    }
    let mut writer = TiffWriter::new();
    let options = EncodeOptions { mode: Mode::Rgba, compression: 7, ..Default::default() };
    assert!(writer.add_rgba(&[0; 16], 2, 2, &options).is_err(), "JPEG has no alpha");
}

#[test]
fn raster_round_trips() {
    // (file, bits, format, photometric)
    let cases = [
        ("extra/float32-deflate-predictor.tif", 32, 3, 1),
        ("extra/int16.tif", 16, 2, 1),
        ("extra/gray12.tif", 12, 1, 1),
        ("rgb16-deflate.tif", 16, 1, 2),
        ("gray16-none.tif", 16, 1, 1),
        ("palette8-lzw.tif", 8, 1, 3),
        ("gray4-none.tif", 4, 1, 1),
    ];
    for (name, bits, format, photometric) in cases {
        let mut file = TiffFile::new(read(name)).unwrap();
        let colormap = (photometric == 3).then(|| file.ifd(0).unwrap().uints(320).unwrap().into_iter().map(|v| v as u16).collect());
        let raster = file.decode_samples(0, None).unwrap();
        let data = sample_bytes(&raster.data);
        for compression in [1, 5, 8, 32773, 50000] {
            for tile in [None, Some((32, 32))] {
                let mut writer = TiffWriter::new();
                let input = RasterInput {
                    width: raster.width,
                    height: raster.height,
                    samples_per_pixel: raster.samples_per_pixel,
                    bits,
                    format,
                    photometric,
                    data: &data,
                    colormap: colormap.clone(),
                    extra: Vec::new(),
                };
                writer.add_raster(&input, &EncodeOptions { compression, tile, ..Default::default() }).unwrap_or_else(|e| panic!("{name}: {e}"));
                let out = writer.finish().unwrap();
                let back = TiffFile::new(out.clone()).unwrap().decode_samples(0, None).unwrap();
                assert!(sample_bytes(&back.data) == data, "{name} compression {compression} {tile:?}");
                let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("raster-{compression}.tif"));
                fs::write(&path, &out).unwrap();
                if let Ok(info) = Command::new("tiffinfo").arg("-D").arg(&path).output() {
                    let stderr = String::from_utf8_lossy(&info.stderr);
                    assert!(!stderr.contains("rror"), "tiffinfo rejects {name} {compression}: {stderr}");
                }
            }
        }
    }
}

#[test]
fn bigtiff_output() {
    let data = read("multipage.tif");
    let mut writer = TiffWriter::with_format(true);
    writer.add_pages(&data, None).unwrap();
    let (w, h, rgba) = pages(&read("rgb8-none.tif")).remove(0);
    writer.add_rgba(&rgba, w, h, &EncodeOptions { mode: Mode::Rgb, tile: Some((64, 64)), ..Default::default() }).unwrap();
    let out = writer.finish().unwrap();
    assert_eq!(&out[..4], b"II+\0");
    let got = pages(&out);
    let mut want = pages(&data);
    want.push((w, h, rgba));
    assert!(got == want);
    libtiff_accepts(&out, "big.tif");
}

#[test]
fn merging_keeps_exif_gps_and_sub_ifds() {
    let source = read("exif.tif");
    let mut writer = TiffWriter::new();
    writer.add_pages(&read("gray8-none.tif"), None).unwrap();
    writer.add_pages(&source, None).unwrap();
    writer.add_pages(&read("subifd.tif"), None).unwrap();
    let out = writer.finish().unwrap();
    let dirs = |data: &[u8], page: usize, tag: u16| {
        let h = Header::read(data).unwrap();
        let ifd = h.chain(data, h.first).remove(page);
        let (dir, _) = h.read_ifd(data, ifd.uint(tag).unwrap()).unwrap();
        dir.entries.iter().map(|e| (e.tag, e.typ, e.data.clone())).collect::<Vec<_>>()
    };
    assert_eq!(dirs(&out, 1, 34665), dirs(&source, 0, 34665), "Exif");
    assert_eq!(dirs(&out, 1, 34853), dirs(&source, 0, 34853), "GPS");
    let mut file = TiffFile::new(out.clone()).unwrap();
    let subs = file.sub_pages(2).unwrap();
    assert_eq!(subs.len(), 2);
    let mut original = TiffFile::new(read("subifd.tif")).unwrap();
    let original_subs = original.sub_pages(0).unwrap();
    for (a, b) in subs.iter().zip(&original_subs) {
        assert_eq!(sample_bytes(&file.decode_samples(*a, None).unwrap().data), sample_bytes(&original.decode_samples(*b, None).unwrap().data));
    }
    libtiff_accepts(&out, "exif-merged.tif");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("exif-merged.tif");
    if let Ok(info) = Command::new("tiffinfo").arg(&path).output() {
        let text = String::from_utf8_lossy(&info.stdout);
        assert!(text.contains("EXIF directory") && text.contains("GPS directory"), "{text}");
    }
}

#[test]
fn extra_tags() {
    let (w, h, rgba) = pages(&read("gray8-none.tif")).remove(0);
    let tags = vec![Entry::ascii(270, "Invoice 42"), Entry::ascii(315, "Scanner"), Entry::shorts(296, &[3]), Entry::rational(282, 118.0), Entry::rational(283, 118.0)];
    let mut writer = TiffWriter::new();
    writer.add_rgba(&rgba, w, h, &EncodeOptions { tags, ..Default::default() }).unwrap();
    let out = writer.finish().unwrap();
    let file = TiffFile::new(out.clone()).unwrap();
    let ifd = file.ifd(0).unwrap();
    assert_eq!(ifd.get(270).unwrap().data, b"Invoice 42\0");
    assert_eq!(ifd.uint(296), Some(3));
    assert_eq!(ifd.floats(282).unwrap(), vec![118.0]);
    libtiff_accepts(&out, "tags.tif");
    let mut writer = TiffWriter::new();
    let bad = EncodeOptions { tags: vec![Entry::longs(256, &[5])], ..Default::default() };
    assert!(writer.add_rgba(&rgba, w, h, &bad).is_err(), "structural tags are refused");
}
