//! One OpenMoji grapheme at a time. Keep the original text for accessibility,
//! editing, copying, search, and fallback on unsupported combinations.
use rble_core::render::TexturePool;
use read_fonts::{
    TableProvider,
    tables::gsub::{LigatureSubst, LigatureSubstFormat1, SubstitutionSubtables},
    types::GlyphId16,
};
use std::sync::Arc;
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source},
};
use unicode_segmentation::UnicodeSegmentation;

pub const FONT: &[u8] = include_bytes!("../../assets/openmoji/OpenMoji.ttf");
pub const LICENSE: &str = include_str!("../../assets/openmoji/LICENSE.txt");
pub const CREDIT: &str = "OpenMoji · CC BY-SA 4.0 · openmoji.org";
const MAX_SIDE: usize = 128;
type Bitmap = Arc<[u8]>;

pub struct Renderer {
    font: FontRef<'static>,
    ligatures: LigatureSubstFormat1<'static>,
    scale: ScaleContext,
    images: TexturePool<(&'static str, usize), Bitmap>,
}

// OpenMoji 17 has one type-4 GSUB lookup. Read its borrowed table once.
// A general text shaper can discard VS16 before matching a ZWJ sequence.
fn ligatures() -> Option<LigatureSubstFormat1<'static>> {
    let font = read_fonts::FontRef::new(FONT).ok()?;
    let lookup = font
        .gsub()
        .ok()?
        .lookup_list()
        .ok()?
        .lookups()
        .get(0)
        .ok()?;
    let SubstitutionSubtables::Ligature(tables) = lookup.subtables().ok()? else {
        return None;
    };
    let LigatureSubst::Format1(table) = tables.get(0).ok()? else {
        return None;
    };
    Some(table)
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            font: FontRef::from_index(FONT, 0).expect("bundled OpenMoji font"),
            ligatures: ligatures().expect("bundled OpenMoji ligatures"),
            scale: ScaleContext::new(),
            images: TexturePool::new(2 * 1024 * 1024),
        }
    }
}
impl Renderer {
    pub fn clear(&mut self) {
        self.images.clear();
    }

    fn glyph(&self, text: &str) -> Option<u16> {
        let cmap = self.font.charmap();
        let mut chars = text.chars();
        let first = cmap.map(chars.next()?);
        if first == 0 {
            return None;
        }
        if matches!(chars.as_str(), "" | "\u{fe0f}") {
            return Some(first);
        }
        let index = self.ligatures.coverage().ok()?.get(GlyphId16::new(first))?;
        let set = self.ligatures.ligature_sets().get(index as usize).ok()?;
        let rest = chars.map(|c| cmap.map(c)).collect::<Vec<_>>();
        for item in set.ligatures().iter().flatten() {
            if item
                .component_glyph_ids()
                .iter()
                .map(|v| v.get().to_u16())
                .eq(rest.iter().copied())
            {
                return Some(item.ligature_glyph().to_u16());
            }
        }
        None
    }

    pub fn render(&mut self, input: &str, side: usize) -> Option<Bitmap> {
        if !(8..=MAX_SIDE).contains(&side) || input.len() > 64 || input.contains('\u{fe0e}') {
            return None;
        }
        let text = emojis::get(input)?.as_str();
        if let Some(image) = self.images.get(&(text, side)) {
            return Some(image.clone());
        }
        let id = self.glyph(text)?;
        // Fit the painted bounds including stroke. Flags have a different aspect ratio.
        let draw = |ctx: &mut ScaleContext, size: f32| {
            let mut scaler = ctx.builder(self.font).size(size).build();
            Render::new(&[Source::ColorOutline(0)]).render(&mut scaler, id)
        };
        let mut image = draw(&mut self.scale, side as f32)?;
        let extent = image.placement.width.max(image.placement.height) as usize;
        if extent < side * 9 / 10 || extent > side {
            image = draw(
                &mut self.scale,
                (side * (side - 2)) as f32 / extent.max(1) as f32,
            )?;
        }
        let (w, h) = (
            image.placement.width as usize,
            image.placement.height as usize,
        );
        if w == 0 || h == 0 || w > side || h > side || image.data.len() != w * h * 4 {
            return None;
        }
        let mut pixels = vec![0; side * side * 4];
        for (y, row) in image.data.chunks_exact(w * 4).enumerate() {
            let offset = ((y + (side - h) / 2) * side + (side - w) / 2) * 4;
            pixels[offset..offset + w * 4].copy_from_slice(row);
        }
        let data: Bitmap = pixels.into();
        self.images.put((text, side), data.len(), data.clone());
        Some(data)
    }
}

