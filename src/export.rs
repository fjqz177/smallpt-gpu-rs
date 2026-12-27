//! PNG 导出的小工具：把 GPU 读回的像素写成磁盘上的图像文件。
//!
//! 单独拆出来是为了三件事：
//! 1. 让 [`crate::app::SmallptApp`] 的文件对话框逻辑保持简短；
//! 2. 这段「数据 → 文件」的代码可以不依赖窗口与 GPU 做单元测试；
//! 3. 把**编码**（纯 CPU，可以放到后台线程）和**落盘**（原子写）拆开：
//!    界面在主线程读回显存后，把最慢的编码交给工作线程，不卡 UI。
//!
//! # 三种输出
//!
//! - [`encode_png`]：8 位 RGBA，就是屏幕上看到的显示画面（原版 `toInt` 的等价物）；
//! - [`encode_png16`]：16 位 RGB，同样的显示编码但保留 16 位精度，给后期调色留余地；
//! - [`encode_hdr`]：Radiance `.hdr`，**线性显示值**，走与显示相同的口径（经典 smallpt
//!   先逐子像素 clamp 再平均），未应用 EV / 最终色调映射 / Gamma；不承诺保留 >1 的
//!   动态范围，给合成/调光用。
//!   后两种通过 [`crate::render::gpu::GpuRenderer::read_display_linear`] 读回与显示同口径的
//!   线性显示值，再用 [`linear_to_rgb16`] 做显示编码或直接交给 `image` 的 RGBE 编码器。
//!
//! # 原子写
//!
//! [`write_atomically`] 先把字节写到同目录的 `.<文件名>.tmp`，再 `rename` 到目标路径。
//! 目标文件只会在 rename 成功后出现或替换；写临时文件或 rename 失败时都会尽力清理
//! 临时文件，但清理本身失败（如权限不足）时仍可能残留 `.tmp`，目标保持原样、不会被截断。

use std::path::{Path, PathBuf};

use image::ImageEncoder as _;

use crate::math::Vec3;
use crate::render::tonemap::{ToneMap, encode_channel};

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

/// 把 16 位 RGB（每像素 3 个 `u16`，行优先）编码成 16 位 PNG 字节。纯 CPU，适合放进工作线程。
pub fn encode_png16(width: u32, height: u32, rgb: &[u16]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("图片宽高必须大于 0".to_owned());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| "图片尺寸过大，无法计算像素字节数".to_owned())?;
    if rgb.len() != expected {
        return Err(format!(
            "16 位像素数 {} 与 {}×{} 的 RGB16 期望值 {} 不符",
            rgb.len(),
            width,
            height,
            expected
        ));
    }
    let mut buffer = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::png::PngEncoder::new(&mut buffer);
    encoder
        .write_image(
            bytemuck::cast_slice(rgb),
            width,
            height,
            image::ExtendedColorType::Rgb16,
        )
        .map_err(|error| format!("16 位 PNG 编码失败：{error}"))?;
    Ok(buffer.into_inner())
}

/// 把**线性显示值** RGB（每像素 3 个 `f32`，行优先）编码成 Radiance `.hdr`
/// （RGBE 共享指数，32 位/像素）。
///
/// 输入通常来自 `read_display_linear`：与显示同一口径（经典 smallpt 先对 2×2 子像素
/// 均值逐通道 clamp 到 `[0, 1]` 再平均），未应用 EV、最终色调映射和 Gamma。
/// 因此不承诺保留 >1 的动态范围，也不保证能靠重新曝光找回高光。
pub fn encode_hdr(width: u32, height: u32, rgb_f32: &[f32]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("图片宽高必须大于 0".to_owned());
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| "图片尺寸过大，无法计算像素数".to_owned())?;
    if rgb_f32.len() != expected {
        return Err(format!(
            "线性像素数 {} 与 {}×{} 的 RGB 期望值 {} 不符",
            rgb_f32.len(),
            width,
            height,
            expected
        ));
    }
    let mut buffer = std::io::Cursor::new(Vec::new());
    let encoder = image::codecs::hdr::HdrEncoder::new(&mut buffer);
    encoder
        .write_image(
            bytemuck::cast_slice(rgb_f32),
            width,
            height,
            image::ExtendedColorType::Rgb32F,
        )
        .map_err(|error| format!("HDR 编码失败：{error}"))?;
    Ok(buffer.into_inner())
}

/// 逐像素的线性 RGB（行优先），从 GPU 累积缓冲算出的平均值。
pub type LinearImage = Vec<Vec3>;

/// 把线性亮度做与显示纹理完全相同的编码（曝光 → 色调映射 → Gamma），输出 16 位 RGB。
///
/// 与 [`crate::render::tonemap::encode_rgb8`] 走同一个 `encode_channel`，
/// 所以 16 位 PNG 看起来和 8 位一样，只是量化从 256 级变成 65536 级。
pub fn linear_to_rgb16(
    linear: &LinearImage,
    tone_map: ToneMap,
    exposure_ev: f32,
    gamma: f32,
) -> Vec<u16> {
    let quantize = |channel: f32| -> u16 {
        (encode_channel(channel, tone_map, exposure_ev, gamma) * 65535.0 + 0.5) as u16
    };
    let mut out = Vec::with_capacity(linear.len() * 3);
    for color in linear {
        out.push(quantize(color.x));
        out.push(quantize(color.y));
        out.push(quantize(color.z));
    }
    out
}

/// 把逐像素线性 RGB 摊平成 `image` 编码器要的连续 `f32` 切片。
pub fn flatten_linear(linear: &LinearImage) -> Vec<f32> {
    let mut out = Vec::with_capacity(linear.len() * 3);
    for color in linear {
        out.push(color.x);
        out.push(color.y);
        out.push(color.z);
    }
    out
}

