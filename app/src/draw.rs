//! Draws the window with Direct2D. Lengths are in units of 1/96 inch.

use crate::{
    grid::Shape,
    shell::{IconKey, Pixels},
};
use std::{borrow::Cow, collections::HashMap};
use windows::{
    Win32::{
        Foundation::{D2DERR_RECREATE_TARGET, HWND},
        Graphics::{
            Direct2D::{
                Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
                D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
                D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{BOOL, HSTRING, Result, w},
};
use windows_numerics::Vector2;

pub const WIDTH: f32 = 680.0;
pub const INPUT: f32 = 62.0;
pub const ROW: f32 = 50.0;
pub const NOTE: f32 = 36.0;
pub const PAD: f32 = 8.0;
pub const ICON: f32 = 32.0;
pub const TILE: f32 = 110.0;
pub const TILE_ICON: f32 = 48.0;
/// Height of the preview, which takes the place of the list.
pub const PREVIEW: f32 = 560.0;
/// Room in it for the contents: below title and facts, above the line on keys.
pub const BODY: (f32, f32) = (WIDTH - 2.0 * BODY_LEFT, PREVIEW - ROW - 2.0 * PAD - 28.0);
const BODY_LEFT: f32 = 24.0;
const BODY_TOP: f32 = INPUT + PAD + ROW + PAD;
/// Where the button for the app grid begins.
pub const BUTTON: f32 = WIDTH - 54.0;
const TEXT_LEFT: f32 = 58.0;
const TEXT_RIGHT: f32 = BUTTON - 6.0;
const LIST_RIGHT: f32 = WIDTH - 20.0;

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    /// whether the blurred desktop shows through
    pub clear: bool,
    /// red, green, blue
    pub accent: [f32; 3],
}

/// One line of results, ready to draw.
pub struct Row<'a> {
    pub title: &'a str,
    pub place: &'a str,
    pub label: Cow<'a, str>,
    /// for an answer
    pub big: bool,
    /// the label is its quick key
    pub quick: bool,
    /// the label is long
    pub wide: bool,
    /// with its size in pixels
    pub icon: (IconKey, i32),
}

/// The selected item instead of the list. Its contents are set with `Canvas::set_body`.
pub struct Preview<'a> {
    pub title: &'a str,
    pub facts: &'a str,
    /// why there are no contents
    pub message: &'a str,
    pub icon: (IconKey, i32),
    /// show the icon large in the middle
    pub plain: bool,
    pub keys: &'a str,
}

/// Contents of a preview.
pub enum Body {
    None,
    /// in a font for code, or not
    Text(String, bool),
    Picture(Pixels),
}

pub struct Scene<'a> {
    pub preview: Option<Preview<'a>>,
    pub text: &'a str,
    pub hint: &'a str,
    pub caret: Option<usize>,
    pub selection: std::ops::Range<usize>,
    pub shape: Shape,
    pub rows: Vec<Row<'a>>,
    pub selected: usize,
    pub note: Option<&'a str>,
    /// share of the list above the first row shown and share shown, when not all fits
    pub scroll: Option<(f32, f32)>,
}

pub fn height(shape: Shape, items: usize, note: bool) -> f32 {
    let list = items.div_ceil(shape.columns()).min(shape.lines()) as f32 * shape.line_height() + if note { NOTE } else { 0.0 };
    if list == 0.0 { INPUT } else { INPUT + 2.0 * PAD + list }
}

pub struct Canvas {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    input: IDWriteTextFormat,
    title: IDWriteTextFormat,
    small: IDWriteTextFormat,
    label: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    tile: IDWriteTextFormat,
    answer: IDWriteTextFormat,
    code: IDWriteTextFormat,
    prose: IDWriteTextFormat,
    picture: Option<Pixels>,
    /// with its height, and how far it is scrolled
    page: Option<(IDWriteTextLayout, f32, f32)>,
    target: Option<Target>,
    /// tags before the text: from, to, name
    tags: Vec<(f32, f32, String)>,
    /// where the text begins
    left: f32,
}

struct Target {
    rt: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    size: (u32, u32),
    /// None for those that have none
    icons: HashMap<(IconKey, i32), Option<ID2D1Bitmap>>,
    /// of the preview; made from `Canvas::picture` when needed
    picture: Option<ID2D1Bitmap>,
}

