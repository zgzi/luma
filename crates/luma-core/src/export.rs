use png::{BitDepth, ColorType, Encoder, PixelDimensions, Unit};

#[derive(Debug)]
pub enum EncodeError {
    Png(png::EncodingError),
}

/// 按 Retina 约定写 pHYs：1x 不写（与系统 screencapture 一致），nx 写 72*n DPI。
pub fn encode_png(rgba: &image::RgbaImage, px_per_pt: f64) -> Result<Vec<u8>, EncodeError> {
    let (w, h) = (rgba.width(), rgba.height());
    let mut encoded = Vec::new();
    let mut encoder = Encoder::new(&mut encoded, w, h);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    if px_per_pt > 1.0 {
        let xppu = (72.0 * px_per_pt / 0.0254).round() as u32;
        encoder.set_pixel_dims(Some(PixelDimensions {
            xppu,
            yppu: xppu,
            unit: Unit::Meter,
        }));
    }
    let mut writer = encoder.write_header().map_err(EncodeError::Png)?;
    writer
        .write_image_data(rgba.as_raw())
        .map_err(EncodeError::Png)?;
    drop(writer);
    Ok(encoded)
}

pub fn decode_png(bytes: &[u8]) -> Result<image::RgbaImage, image::ImageError> {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png).map(|img| img.to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const TWO_X_XPPU: u32 = 5669;

    #[test]
    fn retina_png_carries_phys_and_decodes_back() {
        let img = image::RgbaImage::from_pixel(20, 10, image::Rgba([1, 2, 3, 255]));
        let bytes = encode_png(&img, 2.0).expect("encode");
        let decoded = decode_png(&bytes).expect("decode");
        assert_eq!((decoded.width(), decoded.height()), (20, 10));

        let mut decoder = png::Decoder::new(Cursor::new(&bytes));
        let reader = decoder.read_info().expect("reader");
        let phys = reader.info().pixel_dims.expect("pHYs present");
        assert_eq!(phys.unit, Unit::Meter);
        assert_eq!(phys.xppu, TWO_X_XPPU);
        assert_eq!(phys.yppu, TWO_X_XPPU);
    }

    #[test]
    fn one_x_png_has_no_phys() {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]));
        let bytes = encode_png(&img, 1.0).expect("encode");
        let mut decoder = png::Decoder::new(Cursor::new(&bytes));
        let reader = decoder.read_info().expect("reader");
        assert!(reader.info().pixel_dims.is_none());
    }
}
