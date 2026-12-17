use anyhow::{Context, Result};
use image::{imageops::FilterType, DynamicImage, GenericImageView, RgbaImage};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

const MAX_MEM_COVERS: usize = 24;

#[derive(Clone)]
pub struct CoverArtRenderer {
    covers_dir: PathBuf,
    http: reqwest::Client,
    mem_cache: Arc<RwLock<HashMap<String, DynamicImage>>>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RenderedArt {
    pub ansi: String,
    pub png_path: Option<String>,
}

impl CoverArtRenderer {
    pub fn new(covers_dir: PathBuf, http: reqwest::Client) -> Self {
        Self {
            covers_dir,
            http,
            mem_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn cached_png_path(&self, cover_url: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(cover_url.as_bytes());
        let digest = hasher.finalize();
        let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
        self.covers_dir.join(format!("{hex}.png"))
    }

    /// Downloads (if not cached on disk) and decodes the cover image, saving a local `.png`
    /// for optional `Snacks.image` usage as well.
    pub async fn fetch_or_load(&self, cover_url: &str) -> Result<(DynamicImage, PathBuf)> {
        let png_path = self.cached_png_path(cover_url);

        if let Some(img) = self.mem_cache.read().await.get(cover_url).cloned() {
            return Ok((img, png_path));
        }

        let img = if png_path.exists() {
            let path_clone = png_path.clone();
            tokio::task::spawn_blocking(move || image::open(&path_clone))
                .await
                .context("Image open task panicked")?
                .with_context(|| format!("Failed to read cached cover {:?}", png_path))?
        } else {
            let bytes = self
                .http
                .get(cover_url)
                .send()
                .await
                .with_context(|| format!("Failed to fetch cover art {cover_url}"))?
                .error_for_status()?
                .bytes()
                .await?;

            let path_clone = png_path.clone();
            tokio::task::spawn_blocking(move || -> Result<DynamicImage> {
                let decoded = image::load_from_memory(&bytes)
                    .context("Failed to decode album cover bytes")?;
                if let Some(parent) = path_clone.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = decoded.save(&path_clone);
                Ok(decoded)
            })
            .await
            .context("Image decode task panicked")??
        };

        let mut cache = self.mem_cache.write().await;
        if cache.len() >= MAX_MEM_COVERS {
            cache.clear();
        }
        cache.insert(cover_url.to_string(), img.clone());
        Ok((img, png_path))
    }

    pub async fn render(&self, cover_url: Option<&str>, cols: u32, rows: u32) -> RenderedArt {
        let cols = cols.clamp(8, 80);
        let rows = rows.clamp(4, 40);

        if let Some(url) = cover_url.filter(|u| !u.is_empty() && !u.starts_with("mock://")) {
            match self.fetch_or_load(url).await {
                Ok((img, png_path)) => {
                    let ansi = render_image_to_ansi_halfblocks(&img, cols, rows);
                    return RenderedArt {
                        ansi,
                        png_path: png_path.to_str().map(ToOwned::to_owned),
                    };
                }
                Err(err) => {
                    log::warn!("Cover art fallback triggered ({err})");
                }
            }
        }

        let vinyl = generate_placeholder_vinyl(64);
        let png_path = ensure_placeholder_png(&self.covers_dir, &vinyl);
        RenderedArt {
            ansi: render_image_to_ansi_halfblocks(&vinyl, cols, rows),
            png_path,
        }
    }
}

/// Converts any `DynamicImage` into 24-bit TrueColor ANSI Unicode upper-half-blocks (`▀`),
/// doubling vertical pixel resolution (`cols` x `rows * 2` effective pixels).
pub fn render_image_to_ansi_halfblocks(img: &DynamicImage, cols: u32, rows: u32) -> String {
    let pixel_h = rows.saturating_mul(2).max(2);
    let pixel_w = cols.max(2);
    let resized = img.resize_exact(pixel_w, pixel_h, FilterType::Lanczos3);

    let mut out = String::with_capacity((pixel_w * rows * 38) as usize);
    for row in 0..rows {
        let y_top = row * 2;
        let y_bot = y_top + 1;
        for x in 0..pixel_w {
            let top = resized.get_pixel(x, y_top).0;
            let bot = resized.get_pixel(x, y_bot).0;
            let _ = write!(
                out,
                "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m▀",
                top[0], top[1], top[2], bot[0], bot[1], bot[2]
            );
        }
        out.push_str("\x1b[0m");
        if row + 1 < rows {
            out.push_str("\r\n");
        }
    }
    out
}

/// Generates a sleek Spotify-themed emerald vinyl disc image in memory for idle/local/mock states.
pub fn generate_placeholder_vinyl(size: u32) -> DynamicImage {
    let mut img = RgbaImage::new(size, size);
    let center = (size as f32 - 1.0) / 2.0;
    let max_r = center * 0.92;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();

            let px = if dist > max_r || dist < max_r * 0.12 {
                [24, 24, 37, 255] // Dark mantle background & center spindle hole
            } else if dist < max_r * 0.36 {
                // Spotify Emerald label (#1DB954)
                [29, 185, 84, 255]
            } else {
                // Subtle vinyl grooves + sheen highlight
                let groove = ((dist * 1.6).sin() * 10.0) as i32;
                let angle_sheen = (((dx + dy).abs() / max_r) * 18.0) as i32;
                let base = (34 + groove + angle_sheen).clamp(20, 68) as u8;
                [base, base, (base + 8).min(80), 255]
            };

            img.put_pixel(x, y, image::Rgba(px));
        }
    }
    DynamicImage::ImageRgba8(img)
}

fn ensure_placeholder_png(covers_dir: &Path, img: &DynamicImage) -> Option<String> {
    let path = covers_dir.join("placeholder_vinyl.png");
    if !path.exists() {
        let _ = std::fs::create_dir_all(covers_dir);
        let _ = img.save(&path);
    }
    path.to_str().map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_ansi_halfblocks_dimensions_and_truecolor_codes() {
        let img = generate_placeholder_vinyl(32);
        let ansi = render_image_to_ansi_halfblocks(&img, 12, 6);
        let lines: Vec<&str> = ansi.split("\r\n").collect();
        assert_eq!(lines.len(), 6);
        assert!(ansi.contains("\x1b[38;2;"));
        assert!(ansi.contains("\x1b[48;2;"));
        assert!(ansi.contains('▀'));
        assert!(ansi.ends_with("\x1b[0m"));
    }
}
