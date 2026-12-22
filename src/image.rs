//! Bildvorschau: begrenztes Dekodieren und Verkleinern für die Zelldarstellung.

use std::io::{self, BufRead, Cursor, Read, Seek, SeekFrom};
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::fs_ops::{self, Progress};
use crate::render::Rgb;
use crate::theme::BASE;

/// Größte Datei, die für eine Vorschau gelesen wird.
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_PIXELS: usize = 64_000_000;
const MAX_SIDE: usize = 32_768;
/// Obergrenze für den Puffer des dekodierten Bildes.
const MAX_BUFFER: usize = 256 * 1024 * 1024;
/// Längste Seite der behaltenen, verkleinerten Fassung.
const MAX_KEPT: usize = 1024;

/// Nur ein Bild wird gleichzeitig dekodiert. Sonst summierten sich beim schnellen
/// Blättern durch große Fotos die Puffer aller überholten Vorschauen.
static DECODER: Mutex<()> = Mutex::new(());

/// Ein verkleinertes Bild; daraus entsteht bei jeder Größe die Anzeige neu.
#[derive(Debug, Clone)]
pub struct Picture {
    pub format: &'static str,
    /// Abmessungen des Originals, wie es angezeigt wird.
    pub size: (usize, usize),
    width: usize,
    height: usize,
    pixels: Vec<Rgb>,
}

/// Dekodiertes Bild mit 1 bis 4 Bytes je Pixel (Grau, Grau+Alpha, RGB, RGBA).
struct Raw {
    width: usize,
    height: usize,
    channels: usize,
    data: Vec<u8>,
    /// Ausrichtung nach EXIF, 1 bis 8.
    orientation: u8,
}

type Decode = fn(Source<'_>) -> Result<Raw, String>;

/// Wird die Datei nach ihrer Endung als Bild behandelt?
pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "jpe" | "jfif" | "gif" | "webp"
            )
        })
}

impl Picture {
    /// Lädt ein Bild. Fehler sind fertige Meldungen für die Vorschau.
    pub fn load(path: &Path, size: u64, progress: &Progress) -> Result<Self, String> {
        let too_large = |size| {
            format!(
                "Bild zu groß für die Vorschau ({})",
                fs_ops::human_size(size)
            )
        };
        if size > MAX_FILE {
            return Err(too_large(size));
        }
        let _guard = DECODER.lock().unwrap_or_else(PoisonError::into_inner);
        if progress.is_cancelled() {
            return Err("Abgebrochen".to_owned());
        }
        let (size, bytes) = fs_ops::read_file_prefix(path, MAX_FILE + 1)
            .map_err(|error| fs_ops::describe(&error))?;
        if size > MAX_FILE || bytes.len() as u64 > MAX_FILE {
            return Err(too_large(size));
        }
        Self::decode(bytes, progress)
    }

