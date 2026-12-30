//! Text in pictures and scanned pages, recognised by Windows itself; nothing leaves this PC. Every page is opened anew, so that
//! no file is held while the indexer waits for the PC to have time.

use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Graphics::Imaging::{BitmapDecoder, BitmapAlphaMode, BitmapFrame, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::{
        FileAccessMode,
        Streams::{DataWriter, IRandomAccessStream, InMemoryRandomAccessStream},
    },
    Win32::System::WinRT::CreateRandomAccessStreamOnFile,
    core::{Error, HRESULT, HSTRING, Result},
};

/// Of a PDF or a TIFF.
pub const MOST_PAGES: u32 = 100;
/// Pictures with more pixels are left alone.
const MOST_PIXELS: f64 = 150e6;
/// Larger ones are scaled down to this, which is still more than a page scanned with 300 dpi has.
const ENOUGH_PIXELS: f64 = 16e6;
/// Up to a full screen: letters there are often too small to be recognised and get twice the size.
const FEW_PIXELS: f64 = 2.1e6;
/// Icons are no larger than the first in either direction, lines and patterns are narrower than the second.
const ICON: u32 = 128;
const NARROW: u32 = 16;
/// For pages of a PDF, whose size is given in 1/96 inch.
const DOTS_PER_INCH: f64 = 200.0;
/// Windows knows WebP and HEIC, but what decodes them comes from the Store and is not on every PC.
const NO_DECODER: [HRESULT; 2] = [HRESULT(0x88982F8B_u32 as i32), HRESULT(0xC00D5212_u32 as i32)];

pub fn is_missing_decoder(e: &Error) -> bool {
    NO_DECODER.contains(&e.code())
}

pub struct Eyes {
    engine: OcrEngine,
    /// longest side that Windows takes
    longest: u32,
}

impl Eyes {
    /// None when no language for this is installed.
    pub fn open() -> Option<Self> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().or_else(|_| OcrEngine::TryCreateFromLanguage(&OcrEngine::AvailableRecognizerLanguages()?.GetAt(0)?)).ok()?;
        Some(Self { engine, longest: OcrEngine::MaxImageDimension().ok()? })
    }

    /// The text of one page of a picture, counted from 0, and how many pages are worth reading.
    pub fn picture(&self, path: &str, page: u32) -> Result<(String, u32)> {
        let decoder = BitmapDecoder::CreateAsync(&open(path)?)?.join()?;
        // of other kinds, further pictures are those of an animation
        let pages = if is_tiff(path) { decoder.FrameCount()?.min(MOST_PAGES) } else { 1 };
        let read = || {
            let frame = decoder.GetFrameAsync(page)?.join()?;
            let (w, h) = (frame.PixelWidth()?, frame.PixelHeight()?);
            let pixels = f64::from(w) * f64::from(h);
            if w.max(h) <= ICON || w.min(h) < NARROW || pixels > MOST_PIXELS {
                return Ok(String::new());
            }
            let wished = if pixels <= FEW_PIXELS { 2.0 } else { (ENOUGH_PIXELS / pixels).sqrt().min(1.0) };
            self.see(&frame, wished)
        };
        match read() {
            Err(e) if is_missing_decoder(&e) => Err(e),
            r => Ok((r.unwrap_or_default(), pages)),
        }
    }

    /// The same for a PDF.
    pub fn pdf(&self, path: &str, page: u32) -> Result<(String, u32)> {
        let document = PdfDocument::LoadFromStreamAsync(&open(path)?)?.join()?;
        let read = || {
            let page = document.GetPage(page)?;
            let size = page.Size()?;
            let (w, h) = (f64::from(size.Width), f64::from(size.Height));
            let scale = (DOTS_PER_INCH / 96.0).min((ENOUGH_PIXELS / (w * h)).sqrt()).min(f64::from(self.longest) / w.max(h));
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(((w * scale) as u32).max(1))?;
            options.SetDestinationHeight(((h * scale) as u32).max(1))?;
            let picture = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&picture, &options)?.join()?;
            self.see(&BitmapDecoder::CreateAsync(&picture)?.join()?.GetFrameAsync(0)?.join()?, 1.0)
        };
        Ok((read().unwrap_or_default(), document.PageCount()?.min(MOST_PAGES)))
    }

    fn see(&self, frame: &BitmapFrame, scale: f64) -> Result<String> {
        let (w, h) = (frame.PixelWidth()?, frame.PixelHeight()?);
        let scale = scale.min(f64::from(self.longest) / f64::from(w.max(h)));
        let scaled = |n: u32| ((f64::from(n) * scale) as u32).clamp(1, self.longest);
        let (mut w, mut h) = (scaled(w), scaled(h));
        let transform = BitmapTransform::new()?;
        transform.SetScaledWidth(w)?;
        transform.SetScaledHeight(h)?;
        transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
        let data = frame.GetPixelDataTransformedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Straight, &transform, ExifOrientationMode::RespectExifOrientation, ColorManagementMode::DoNotColorManage)?.join()?.DetachPixelData()?;
        // photos taken with the camera on its side are turned by now
        if frame.OrientedPixelWidth()? != frame.PixelWidth()? {
            (w, h) = (h, w);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&gray(&data))?;
        let picture = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Gray8, w as i32, h as i32)?;
        let lines = self.engine.RecognizeAsync(&picture)?.join()?.Lines()?;
        Ok(joined(lines.into_iter().filter_map(|l| l.Text().ok()).map(|l| l.to_string())))
    }
}

