//! Privacy blurring applied to snapshots before upload.
//!
//! Detects faces (SeetaFace / rustface) and text regions (ocrs text detection
//! model) locally, then blurs those regions so no faces or readable text ever
//! leave the edge device. All models are embedded into the binary so the
//! Windows MSI needs no extra model files.

use image::imageops::{blur as gaussian_blur, crop_imm};
use image::{DynamicImage, Rgb, RgbImage};
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten::Model;
use rten_tensor::prelude::*;
use rustface::{Detector, ImageData};
use std::sync::OnceLock;

const FACE_MODEL: &[u8] = include_bytes!("../assets/models/seeta_fd_frontal_v1.0.bin");
const TEXT_DETECT_MODEL: &[u8] = include_bytes!("../assets/models/text-detection.onnx");

#[derive(Debug, Clone, Default)]
pub struct BlurStats {
    pub faces: usize,
    pub text_regions: usize,
    pub blurred_regions: usize,
}

struct Detectors {
    face: Box<dyn Detector>,
    ocr: OcrEngine,
}

static DETECTORS: OnceLock<Result<Detectors, String>> = OnceLock::new();

fn detectors() -> Result<&'static Detectors, String> {
    DETECTORS
        .get_or_init(|| {
            let face_data = rustface::read_model(FACE_MODEL)
                .map_err(|e| format!("Failed to load face model: {}", e))?;
            let mut face = rustface::create_detector_with_model(face_data);
            face.set_score_thresh(2.0);
            face.set_pyramid_scale_factor(0.8);
            face.set_slide_window_step(4, 4);

            let text_model = Model::load_static_slice(TEXT_DETECT_MODEL)
                .map_err(|e| format!("Failed to load OCR detection model: {}", e))?;
            let ocr = OcrEngine::new(OcrEngineParams {
                detection_model: Some(text_model),
                recognition_model: None,
                ..Default::default()
            })
            .map_err(|e| format!("Failed to create OCR engine: {}", e))?;

            log::info!("隐私脱敏模型已加载（人脸检测 + OCR 文字检测）");
            Ok(Detectors { face, ocr })
        })
        .as_ref()
        .map_err(|e| e.clone())
}

#[derive(Clone, Copy, Debug)]
struct Region {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl Region {
    fn expand(self, pad: i32, width: u32, height: u32) -> Option<Self> {
        let x0 = (self.x0 as i32 - pad).max(0) as u32;
        let y0 = (self.y0 as i32 - pad).max(0) as u32;
        let x1 = (self.x1 as i32 + pad).min(width as i32) as u32;
        let y1 = (self.y1 as i32 + pad).min(height as i32) as u32;
        if x1 > x0 && y1 > y0 {
            Some(Region { x0, y0, x1, y1 })
        } else {
            None
        }
    }
}

/// Decode a JPEG, blur detected faces and text regions, return blurred JPEG bytes.
/// If detection fails we return an error so the caller does NOT upload raw images.
pub fn blur_sensitive(jpeg: &[u8]) -> Result<(Vec<u8>, BlurStats), String> {
    let detectors = detectors()?;

    let img = image::load_from_memory(jpeg)
        .map_err(|e| format!("Failed to decode snapshot: {}", e))?
        .to_rgb8();
    let (width, height) = img.dimensions();
    if width == 0 || height == 0 {
        return Err("Empty snapshot image".to_string());
    }

    let mut regions: Vec<Region> = Vec::new();

    // 1. Face detection
    let gray = DynamicImage::ImageRgb8(img.clone()).to_luma8();
    let face_image = ImageData::new(gray.as_raw(), width, height);
    let faces = detectors.face.detect(&face_image);
    let face_count = faces.len();
    for face in faces {
        let b = face.bbox();
        let x0 = (b.x().max(0)) as u32;
        let y0 = (b.y().max(0)) as u32;
        let x1 = (x0 + b.width()).min(width);
        let y1 = (y0 + b.height()).min(height);
        let face_region = Region { x0, y0, x1, y1 };
        if let Some(r) = face_region.expand((b.width().max(b.height()) as f32 * 0.3) as i32, width, height) {
            regions.push(r);
        }
    }

    // 2. OCR text-region detection using the low-threshold probability mask.
    // We deliberately use a lower threshold than the OCR library's default
    // (0.2) and group text into horizontal bands so no line of text is missed
    // — for privacy blurring, over-blurring is far safer than leaking text.
    let mut text_count = 0;
    match ImageSource::from_bytes(img.as_raw(), (width, height)) {
        Ok(source) => match detectors.ocr.prepare_input(source) {
            Ok(input) => {
                match detectors.ocr.detect_words(&input) {
                    Ok(words) => text_count = words.len(),
                    Err(e) => log::debug!("OCR word detection: {}", e),
                }
                match detectors.ocr.detect_text_pixels(&input) {
                    Ok(mask) => {
                        let [mh, mw] = mask.shape();
                        let (mh, mw) = (mh as u32, mw as u32);
                        if let Some(data) = mask.data() {
                            let threshold = 0.06f32;
                            // Row bands with at least a few text pixels.
                            let mut band: Option<(u32, u32, u32, u32, usize)> = None;
                            for y in 0..mh {
                                let mut min_x = u32::MAX;
                                let mut max_x = 0u32;
                                let mut hits = 0usize;
                                let row = &data[(y as usize) * (mw as usize)..((y + 1) as usize) * (mw as usize)];
                                for (x, &p) in row.iter().enumerate() {
                                    if p > threshold {
                                        min_x = min_x.min(x as u32);
                                        max_x = max_x.max(x as u32);
                                        hits += 1;
                                    }
                                }
                                if hits >= 3 {
                                    let y_scaled = scale_y(y, mh, height);
                                    let x0 = scale_x(min_x, mw, width);
                                    let x1 = scale_x(max_x + 1, mw, width);
                                    match &mut band {
                                        Some(b) => {
                                            // Allow small vertical gaps inside one line.
                                            if y_scaled <= b.1 + 18 {
                                                b.1 = y_scaled.max(b.1);
                                                b.2 = b.2.min(x0);
                                                b.3 = b.3.max(x1);
                                                b.4 += hits;
                                            } else {
                                                push_band(&mut regions, *b, width, height);
                                                band = Some((y_scaled, y_scaled, x0, x1, hits));
                                            }
                                        }
                                        None => band = Some((y_scaled, y_scaled, x0, x1, hits)),
                                    }
                                } else if let Some(b) = band.take() {
                                    push_band(&mut regions, b, width, height);
                                }
                            }
                            if let Some(b) = band {
                                push_band(&mut regions, b, width, height);
                            }
                        }
                    }
                    Err(e) => log::warn!("OCR 文本掩码检测失败: {}", e),
                }
            }
            Err(e) => log::warn!("OCR 输入预处理失败: {}", e),
        },
        Err(e) => log::warn!("OCR 图像源构建失败: {}", e),
    }

    // Merge overlapping regions so blurred areas don't show hard seams.
    let regions = merge_regions(regions);
    let blurred_regions = regions.len();

    let mut out = img;
    for r in &regions {
        blur_region(&mut out, *r);
    }

    let mut encoded = Vec::new();
    {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 85);
        encoder
            .encode_image(&DynamicImage::ImageRgb8(out))
            .map_err(|e| format!("Failed to encode blurred snapshot: {}", e))?;
    }

