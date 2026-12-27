//! 像素证据：首帧与透明洞验收共用的 RGBA 图像模型。
//!
//! 这里不依赖 X11、GL 或 WebKit，只回答两个客观问题：
//! 1. 这块像素里有没有真实画面（非黑、非透明）；
//! 2. 某块区域的实际 alpha 是多少。
//!
//! 首帧和透明洞都必须基于真实像素，而不是「引擎说加载完了」或「窗口设了
//! RGBA visual」。因此把像素读取结果收敛成一个可测试、可持久的模型。
use serde::Serialize;

/// alpha 达到该值才视为「不透明」。留 1 的余量给合成器舍入。
pub const ALPHA_OPAQUE_MIN: u8 = 254;
/// 透明洞允许的最大 alpha。0 是理想值；1 是抗锯齿/合成舍入的边界。
pub const ALPHA_TRANSPARENT_MAX: u8 = 1;
/// 非黑像素占比低于该值视为空画面（与 S2-D 既有口径一致）。
pub const NON_BLACK_EPSILON: f64 = 0.002;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("image dimensions must be non-zero")]
    ZeroDimension,
    #[error("RGBA buffer length mismatch: expected {expected}, got {actual}")]
    LengthMismatch { expected: usize, actual: usize },
}

/// 紧凑 RGBA8 图像（每像素 4 字节，行间无 padding）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::ZeroDimension);
        }
        let expected = width as usize * height as usize * 4;
        if data.len() != expected {
            return Err(ImageError::LengthMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// 生成整块纯色图像，主要供门禁夹具使用。
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::ZeroDimension);
        }
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..(width as usize * height as usize) {
            data.extend_from_slice(&rgba);
        }
        Self::new(width, height, data)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = ((y as usize * self.width as usize) + x as usize) * 4;
        Some([
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ])
    }

    pub fn alpha(&self, x: u32, y: u32) -> Option<u8> {
        self.pixel(x, y).map(|p| p[3])
    }

    /// 设置单个像素。越界返回 false，供测试/图像裁剪使用。
    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let i = ((y as usize * self.width as usize) + x as usize) * 4;
        self.data[i..i + 4].copy_from_slice(&rgba);
        true
    }

    /// 全量统计。透明像素按「无内容」处理（RGB 不参与非黑/亮度）。
    pub fn stats(&self) -> PixelStats {
        let mut samples = 0u64;
        let mut non_black = 0u64;
        let mut white = 0u64;
        let mut luma = 0f64;
        for px in self.data.as_chunks::<4>().0 {
            samples += 1;
            accumulate(px, &mut non_black, &mut white, &mut luma);
        }
        finish(samples, non_black, white, luma)
    }

    /// 稀疏网格统计：用于 Render API 首帧窗口，避免每帧整帧 GPU 回读。
    ///
    /// 网格坐标取**格心**：第 `i` 个采样点位于 `(i + 0.5) × len / n`，等价于
    /// 把图像均分成 `cols × rows` 个格子、每格只读中心一个像素。
    ///
    /// 为什么不用端点对齐（`i × (len-1) / (n-1)`）：那样首末采样会压在
    /// `0` 和 `len-1` 这两条图像边框上。FBO 和截图的边缘经常带 1px 黑边、
    /// 裁切边或合成边框，端点采样会把这圈边框直接算进 `non_black_ratio`，
    /// 让一块纯黑画面“看起来有内容”。格心采样天然避开边框，样本也仍均匀
    /// 覆盖整幅图像。`cols/rows` 会被夹到图像尺寸内。
    pub fn stats_sparse(&self, cols: u32, rows: u32) -> PixelStats {
        let cols = cols.clamp(1, self.width);
        let rows = rows.clamp(1, self.height);
        let mut samples = 0u64;
        let mut non_black = 0u64;
        let mut white = 0u64;
        let mut luma = 0f64;
        for j in 0..rows {
            let y = cell_center(j, rows, self.height);
            for i in 0..cols {
                let x = cell_center(i, cols, self.width);
                if let Some(px) = self.pixel(x, y) {
                    samples += 1;
                    accumulate(&px, &mut non_black, &mut white, &mut luma);
                }
            }
        }
        finish(samples, non_black, white, luma)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct PixelStats {
    pub samples: u64,
    pub non_black_ratio: f64,
    pub white_ratio: f64,
    pub mean_luma: f64,
}

impl PixelStats {
    /// 是否包含真实画面。样本为空或几乎全黑都返回 false。
    pub fn has_picture(&self) -> bool {
        self.samples > 0 && self.non_black_ratio >= NON_BLACK_EPSILON
    }

    pub fn is_black(&self) -> bool {
        !self.has_picture()
    }
}

/// 第 `i` 个格子的中心在长度为 `len` 的轴上的坐标。
///
/// 用整数算 `((2i + 1) × len) / (2n)`，避免浮点舍入：向下取整后必然落在
/// `[0, len-1]`，且 `n <= len` 时相邻格心至少相差 1 像素，不会重复采样。
/// 单格时退化为 `len / 2`，即几何中心。
fn cell_center(i: u32, n: u32, len: u32) -> u32 {
    let den = 2 * n as u64;
    let num = (2 * i as u64 + 1) * len as u64;
    ((num / den) as u32).min(len.saturating_sub(1))
}

fn accumulate(px: &[u8], non_black: &mut u64, white: &mut u64, luma: &mut f64) {
    let alpha = px[3];
    if alpha == 0 {
        return;
    }
    let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    if mx > 16.0 {
        *non_black += 1;
    }
    if mn > 240.0 {
        *white += 1;
    }
    *luma += 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

fn finish(samples: u64, non_black: u64, white: u64, luma: f64) -> PixelStats {
    if samples == 0 {
        return PixelStats::default();
    }
    let n = samples as f64;
    PixelStats {
        samples,
        non_black_ratio: non_black as f64 / n,
        white_ratio: white as f64 / n,
        mean_luma: luma / n / 255.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_rgb_does_not_count_as_picture() {
        let img = RgbaImage::filled(2, 2, [255, 255, 255, 0]).unwrap();
        let s = img.stats();
        assert_eq!(s.samples, 4);
        assert!(s.is_black(), "alpha=0 的白色不是画面: {s:?}");
    }

    #[test]
    fn opaque_color_counts_as_picture() {
        let img = RgbaImage::filled(2, 2, [20, 30, 40, 255]).unwrap();
        let s = img.stats();
        assert!(s.has_picture());
        assert!((s.non_black_ratio - 1.0).abs() < 1e-9);
        assert!(s.mean_luma > 0.0);
    }

    #[test]
    fn sparse_sampling_keeps_black_detection() {
        let img = RgbaImage::filled(64, 36, [0, 0, 0, 255]).unwrap();
        let s = img.stats_sparse(8, 8);
        assert_eq!(s.samples, 64);
        assert!(s.is_black());
    }

    #[test]
    fn sparse_grid_ignores_image_border() {
        // 只有最外圈是白的：端点对齐会正好采到 0 / len-1 这两行两列，
        // 格心采样必须完全避开。
        let mut img = RgbaImage::filled(64, 36, [0, 0, 0, 255]).unwrap();
        for x in 0..64 {
            img.set_pixel(x, 0, [255, 255, 255, 255]);
            img.set_pixel(x, 35, [255, 255, 255, 255]);
        }
        for y in 0..36 {
            img.set_pixel(0, y, [255, 255, 255, 255]);
            img.set_pixel(63, y, [255, 255, 255, 255]);
        }
        assert!(img.stats().has_picture(), "整帧扫描当然能看到边框");
        let s = img.stats_sparse(16, 9);
        assert_eq!(s.samples, 144);
        assert_eq!(s.non_black_ratio, 0.0, "边框不得进入格心采样: {s:?}");
        assert!(s.is_black());
    }

    #[test]
    fn cell_center_stays_inside_and_strictly_increasing() {
        for len in [1u32, 2, 3, 5, 64, 1080] {
            for n in 1..=len.min(36) {
                let mut prev = None;
                for i in 0..n {
                    let c = cell_center(i, n, len);
                    assert!(c < len, "len={len} n={n} i={i} → {c} 越界");
                    if let Some(p) = prev {
                        assert!(
                            c > p,
                            "格心必须严格递增: len={len} n={n} i={i} → {c} <= {p}"
                        );
                    }
                    prev = Some(c);
                }
            }
        }
        assert_eq!(cell_center(0, 1, 1080), 540, "单格取几何中心");
        assert_eq!(cell_center(0, 16, 64), 2, "首格心不能落在 0");
        assert_eq!(cell_center(15, 16, 64), 62, "末格心不能落在 63");
    }

    #[test]
    fn rejects_length_mismatch() {
        let err = RgbaImage::new(2, 2, vec![0; 15]).unwrap_err();
        assert!(matches!(err, ImageError::LengthMismatch { .. }));
    }
}