    fn decode(bytes: Vec<u8>, progress: &Progress) -> Result<Self, String> {
        // Der Inhalt entscheidet, nicht die Endung.
        let (format, decode): (_, Decode) = match bytes.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => ("PNG", decode_png),
            [0xff, 0xd8, 0xff, ..] => ("JPEG", decode_jpeg),
            [b'G', b'I', b'F', b'8', ..] => ("GIF", decode_gif),
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => ("WebP", decode_webp),
            _ => return Err("Kein lesbares Bild".to_owned()),
        };
        let raw = decode(Source {
            inner: Cursor::new(bytes),
            progress,
        })?;
        let stride = raw.width * raw.channels;
        if raw.width == 0 || raw.height == 0 || raw.data.len() < stride * raw.height {
            return Err(damaged(format));
        }
        let (width, height) = fit((raw.width, raw.height), (MAX_KEPT, MAX_KEPT));
        let pixels = shrink((raw.width, raw.height), (width, height), |x, y| {
            let at = y * stride + x * raw.channels;
            let pixel = &raw.data[at..at + raw.channels];
            match *pixel {
                [v] => Rgb(v, v, v),
                [v, a] => over_base(v, v, v, a),
                [r, g, b] => Rgb(r, g, b),
                [r, g, b, a] => over_base(r, g, b, a),
                _ => BASE,
            }
        });
        let picture = Self {
            format,
            size: (raw.width, raw.height),
            width,
            height,
            pixels,
        };
        Ok(picture.oriented(raw.orientation))
    }

    /// Dreht oder spiegelt nach EXIF, damit Fotos aufrecht erscheinen.
    fn oriented(self, orientation: u8) -> Self {
        if !(2..=8).contains(&orientation) {
            return self;
        }
        let (w, h) = (self.width, self.height);
        let swapped = orientation >= 5;
        let (width, height) = if swapped { (h, w) } else { (w, h) };
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for y in 0..height {
            for x in 0..width {
                let (sx, sy) = match orientation {
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (y, h - 1 - x),
                    7 => (w - 1 - y, h - 1 - x),
                    _ => (w - 1 - y, x),
                };
                pixels.push(self.pixels[sy * w + sx]);
            }
        }
        let size = if swapped {
            (self.size.1, self.size.0)
        } else {
            self.size
        };
        Self {
            size,
            width,
            height,
            pixels,
            ..self
        }
    }

    /// Skaliert auf höchstens `columns` × `rows` Bildpunkte, ohne zu vergrößern.
    /// Liefert Breite, Höhe und die Punkte zeilenweise.
    pub fn scaled(&self, columns: usize, rows: usize) -> (usize, usize, Vec<Rgb>) {
        if columns == 0 || rows == 0 {
            return (0, 0, Vec::new());
        }
        let (width, height) = fit((self.width, self.height), (columns, rows));
        let pixels = shrink((self.width, self.height), (width, height), |x, y| {
            self.pixels[y * self.width + x]
        });
        (width, height, pixels)
    }
}

/// Größte Abmessungen innerhalb von `room` bei gleichem Seitenverhältnis.
fn fit((width, height): (usize, usize), room: (usize, usize)) -> (usize, usize) {
    if width <= room.0 && height <= room.1 {
        (width, height)
    } else if width * room.1 >= height * room.0 {
        let scaled = (height * room.0 + width / 2) / width;
        (room.0, scaled.clamp(1, room.1))
    } else {
        let scaled = (width * room.1 + height / 2) / height;
        (scaled.clamp(1, room.0), room.1)
    }
}

/// Verkleinert durch Mitteln aller Bildpunkte, die auf einen Zielpunkt fallen.
fn shrink(
    from: (usize, usize),
    to: (usize, usize),
    pixel: impl Fn(usize, usize) -> Rgb,
) -> Vec<Rgb> {
    let range = |index: usize, from: usize, to: usize| {
        let start = index * from / to;
        start..((index + 1) * from / to).max(start + 1)
    };
    let mut out = Vec::with_capacity(to.0 * to.1);
    for row in 0..to.1 {
        for column in 0..to.0 {
            let mut sum = [0u64; 3];
            let mut count = 0u64;
            for y in range(row, from.1, to.1) {
                for x in range(column, from.0, to.0) {
                    let Rgb(r, g, b) = pixel(x, y);
                    sum[0] += u64::from(r);
                    sum[1] += u64::from(g);
                    sum[2] += u64::from(b);
                    count += 1;
                }
            }
            let mean = |sum: u64| u8::try_from(sum / count).unwrap_or(u8::MAX);
            out.push(Rgb(mean(sum[0]), mean(sum[1]), mean(sum[2])));
        }
    }
    out
}

/// Durchsichtiges erscheint auf dem Hintergrund der Oberfläche.
fn over_base(r: u8, g: u8, b: u8, alpha: u8) -> Rgb {
    let alpha = u16::from(alpha);
    let blend = |color: u8, base: u8| {
        let value = (u16::from(color) * alpha + u16::from(base) * (255 - alpha)) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    Rgb(blend(r, BASE.0), blend(g, BASE.1), blend(b, BASE.2))
}

/// Eingelesene Datei, deren Lesen nach einem Abbruch fehlschlägt. So endet auch
/// das Dekodieren vorzeitig, sobald das Bild nicht mehr gebraucht wird.
struct Source<'a> {
    inner: Cursor<Vec<u8>>,
    progress: &'a Progress,
}

impl Source<'_> {
    fn check(&self) -> io::Result<()> {
        if self.progress.is_cancelled() {
            // Nicht `Interrupted`: Das würden Leser einfach wiederholen.
            Err(io::Error::other("Abgebrochen"))
        } else {
            Ok(())
        }
    }
}

impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.inner.read(buf)
    }
}

