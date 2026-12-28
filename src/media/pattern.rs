//! A synthetic screen: a timecode the viewer can read back, motion, and text for judging legibility.

use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_core_text::{CTFont, CTLine, kCTFontAttributeName};
use objc2_core_video::*;

use super::HostTime;
use super::encoder::Encoder;

pub const SIZE: (usize, usize) = (1920, 1080);
const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// `HostTime` as 48 black or white cells, most significant bit first, along the top edge.
const CODE_BITS: usize = 48;
const CODE_CELL: f64 = 24.0;
const TEXT: &str = "The quick brown fox: fn main() { rm -rf ./build; } 0O 1lI {}[]() 한글 승인 거부";
const TEXT_SIZES: [f64; 6] = [11.0, 13.0, 16.0, 20.0, 26.0, 34.0];

/// Draws on its own thread until dropped.
pub struct Pattern(Arc<AtomicBool>);

impl Pattern {
    /// `busy` adds grainy video, with this long from frame to frame.
    pub fn start(encoder: Arc<Encoder>, busy: Option<Duration>) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        std::thread::spawn(move || {
            let mut grain = busy.map(|_| Grain::new());
            let mut next = Instant::now();
            while flag.load(Ordering::Relaxed) {
                let now = HostTime::now();
                if let Err(error) = draw(now, grain.as_mut()).and_then(|image| encoder.encode(&image, now)) {
                    eprintln!("test pattern: {error:#}");
                    return;
                }
                next += busy.unwrap_or(FRAME);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        });
        Self(running)
    }
}

impl Drop for Pattern {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

fn draw(now: HostTime, grain: Option<&mut Grain>) -> Result<CFRetained<CVPixelBuffer>> {
    let image = new_image()?;
    unsafe {
        let status = CVPixelBufferLockBaseAddress(&image, CVPixelBufferLockFlags(0));
        ensure!(status == 0, "CVPixelBufferLockBaseAddress failed: {status}");
        let context = CGBitmapContextCreate(
            CVPixelBufferGetBaseAddress(&image),
            SIZE.0,
            SIZE.1,
            8,
            CVPixelBufferGetBytesPerRow(&image),
            CGColorSpace::new_device_rgb().as_deref(),
            CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        );
        if let Some(context) = &context {
            paint(context, now);
        }
        if let Some(grain) = grain {
            let row = CVPixelBufferGetBytesPerRow(&image);
            let base = CVPixelBufferGetBaseAddress(&image).cast::<u8>();
            // SAFETY: the buffer is locked, has `SIZE.1` rows of `row` bytes, and nothing else uses it.
            grain.paint(std::slice::from_raw_parts_mut(base, row * SIZE.1), row);
        }
        CVPixelBufferUnlockBaseAddress(&image, CVPixelBufferLockFlags(0));
        context.context("no bitmap context")?;
    }
    Ok(image)
}

/// Something like a grainy film of 1280x720 in the lower right: new noise in every frame.
struct Grain {
    pixels: Vec<u8>,
    random: u64,
}

impl Grain {
    const SIZE: (usize, usize) = (1280, 720);

    fn new() -> Self {
        let mut grain = Self { pixels: Vec::new(), random: 1 };
        let gray = |random: u64| (96 + random % 64) as u8;
        // Twice as much as is shown, so that each frame can start somewhere else.
        grain.pixels = (0..Self::SIZE.0 * Self::SIZE.1 * 2).flat_map(|_| [gray(grain.next()); 4]).collect();
        grain
    }

    /// Xorshift. The same numbers in every run.
    fn next(&mut self) -> u64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random >> 32
    }

    fn paint(&mut self, image: &mut [u8], row: usize) {
        let width = Self::SIZE.0 * 4;
        let start = self.next() as usize % (self.pixels.len() / 8) * 4;
        let rows = image.chunks_exact_mut(row).skip(SIZE.1 - Self::SIZE.1);
        for (to, from) in rows.zip(self.pixels[start..].chunks_exact(width)) {
            to[(SIZE.0 * 4 - width)..SIZE.0 * 4].copy_from_slice(from);
        }
    }
}

fn paint(context: &CGContext, now: HostTime) {
    let (width, height) = (SIZE.0 as f64, SIZE.1 as f64);
    fill(context, 0.96, rect(0.0, 0.0, width, height));

    let row = height - CODE_CELL;
    for bit in 0..CODE_BITS {
        let set = now.0 >> (CODE_BITS - 1 - bit) & 1 == 1;
        fill(context, if set { 1.0 } else { 0.0 }, rect(bit as f64 * CODE_CELL, row, CODE_CELL, CODE_CELL));
    }

    let seconds = now.0 as f64 / 1e6;
    fill(context, 0.3, rect((seconds * 400.0) % width, 60.0, 120.0, 120.0));

    CGContext::set_gray_fill_color(Some(context), 0.05, 1.0);
    let mut y = height - 120.0;
    for size in TEXT_SIZES {
        draw_text(context, size, 40.0, y);
        y -= size * 2.2;
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
}

fn fill(context: &CGContext, gray: f64, area: CGRect) {
    CGContext::set_gray_fill_color(Some(context), gray, 1.0);
    CGContext::fill_rect(Some(context), area);
}

fn draw_text(context: &CGContext, size: f64, x: f64, y: f64) {
    unsafe {
        let font = CTFont::with_name(&CFString::from_static_str("Menlo"), size, ptr::null());
        let font: &CFType = &font;
        let attributes = CFDictionary::from_slices(&[kCTFontAttributeName], &[font]);
        let text = CFString::from_str(&format!("{size}px {TEXT}"));
        if let Some(text) = CFAttributedString::new(None, Some(&text), Some(attributes.as_opaque())) {
            CGContext::set_text_position(Some(context), x, y);
            CTLine::with_attributed_string(&text).draw(context);
        }
    }
}

fn new_image() -> Result<CFRetained<CVPixelBuffer>> {
    let mut raw = ptr::null_mut();
    unsafe {
        // An IOSurface-backed buffer reaches the hardware encoder without a copy.
        let surface = CFDictionary::<CFString, CFType>::empty();
        let surface: &CFType = surface.as_opaque();
        let attributes = CFDictionary::from_slices(&[kCVPixelBufferIOSurfacePropertiesKey], &[surface]);
        let status = CVPixelBufferCreate(
            None,
            SIZE.0,
            SIZE.1,
            kCVPixelFormatType_32BGRA,
            Some(attributes.as_opaque()),
            NonNull::from(&mut raw),
        );
        ensure!(status == 0, "CVPixelBufferCreate failed: {status}");
        Ok(CFRetained::from_raw(NonNull::new(raw).context("no pixel buffer")?))
    }
}
