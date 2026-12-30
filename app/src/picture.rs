//! Turns pictures from the clipboard into PNG and back.

use crate::shell::Pixels;
use windows::{
    Win32::{
        Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_END, STREAM_SEEK_SET},
        UI::Shell::SHCreateMemStream,
    },
    core::{Error, GUID, Interface, Result},
};

/// Larger ones are left alone.
const MOST_PIXELS: u64 = 60_000_000;

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn decode(f: &IWICImagingFactory, file: &[u8]) -> Result<(IWICBitmapSource, u32, u32)> {
    unsafe {
        let stream = SHCreateMemStream(Some(file)).ok_or_else(Error::empty)?;
        let frame = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MOST_PIXELS {
            return Err(Error::empty());
        }
        Ok((frame.cast()?, w, h))
    }
}

fn pixels(source: &IWICBitmapSource, format: &GUID, w: u32, h: u32) -> Result<Vec<u8>> {
    let mut data = vec![0; w as usize * h as usize * 4];
    unsafe { WICConvertBitmapSource(format, source)?.CopyPixels(std::ptr::null(), w * 4, &mut data)? };
    Ok(data)
}

pub fn size(file: &[u8]) -> Result<(u32, u32)> {
    decode(&factory()?, file).map(|(_, w, h)| (w, h))
}

/// For drawing, no larger than `room`.
pub fn fitted(file: &[u8], room: (u32, u32)) -> Result<Pixels> {
    let f = factory()?;
    let (mut source, mut width, mut height) = decode(&f, file)?;
    if width > room.0 || height > room.1 {
        (width, height) = crate::preview::fitting((width as f32, height as f32), room);
        unsafe {
            // multiplied first, or what cannot be seen would colour the edges
            let source1 = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &source)?;
            let scaler = f.CreateBitmapScaler()?;
            scaler.Initialize(&source1, width, height, WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
    }
    Ok(Pixels { width, height, data: pixels(&source, &GUID_WICPixelFormat32bppPBGRA, width, height)? })
}

/// `dib` is what the clipboard calls CF_DIB: a BMP file without its first header.
pub fn png_of_dib(dib: &[u8]) -> Result<(Vec<u8>, u32, u32)> {
    let number = |at: usize| dib.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (header, bits, compression, colors) = (number(0), number(12) >> 16, number(16), number(32));
    let masks = match (header, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let colors = if colors == 0 && bits <= 8 { 1 << bits } else { colors };
    let start = 14 + u64::from(header) + masks + u64::from(colors) * 4;
    let all = 14 + dib.len() as u64;
    let (Ok(start), Ok(length)) = (u32::try_from(start), u32::try_from(all)) else { return Err(Error::empty()) };
    if header < 40 || start >= length {
        return Err(Error::empty());
    }
    let mut file = b"BM".to_vec();
    file.extend(length.to_le_bytes());
    file.extend([0; 4]);
    file.extend(start.to_le_bytes());
    file.extend(dib);

    let f = factory()?;
    let (source, w, h) = decode(&f, &file)?;
    unsafe {
        let out = SHCreateMemStream(None).ok_or_else(Error::empty)?;
        let encoder = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&out, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(Error::empty)?;
        frame.Initialize(None)?;
        frame.WriteSource(&source, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
        let mut length = 0;
        out.Seek(0, STREAM_SEEK_END, Some(&mut length))?;
        out.Seek(0, STREAM_SEEK_SET, None)?;
        let mut png = vec![0u8; length as usize];
        let mut got = 0;
        out.Read(png.as_mut_ptr().cast(), png.len() as u32, Some(&mut got)).ok()?;
        png.truncate(got as usize);
        Ok((png, w, h))
    }
}

/// On white, as most programs that take this know no transparency.
pub fn dib_of(file: &[u8]) -> Result<Vec<u8>> {
    let (source, w, h) = decode(&factory()?, file)?;
    let mut data = pixels(&source, &GUID_WICPixelFormat32bppBGRA, w, h)?;
    for c in data.as_chunks_mut::<4>().0 {
        for i in 0..3 {
            c[i] = ((u32::from(c[i]) * u32::from(c[3]) + 255 * (255 - u32::from(c[3]))) / 255) as u8;
        }
        c[3] = 255;
    }
    let mut out = vec![];
    for n in [40, w, h, 1 | 32 << 16, 0, data.len() as u32, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    // the lowest row first
    for row in data.chunks(w as usize * 4).rev() {
        out.extend(row);
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::shell::Com;

    /// 2 × 2 pixels of 24 bits: blue and green above, red and white below.
    pub fn a_dib() -> Vec<u8> {
        let mut d: Vec<u8> = [40, 2, 2, 1 | 24 << 16, 0, 16, 0, 0, 0, 0u32].iter().flat_map(|n| n.to_le_bytes()).collect();
        d.extend([0, 0, 255, 255, 255, 255, 0, 0]);
        d.extend([255, 0, 0, 0, 255, 0, 0, 0]);
        d
    }

    #[test]
    fn pictures_survive_the_way_there_and_back() {
        let _com = Com::new();
        let (png, w, h) = png_of_dib(&a_dib()).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!((w, h, size(&png).unwrap()), (2, 2, (2, 2)));
        let p = fitted(&png, (100, 100)).unwrap();
        assert_eq!(p.data, [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
        assert_eq!(fitted(&png, (1, 1)).map(|p| (p.width, p.height)).unwrap(), (1, 1));
        let dib = dib_of(&png).unwrap();
        assert_eq!(dib[40..], [0, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(png_of_dib(&dib).unwrap().0.len() > 8, size(&png).is_ok());
        for bad in [&b""[..], b"abc", &a_dib()[..40], &[0xFF; 60]] {
            assert!(png_of_dib(bad).is_err() && size(bad).is_err());
        }
    }
}
