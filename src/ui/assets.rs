use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use gpui::{Hsla, ImageSource, RenderImage, Rgba};
use image::{Frame, ImageReader, Limits, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use smallvec::SmallVec;

use crate::config::{ProviderKind, ThemeMode, read_regular_file_bounded};

const ANTIGRAVITY_DARK_SVG: &[u8] = include_bytes!("../../assets/icons/antigravity-dark.svg");
const ANTIGRAVITY_LIGHT_SVG: &[u8] = include_bytes!("../../assets/icons/antigravity-light.svg");
const OPENCODE_DARK_SVG: &[u8] = include_bytes!("../../assets/icons/opencode-dark.svg");
const OPENCODE_LIGHT_SVG: &[u8] = include_bytes!("../../assets/icons/opencode-light.svg");
const MISTRAL_SVG: &[u8] = include_bytes!("../../assets/icons/mistral.svg");
const VERCEL_DARK_SVG: &[u8] = include_bytes!("../../assets/icons/vercel-dark.svg");
const VERCEL_LIGHT_SVG: &[u8] = include_bytes!("../../assets/icons/vercel-light.svg");

const ICON_RASTER_PX: u32 = 48;
const MAX_CUSTOM_ICON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_RASTER_DIMENSION: u32 = 4096;
const MAX_RASTER_ALLOC_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
enum IconEntry {
    Pending,
    Failed,
    Ready(Arc<RenderImage>),
}

impl IconEntry {
    fn as_image_source(&self) -> Option<ImageSource> {
        match self {
            Self::Ready(arc) => Some(ImageSource::Render(Arc::clone(arc))),
            Self::Pending | Self::Failed => None,
        }
    }
}

#[derive(Default)]
pub struct IconCache {
    cache: HashMap<String, IconEntry>,
}

impl IconCache {
    pub fn get_for_provider(
        &mut self,
        kind: ProviderKind,
        theme: ThemeMode,
        on_surface: Option<Hsla>,
        custom_path: Option<&str>,
    ) -> Option<ImageSource> {
        if kind == ProviderKind::Custom {
            let path = custom_path?;
            let key = format!("custom:{path}");
            return self.cache.get(&key).and_then(IconEntry::as_image_source);
        }

        let tint_hex = on_surface
            .filter(|_| kind == ProviderKind::MistralVibe)
            .map(hsla_to_hex);
        let key = match tint_hex.as_deref() {
            Some(hex) => format!("{kind:?}:{theme:?}:{hex}"),
            None => format!("{kind:?}:{theme:?}"),
        };

        if let Some(entry) = self.cache.get(&key) {
            return entry.as_image_source();
        }

        if kind == ProviderKind::MistralVibe {
            let stale_prefix = format!("{kind:?}:{theme:?}:");
            self.cache.retain(|k, _| !k.starts_with(&stale_prefix));
        }

        let rendered = match (kind, theme) {
            (ProviderKind::Antigravity, ThemeMode::Dark) => render_svg_bytes(ANTIGRAVITY_LIGHT_SVG),
            (ProviderKind::Antigravity, ThemeMode::Light) => render_svg_bytes(ANTIGRAVITY_DARK_SVG),
            (ProviderKind::Opencode, ThemeMode::Dark) => render_svg_bytes(OPENCODE_DARK_SVG),
            (ProviderKind::Opencode, ThemeMode::Light) => render_svg_bytes(OPENCODE_LIGHT_SVG),
            (ProviderKind::MistralVibe, _) => match tint_hex.as_deref() {
                Some(hex) => {
                    let tinted = String::from_utf8_lossy(MISTRAL_SVG)
                        .replace("fill=\"black\"", &format!("fill=\"{hex}\""));
                    render_svg_bytes(tinted.as_bytes())
                }
                None => {
                    if theme == ThemeMode::Dark {
                        let tinted = String::from_utf8_lossy(MISTRAL_SVG)
                            .replace("fill=\"black\"", "fill=\"#FFFFFF\"");
                        render_svg_bytes(tinted.as_bytes())
                    } else {
                        render_svg_bytes(MISTRAL_SVG)
                    }
                }
            },
            (ProviderKind::VercelAiGateway, ThemeMode::Dark) => render_svg_bytes(VERCEL_LIGHT_SVG),
            (ProviderKind::VercelAiGateway, ThemeMode::Light) => render_svg_bytes(VERCEL_DARK_SVG),
            (ProviderKind::Custom, _) => None,
        };

        let entry = match rendered {
            Some(img) => IconEntry::Ready(Arc::new(img)),
            None => IconEntry::Failed,
        };
        let out = entry.as_image_source();
        self.cache.insert(key, entry);
        out
    }

    pub fn needs_custom_load(&self, path: &str) -> bool {
        !self.cache.contains_key(&format!("custom:{path}"))
    }

    pub fn mark_custom_pending(&mut self, path: &str) {
        self.cache
            .entry(format!("custom:{path}"))
            .or_insert(IconEntry::Pending);
    }

    pub fn insert_custom(&mut self, path: &str, image: Option<RenderImage>) {
        let entry = match image {
            Some(img) => IconEntry::Ready(Arc::new(img)),
            None => IconEntry::Failed,
        };
        self.cache.insert(format!("custom:{path}"), entry);
    }

    pub fn clear_failed_custom(&mut self) {
        self.cache
            .retain(|k, v| !k.starts_with("custom:") || !matches!(v, IconEntry::Failed));
    }

    pub fn clear_failed_custom_for(&mut self, path: &str) {
        let key = format!("custom:{path}");
        if matches!(self.cache.get(&key), Some(IconEntry::Failed)) {
            self.cache.remove(&key);
        }
    }
}

pub fn load_custom_icon(path: &Path) -> Option<RenderImage> {
    let bytes = match read_regular_file_bounded(path, MAX_CUSTOM_ICON_BYTES, true) {
        Ok(b) => b,
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "Failed to read custom icon");
            return None;
        }
    };
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));

    if is_svg {
        render_svg_bytes(&bytes)
    } else {
        render_raster_bytes(&bytes)
    }
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgba: Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn render_svg_bytes(bytes: &[u8]) -> Option<RenderImage> {
    let opt = usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(bytes, &opt).ok()?;
    let mut pixmap = Pixmap::new(ICON_RASTER_PX, ICON_RASTER_PX)?;

    let size = tree.size();
    let w = size.width();
    let h = size.height();
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = (ICON_RASTER_PX as f32 / w).min(ICON_RASTER_PX as f32 / h);
    let tx = (ICON_RASTER_PX as f32 - w * scale) * 0.5;
    let ty = (ICON_RASTER_PX as f32 - h * scale) * 0.5;
    let transform = Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut data = pixmap.take();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            px[0] = ((px[0] as f32 / af).round().min(255.0)) as u8;
            px[1] = ((px[1] as f32 / af).round().min(255.0)) as u8;
            px[2] = ((px[2] as f32 / af).round().min(255.0)) as u8;
        }
        px.swap(0, 2);
    }

    let img = RgbaImage::from_raw(ICON_RASTER_PX, ICON_RASTER_PX, data)?;
    Some(RenderImage::new(SmallVec::from_elem(Frame::new(img), 1)))
}

fn render_raster_bytes(bytes: &[u8]) -> Option<RenderImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_RASTER_DIMENSION);
    limits.max_image_height = Some(MAX_RASTER_DIMENSION);
    limits.max_alloc = Some(MAX_RASTER_ALLOC_BYTES);

    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let mut rgba = if decoded.width() > ICON_RASTER_PX || decoded.height() > ICON_RASTER_PX {
        decoded
            .thumbnail(ICON_RASTER_PX, ICON_RASTER_PX)
            .into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    for px in rgba.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(RenderImage::new(SmallVec::from_elem(Frame::new(rgba), 1)))
}
