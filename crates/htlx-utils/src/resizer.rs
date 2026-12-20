//! Image Resizer.
//!
//! Sizes are written the way people actually think about them: `50%`, `1200`,
//! `1200x800`, or `x800`. The aspect ratio is preserved whenever only one
//! dimension is given.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use image::imageops::FilterType;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub percent: Option<f64>,
}

impl Size {
    pub fn parse(text: &str) -> Result<Size> {
        let text = text.trim();
        if text.is_empty() {
            bail!("no size given: use 50%, 1200, 1200x800 or x800");
        }
        if let Some(percent) = text.strip_suffix('%') {
            let value: f64 = percent
                .trim()
                .parse()
                .with_context(|| format!("`{text}` is not a percentage"))?;
            if !(1.0..=1000.0).contains(&value) {
                bail!("percentage must be between 1% and 1000%");
            }
            return Ok(Size {
                width: None,
                height: None,
                percent: Some(value / 100.0),
            });
        }
        match text.split_once(['x', 'X']) {
            Some((width, height)) => {
                let width = if width.trim().is_empty() {
                    None
                } else {
                    Some(parse_dimension(width)?)
                };
                let height = if height.trim().is_empty() {
                    None
                } else {
                    Some(parse_dimension(height)?)
                };
                if width.is_none() && height.is_none() {
                    bail!("`{text}` names no dimension");
                }
                Ok(Size {
                    width,
                    height,
                    percent: None,
                })
            }
            None => Ok(Size {
                width: Some(parse_dimension(text)?),
                height: None,
                percent: None,
            }),
        }
    }

    /// The target pixel size for a source of `width × height`.
    pub fn target(&self, width: u32, height: u32) -> (u32, u32) {
        let width_f = width as f64;
        let height_f = height as f64;
        if let Some(percent) = self.percent {
            return (
                (width_f * percent).round().max(1.0) as u32,
                (height_f * percent).round().max(1.0) as u32,
            );
        }
        match (self.width, self.height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => {
                let scale = w as f64 / width_f;
                (w, (height_f * scale).round().max(1.0) as u32)
            }
            (None, Some(h)) => {
                let scale = h as f64 / height_f;
                ((width_f * scale).round().max(1.0) as u32, h)
            }
            (None, None) => (width, height),
        }
    }

    pub fn describe(&self) -> String {
        if let Some(percent) = self.percent {
            return format!("{}%", (percent * 100.0).round());
        }
        match (self.width, self.height) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            (Some(w), None) => format!("{w} wide"),
            (None, Some(h)) => format!("{h} tall"),
            (None, None) => "unchanged".into(),
        }
    }
}

fn parse_dimension(text: &str) -> Result<u32> {
    let value: u32 = text
        .trim()
        .parse()
        .with_context(|| format!("`{}` is not a pixel count", text.trim()))?;
    if value == 0 {
        bail!("a dimension of 0 pixels is not useful");
    }
    Ok(value)
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Appended before the extension, e.g. `_resized`.
    pub suffix: String,
    pub out_dir: Option<PathBuf>,
    pub format: Option<String>,
    pub quality: u8,
    /// Overwrite the original instead of writing beside it.
    pub replace: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            suffix: "_resized".into(),
            out_dir: None,
            format: None,
            quality: 90,
            replace: false,
        }
    }
}

pub fn supported_extensions() -> &'static [&'static str] {
    &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "gif"]
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            supported_extensions()
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
        .unwrap_or(false)
}

/// Resize one file, returning where the result was written.
pub fn resize_file(path: &Path, size: Size, options: &Options) -> Result<PathBuf> {
    let image = image::open(path)
        .with_context(|| format!("opening {} (is it an image?)", path.display()))?;
    let (source_width, source_height) = (image.width(), image.height());
    let (target_width, target_height) = size.target(source_width, source_height);

    let resized = if target_width == source_width && target_height == source_height {
        image
    } else {
        image.resize_exact(target_width, target_height, FilterType::Lanczos3)
    };

    let destination = destination_for(path, options)?;
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }

    let format = options
        .format
        .clone()
        .unwrap_or_else(|| extension_of(&destination));
    save(&resized, &destination, &format, options.quality)?;
    Ok(destination)
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("png")
        .to_ascii_lowercase()
}

