//! The Metal layer: when to draw and how long it took.

use crate::develop::Developed;
use crate::gpu::{Gpu, Refined, Scene, TARGET};
use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_foundation::NSSize;
use objc2_metal::*;
use objc2_quartz_core::*;
use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};
use svif_core::edit::Recipe;
use svif_core::geom::{Rect, Size};
use svif_core::orientation::Orientation;

pub fn now() -> f64 {
    CACurrentMediaTime()
}

/// Time from an input event to the moment its picture appeared on the display.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub struct Sample {
    pub event: f64,
    pub presented: f64,
}

pub struct Canvas {
    pub layer: Retained<CAMetalLayer>,
    pub gpu: Arc<Gpu>,
    in_flight: Arc<AtomicI32>,
    pub samples: Option<Arc<Mutex<Vec<Sample>>>>,
    size: Cell<Size>,
}

/// What to put on screen. `refine` asks for the high quality version in the same frame.
pub struct Frame<'a> {
    pub scene: Option<Scene<'a>>,
    pub refine: Option<(Rect, Orientation)>,
    /// Changes to make first, and their previous result whose memory can be used again.
    pub develop: Option<(Recipe, Option<Developed>)>,
    pub event: f64,
}

/// What came out of drawing a frame.
#[derive(Default)]
pub struct Drawn {
    /// False when nothing was drawn.
    pub ok: bool,
    pub refined: Option<Refined>,
    pub developed: Option<Developed>,
}

impl Canvas {
    pub fn new(gpu: Arc<Gpu>) -> Canvas {
        let layer = CAMetalLayer::new();
        layer.setDevice(Some(&gpu.device));
        layer.setPixelFormat(TARGET);
        layer.setColorspace(Some(&crate::decode::display_p3()));
        layer.setFramebufferOnly(true);
        layer.setOpaque(true);
        // Two were measured: input then waits for the display inside `nextDrawable`.
        layer.setMaximumDrawableCount(3);
        layer.setDisplaySyncEnabled(true);
        let trace = cfg!(feature = "selftest") || std::env::var_os("SVIF_TRACE").is_some();
        Canvas {
            layer,
            gpu,
            in_flight: Default::default(),
            samples: trace.then(Default::default),
            size: Cell::new(Size::default()),
        }
    }

    pub fn resize(&self, pixels: Size, scale: f64) {
        self.size.set(pixels);
        self.layer.setContentsScale(scale);
        self.layer.setDrawableSize(NSSize::new(pixels.w, pixels.h));
    }

    /// A third frame would wait for the display and block the main thread.
    pub fn is_busy(&self) -> bool {
        self.in_flight.load(Ordering::Acquire) >= 2
    }

    pub fn draw(&self, f: Frame) -> Drawn {
        // The pool returns the drawable right away instead of at the end of the run loop turn.
        autoreleasepool(|_| {
            let Some(drawable) = self.layer.nextDrawable() else {
                return Drawn::default();
            };
            let Some(cb) = self.gpu.frame() else {
                return Drawn::default();
            };
            let mut scene = f.scene;
            let developed = match (&scene, f.develop) {
                (Some(s), Some((r, old))) => self.gpu.develop(&cb, s.picture, &r, old),
                _ => None,
            };
            if let (Some(s), Some(d)) = (&mut scene, &developed) {
                s.picture = &d.picture;
            }
            let refined = match (&scene, f.refine) {
                (Some(s), Some((image, o))) => self.gpu.refine(&cb, s.picture, image, o, self.size.get()),
                _ => None,
            };
            let scene = scene.map(|mut s| {
                s.refined = refined.as_ref().or(s.refined);
                s
            });
            self.gpu.draw(&cb, &drawable.texture(), scene.as_ref());

            self.in_flight.fetch_add(1, Ordering::AcqRel);
            let (left, samples, event) = (self.in_flight.clone(), self.samples.clone(), f.event);
            let done = RcBlock::new(move |d: NonNull<ProtocolObject<dyn MTLDrawable>>| {
                left.fetch_sub(1, Ordering::AcqRel);
                // Zero means that the frame was never shown.
                let presented = unsafe { d.as_ref() }.presentedTime();
                if let Some(s) = &samples
                    && presented > 0.0
                    && event > 0.0
                {
                    s.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(Sample { event, presented });
                    if cfg!(not(feature = "selftest")) {
                        eprintln!("input to display: {:.1} ms", (presented - event) * 1e3);
                    }
                }
            });
            unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&done)) };
            cb.presentDrawable(ProtocolObject::from_ref(&*drawable));
            cb.commit();
            Drawn {
                ok: true,
                refined,
                developed,
            }
        })
    }
}
