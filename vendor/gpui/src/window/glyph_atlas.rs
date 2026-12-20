//! Track the window's glyph allocations independently of the lookup cache.
//! A packed texture is charged once, even when it also contains SVG masks.
use super::*;

const MAX_GLYPH_BYTES: usize = 32 * 1024 * 1024;
const MAX_GLYPH_TILES: usize = 65_536;

#[derive(Default)]
pub(super) struct GlyphAtlasCache {
    tiles: FxHashMap<AtlasKey, (AtlasTextureId, u32)>,
    pages: FxHashMap<AtlasTextureId, usize>,
    bytes: usize,
    retry_in: u8,
}

impl GlyphAtlasCache {
    pub(super) fn record(&mut self, key: AtlasKey, tile: AtlasTile, atlas: &dyn PlatformAtlas) {
        let id = tile.texture_id;
        self.tiles.insert(key, (id, tile.tile_id.0));
        self.pages.entry(id).or_insert_with(|| {
            let bytes = atlas.texture_bytes(id);
            self.bytes += bytes;
            bytes
        });
    }

    fn recount(&mut self) {
        let retained: FxHashSet<_> = self.tiles.values().map(|&(id, _)| id).collect();
        self.pages.retain(|id, _| retained.contains(id));
        self.bytes = self.pages.values().sum();
    }

    pub(super) fn retain_scale(&mut self, scale: f32) {
        self.tiles.retain(|key, _| {
            matches!(key,
            AtlasKey::Glyph(p) | AtlasKey::GlyphShadow(p, _) if p.scale_factor == scale)
        });
        self.recount();
    }

    pub(super) fn finish_frame(&mut self, atlas: &dyn PlatformAtlas, scene: &Scene) -> bool {
        if self.bytes <= MAX_GLYPH_BYTES && self.tiles.len() <= MAX_GLYPH_TILES {
            return false;
        }
        // A live scene may itself exceed the budget. Avoid rescanning it at frame rate.
        if self.retry_in > 0 {
            self.retry_in -= 1;
            return false;
        }
        // Scene::replay has already inserted cached paint, including deferred draws.
        let mut live = FxHashSet::default();
        let mut pin = |tile: AtlasTile| {
            live.insert((tile.texture_id, tile.tile_id.0));
        };
        for sprite in &scene.monochrome_sprites {
            pin(sprite.tile);
        }
        for sprite in &scene.subpixel_sprites {
            pin(sprite.tile);
        }
        for sprite in &scene.polychrome_sprites {
            pin(sprite.tile);
        }

        let before = self.tiles.len();
        // Restrict removal to keys tracked by this window. Atlas invalidation
        // or another owner may have left unrelated allocations in the backend.
        atlas.remove_where(&mut |key| self.tiles.get(key).is_some_and(|tile| !live.contains(tile)));
        self.tiles.retain(|_, tile| live.contains(tile));
        if before != self.tiles.len() {
            self.recount();
        }
        if self.bytes > MAX_GLYPH_BYTES || self.tiles.len() > MAX_GLYPH_TILES {
            self.retry_in = 30;
        }
        before != self.tiles.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Bounds, ContentMask, DevicePixels, FontId, GlyphId, HeadlessAtlas, MonochromeSprite,
        RenderGlyphParams, ScaledPixels, SpriteAnimationId, px, size,
    };

    #[test]
    fn pressure_retains_replayed_glyph_and_evicts_unreferenced_shadow() {
        let atlas = HeadlessAtlas::default();
        let mut cache = GlyphAtlasCache::default();
        let params = RenderGlyphParams {
            font_id: FontId(1),
            glyph_id: GlyphId(42),
            font_size: px(14.),
            subpixel_variant: Default::default(),
            scale_factor: 1.,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        };
        let glyph = AtlasKey::Glyph(params.clone());
        let shadow = AtlasKey::GlyphShadow(params, 6);
        let mut allocate = |key: AtlasKey| {
            let tile = atlas
                .get_or_insert_with(key.clone(), &mut || {
                    Ok(Some((
                        size(DevicePixels(4096), DevicePixels(4097)),
                        std::borrow::Cow::Borrowed(&[]),
                    )))
                })
                .unwrap()
                .unwrap();
            cache.record(key, tile, &atlas);
            tile
        };
        let tile = allocate(glyph.clone());
        allocate(shadow.clone());
        let bounds = Bounds {
            origin: Default::default(),
            size: size(ScaledPixels(10.), ScaledPixels(10.)),
        };
        let mut previous = Scene::default();
        previous.insert_primitive(MonochromeSprite {
            order: 0,
            tile,
            animation: SpriteAnimationId::NONE,
            bounds,
            content_mask: ContentMask { bounds },
            color: Default::default(),
            transformation: Default::default(),
        });
        let mut scene = Scene::default();
        scene.replay(0..previous.len(), &previous);
        scene.finish();
        assert!(cache.finish_frame(&atlas, &scene));
        assert!(atlas.contains(&glyph));
        assert!(!atlas.contains(&shadow));
        assert!(atlas.take_glyphs_invalidated());
        assert_eq!(cache.bytes, 4096 * 4097);
        assert!(!cache.finish_frame(&atlas, &scene));
        cache.retain_scale(2.);
        assert_eq!(cache.bytes, 0);
    }
}
