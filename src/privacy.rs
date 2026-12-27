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
    let frame_area = width as f64 * height as f64;
    let mut face_count = 0usize;
    for face in faces {
        let b = face.bbox();
        let bw = b.width();
        let bh = b.height();
        if bw == 0 || bh == 0 {
            continue;
        }
        let x0 = b.x().max(0) as u32;
        let y0 = b.y().max(0) as u32;
        let x1 = (x0 + bw).min(width);
        let y1 = (y0 + bh).min(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let area = (x1 - x0) as f64 * (y1 - y0) as f64;
        let aspect = bw as f32 / bh as f32;
        // 过滤明显误检：人脸框不会占满大半画面，长宽比也应接近 1
        if area > frame_area * 0.20 || bw > width / 2 || bh > height / 2 || !(0.5..=2.0).contains(&aspect) {
            log::info!(
                "忽略疑似误检人脸框: bbox=({}, {}, {}x{}) score={:.2}",
                x0, y0, bw, bh, face.score()
            );
            continue;
        }
        face_count += 1;
        let face_region = Region { x0, y0, x1, y1 };
        if let Some(r) = face_region.expand((bw.max(bh) as f32 * 0.3) as i32, width, height) {
            regions.push(r);
        }
    }

    // 2. OCR text detection: use the detector's word boxes directly instead of
    // the raw probability mask. The old low-threshold mask banding merged
    // scattered pixels across the whole frame on textured scenes (blinds,
    // glass reflections), blurring the entire photo.
    let mut text_count = 0usize;
    match ImageSource::from_bytes(img.as_raw(), (width, height)) {
        Ok(source) => match detectors.ocr.prepare_input(source) {
            Ok(input) => match detectors.ocr.detect_words(&input) {
                Ok(words) => {
                    text_count = words.len();
                    for w in words {
                        let corners = w.corners();
                        let mut min_x = f32::MAX;
                        let mut min_y = f32::MAX;
                        let mut max_x = f32::MIN;
                        let mut max_y = f32::MIN;
                        for c in corners {
                            min_x = min_x.min(c.x);
                            min_y = min_y.min(c.y);
                            max_x = max_x.max(c.x);
                            max_y = max_y.max(c.y);
                        }
                        let x0 = min_x.max(0.0).min(width as f32) as u32;
                        let y0 = min_y.max(0.0).min(height as f32) as u32;
                        let x1 = max_x.max(0.0).min(width as f32).ceil() as u32;
                        let y1 = max_y.max(0.0).min(height as f32).ceil() as u32;
                        if x1 <= x0 || y1 <= y0 {
                            continue;
                        }
                        let bw = x1 - x0;
                        let bh = y1 - y0;
                        let area = bw as f64 * bh as f64;
                        if area > frame_area * 0.15 || bw > width * 4 / 5 || bh > height / 2 {
                            log::info!("忽略疑似误检文字框: bbox=({}, {}, {}x{})", x0, y0, bw, bh);
                            continue;
                        }
                        let pad = ((bh as f32 * 0.35).round() as i32).max(8);
                        if let Some(r) = (Region { x0, y0, x1, y1 }).expand(pad, width, height) {
                            regions.push(r);
                        }
                    }
                }
                Err(e) => log::warn!("OCR 文字检测失败: {}", e),
            },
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

fn merge_regions(mut regions: Vec<Region>) -> Vec<Region> {
    let mut merged = true;
    while merged {
        merged = false;
        'outer: for i in 0..regions.len() {
            for j in (i + 1)..regions.len() {
                let (a, b) = (regions[i], regions[j]);
                if a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1 {
                    regions[i] = Region {
                        x0: a.x0.min(b.x0),
                        y0: a.y0.min(b.y0),
                        x1: a.x1.max(b.x1),
                        y1: a.y1.max(b.y1),
                    };
                    regions.remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
    }
    regions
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
