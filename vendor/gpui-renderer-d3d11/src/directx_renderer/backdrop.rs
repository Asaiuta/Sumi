//! Snapshot only the popup and the blur kernel's margin. The copy and
//! downsampling stay on the GPU and the allocation is reused between frames.
use super::*;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_RESOURCE_MISC_GENERATE_MIPS,
};

pub(super) struct Snapshot {
    size: (u32, u32),
    texture: ID3D11Texture2D,
    view: Option<ID3D11ShaderResourceView>,
}

impl D3D11Renderer {
    pub(super) fn draw_backdrop(&mut self, quad: &Quad, index: usize) -> Result<()> {
        let devices = self.devices.as_ref().context("devices missing")?;
        let resources = self.resources.as_mut().context("resources missing")?;
        let source = resources
            .render_target
            .as_ref()
            .context("render target missing")?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut desc) };
        let margin = (3. * quad.background.backdrop_sigma()).ceil();
        let area = D3D11_BOX {
            left: (quad.bounds.left().0 - margin).floor().max(0.) as u32,
            top: (quad.bounds.top().0 - margin).floor().max(0.) as u32,
            right: ((quad.bounds.right().0 + margin).ceil() as u32).min(desc.Width),
            bottom: ((quad.bounds.bottom().0 + margin).ceil() as u32).min(desc.Height),
            front: 0,
            back: 1,
        };
        if area.right <= area.left || area.bottom <= area.top {
            return Ok(());
        }
        let size = (area.right - area.left, area.bottom - area.top);
        if resources
            .backdrop
            .as_ref()
            .is_none_or(|copy| copy.size != size)
        {
            desc.Width = size.0;
            desc.Height = size.1;
            desc.MipLevels = 0;
            desc.BindFlags = (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32;
            desc.MiscFlags = D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32;
            let mut texture = None;
            let mut view = None;
            unsafe {
                devices
                    .device
                    .CreateTexture2D(&desc, None, Some(&mut texture))?
            };
            let texture = texture.context("create backdrop texture")?;
            unsafe {
                devices
                    .device
                    .CreateShaderResourceView(&texture, None, Some(&mut view))?
            };
            resources.backdrop = Some(Snapshot {
                size,
                texture,
                view,
            });
        }
        let copy = resources.backdrop.as_ref().context("backdrop missing")?;
        let context = &devices.device_context;
        unsafe {
            context.CopySubresourceRegion(&copy.texture, 0, 0, 0, 0, source, 0, Some(&area));
            context.GenerateMips(copy.view.as_ref().context("backdrop view missing")?);
        }
        self.pipelines.quad_pipeline.draw_range_with_texture(
            context,
            slice::from_ref(&copy.view),
            self.globals
                .batch_params_buffer
                .as_ref()
                .context("batch params buffer missing")?,
            slice::from_ref(&self.globals.sampler),
            index as u32,
            1,
        )
    }
}