/// Group adjacent ordinary text so Chinese shaping and line breaking stay native.
pub fn runs(text: &str) -> Vec<(&str, bool)> {
    let mut start = 0;
    let mut result = Vec::new();
    for (i, cluster) in text.grapheme_indices(true) {
        if emojis::get(cluster).is_some() && !cluster.contains('\u{fe0e}') {
            if start < i {
                result.push((&text[start..i], false));
            }
            result.push((cluster, true));
            start = i + cluster.len();
        }
    }
    if start < text.len() {
        result.push((&text[start..], false))
    }
    result
}

/// An avatar initial may be a whole flag, family or profession.
pub fn initial(name: &str) -> &str {
    name.graphemes(true).next().unwrap_or("·")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn license_and_integrity() {
        assert_eq!(
            format!("{:x}", Sha256::digest(FONT)),
            "8376fee074649ece235faba0d157d851f3d93632f0540ad1165feba1aba9ba37"
        );
        assert!(LICENSE.contains("Attribution-ShareAlike 4.0 International"));
    }
    #[test]
    #[ignore = "rasterizes the full Unicode emoji catalog"]
    fn catalog_coverage() {
        let mut font = Renderer::default();
        let mut missing = Vec::new();
        let mut total = 0;
        for base in emojis::iter() {
            let variants = base
                .skin_tones()
                .into_iter()
                .flatten()
                .filter(|e| e.as_str() != base.as_str());
            for emoji in std::iter::once(base).chain(variants) {
                if emoji.unicode_version().major() > 17 {
                    continue;
                }
                total += 1;
                if [20, 48, 64, 96]
                    .into_iter()
                    .any(|side| font.render(emoji.as_str(), side).is_none())
                {
                    missing.push(emoji.as_str());
                }
            }
        }
        println!(
            "OpenMoji: {} of {total} Unicode emoji rendered",
            total - missing.len()
        );
        assert_eq!(total, 3944);
        assert!(
            missing.is_empty(),
            "Missing glyphs: {:?}",
            &missing[..missing.len().min(30)]
        );
    }
    #[test]
    fn flags_zwj_and_variants_are_color_glyphs() {
        assert_eq!(initial("👩🏽‍💻队友"), "👩🏽‍💻");
        assert_eq!(initial("🇨🇳队友"), "🇨🇳");
        let mut font = Renderer::default();
        for cluster in [
            "🐣",
            "🥰",
            "🎧",
            "🇨🇳",
            "🇺🇸",
            "👩‍💻",
            "👨‍👩‍👧‍👦",
            "👋🏽",
            "❤️",
            "1️⃣",
            "❤️‍🔥",
            "🙂‍↔️",
            "🧔🏻‍♂️",
        ] {
            for px in [20, 48, 96] {
                let pixels = font
                    .render(cluster, px)
                    .unwrap_or_else(|| panic!("missing {cluster} at {px}"));
                assert_eq!(pixels.len(), px * px * 4);
                assert!(
                    pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] > 100 && (p[0] != p[1] || p[1] != p[2])),
                    "{cluster}"
                );
            }
        }
        for ordinary in ["Rble", "中文", "2", "🚀🤗", "A", "♥︎"] {
            assert!(font.render(ordinary, 48).is_none(), "{ordinary}");
        }
        assert_eq!(
            runs("你好🇨🇳 Rble 2👩‍💻🍃"),
            vec![
                ("你好", false),
                ("🇨🇳", true),
                (" Rble 2", false),
                ("👩‍💻", true),
                ("🍃", true)
            ]
        );
        font.clear();
        assert!(font.images.used() == 0);
    }
}
