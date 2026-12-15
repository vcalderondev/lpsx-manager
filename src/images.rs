//! Artwork written to the USB stick: the console reads covers and logos as PNG and
//! backgrounds as JPEG, at the sizes LPSX expects. Images are only ever downscaled.

use image::{
    DynamicImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder, imageops::FilterType,
};
use std::io::Cursor;

pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtKind {
    Cover,
    Background,
    MediaArt,
    Logo,
}

impl ArtKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cover => "Cover",
            Self::Background => "Background",
            Self::MediaArt => "Disc / cartridge",
            Self::Logo => "Logo",
        }
    }
}

struct Target {
    png: bool,
    max_width: u32,
    max_height: u32,
    quality: u8,
}

fn target(kind: ArtKind) -> Target {
    match kind {
        ArtKind::Cover => Target {
            png: true,
            max_width: 512,
            max_height: 512,
            quality: 0,
        },
        ArtKind::Background => Target {
            png: false,
            max_width: 1920,
            max_height: 1080,
            quality: 86,
        },
        ArtKind::MediaArt => Target {
            png: true,
            max_width: 512,
            max_height: 512,
            quality: 0,
        },
        ArtKind::Logo => Target {
            png: true,
            max_width: 760,
            max_height: 220,
            quality: 0,
        },
    }
}

pub fn decode(data: &[u8]) -> Result<DynamicImage, String> {
    if data.len() > MAX_IMAGE_BYTES {
        return Err("The image exceeds 32 MiB.".into());
    }
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|error| error.to_string())
}

pub fn convert_image(data: &[u8], kind: ArtKind) -> Result<Vec<u8>, String> {
    let target = target(kind);
    let image = decode(data)?;
    let scale = (target.max_width as f64 / image.width() as f64)
        .min(target.max_height as f64 / image.height() as f64)
        .min(1.0);
    let width = (image.width() as f64 * scale).round().max(1.0) as u32;
    let height = (image.height() as f64 * scale).round().max(1.0) as u32;
    let image = if width == image.width() && height == image.height() {
        image
    } else {
        image.resize(width, height, FilterType::Lanczos3)
    };
    let mut output = Vec::new();
    if target.png {
        image
            .write_to(&mut Cursor::new(&mut output), ImageFormat::Png)
            .map_err(|error| error.to_string())?;
    } else {
        let rgb = image.to_rgb8();
        JpegEncoder::new_with_quality(&mut output, target.quality)
            .encode_image(&rgb)
            .map_err(|error| error.to_string())?;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn writes_the_expected_formats_without_upscaling() {
        let source = RgbaImage::from_pixel(64, 32, Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(source)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();

        let cover = convert_image(&bytes, ArtKind::Cover).unwrap();
        let cover = image::load_from_memory(&cover).unwrap();
        assert_eq!((cover.width(), cover.height()), (64, 32));
        assert_eq!(&cover.to_rgba8().get_pixel(0, 0).0[..3], &[255, 0, 0]);

        let background = convert_image(&bytes, ArtKind::Background).unwrap();
        assert!(background.starts_with(&[0xff, 0xd8]));
        let background = image::load_from_memory(&background).unwrap();
        assert_eq!((background.width(), background.height()), (64, 32));
    }
}
