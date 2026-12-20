use super::*;

#[derive(Clone, Copy)]
pub(super) struct GlyphShadow {
    offset: Point<Pixels>,
    sigma: u16,
    color: Hsla,
}

impl Window {
    /// Paint only the shadows of the supplied glyphs. Call before painting
    /// the foreground, so overlapping letters never darken their neighbors.
    pub fn with_glyph_shadow<R>(
        &mut self,
        offset: Point<Pixels>,
        sigma: Pixels,
        color: Hsla,
        paint: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let sigma = (sigma.scale(self.scale_factor()).0 * 2.)
            .round()
            .clamp(1., 256.) as u16;
        let previous = self.glyph_shadow.replace(GlyphShadow {
            offset,
            sigma,
            color,
        });
        let result = paint(self);
        self.glyph_shadow = previous;
        result
    }

    pub(super) fn paint_shadow_glyph(
        &mut self,
        mut params: RenderGlyphParams,
        origin: Point<ScaledPixels>,
        shadow: GlyphShadow,
        alpha: f32,
    ) -> Result<()> {
        // A soft mask needs only one atlas entry per glyph, even while moving.
        params.subpixel_rendering = false;
        params.subpixel_variant = Default::default();
        let raster = self.text_system.raster_bounds(&params)?;
        if raster.is_zero() {
            return Ok(());
        }
        let sigma = f32::from(shadow.sigma) / 2.;
        let pad = (3. * sigma).ceil() as u32;
        let key = AtlasKey::GlyphShadow(params.clone(), shadow.sigma);
        let tile = self.sprite_atlas.get_or_insert_with(key.clone(), &mut || {
            let (size, bytes) = self
                .text_system
                .rasterize_glyph_with_bounds(&params, raster)?;
            let alpha = if params.is_emoji {
                bytes.chunks_exact(4).map(|p| p[3]).collect()
            } else {
                bytes
            };
            let glyph = image::GrayImage::from_raw(size.width.into(), size.height.into(), alpha)
                .context("invalid glyph coverage")?;
            let mut padded =
                image::GrayImage::new(glyph.width() + 2 * pad, glyph.height() + 2 * pad);
            image::imageops::replace(&mut padded, &glyph, pad.into(), pad.into());
            let blurred = image::imageops::fast_blur(&padded, sigma);
            let extent = crate::size(
                DevicePixels(blurred.width() as i32),
                DevicePixels(blurred.height() as i32),
            );
            Ok(Some((extent, Cow::Owned(blurred.into_raw()))))
        })?;
        if let Some(tile) = tile {
            self.glyph_cache.atlas.record(key, tile, self.sprite_atlas.as_ref());
            let offset = shadow.offset.scale(self.scale_factor());
            let bounds = Bounds {
                origin: origin
                    + raster.origin.map(|x| ScaledPixels(x.0 as f32 - pad as f32))
                    + offset,
                size: tile.bounds.size.map(Into::into),
            };
            self.insert_primitive(MonochromeSprite {
                order: 0,
                animation: SpriteAnimationId::NONE,
                bounds,
                content_mask: self.snapped_content_mask(),
                color: shadow.color.opacity(alpha * self.element_opacity()),
                tile,
                transformation: TransformationMatrix::unit(),
            });
        }
        Ok(())
    }
}
