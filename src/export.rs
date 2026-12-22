//! PNG 导出的小工具：把 GPU 读回的 RGBA8 字节写成磁盘上的 PNG 文件。
//!
//! 单独拆出来是为了两件事：
//! 1. 让 [`crate::app::SmallptApp`] 的文件对话框逻辑保持简短；
//! 2. 这段「数据 → 文件」的代码可以不依赖窗口与 GPU 做单元测试。

use std::path::Path;

/// 把行优先、左上角原点的 RGBA8 像素数据保存为 PNG。
///
/// 输入必须是 `width × height × 4` 字节（每像素 R、G、B、A 各一字节）。
/// 与 GPU 显示纹理一致，alpha 应当为 255；这里原样写出，不做额外预乘处理。
pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: Vec<u8>) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("图片宽高必须大于 0".to_owned());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "图片尺寸过大，无法计算像素字节数".to_owned())?;
    if rgba.len() != expected {
        return Err(format!(
            "像素字节数 {} 与 {}×{} 的 RGBA8 期望值 {} 不符",
            rgba.len(),
            width,
            height,
            expected
        ));
    }

    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "RGBA 缓冲无法构造成图像".to_owned())?;
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|error| format!("写入 PNG 失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_png_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "smallpt-gpu-rs-{tag}-{}-{nanos}.png",
            std::process::id()
        ))
    }

    #[test]
    fn exports_rgba_pixels_as_a_readable_png() {
        let path = temp_png_path("export");
        // 2×2 图像，四个像素分别填充不同的 RGBA。
        let pixels = vec![
            255, 0, 0, 255, // 左上：红
            0, 255, 0, 255, // 右上：绿
            0, 0, 255, 255, // 左下：蓝
            255, 255, 255, 255, // 右下：白
        ];
        save_rgba_png(&path, 2, 2, pixels.clone()).expect("写出 PNG 应成功");

        let bytes = fs::read(&path).expect("应能读回 PNG 文件");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "PNG 文件头魔术字节");
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .expect("写出的是合法 PNG")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.as_raw(), &pixels);

        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejects_wrong_buffer_sizes_and_bad_paths() {
        let path = temp_png_path("bad-size");
        let error = save_rgba_png(&path, 2, 2, vec![0; 15]).unwrap_err();
        assert!(error.contains("不符"));
        assert!(!path.exists());

        let error = save_rgba_png(&path, 0, 2, Vec::new()).unwrap_err();
        assert!(error.contains("大于 0"));

        let missing_dir = temp_png_path("missing-dir").join("nested").join("x.png");
        let error = save_rgba_png(&missing_dir, 1, 1, vec![1, 2, 3, 255]).unwrap_err();
        assert!(
            error.contains("写入 PNG 失败"),
            "错误应说明写入失败：{error}"
        );
    }
}