impl BufRead for Source<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.check()?;
        let bytes = self.inner.fill_buf()?;
        Ok(&bytes[..bytes.len().min(64 * 1024)])
    }

    fn consume(&mut self, amount: usize) {
        self.inner.consume(amount);
    }
}

impl Seek for Source<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

fn damaged(format: &str) -> String {
    format!("{format}-Bild ist beschädigt oder unvollständig")
}

/// Prüft die Abmessungen, bevor Speicher angefordert wird.
fn check_size(width: usize, height: usize) -> Result<(), String> {
    if width > MAX_SIDE || height > MAX_SIDE || width.saturating_mul(height) > MAX_PIXELS {
        return Err(format!("Bild zu groß für die Vorschau ({width}×{height})"));
    }
    Ok(())
}

/// Angeforderter Puffer; die Größe ist vorher geprüft.
fn buffer(len: Option<usize>, format: &str) -> Result<Vec<u8>, String> {
    len.filter(|len| *len <= MAX_BUFFER)
        .map(|len| vec![0; len])
        .ok_or_else(|| format!("{format}-Bild braucht zu viel Speicher"))
}

fn decode_png(source: Source<'_>) -> Result<Raw, String> {
    let fail = |_: png::DecodingError| damaged("PNG");
    let mut decoder = png::Decoder::new_with_limits(source, png::Limits { bytes: MAX_BUFFER });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(fail)?;
    let (width, height) = reader.info().size();
    let (width, height) = (width as usize, height as usize);
    check_size(width, height)?;
    let mut data = buffer(reader.output_buffer_size(), "PNG")?;
    reader.next_frame(&mut data).map_err(fail)?;
    let orientation = reader
        .info()
        .exif_metadata
        .as_deref()
        .map_or(1, exif_orientation);
    Ok(Raw {
        width,
        height,
        channels: reader.output_color_type().0.samples(),
        data,
        orientation,
    })
}

fn decode_jpeg(source: Source<'_>) -> Result<Raw, String> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(MAX_SIDE)
        .set_max_height(MAX_SIDE)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(source, options);
    decoder.decode_headers().map_err(|_| damaged("JPEG"))?;
    let (width, height) = decoder.dimensions().ok_or_else(|| damaged("JPEG"))?;
    check_size(width, height)?;
    let data = decoder.decode().map_err(|_| damaged("JPEG"))?;
    Ok(Raw {
        width,
        height,
        channels: 3,
        data,
        orientation: decoder.exif().map_or(1, |exif| exif_orientation(exif)),
    })
}

/// Nur das erste Bild, an seinem Platz auf der gesamten Fläche.
fn decode_gif(source: Source<'_>) -> Result<Raw, String> {
    let fail = |_: gif::DecodingError| damaged("GIF");
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    if let Some(limit) = NonZeroU64::new(MAX_BUFFER as u64) {
        options.set_memory_limit(gif::MemoryLimit::Bytes(limit));
    }
    let mut decoder = options.read_info(source).map_err(fail)?;
    let (width, height) = (usize::from(decoder.width()), usize::from(decoder.height()));
    check_size(width, height)?;
    let mut data = buffer(Some(width * height * 4), "GIF")?;
    let frame = decoder
        .read_next_frame()
        .map_err(fail)?
        .ok_or_else(|| damaged("GIF"))?;
    let (left, top) = (usize::from(frame.left), usize::from(frame.top));
    let frame_width = usize::from(frame.width);
    let visible = frame_width.min(width.saturating_sub(left));
    if visible > 0 {
        let rows = frame.buffer.chunks_exact(frame_width * 4);
        for (row, pixels) in rows.enumerate().take(height.saturating_sub(top)) {
            let at = ((top + row) * width + left) * 4;
            data[at..at + visible * 4].copy_from_slice(&pixels[..visible * 4]);
        }
    }
    Ok(Raw {
        width,
        height,
        channels: 4,
        data,
        orientation: 1,
    })
}

fn decode_webp(source: Source<'_>) -> Result<Raw, String> {
    let fail = |_: image_webp::DecodingError| damaged("WebP");
    let mut decoder = image_webp::WebPDecoder::new(source).map_err(fail)?;
    decoder.set_memory_limit(MAX_BUFFER);
    let (width, height) = decoder.dimensions();
    let (width, height) = (width as usize, height as usize);
    check_size(width, height)?;
    let mut data = buffer(decoder.output_buffer_size(), "WebP")?;
    decoder.read_image(&mut data).map_err(fail)?;
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let exif = decoder.exif_metadata().ok().flatten();
    Ok(Raw {
        width,
        height,
        channels,
        data,
        orientation: exif.as_deref().map_or(1, exif_orientation),
    })
}

