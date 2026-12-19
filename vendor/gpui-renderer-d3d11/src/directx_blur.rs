//! Bounded image effects on the atlas's D3D11 device. No GPU readback.
use anyhow::{Context, Result, ensure};
use gpui::{
    BlurredImage, Bounds, DevicePixels, ImageEffect, ImageEffectStats, ImageId, MaskedImage,
};
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*};

use crate::directx_renderer::shader_resources::{ShaderModule, ShaderStage, shader_bytes};

const KERNEL_SIZE: usize = 257;

#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    size: [f32; 2],
    padded_size: [f32; 2],
    crop: [f32; 2],
    direction: [f32; 2],
    padding: f32,
    scale: f32,
    saturation: f32,
    taps: u32,
    background: [f32; 4],
    kernel: [[f32; 4]; KERNEL_SIZE],
}

struct Kernel {
    sigma: f32,
    radius: usize,
    taps: u32,
    weights: [[f32; 4]; KERNEL_SIZE],
}
impl Kernel {
    fn new(sigma: f32) -> Self {
        let weights = reference_kernel(sigma);
        let radius = weights.len() / 2;
        let mut kernel = [[0.; 4]; KERNEL_SIZE];
        kernel[0][1] = weights[radius];
        let mut taps = 1;
        for i in (1..=radius).step_by(2) {
            let a = weights[radius + i];
            let b = if i < radius {
                weights[radius + i + 1]
            } else {
                0.
            };
            if a + b == 0. {
                continue;
            }
            kernel[taps] = [i as f32 + b / (a + b), a + b, 0., 0.];
            taps += 1;
        }
        Self {
            sigma,
            radius,
            taps: taps as u32,
            weights: kernel,
        }
    }
}
impl Params {
    fn base(size: gpui::Size<DevicePixels>, source: gpui::Size<DevicePixels>) -> Self {
        let size = [size.width.0 as f32, size.height.0 as f32];
        let fit = (size[0] / source.width.0 as f32).max(size[1] / source.height.0 as f32);
        Self {
            size,
            padded_size: size,
            crop: [
                size[0] / (source.width.0 as f32 * fit),
                size[1] / (source.height.0 as f32 * fit),
            ],
            direction: [0.; 2],
            padding: 0.,
            scale: 1.,
            saturation: 1.,
            taps: 0,
            background: [0.; 4],
            kernel: [[0.; 4]; KERNEL_SIZE],
        }
    }
    fn blur(effect: &BlurredImage, kernel: &Kernel) -> Self {
        let mut params = Self::base(effect.size, effect.source.size(0));
        params.padded_size = params.size.map(|v| v + 2. * kernel.radius as f32);
        params.padding = kernel.radius as f32;
        params.scale = effect.source_scale;
        params.saturation = effect.saturation;
        params.taps = kernel.taps;
        params.kernel = kernel.weights;
        params.background = [
            effect.background[0],
            effect.background[1],
            effect.background[2],
            1.,
        ];
        params
    }
    fn mask(effect: &MaskedImage) -> Self {
        let mut params = Self::base(effect.size, effect.source.size(0));
        params.taps = effect.stops.len() as u32;
        for (target, stop) in params.kernel.iter_mut().zip(&effect.stops) {
            target[..2].copy_from_slice(stop);
        }
        params
    }
}

fn reference_kernel(sigma: f32) -> Vec<f32> {
    if sigma == 0. {
        return vec![1.];
    }
    if sigma < 2. {
        let radius = (sigma * 3.).ceil() as i32;
        let mut weights: Vec<f32> = (-radius..=radius)
            .map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp())
            .collect();
        let sum: f32 = weights.iter().sum();
        for weight in &mut weights {
            *weight /= sum;
        }
        return weights;
    }
    let mut low = ((12. * sigma * sigma / 5.).sqrt() + 1.).floor() as usize;
    if low.is_multiple_of(2) {
        low -= 1;
    }
    let lo = low as f32;
    let count =
        ((12. * sigma * sigma - 5. * lo * lo - 20. * lo - 15.) / (-4. * lo - 4.)).round() as usize;
    let mut weights = vec![1.];
    for pass in 0..5 {
        let width = if pass < count { low } else { low + 2 };
        let mut convolved = vec![0.; weights.len() + width - 1];
        for (offset, value) in weights.iter().enumerate() {
            for target in &mut convolved[offset..offset + width] {
                *target += value / width as f32;
            }
        }
        weights = convolved;
    }
    weights
}

