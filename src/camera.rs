//! Looks for QR codes through the camera. Frames are only held long enough to
//! show and read them, and the camera is released when this is dropped.
use crate::import::{QrText, scan_frame};
use eframe::egui;
use image::GrayImage;
use nokhwa::pixel_format::RgbFormat;
use nokhwa::utils::{CameraIndex, RequestedFormat, RequestedFormatType};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

pub enum Seen {
    /// A QR code not reported before.
    Code(QrText),
    Failed(String),
}

pub struct Camera {
    stop: Arc<AtomicBool>,
    frames: mpsc::Receiver<egui::ColorImage>,
    seen: mpsc::Receiver<Seen>,
    preview: Option<egui::TextureHandle>,
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Camera {
    pub fn start(ctx: &egui::Context) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (frame_send, frames) = mpsc::sync_channel(1);
        let (seen_send, seen) = mpsc::channel();
        let (stopped, ctx) = (stop.clone(), ctx.clone());
        thread::spawn(move || {
            if let Err(reason) = capture(&stopped, &frame_send, &seen_send, &ctx) {
                let _ = seen_send.send(Seen::Failed(reason));
                ctx.request_repaint();
            }
        });
        Self { stop, frames, seen, preview: None }
    }

    pub fn next(&self) -> Option<Seen> {
        self.seen.try_recv().ok()
    }

    /// The latest picture, once there is one.
    pub fn preview(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if let Ok(frame) = self.frames.try_recv() {
            match &mut self.preview {
                Some(texture) => texture.set(frame, egui::TextureOptions::LINEAR),
                None => self.preview = Some(ctx.load_texture("camera", frame, egui::TextureOptions::LINEAR)),
            }
        }
        self.preview.as_ref()
    }
}

#[cfg(target_os = "macos")]
fn ask_permission() -> Result<(), String> {
    if nokhwa::nokhwa_check() {
        return Ok(());
    }
    let (send, answer) = mpsc::channel();
    nokhwa::nokhwa_initialize(move |allowed| {
        let _ = send.send(allowed);
    });
    match answer.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(true) => Ok(()),
        _ => Err("Camera access was not allowed. Allow it in System Settings > Privacy & Security > Camera.".into()),
    }
}

fn capture(
    stop: &AtomicBool,
    frames: &mpsc::SyncSender<egui::ColorImage>,
    seen: &mpsc::Sender<Seen>,
    ctx: &egui::Context,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    ask_permission()?;
    let failed = |e: nokhwa::NokhwaError| format!("Could not use the camera: {e}");
    let format = RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestResolution);
    let mut camera = nokhwa::Camera::new(CameraIndex::Index(0), format).map_err(failed)?;
    camera.open_stream().map_err(failed)?;

    let mut reported: Vec<QrText> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let image = camera.frame().map_err(failed)?.decode_image::<RgbFormat>().map_err(failed)?;
        let (width, height) = (image.width() as usize, image.height() as usize);
        let rgb = image.into_raw();
        let pixel = |x: usize, y: usize| &rgb[(y * width + x) * 3..][..3];

        // Large pictures are thinned out: enough for a QR code, much quicker to read.
        let step = width.div_ceil(1280).max(1);
        let gray = GrayImage::from_fn((width / step) as u32, (height / step) as u32, |x, y| {
            let p = pixel(x as usize * step, y as usize * step);
            image::Luma([((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000) as u8])
        });
        for text in scan_frame(&gray) {
            if !reported.contains(&text) {
                reported.push(text.clone());
                let _ = seen.send(Seen::Code(text));
            }
        }

        // Mirrored, like a mirror, so moving the phone feels natural.
        let step = width.div_ceil(400).max(1);
        let (w, h) = (width / step, height / step);
        let pixels = (0..h)
            .flat_map(|y| (0..w).rev().map(move |x| (x, y)))
            .map(|(x, y)| {
                let p = pixel(x * step, y * step);
                egui::Color32::from_rgb(p[0], p[1], p[2])
            })
            .collect();
        let _ = frames.try_send(egui::ColorImage::new([w, h], pixels));
        ctx.request_repaint();
    }
    Ok(())
}