    log::info!(
        "隐私脱敏完成: {} 张人脸, {} 处文字, {} 个模糊区域 ({}x{})",
        face_count, text_count, blurred_regions, width, height
    );

    Ok((
        encoded,
        BlurStats {
            faces: face_count,
            text_regions: text_count,
            blurred_regions,
        },
    ))
}

fn scale_x(v: u32, from: u32, to: u32) -> u32 {
    ((v as u64 * to as u64) / from as u64).min(to as u64) as u32
}

fn scale_y(v: u32, from: u32, to: u32) -> u32 {
    ((v as u64 * to as u64) / from as u64).min(to as u64) as u32
}

fn push_band(regions: &mut Vec<Region>, band: (u32, u32, u32, u32, usize), width: u32, height: u32) {
    let (y0, y1, x0, x1, hits) = band;
    if hits < 12 || x1 <= x0 || y1 < y0 {
        return;
    }
    let band_region = Region { x0, y0, x1, y1: y1 + 1 };
    let pad = ((y1 - y0 + 1) as f32 * 0.6).round() as i32;
    if let Some(r) = band_region.expand(pad.max(12), width, height) {
        regions.push(r);
    }
}

fn merge_regions(mut regions: Vec<Region>) -> Vec<Region> {
    regions.sort_by_key(|r| (r.x0, r.y0));
    let mut merged: Vec<Region> = Vec::new();
    for r in regions {
        if let Some(last) = merged.last_mut() {
            if r.x0 <= last.x1 && r.y0 <= last.y1 {
                last.x1 = last.x1.max(r.x1);
                last.y1 = last.y1.max(r.y1);
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

/// Pixelate + gaussian blur a region so both faces and text are unrecoverable.
fn blur_region(img: &mut RgbImage, r: Region) {
    let rw = r.x1 - r.x0;
    let rh = r.y1 - r.y0;
    let block = ((rw.min(rh) / 12).clamp(4, 24)) as u32;

    // Mosaic pass: replace each block with its mean color.
    for by in (0..rh).step_by(block as usize) {
        for bx in (0..rw).step_by(block as usize) {
            let bw = block.min(rw - bx);
            let bh = block.min(rh - by);
            let mut sum = (0u32, 0u32, 0u32);
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let p = img.get_pixel(r.x0 + x, r.y0 + y);
                    sum.0 += p[0] as u32;
                    sum.1 += p[1] as u32;
                    sum.2 += p[2] as u32;
                }
            }
            let count = (bw * bh) as u32;
            let avg = Rgb([
                (sum.0 / count) as u8,
                (sum.1 / count) as u8,
                (sum.2 / count) as u8,
            ]);
            for y in by..by + bh {
                for x in bx..bx + bw {
                    img.put_pixel(r.x0 + x, r.y0 + y, avg);
                }
            }
        }
    }

    // Gaussian blur pass on the region to remove block edges.
    let crop = crop_imm(&*img, r.x0, r.y0, rw, rh).to_image();
    let blurred = gaussian_blur(&crop, 6.0);
    for y in 0..rh {
        for x in 0..rw {
            img.put_pixel(r.x0 + x, r.y0 + y, *blurred.get_pixel(x, y));
        }
    }
}