struct Texture {
    size: [u32; 2],
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    target: Option<ID3D11RenderTargetView>,
}

impl Texture {
    fn new(device: &ID3D11Device, width: u32, height: u32, pixels: Option<&[u8]>) -> Result<Self> {
        if let Some(bytes) = pixels {
            ensure!(
                bytes.len() == width as usize * height as usize * 4,
                "Invalid BGRA source length"
            );
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
            ..Default::default()
        };
        let initial = pixels.map(|bytes| D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        });
        unsafe {
            let mut texture = None;
            device.CreateTexture2D(
                &desc,
                initial.as_ref().map(|d| d as *const _),
                Some(&mut texture),
            )?;
            let texture = texture.context("Create image-effect texture")?;
            let mut view = None;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            let mut target = None;
            device.CreateRenderTargetView(&texture, None, Some(&mut target))?;
            Ok(Self {
                size: [width, height],
                texture,
                view: view.context("Create image-effect SRV")?,
                target,
            })
        }
    }
}

struct Scratch {
    a: Texture,
    b: Texture,
    output: Texture,
}

fn working_texture(
    previous: Option<Texture>,
    device: &ID3D11Device,
    size: [f32; 2],
    stats: &mut ImageEffectStats,
) -> Result<Texture> {
    let size = size.map(|v| v as u32);
    if let Some(texture) = previous
        && texture.size == size
    {
        return Ok(texture);
    }
    stats.working_allocations += 1;
    Texture::new(device, size[0], size[1], None)
}

pub(crate) struct ImageEffectRenderer {
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    crop: ID3D11PixelShader,
    blur: ID3D11PixelShader,
    finish: ID3D11PixelShader,
    mask: ID3D11PixelShader,
    source: Option<(ImageId, Texture)>,
    scratch: Option<Scratch>,
    mask_output: Option<Texture>,
    kernel: Option<Kernel>,
    params: ID3D11Buffer,
    sampler: Option<ID3D11SamplerState>,
}