/// 原子写：先写同目录的临时文件，再 rename 覆盖目标。
///
/// 临时文件名是 `.<目标文件名>.tmp`（带前导点，资源管理器里不显眼）。
/// 写临时文件失败（如磁盘满）或 rename 失败时都会尽力清理临时文件，并返回原始错误；
/// 清理本身失败时可能残留 `.tmp`，但目标路径保持原样，不会被截断。
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = temporary_path_for(path);
    if let Err(error) = std::fs::write(&temporary, bytes) {
        // 写失败时也不要留下半截临时文件；清理是否成功都不应掩盖原始写入错误。
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        // rename 失败时不要把临时文件留在用户目录里；清理失败仍返回原始 rename 错误。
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
    fn missing_directory_fails_without_creating_target() {
        // 目标位于不存在的目录：写临时文件在创建阶段就失败；
        // 本用例不覆盖临时文件已创建后的清理分支。
        let missing_dir = temp_png_path("atomic-missing").join("nested").join("x.png");
        assert!(write_atomically(&missing_dir, b"png").is_err());
        assert!(!missing_dir.exists());
    }

    #[test]
    fn atomic_write_cleans_up_temp_file_when_rename_onto_directory_fails() {
        // 目标已存在同名目录：临时文件能成功写入，但 rename 文件到目录必然失败。
        let root = temp_png_path("atomic-rename-fail");
        let target = root.join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), b"original").unwrap();
        let temporary = root.join(".target.tmp");

        let result = write_atomically(&target, b"new contents");
        let target_unchanged = target.is_dir()
            && fs::read(target.join("keep.txt")).ok().as_deref() == Some(b"original".as_slice());
        let temp_removed = !temporary.exists();
        let _ = fs::remove_dir_all(&root);

        assert!(result.is_err(), "目标是已存在的目录时 rename 应失败");
        assert!(target_unchanged, "失败后目标仍应是原来的目录且内容不变");
        assert!(temp_removed, "rename 失败后应删除临时文件 {temporary:?}");
    }

    #[test]
    fn encodes_16_bit_png_that_decodes_back_exactly() {
        let pixels: Vec<u16> = vec![0, 32768, 65535, 12345, 23456, 1];
        let bytes = encode_png16(2, 1, &pixels).expect("16 位 PNG 应能编码");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .expect("写出的是合法 PNG")
            .to_rgb16();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.as_raw(), &pixels, "16 位应无损往返");

        assert!(encode_png16(0, 1, &pixels).is_err());
        assert!(encode_png16(2, 1, &pixels[..5]).is_err());
    }

    #[test]
    fn encodes_radiance_hdr_with_scene_linear_values() {
        // 这里只测编码器：合成输入里的 12.0 经 RGBE 往返后仍是 12.0；
        // 真实导出的显示口径（经典 smallpt 会预 clamp）见 encode_hdr 文档。
        let linear = vec![12.0_f32, 0.25, 1.0, 0.0, 3.5, 0.125];
        let bytes = encode_hdr(2, 1, &linear).expect("HDR 应能编码");
        assert!(bytes.starts_with(b"#?RADIANCE\n"), "Radiance 魔术字节");
        assert!(
            bytes
                .windows(b"FORMAT=32-bit_rle_rgbe".len())
                .any(|w| w == b"FORMAT=32-bit_rle_rgbe")
        );

        let decoder = image::codecs::hdr::HdrDecoder::new(std::io::Cursor::new(&bytes[..]))
            .expect("解码器应接受这份文件");
        let decoded = image::DynamicImage::from_decoder(decoder)
            .expect("应能解码")
            .to_rgb32f();
        assert_eq!(decoded.dimensions(), (2, 1));
        // RGBE 每像素共享一个指数、8 位尾数：小通道相对大通道的误差可达其量级的 1/128，
        // 所以按像素最大通道设容差，而不是按每个通道自己的相对误差。
        for (got, want) in decoded
            .as_raw()
            .as_chunks::<3>()
            .0
            .iter()
            .zip(linear.as_chunks::<3>().0)
        {
            let scale = want.iter().fold(0.0_f32, |acc, value| acc.max(value.abs()));
            for channel in 0..3 {
                assert!(
                    (got[channel] - want[channel]).abs() <= scale / 128.0 + 1.0e-9,
                    "HDR 往返偏差过大：{} vs {}",
                    got[channel],
                    want[channel]
                );
            }
        }
    }

    #[test]
    fn linear_to_rgb16_matches_the_display_curve_at_16_bit_precision() {
        let linear = vec![Vec3::ZERO, Vec3::splat(1.0), Vec3::splat(0.5)];
        let rgb = linear_to_rgb16(&linear, ToneMap::Clamp, 0.0, 2.2);
        assert_eq!(&rgb[..3], &[0, 0, 0]);
        assert_eq!(&rgb[3..6], &[65535, 65535, 65535]);
        // 与 8 位编码一致：8 位是 186（pow(0.5, 1/2.2) ≈ 0.7297），16 位约为 47824。
        let expected = (encode_channel(0.5, ToneMap::Clamp, 0.0, 2.2) * 65535.0 + 0.5) as u16;
        assert_eq!(rgb[6], expected);
        assert!((186.0 / 255.0 - expected as f32 / 65535.0).abs() < 0.002);

        // 曝光 +1 EV 让 0.5 变成 1.0（截断后满量程）。
        let brighter = linear_to_rgb16(&linear, ToneMap::Clamp, 1.0, 2.2);
        assert_eq!(&brighter[3..6], &[65535, 65535, 65535]);
        assert!(brighter[6] > expected);
    }
}
