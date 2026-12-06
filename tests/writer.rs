//! Merging, splitting and encoding: the output is read back by tiff-wasm and, when libtiff's tools are installed,
//! checked by libtiff itself (tiffinfo -D reads every strip; tiff2rgba decodes every page).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tiff_wasm::{EncodeOptions, Mode, TiffFile, TiffWriter};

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
            let p = file.decode(i).unwrap();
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
    assert!(info.status.success() && !stderr.contains("rror"), "tiffinfo rejects {name}: {stderr}");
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
    let options = EncodeOptions { mode, compression, threshold: 128, dpi: 300.0 };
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
            let compressions: &[u32] = if mode == Mode::Bilevel { &[0, 1, 4, 5, 8, 32773] } else { &[0, 1, 5, 8, 32773] };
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
    let options = EncodeOptions { mode: Mode::Gray, compression: 4, threshold: 128, dpi: 0.0 };
    assert!(writer.add_rgba(&[0; 16], 2, 2, &options).is_err(), "G4 needs bilevel");
    let options = EncodeOptions { mode: Mode::Auto, compression: 0, threshold: 128, dpi: 0.0 };
    assert!(writer.add_rgba(&[0; 15], 2, 2, &options).is_err(), "wrong length");
    assert!(writer.add_rgba(&[], 0, 0, &options).is_err(), "empty page");
}