impl ImageEffectRenderer {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let mut context = None;
            device.CreateDeferredContext(0, Some(&mut context))?;
            let mut vertex = None;
            let bytes = shader_bytes(ShaderModule::ImageCrop, ShaderStage::Vertex)?;
            device.CreateVertexShader(bytes, None, Some(&mut vertex))?;
            let pixel = |module| -> Result<ID3D11PixelShader> {
                let bytes = shader_bytes(module, ShaderStage::Fragment)?;
                let mut shader = None;
                device.CreatePixelShader(bytes, None, Some(&mut shader))?;
                shader.context("Create image-effect pixel shader")
            };
            let mut params = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Params>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut params),
            )?;
            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: D3D11_FLOAT32_MAX,
                    ComparisonFunc: D3D11_COMPARISON_ALWAYS,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            Ok(Self {
                context: context.context("Create effect command context")?,
                vertex: vertex.context("Create effect vertex shader")?,
                crop: pixel(ShaderModule::ImageCrop)?,
                blur: pixel(ShaderModule::ImageBlur)?,
                finish: pixel(ShaderModule::ImageFinish)?,
                mask: pixel(ShaderModule::ImageMask)?,
                source: None,
                scratch: None,
                mask_output: None,
                kernel: None,
                params: params.context("Create effect constants")?,
                sampler,
            })
        }
    }

    fn pass(
        &self,
        input: &Texture,
        output: &Texture,
        shader: &ID3D11PixelShader,
        params: &Params,
        size: [f32; 2],
    ) {
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context
                .OMSetRenderTargets(Some(std::slice::from_ref(&output.target)), None);
            self.context.UpdateSubresource(
                &self.params,
                0,
                None,
                (params as *const Params).cast(),
                0,
                0,
            );
            self.context
                .PSSetConstantBuffers(2, Some(&[Some(self.params.clone())]));
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size[0],
                Height: size[1],
                MaxDepth: 1.,
                ..Default::default()
            }]));
            self.context.PSSetShader(shader, None);
            self.context
                .PSSetShaderResources(0, Some(&[Some(input.view.clone())]));
            self.context.Draw(3, 0);
        }
    }

    pub fn working_bytes(&self) -> u64 {
        let bytes = |t: &Texture| u64::from(t.size[0]) * u64::from(t.size[1]) * 4;
        self.source.as_ref().map_or(0, |(_, t)| bytes(t))
            + self
                .scratch
                .as_ref()
                .map_or(0, |s| bytes(&s.a) + bytes(&s.b) + bytes(&s.output))
            + self.mask_output.as_ref().map_or(0, bytes)
    }

    pub fn clear_working(&mut self) {
        self.source = None;
        self.scratch = None;
        self.mask_output = None;
        self.kernel = None;
        unsafe {
            self.context.ClearState();
        }
    }

    pub fn render_into(
        &mut self,
        device: &ID3D11Device,
        immediate: &ID3D11DeviceContext,
        effect: &ImageEffect,
        destination: &ID3D11Texture2D,
        bounds: Bounds<DevicePixels>,
        stats: &mut ImageEffectStats,
    ) -> Result<()> {
        effect.validate()?;
        let pixels = effect.source();
        let source = match self.source.take() {
            Some((id, texture)) if id == pixels.id => texture,
            _ => {
                stats.source_uploads += 1;
                let size = pixels.size(0);
                Texture::new(
                    device,
                    size.width.0 as u32,
                    size.height.0 as u32,
                    Some(pixels.as_bytes(0).context("Effect needs decoded pixels")?),
                )?
            }
        };
        unsafe {
            self.context.ClearState();
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vertex, None);
            self.context
                .PSSetSamplers(0, Some(std::slice::from_ref(&self.sampler)));
        }
        let mut scratch = None;
        let mut mask_output = None;
        let output = match effect {
            ImageEffect::Blur(blur) => {
                if self.kernel.as_ref().is_none_or(|k| k.sigma != blur.sigma) {
                    self.kernel = Some(Kernel::new(blur.sigma));
                    stats.kernel_builds += 1;
                }
                let mut params = Params::blur(blur, self.kernel.as_ref().unwrap());
                let (a, b, output) = self.scratch.take().map_or((None, None, None), |s| {
                    (Some(s.a), Some(s.b), Some(s.output))
                });
                let work = Scratch {
                    a: working_texture(a, device, params.padded_size, stats)?,
                    b: working_texture(b, device, params.padded_size, stats)?,
                    output: working_texture(output, device, params.size, stats)?,
                };
                self.pass(&source, &work.a, &self.crop, &params, params.padded_size);
                params.direction = [1. / params.padded_size[0], 0.];
                self.pass(&work.a, &work.b, &self.blur, &params, params.padded_size);
                params.direction = [0., 1. / params.padded_size[1]];
                self.pass(&work.b, &work.a, &self.blur, &params, params.padded_size);
                self.pass(&work.a, &work.output, &self.finish, &params, params.size);
                scratch = Some(work);
                &scratch.as_ref().unwrap().output
            }
            ImageEffect::Mask(mask) => {
                let params = Params::mask(mask);
                let output = working_texture(self.mask_output.take(), device, params.size, stats)?;
                self.pass(&source, &output, &self.mask, &params, params.size);
                mask_output = Some(output);
                mask_output.as_ref().unwrap()
            }
        };
        unsafe {
            self.context.PSSetShaderResources(0, Some(&[None]));
            self.context.OMSetRenderTargets(None, None);
            self.context.CopySubresourceRegion(
                destination,
                0,
                bounds.left().0 as u32,
                bounds.top().0 as u32,
                0,
                &output.texture,
                0,
                None,
            );
            let mut commands = None;
            self.context.FinishCommandList(false, Some(&mut commands))?;
            immediate.ExecuteCommandList(
                commands.as_ref().context("Finish image-effect commands")?,
                true,
            );
        }
        self.source = Some((pixels.id, source));
        if let Some(work) = scratch {
            self.scratch = Some(work);
        }
        if let Some(output) = mask_output {
            self.mask_output = Some(output);
        }
        Ok(())
    }
}
