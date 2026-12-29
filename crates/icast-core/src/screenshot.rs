// SPDX-License-Identifier: GPL-3.0-only
//! Converts native BGRA8 frames into lossless PNG screenshots at original resolution.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use crate::native_abi::VideoFrameInfo;

pub fn save_bgra_png(info: &VideoFrameInfo, bgra: &[u8], destination: &Path) -> Result<(), String> {
    if info.pixel_format != 1
        || info.width == 0
        || info.height == 0
        || info.width > 8192
        || info.height > 8192
    {
        return Err("截图格式或尺寸异常。".to_string());
    }
    let width = info.width as usize;
    let height = info.height as usize;
    let stride = info.stride as usize;
    if stride < width * 4 || (stride as u64) * (height as u64) > bgra.len() as u64 {
        return Err("截图缓冲区尺寸异常。".to_string());
    }

    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let src_row = &bgra[y * stride..y * stride + width * 4];
        let dst_row = &mut rgba[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let i = x * 4;
            dst_row[i] = src_row[i + 2]; // R
            dst_row[i + 1] = src_row[i + 1]; // G
            dst_row[i + 2] = src_row[i]; // B
            dst_row[i + 3] = 255; // A
        }
    }

    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建截图目录：{e}"))?;
    }
    let file = File::create(destination).map_err(|e| format!("无法创建截图文件：{e}"))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, info.width, info.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|e| format!("写入 PNG 头部失败：{e}"))?;
    png_writer
        .write_image_data(&rgba)
        .map_err(|e| format!("写入 PNG 像素失败：{e}"))?;
    Ok(())
}