fn bitmap(rt: &ID2D1HwndRenderTarget, p: &Pixels) -> Option<ID2D1Bitmap> {
    let properties = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
    unsafe { rt.CreateBitmap(D2D_SIZE_U { width: p.width, height: p.height }, Some(p.data.as_ptr().cast()), 4 * p.width, &properties) }.ok()
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// Byte offset in `s` to UTF-16 position.
fn to_utf16(s: &str, at: usize) -> u32 {
    s[..at].encode_utf16().count() as u32
}

fn from_utf16(s: &str, at: u32) -> usize {
    let mut units = 0;
    s.char_indices().find(|(_, c)| { units += c.len_utf16() as u32; units > at }).map_or(s.len(), |(i, _)| i)
}

impl Canvas {
    pub fn new() -> Result<Self> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |font, size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(font, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(f)
            };
            let input = format(w!("Segoe UI Variable Display"), 22.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            let title = format(w!("Segoe UI Variable Text"), 14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let small = format(w!("Segoe UI Variable Small"), 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            let label = format(w!("Segoe UI Variable Small"), 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            let glyph = format(w!("Segoe Fluent Icons"), 19.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            let tile = format(w!("Segoe UI Variable Small"), 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            let answer = format(w!("Segoe UI Variable Display"), 19.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let code = format(w!("Consolas"), 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            let prose = format(w!("Segoe UI Variable Text"), 13.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            for f in [&code, &prose] {
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            }
            code.SetIncrementalTabStop(4.0 * 6.9)?;
            label.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            tile.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            // up to two lines, as many names only differ at the end
            tile.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            tile.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            for f in [&title, &small, &tile, &answer] {
                let dots = write.CreateEllipsisTrimmingSign(f)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            }
            Ok(Self { factory: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?, write, input, title, small, label, glyph, tile, answer, code, prose, picture: None, page: None, target: None, tags: vec![], left: TEXT_LEFT })
        }
    }

    fn target(&mut self, window: HWND, size: (u32, u32), dpi: f32) -> Result<&mut Target> {
        unsafe {
            let pixels = D2D_SIZE_U { width: size.0, height: size.1 };
            if self.target.is_none() {
                let properties = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, ..Default::default() };
                // not waiting for the screen: the composition shows it with the next picture anyway
                let of_window = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: window, pixelSize: pixels, presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY };
                let rt = self.factory.CreateHwndRenderTarget(&properties, &of_window)?;
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // coloured fringes need a solid background
                let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
                self.target = Some(Target { rt, brush, size, icons: HashMap::new(), picture: None });
            }
            let t = self.target.as_mut().expect("just made");
            if t.size != size {
                t.rt.Resize(&pixels)?;
                t.size = size;
            }
            t.rt.SetDpi(dpi, dpi);
            Ok(t)
        }
    }

    pub fn has_icon(&self, key: &(IconKey, i32)) -> bool {
        self.target.as_ref().is_some_and(|t| t.icons.contains_key(key))
    }

    pub fn add_icon(&mut self, key: (IconKey, i32), p: Option<Pixels>) {
        let Some(t) = &mut self.target else { return };
        if t.icons.len() > 2000 {
            t.icons.clear();
        }
        let bitmap = p.and_then(|p| bitmap(&t.rt, &p));
        t.icons.insert(key, bitmap);
    }

    /// Changes what the preview shows, from its top.
    pub fn set_body(&mut self, body: Body) {
        (self.picture, self.page) = (None, None);
        if let Some(t) = &mut self.target {
            t.picture = None;
        }
        match body {
            Body::None => {}
            Body::Picture(p) => self.picture = Some(p),
            Body::Text(s, code) => {
                let mut m = DWRITE_TEXT_METRICS::default();
                let layout = unsafe { self.write.CreateTextLayout(&HSTRING::from(s), if code { &self.code } else { &self.prose }, BODY.0, BODY.1) };
                self.page = layout.ok().filter(|l| unsafe { l.GetMetrics(&mut m) }.is_ok()).map(|l| (l, m.height, 0.0));
            }
        }
    }

    pub fn has_body(&self) -> bool {
        self.picture.is_some() || self.page.is_some()
    }

    /// Whether there is text, which `scroll_body` moves.
    pub fn has_text(&self) -> bool {
        self.page.is_some()
    }

    pub fn scroll_body(&mut self, by: f32) {
        if let Some((_, height, at)) = &mut self.page {
            *at = (*at + by).clamp(0.0, (*height - BODY.1).max(0.0));
        }
    }

    /// Shows these before the text.
    pub fn set_tags(&mut self, names: &[String]) {
        if self.tags.iter().map(|t| &t.2).eq(names) {
            return;
        }
        let mut at = TEXT_LEFT;
        self.tags = names
            .iter()
            .map(|n| {
                let mut m = DWRITE_TEXT_METRICS::default();
                let measured = unsafe { self.write.CreateTextLayout(&HSTRING::from(n), &self.small, 1000.0, INPUT).and_then(|l| l.GetMetrics(&mut m)) };
                let from = at;
                let to = from + 18.0 + if measured.is_ok() { m.widthIncludingTrailingWhitespace.ceil() } else { 80.0 };
                at = to + 6.0;
                (from, to, n.clone())
            })
            .collect();
        self.left = if names.is_empty() { TEXT_LEFT } else { at + 4.0 };
    }

    fn input_layout(&self, text: &str) -> Result<IDWriteTextLayout> {
        unsafe { self.write.CreateTextLayout(&HSTRING::from(text), &self.input, 100_000.0, INPUT) }
    }

    fn caret_x(layout: &IDWriteTextLayout, text: &str, at: usize) -> Result<f32> {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        unsafe { layout.HitTestTextPosition(to_utf16(text, at), false, &mut x, &mut y, &mut m)? };
        Ok(x)
    }

    /// How far long text is moved to the left to keep the caret in sight.
    fn shift(x: f32, left: f32) -> f32 {
        (x - (TEXT_RIGHT - left - 4.0)).max(0.0)
    }

    /// Where the caret is, from the left of the window.
    pub fn caret(&self, text: &str, at: usize) -> f32 {
        let x = self.input_layout(text).and_then(|l| Self::caret_x(&l, text, at)).unwrap_or(0.0);
        self.left + x - Self::shift(x, self.left)
    }

    /// The offset in `text` nearest to `x`.
    pub fn hit(&self, text: &str, caret: usize, x: f32) -> usize {
        let find = || -> Result<usize> {
            let l = self.input_layout(text)?;
            let shift = Self::shift(Self::caret_x(&l, text, caret)?, self.left);
            let (mut trailing, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
            unsafe { l.HitTestPoint(x - self.left + shift, INPUT / 2.0, &mut trailing, &mut inside, &mut m)? };
            Ok(from_utf16(text, m.textPosition + if trailing.as_bool() { m.length } else { 0 }))
        };
        find().unwrap_or(text.len())
    }

    pub fn draw(&mut self, window: HWND, size: (u32, u32), dpi: f32, theme: Theme, scene: &Scene) -> Result<()> {
        let layout = self.input_layout(scene.text)?;
        let (small, title, label, glyph, input, tile, answer) = (self.small.clone(), self.title.clone(), self.label.clone(), self.glyph.clone(), self.input.clone(), self.tile.clone(), self.answer.clone());
        let (tags, begin) = (self.tags.clone(), self.left);
        self.target(window, size, dpi)?;
        let Some(t) = &mut self.target else { return Ok(()) };
        if let (None, Some(p)) = (&t.picture, &self.picture) {
            t.picture = bitmap(&t.rt, p);
        }
        let r = unsafe { paint(t, theme, scene, &layout, (&tags, begin), self.page.as_ref(), dpi, [&input, &title, &small, &label, &glyph, &tile, &answer]) };
        if let Err(e) = &r
            && e.code() == D2DERR_RECREATE_TARGET
        {
            self.target = None; // the graphics card was reset: the next picture starts afresh
        }
        r
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn paint(t: &Target, theme: Theme, s: &Scene, layout: &IDWriteTextLayout, (tags, begin): (&[(f32, f32, String)], f32), page: Option<&(IDWriteTextLayout, f32, f32)>, dpi: f32, [input, title, small, label, glyph, tile, answer]: [&IDWriteTextFormat; 7]) -> Result<()> {
    let ink = if theme.dark { [1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0] };
    let color = |c: [f32; 3], a: f32| D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a };
    let background = match (theme.dark, theme.clear) {
        (true, true) => color([0.0, 0.0, 0.0], 0.25),
        // premultiplied
        (false, true) => color([0.45, 0.45, 0.45], 0.45),
        (true, false) => color([0.125, 0.125, 0.125], 1.0),
        (false, false) => color([0.96, 0.96, 0.96], 1.0),
    };
    let (strong, weak) = (color(ink, 0.95), color(ink, 0.62));
    unsafe {
        let use_color = |c: D2D1_COLOR_F| {
            t.brush.SetColor(&c);
            &t.brush
        };
        let line = |text: &str, format: &IDWriteTextFormat, r: D2D_RECT_F, c| {
            t.rt.DrawText(&HSTRING::from(text), format, &r, use_color(c), D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, Default::default());
        };
        t.rt.BeginDraw();
        t.rt.Clear(Some(&background));

        // the text field
        line("\u{E721}", glyph, rect(21.0, 0.0, 50.0, INPUT), weak);
        for (from, to, name) in tags {
            let r = D2D1_ROUNDED_RECT { rect: rect(*from, 18.0, *to, INPUT - 18.0), radiusX: 6.0, radiusY: 6.0 };
            t.rt.FillRoundedRectangle(&r, use_color(color(theme.accent, 0.28)));
            line(name, small, rect(from + 9.0, 18.0, to + 2.0, INPUT - 18.0), strong);
        }
        if s.text.is_empty() {
            line(s.hint, input, rect(begin, 0.0, TEXT_RIGHT, INPUT), color(ink, 0.45));
        }
        let caret = s.caret.unwrap_or(s.selection.end);
        let x = Canvas::caret_x(layout, s.text, caret)?;
        let left = begin - Canvas::shift(x, begin);
        t.rt.PushAxisAlignedClip(&rect(begin - 1.0, 0.0, TEXT_RIGHT, INPUT), D2D1_ANTIALIAS_MODE_ALIASED);
        if !s.selection.is_empty() {
            let (a, b) = (Canvas::caret_x(layout, s.text, s.selection.start)?, Canvas::caret_x(layout, s.text, s.selection.end)?);
            t.rt.FillRectangle(&rect(left + a, 17.0, left + b, INPUT - 16.0), use_color(color(theme.accent, 0.5)));
        }
        t.rt.DrawTextLayout(Vector2 { X: left, Y: 0.0 }, layout, use_color(strong), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        if s.caret.is_some() {
            t.rt.FillRectangle(&rect(left + x, 18.0, left + x + 1.5, INPUT - 17.0), use_color(strong));
        }
        t.rt.PopAxisAlignedClip();
        let in_grid = s.shape == Shape::Grid;
        line("\u{E71D}", glyph, rect(BUTTON + 12.0, 0.0, WIDTH, INPUT), if in_grid { color(theme.accent, 1.0) } else { weak });

        if !s.rows.is_empty() || s.note.is_some() || s.preview.is_some() {
            t.rt.FillRectangle(&rect(0.0, INPUT, WIDTH, INPUT + 1.0), use_color(color(ink, 0.09)));
        }
        let highlight = color(ink, if theme.dark { 0.1 } else { 0.07 });
        let draw_icon = |icon: &(IconKey, i32), x: f32, y: f32, size: f32| {
            if let Some(Some(b)) = t.icons.get(icon) {
                t.rt.DrawBitmap(b, Some(&rect(x, y, x + size, y + size)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        };
        if let Some(p) = &s.preview {
            let top = INPUT + PAD;
            if let IconKey::Sign(c) = p.icon.0 {
                line(c.encode_utf8(&mut [0; 4]), glyph, rect(24.0, top, TEXT_LEFT, top + ROW), strong);
            }
            draw_icon(&p.icon, 18.0, top + (ROW - ICON) / 2.0, ICON);
            line(p.title, title, rect(TEXT_LEFT + 4.0, top + 5.0, LIST_RIGHT, top + 27.0), strong);
            line(p.facts, small, rect(TEXT_LEFT + 4.0, top + 26.0, LIST_RIGHT, top + 43.0), weak);
            let area = rect(BODY_LEFT, BODY_TOP, BODY_LEFT + BODY.0, BODY_TOP + BODY.1);
            let middle = BODY_TOP + BODY.1 / 2.0;
            if let Some(b) = &t.picture {
                let size = b.GetPixelSize();
                // one pixel for one, or smaller to fit
                let (w, h) = (size.width as f32 * 96.0 / dpi, size.height as f32 * 96.0 / dpi);
                let scale = (BODY.0 / w).min(BODY.1 / h).min(1.0);
                let whole = |x: f32| (x * dpi / 96.0).round() * 96.0 / dpi;
                let (x, y) = (whole((WIDTH - w * scale) / 2.0), whole(middle - h * scale / 2.0));
                t.rt.DrawBitmap(b, Some(&rect(x, y, x + w * scale, y + h * scale)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
            if let Some((layout, height, at)) = page {
                let back = rect(area.left - 12.0, area.top, area.right + 12.0, area.bottom);
                t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: back, radiusX: 6.0, radiusY: 6.0 }, use_color(color(ink, 0.05)));
                t.rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
                t.rt.DrawTextLayout(Vector2 { X: area.left, Y: area.top + 6.0 - at }, layout, use_color(strong), D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                t.rt.PopAxisAlignedClip();
                if *height > BODY.1 {
                    let (from, length) = (area.top + at / height * BODY.1, BODY.1 / height * BODY.1);
                    let bar = rect(WIDTH - 5.0, from, WIDTH - 2.0, from + length.max(12.0));
                    t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bar, radiusX: 1.5, radiusY: 1.5 }, use_color(color(ink, 0.3)));
                }
            }
            if p.plain {
                draw_icon(&p.icon, (WIDTH - 96.0) / 2.0, middle - 60.0, 96.0);
            }
            if !p.message.is_empty() {
                line(p.message, tile, rect(area.left, middle + 48.0, area.right, middle + 84.0), weak);
            }
            line(p.keys, small, rect(BODY_LEFT, area.bottom + 4.0, LIST_RIGHT, INPUT + PREVIEW - 4.0), weak);
            return t.rt.EndDraw(None, None);
        }
        let mut top = INPUT + PAD;
        for (i, row) in s.rows.iter().enumerate().filter(|_| in_grid) {
            let (x, y) = s.shape.corner(i);
            let (width, right) = (s.shape.item_width(), x + s.shape.item_width());
            if i == s.selected {
                t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(x + 2.0, y + 2.0, right - 2.0, y + TILE - 2.0), radiusX: 6.0, radiusY: 6.0 }, use_color(highlight));
                let middle = x + width / 2.0;
                let bar = rect(middle - 9.0, y + TILE - 6.0, middle + 9.0, y + TILE - 3.0);
                t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bar, radiusX: 1.5, radiusY: 1.5 }, use_color(color(theme.accent, 1.0)));
            }
            draw_icon(&row.icon, x + (width - TILE_ICON) / 2.0, y + 12.0, TILE_ICON);
            line(row.title, tile, rect(x + 6.0, y + 66.0, right - 6.0, y + 99.0), strong);
            top = y + TILE;
        }
        for (i, row) in s.rows.iter().enumerate().filter(|_| !in_grid) {
            let bottom = top + ROW;
            if i == s.selected {
                let r = D2D1_ROUNDED_RECT { rect: rect(PAD, top, WIDTH - PAD, bottom), radiusX: 6.0, radiusY: 6.0 };
                t.rt.FillRoundedRectangle(&r, use_color(highlight));
                let bar = D2D1_ROUNDED_RECT { rect: rect(PAD, top + 16.0, PAD + 3.0, bottom - 16.0), radiusX: 1.5, radiusY: 1.5 };
                t.rt.FillRoundedRectangle(&bar, use_color(color(theme.accent, 1.0)));
            }
            let sign = if let IconKey::Sign(c) = row.icon.0 { Some(c) } else { None };
            if let Some(c) = sign {
                line(c.encode_utf8(&mut [0; 4]), glyph, rect(24.0, top, TEXT_LEFT, bottom), strong);
            }
            draw_icon(&row.icon, 18.0, top + (ROW - ICON) / 2.0, ICON);
            let right = LIST_RIGHT - if row.quick || row.wide { 140.0 } else { 96.0 };
            if row.big {
                line(row.title, answer, rect(TEXT_LEFT + 4.0, top + 2.0, right, top + 29.0), strong);
                line(row.place, small, rect(TEXT_LEFT + 4.0, top + 28.0, right, top + 45.0), weak);
            } else if row.place.is_empty() {
                line(row.title, title, rect(TEXT_LEFT + 4.0, top, right, bottom), strong);
            } else {
                line(row.title, title, rect(TEXT_LEFT + 4.0, top + 5.0, right, top + 27.0), strong);
                line(row.place, small, rect(TEXT_LEFT + 4.0, top + 26.0, right, top + 43.0), weak);
            }
            line(&row.label, label, rect(right, top, LIST_RIGHT - 4.0, bottom), if row.quick { color(theme.accent, 1.0) } else { weak });
            top = bottom;
        }
        if let Some((above, shown)) = s.scroll {
            let (from, length) = (INPUT + PAD, s.shape.lines() as f32 * s.shape.line_height());
            let bar = rect(WIDTH - 5.0, from + above * length, WIDTH - 2.0, from + (above + shown) * length);
            t.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bar, radiusX: 1.5, radiusY: 1.5 }, use_color(color(ink, 0.3)));
        }
        if let Some(note) = s.note {
            line(note, small, rect(TEXT_LEFT + 4.0, top, LIST_RIGHT, top + NOTE), weak);
        }
        t.rt.EndDraw(None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_convert_both_ways() {
        let s = "a😀ö";
        for (i, _) in s.char_indices().chain([(s.len(), ' ')]) {
            assert_eq!(from_utf16(s, to_utf16(s, i)), i);
        }
    }
}