/// Liest das Feld „Orientation“ (0x0112); alles Unklare gilt als aufrecht.
fn exif_orientation(exif: &[u8]) -> u8 {
    let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let little = tiff.starts_with(b"II");
    let number = |at: usize, len: usize| -> Option<usize> {
        let bytes = tiff.get(at..at.checked_add(len)?)?;
        let join = |value: usize, byte: &u8| (value << 8) | usize::from(*byte);
        Some(if little {
            bytes.iter().rev().fold(0, join)
        } else {
            bytes.iter().fold(0, join)
        })
    };
    let find = || -> Option<usize> {
        let directory = number(4, 4)?;
        (0..number(directory, 2)?)
            .map(|index| directory + 2 + index * 12)
            .take_while(|at| *at < tiff.len())
            .find(|at| number(*at, 2) == Some(0x0112))
            .and_then(|at| number(at + 8, 2))
    };
    find()
        .and_then(|value| u8::try_from(value).ok())
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn decode(bytes: &[u8]) -> Result<Picture, String> {
        Picture::decode(bytes.to_vec(), &Progress::default())
    }

    fn png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        let mut writer = encoder.write_header().expect("PNG-Kopf");
        writer.write_image_data(data).expect("PNG-Daten");
        drop(writer);
        out
    }

    #[track_caller]
    fn near(picture: &Picture, x: usize, y: usize, expected: Rgb) {
        let Rgb(r, g, b) = picture.pixels[y * picture.width + x];
        let close = |a: u8, b: u8| a.abs_diff(b) < 25;
        assert!(
            close(r, expected.0) && close(g, expected.1) && close(b, expected.2),
            "({x},{y}): {:?} statt {expected:?}",
            Rgb(r, g, b)
        );
    }

    const RED: Rgb = Rgb(200, 30, 30);
    const GREEN: Rgb = Rgb(30, 200, 30);
    const BLUE: Rgb = Rgb(30, 30, 200);

    #[test]
    fn all_formats_decode_to_the_same_picture() -> Result<(), String> {
        let files: [(&str, &[u8]); 6] = [
            ("PNG", include_bytes!("../tests/fixtures/transparent.png")),
            ("JPEG", include_bytes!("../tests/fixtures/klein.jpg")),
            ("GIF", include_bytes!("../tests/fixtures/animiert.gif")),
            ("WebP", include_bytes!("../tests/fixtures/klein.webp")),
            ("WebP", include_bytes!("../tests/fixtures/animiert.webp")),
            ("WebP", include_bytes!("../tests/fixtures/transparent.webp")),
        ];
        for (format, bytes) in files {
            let picture = decode(bytes)?;
            assert_eq!((picture.format, picture.size), (format, (16, 8)));
            near(&picture, 1, 1, GREEN);
            near(&picture, 5, 6, RED);
            near(&picture, 13, 3, BLUE);
        }
        // Durchsichtiges zeigt den Hintergrund der Oberfläche.
        let picture = decode(include_bytes!("../tests/fixtures/transparent.png"))?;
        near(&picture, 15, 7, BASE);
        Ok(())
    }

    #[test]
    fn exif_orientation_is_applied() -> Result<(), String> {
        let picture = decode(include_bytes!("../tests/fixtures/gedreht.jpg"))?;
        assert_eq!(picture.size, (8, 16));
        // Im Uhrzeigersinn gedreht: Die grüne Ecke wandert nach oben rechts.
        near(&picture, 6, 1, GREEN);
        near(&picture, 1, 5, RED);
        near(&picture, 4, 14, BLUE);
        for broken in [
            &b""[..],
            b"II",
            b"MM\0*\xff\xff\xff\xff",
            b"II*\0\x08\0\0\0\xff\xff",
        ] {
            assert_eq!(exif_orientation(broken), 1);
        }
        Ok(())
    }

    #[test]
    fn every_orientation_moves_the_corner_correctly() {
        let mut pixels = vec![BLUE; 6];
        pixels[0] = RED;
        let picture = Picture {
            format: "PNG",
            size: (3, 2),
            width: 3,
            height: 2,
            pixels,
        };
        let corners = [
            (0, 0),
            (2, 0),
            (2, 1),
            (0, 1),
            (0, 0),
            (1, 0),
            (1, 2),
            (0, 2),
        ];
        for (orientation, (x, y)) in (1u8..).zip(corners) {
            let turned = picture.clone().oriented(orientation);
            assert_eq!(turned.pixels[y * turned.width + x], RED, "{orientation}");
            assert_eq!(turned.pixels.len(), 6);
        }
    }

    #[test]
    fn scaling_keeps_the_aspect_ratio_and_never_enlarges() -> Result<(), String> {
        let picture = decode(&png(400, 200, png::ColorType::Grayscale, &[90; 80_000]))?;
        for (room, expected) in [
            ((100, 100), (100, 50)),
            ((100, 20), (40, 20)),
            ((1000, 1000), (400, 200)),
            ((1, 1), (1, 1)),
            ((0, 5), (0, 0)),
        ] {
            let (width, height, pixels) = picture.scaled(room.0, room.1);
            assert_eq!((width, height), expected);
            assert_eq!(pixels.len(), width * height);
            assert!(pixels.iter().all(|pixel| *pixel == Rgb(90, 90, 90)));
        }
        // Extreme Formate behalten mindestens einen Bildpunkt.
        assert_eq!(fit((20_000, 1), (50, 50)), (50, 1));
        assert_eq!(fit((1, 20_000), (50, 50)), (1, 50));
        Ok(())
    }

    #[test]
    fn large_pictures_are_kept_small() -> Result<(), String> {
        let picture = decode(&png(3000, 1500, png::ColorType::Grayscale, &[7; 4_500_000]))?;
        assert_eq!(picture.size, (3000, 1500));
        assert_eq!((picture.width, picture.height), (1024, 512));
        Ok(())
    }

    #[test]
    fn limits_apply_before_memory_is_allocated() {
        // Gültiger Kopf mit riesigen Abmessungen, aber ohne passende Daten.
        let mut out = Vec::new();
        let encoder = png::Encoder::new(&mut out, 30_000, 30_000);
        let mut writer = encoder.write_header().expect("PNG-Kopf");
        writer
            .write_chunk(png::chunk::IDAT, &[])
            .expect("PNG-Block");
        drop(writer);
        let error = decode(&out).expect_err("zu groß");
        assert!(error.contains("30000×30000"), "{error}");
        let error = Picture::load(Path::new("/fehlt.png"), MAX_FILE + 1, &Progress::default())
            .expect_err("zu groß");
        assert!(error.contains("64M"), "{error}");
    }

    #[test]
    fn damaged_files_give_a_message_instead_of_a_panic() {
        let files: [&[u8]; 5] = [
            include_bytes!("../tests/fixtures/transparent.png"),
            include_bytes!("../tests/fixtures/klein.jpg"),
            include_bytes!("../tests/fixtures/animiert.gif"),
            include_bytes!("../tests/fixtures/klein.webp"),
            include_bytes!("../tests/fixtures/animiert.webp"),
        ];
        for bytes in files {
            for len in 0..bytes.len() {
                // Abgeschnitten: Fehler oder ein teilweise lesbares Bild, nie eine Panik.
                let _ = decode(&bytes[..len]);
                let mut flipped = bytes.to_vec();
                flipped[len] ^= 0xff;
                let _ = decode(&flipped);
            }
            assert!(decode(&bytes[..12]).is_err());
        }
        assert_eq!(decode(b"Text").expect_err("Text"), "Kein lesbares Bild");
    }

    #[test]
    fn cancelled_loading_stops() -> io::Result<()> {
        let tmp = TempDir::new()?;
        let file = tmp.path().join("a.png");
        std::fs::write(&file, include_bytes!("../tests/fixtures/transparent.png"))?;
        let progress = Progress::default();
        assert!(Picture::load(&file, 100, &progress).is_ok());
        progress.cancel();
        assert!(Picture::load(&file, 100, &progress).is_err());
        let bytes = include_bytes!("../tests/fixtures/transparent.png").to_vec();
        assert!(Picture::decode(bytes, &progress).is_err());
        Ok(())
    }
}
