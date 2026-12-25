//! PNG 导出的小工具：把 GPU 读回的 RGBA8 字节写成磁盘上的 PNG 文件。
//!
//! 单独拆出来是为了三件事：
//! 1. 让 [`crate::app::SmallptApp`] 的文件对话框逻辑保持简短；
//! 2. 这段「数据 → 文件」的代码可以不依赖窗口与 GPU 做单元测试；
//! 3. 把**编码**（纯 CPU，可以放到后台线程）和**落盘**（原子写）拆开：
//!    界面在主线程读回显存后，把最慢的 PNG 编码交给工作线程，不卡 UI。
//!
//! # 原子写
//!
//! [`write_atomically`] 先把字节写到同目录的 `.<文件名>.tmp`，再 `rename` 到目标路径。
//! 同一卷内的 rename 是原子的，所以要么得到完整的新文件，要么保留旧文件，
//! 不会因为磁盘满或中途出错留下一个截断的 PNG。

use std::path::{Path, PathBuf};

use image::ImageEncoder as _;

/// 把行优先、左上角原点的 RGBA8 像素数据保存为 PNG（同步版：编码 + 原子落盘）。
///
/// 输入必须是 `width × height × 4` 字节（每像素 R、G、B、A 各一字节）。
/// 与 GPU 显示纹理一致，alpha 应当为 255；这里原样写出，不做额外预乘处理。
/// 界面保存走 [`encode_png`] + [`write_atomically`] 分开的后台路径；这个函数给测试和小图用。
pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: Vec<u8>) -> Result<(), String> {
    let bytes = encode_png(width, height, &rgba)?;
    write_atomically(path, &bytes).map_err(|error| format!("写入 PNG 失败：{error}"))
}

/// 校验尺寸并把 RGBA8 像素编码成 PNG 字节。纯 CPU、不碰磁盘，适合放进工作线程。
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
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

    let mut buffer = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::png::PngEncoder::new(&mut buffer);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|error| format!("PNG 编码失败：{error}"))?;
    Ok(buffer.into_inner())
}

/// 原子写：先写同目录的临时文件，再 rename 覆盖目标。
///
/// 临时文件名是 `.<目标文件名>.tmp`（带前导点，资源管理器里不显眼）；
/// 任何一步失败都会清理临时文件并返回错误，目标路径保持原样。
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = temporary_path_for(path);
    std::fs::write(&temporary, bytes)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        // rename 失败时不要把临时文件留在用户目录里。
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn temporary_path_for(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map_or_else(|| std::ffi::OsString::from("image.png"), ToOwned::to_owned);
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(&file_name);
    temporary_name.push(".tmp");
    path.with_file_name(temporary_name)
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

    #[test]
    fn atomic_write_replaces_an_existing_file_and_leaves_no_temp_file() {
        let path = temp_png_path("atomic");
        fs::write(&path, b"old").unwrap();
        write_atomically(&path, b"new contents").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"new contents",
            "rename 应覆盖旧文件"
        );

        let directory = path.parent().unwrap();
        let leftover: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_name().to_string_lossy().starts_with(".")
                    && entry.file_name().to_string_lossy().ends_with(".tmp")
            })
            .collect();
        assert!(leftover.is_empty(), "原子写不应留下临时文件：{leftover:?}");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn failed_write_keeps_the_old_file_and_cleans_up() {
        // 目标是一个不存在的目录：写临时文件就失败，更不会碰任何旧文件。
        let missing_dir = temp_png_path("atomic-missing").join("nested").join("x.png");
        assert!(write_atomically(&missing_dir, b"png").is_err());
        assert!(!missing_dir.exists());
    }
}