fn is_tiff(path: &str) -> bool {
    let path = path.to_lowercase();
    path.ends_with(".tif") || path.ends_with(".tiff")
}

fn open(path: &str) -> Result<IRandomAccessStream> {
    unsafe { CreateRandomAccessStreamOnFile(&HSTRING::from(path), FileAccessMode::Read.0 as u32) }
}

/// Brightness of each pixel of 4 bytes. What is transparent gets a background that the rest stands out from.
fn gray(data: &[u8]) -> Vec<u8> {
    let pixels = data.as_chunks::<4>().0;
    let bright = |p: &[u8; 4]| (u32::from(p[0]) * 29 + u32::from(p[1]) * 150 + u32::from(p[2]) * 77) >> 8;
    let (sum, all) = pixels.iter().fold((0u64, 0u64), |(s, n), p| (s + u64::from(bright(p) * u32::from(p[3])), n + u64::from(p[3])));
    let behind = if sum > all * 170 { 0 } else { 255 };
    pixels.iter().map(|p| ((bright(p) * u32::from(p[3]) + behind * (255 - u32::from(p[3]))) / 255) as u8).collect()
}

/// Leaves out lines without any real word, which are mostly patterns taken for letters, and joins words parted at the end of a line.
fn joined(lines: impl Iterator<Item = String>) -> String {
    let mut out = String::new();
    for l in lines.filter(|l| l.split(|c: char| !c.is_alphanumeric()).any(|w| w.chars().count() >= 3)) {
        if out.ends_with('-') && l.starts_with(char::is_lowercase) {
            out.pop();
        } else if !out.is_empty() {
            out.push('\n');
        }
        out += &l;
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{store::tests::Folder, text::Reader};
    use windows::{
        Foundation::PropertyValue,
        Graphics::Imaging::{BitmapEncoder, BitmapPropertySet, BitmapTypedValue},
        Storage::Streams::DataReader,
        Win32::{
            Foundation::{COLORREF, RECT},
            Graphics::Gdi::{
                ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_LEFT, DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush,
                GetStockObject, HBRUSH, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, WHITE_BRUSH,
            },
        },
        core::w,
    };

    const WORDS: [&str; 3] = ["Rechnung für Herrn Müller", "Straße der Übergabe", "Kwetschgendatschi"];

    /// Black on white, 4 bytes for each pixel, with its width and height.
    fn drawn(lines: &[&str], size: i32) -> (Vec<u8>, u32, u32) {
        let (w, h) = (size * 18, size * 2 * (lines.len() as i32 + 1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            let header = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &BITMAPINFO { bmiHeader: header, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let font = CreateFontW(-size, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Arial"));
            let (bitmap0, font0) = (SelectObject(dc, bitmap.into()), SelectObject(dc, font.into()));
            FillRect(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0));
            let mut text: Vec<u16> = lines.join("\n\n").encode_utf16().collect();
            let mut at = RECT { left: size, top: size, right: w, bottom: h };
            DrawTextW(dc, &mut text, &mut at, DT_LEFT);
            let _ = GdiFlush();
            let mut data = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
            data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            SelectObject(dc, bitmap0);
            SelectObject(dc, font0);
            let _ = (DeleteObject(bitmap.into()), DeleteObject(font.into()), DeleteDC(dc));
            (data, w as u32, h as u32)
        }
    }

    /// `turn` is how a camera notes its position.
    fn encoded(kind: &str, pages: &[(Vec<u8>, u32, u32)], turn: Option<u16>) -> Vec<u8> {
        let id = match kind {
            "png" => BitmapEncoder::PngEncoderId(),
            "jpg" => BitmapEncoder::JpegEncoderId(),
            "bmp" => BitmapEncoder::BmpEncoderId(),
            _ => BitmapEncoder::TiffEncoderId(),
        };
        let out = InMemoryRandomAccessStream::new().unwrap();
        let e = BitmapEncoder::CreateAsync(id.unwrap(), &out).unwrap().join().unwrap();
        for (i, (data, w, h)) in pages.iter().enumerate() {
            if i > 0 {
                e.GoToNextFrameAsync().unwrap().join().unwrap();
            }
            e.SetPixelData(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Straight, *w, *h, 96.0, 96.0, data).unwrap();
            if let Some(t) = turn {
                let set = BitmapPropertySet::new().unwrap();
                let value = BitmapTypedValue::Create(&PropertyValue::CreateUInt16(t).unwrap(), windows::Foundation::PropertyType::UInt16).unwrap();
                set.Insert(&HSTRING::from("System.Photo.Orientation"), &value).unwrap();
                e.BitmapProperties().unwrap().SetPropertiesAsync(&set).unwrap().join().unwrap();
            }
        }
        e.FlushAsync().unwrap().join().unwrap();
        let size = out.Size().unwrap() as u32;
        let r = DataReader::CreateDataReader(&out.GetInputStreamAt(0).unwrap()).unwrap();
        r.LoadAsync(size).unwrap().join().unwrap();
        let mut b = vec![0; size as usize];
        r.ReadBytes(&mut b).unwrap();
        b
    }

    /// A picture file of this kind with these lines.
    pub fn saved(kind: &str, lines: &[&str], size: i32) -> Vec<u8> {
        encoded(kind, &[drawn(lines, size)], None)
    }

    /// A PDF whose pages are only pictures.
    pub fn scan(pages: &[&[&str]]) -> Vec<u8> {
        let mut objects = vec![b"<</Type/Catalog/Pages 2 0 R>>".to_vec(), vec![]];
        let mut kids = String::new();
        for lines in pages {
            let page = drawn(lines, 60);
            let jpg = encoded("jpg", std::slice::from_ref(&page), None);
            let n = objects.len() + 1;
            kids += &format!("{n} 0 R ");
            let draw = "500 0 0 200 20 500 cm /P Do";
            objects.push(format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents {} 0 R/Resources<</XObject<</P {} 0 R>>>>>>", n + 1, n + 2).into_bytes());
            objects.push(format!("<</Length {}>>stream\n{draw}\nendstream", draw.len()).into_bytes());
            let mut picture = format!("<</Type/XObject/Subtype/Image/Width {}/Height {}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode/Length {}>>stream\n", page.1, page.2, jpg.len()).into_bytes();
            picture.extend(jpg);
            picture.extend(b"\nendstream");
            objects.push(picture);
        }
        objects[1] = format!("<</Type/Pages/Kids[{kids}]/Count {}>>", pages.len()).into_bytes();
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (i, o) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", out.len());
            out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
            out.extend(o);
            out.extend(b"\nendobj\n");
        }
        let at = out.len();
        out.extend(format!("{table}trailer<</Size {}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF", objects.len() + 1).into_bytes());
        out
    }

    fn turned(p: &(Vec<u8>, u32, u32)) -> (Vec<u8>, u32, u32) {
        let (w, h) = (p.1 as usize, p.2 as usize);
        let from = p.0.as_chunks::<4>().0;
        // a quarter to the left
        ((0..w).flat_map(|y| (0..h).flat_map(move |x| from[x * w + (w - 1 - y)])).collect(), p.2, p.1)
    }

    /// Reads a file of this content with its first page.
    fn see(f: &Folder, name: &str, data: &[u8]) -> (String, u32) {
        let path = f.0.join(name);
        std::fs::write(&path, data).unwrap();
        let how = crate::text::how(name).unwrap();
        Reader::default().page(path.to_str().unwrap(), how, 0).unwrap()
    }

    #[test]
    fn german_text_is_recognised() {
        let f = Folder::new("eyes-german");
        let want = WORDS.join("\n");
        for (kind, size) in [("png", 40), ("jpg", 40), ("bmp", 40), ("tif", 40), ("png", 13)] {
            assert_eq!(see(&f, &format!("a{size}.{kind}"), &saved(kind, &WORDS, size)), (want.clone(), 1), "{kind} {size}");
        }
        let page = drawn(&WORDS, 40);
        let side = encoded("jpg", &[turned(&page)], Some(6));
        assert_eq!(see(&f, "side.jpg", &side).0, want, "taken with the camera on its side");
        for (name, light) in [("dark.png", 0), ("light.png", 255)] {
            let mut p = page.clone();
            p.0.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p = [light, light, light, 255 - p[0]]);
            assert_eq!(see(&f, name, &encoded("png", &[p], None)).0, want, "{name} on nothing");
        }
        let (text, pages) = see(&f, "two.tiff", &encoded("tiff", &[page, drawn(&["Rückseite"], 40)], None));
        assert_eq!((text, pages), (want, 2));
        assert_eq!(Reader::default().page(f.0.join("two.tiff").to_str().unwrap(), crate::text::how("two.tiff").unwrap(), 1).unwrap().0, "Rückseite");
    }

    #[test]
    fn scanned_pages_are_recognised() {
        let f = Folder::new("eyes-scan");
        let path = f.0.join("s.pdf");
        std::fs::write(&path, scan(&[&WORDS, &["Rückseite"]])).unwrap();
        let (path, how) = (path.to_str().unwrap(), crate::text::how("s.pdf").unwrap());
        let mut r = Reader::default();
        let text = r.read(path, how).unwrap();
        assert!(r.is_scan(how, &text), "{text:?}");
        assert!(!r.is_scan(how, &"Text ".repeat(30)));
        assert_eq!(r.page(path, how, 0).unwrap(), (WORDS.join("\n"), 2));
        assert_eq!(r.page(path, how, 1).unwrap().0, "Rückseite");
        assert_eq!(r.page(path, how, 7).unwrap().0, "");
    }

    #[test]
    fn pictures_without_text_do_no_harm() {
        let f = Folder::new("eyes-none");
        assert_eq!(see(&f, "white.png", &encoded("png", &[(vec![255; 400 * 300 * 4], 400, 300)], None)).0, "");
        assert_eq!(see(&f, "icon.png", &saved("png", &["Wort"], 7)).0, "", "126 pixels wide");
        for name in ["broken.png", "broken.jpg", "broken.pdf", "broken.heic"] {
            assert_eq!(see(&f, name, b"%PDF-1.4 no picture at all").0, "", "{name}");
        }
        // of 1 × 1 pixels: either Windows can decode it, or it is left for later
        let webp = b"RIFF\x1a\0\0\0WEBPVP8L\x0d\0\0\0\x2f\0\0\0\x10\x07\x10\x11\x11\x88\x88\xfe\x07\0";
        std::fs::write(f.0.join("a.webp"), webp).unwrap();
        let seen = Reader::default().page(f.0.join("a.webp").to_str().unwrap(), crate::text::how("a.webp").unwrap(), 0);
        assert!(seen.as_ref().map_or_else(|e| e.kind() == std::io::ErrorKind::Unsupported, |s| *s == (String::new(), 1)), "{seen:?}");

        let half = saved("png", &WORDS, 40);
        see(&f, "half.png", &half[..half.len() / 2]);
        assert!(Reader::default().page(f.0.join("gone.png").to_str().unwrap(), crate::text::how("gone.png").unwrap(), 0).is_err());

        // two colours, 13,000 × 12,000 pixels
        let mut b = b"BM".to_vec();
        for n in [62 + 1628 * 12_000, 0, 62, 40, 13_000, 12_000, 1 | 1 << 16, 0, 0, 0, 0, 2, 0, 0, 0xFF_FFFFu32] {
            b.extend(n.to_le_bytes());
        }
        b.resize(62 + 1628 * 12_000, 0xFF);
        assert_eq!(see(&f, "large.bmp", &b).0, "");
    }

    #[test]
    fn lines_become_text() {
        let j = |l: &[&str]| joined(l.iter().map(|l| l.to_string()));
        assert_eq!(j(&["Die Rech-", "nung vom", "o o .", "Nord-", "Süd 5"]), "Die Rechnung vom\nNord-\nSüd 5");
        assert_eq!(j(&[]), "");
    }
}