fn save(image: &image::DynamicImage, path: &Path, format: &str, quality: u8) -> Result<()> {
    match format.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => {
            use image::ImageEncoder;
            let rgb = image.to_rgb8();
            let file = std::fs::File::create(path)
                .with_context(|| format!("creating {}", path.display()))?;
            let writer = std::io::BufWriter::new(file);
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                writer,
                quality.clamp(1, 100),
            );
            encoder
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .with_context(|| format!("encoding JPEG {}", path.display()))?;
            Ok(())
        }
        other => {
            let format = image::ImageFormat::from_extension(other).with_context(|| {
                format!("`{other}` is not a format this build can write: use png, jpeg or webp")
            })?;
            image
                .save_with_format(path, format)
                .with_context(|| format!("writing {}", path.display()))
        }
    }
}

fn destination_for(source: &Path, options: &Options) -> Result<PathBuf> {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".into());
    let extension = options
        .format
        .clone()
        .unwrap_or_else(|| extension_of(source));

    if options.replace {
        let mut path = source.to_path_buf();
        if extension_of(source) != extension {
            path.set_extension(&extension);
        }
        return Ok(path);
    }

    let name = format!("{stem}{}.{extension}", options.suffix);
    match &options.out_dir {
        Some(dir) => Ok(dir.join(name)),
        None => Ok(source
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(name)),
    }
}

pub fn run(files: &[PathBuf], size: Size, options: &Options) -> Result<()> {
    if files.is_empty() {
        bail!("no files given");
    }
    let mut failures = 0;
    for file in files {
        match resize_file(file, size, options) {
            Ok(path) => println!("{}", path.display()),
            Err(err) => {
                failures += 1;
                eprintln!("htlx: {}: {err}", file.display());
            }
        }
    }
    if failures > 0 {
        bail!("{failures} of {} file(s) failed", files.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_percentages() {
        let size = Size::parse("50%").unwrap();
        assert_eq!(size.percent, Some(0.5));
        assert_eq!(size.describe(), "50%");
        assert!(Size::parse("0%").is_err());
        assert!(Size::parse("2000%").is_err());
    }

    #[test]
    fn parses_dimensions() {
        assert_eq!(Size::parse("1200").unwrap().width, Some(1200));
        let both = Size::parse("1200x800").unwrap();
        assert_eq!((both.width, both.height), (Some(1200), Some(800)));
        let tall = Size::parse("x800").unwrap();
        assert_eq!((tall.width, tall.height), (None, Some(800)));
        assert!(Size::parse("1200x").unwrap().height.is_none());
        assert!(Size::parse("x").is_err());
        assert!(Size::parse("").is_err());
        assert!(Size::parse("big").is_err());
        assert!(Size::parse("0").is_err());
    }

    #[test]
    fn targets_preserve_the_aspect_ratio() {
        let size = Size::parse("400").unwrap();
        assert_eq!(size.target(800, 600), (400, 300));

        let size = Size::parse("x300").unwrap();
        assert_eq!(size.target(800, 600), (400, 300));

        let size = Size::parse("50%").unwrap();
        assert_eq!(size.target(800, 600), (400, 300));

        let size = Size::parse("100x100").unwrap();
        assert_eq!(size.target(800, 600), (100, 100), "explicit wins");
    }

    #[test]
    fn targets_never_collapse_to_zero() {
        let size = Size::parse("1").unwrap();
        let (width, height) = size.target(100, 50);
        assert_eq!(width, 1);
        assert!(height >= 1);
    }

    #[test]
    fn output_names_do_not_clobber_the_original() {
        let source = Path::new("/tmp/holiday.png");
        let options = Options::default();
        assert_eq!(
            destination_for(source, &options).unwrap(),
            PathBuf::from("/tmp/holiday_resized.png")
        );

        let replacing = Options {
            replace: true,
            ..Default::default()
        };
        assert_eq!(
            destination_for(source, &replacing).unwrap(),
            PathBuf::from("/tmp/holiday.png")
        );

        let converting = Options {
            format: Some("webp".into()),
            ..Default::default()
        };
        assert_eq!(
            destination_for(source, &converting).unwrap(),
            PathBuf::from("/tmp/holiday_resized.webp")
        );
    }

    #[test]
    fn resizing_a_real_png() {
        let dir = std::env::temp_dir().join(format!("htlx-resize-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("in.png");
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        image.save(&source).unwrap();

        let out = resize_file(
            &source,
            Size::parse("50%").unwrap(),
            &Options::default(),
        )
        .unwrap();
        let result = image::open(&out).unwrap();
        assert_eq!((result.width(), result.height()), (20, 10));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_images_are_reported_clearly() {
        let err = resize_file(
            Path::new("/etc/hostname"),
            Size::parse("50%").unwrap(),
            &Options::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("hostname"), "{err}");
    }
}
