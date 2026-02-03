#![cfg(windows)]

use raw_window_handle::{RawWindowHandle, Win32WindowHandle};
use rustfft::{Fft, FftPlanner, num_complex::Complex};
use std::{num::NonZeroIsize, sync::Arc, time::Instant};
use wgpu::util::DeviceExt;
use winapi::shared::windef::HWND;
use windows::{Win32::Media::Audio::*, Win32::System::Com::*};
use winit::{event::*, event_loop::EventLoop, window::WindowBuilder};

mod wallpaper;
use wallpaper::get_wallpaper_window;

const POINTS: u32 = 10001;
const BAND_COUNT: usize = 32;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    t: f32,
    w: f32,
    h: f32,
    audio: f32,
    bands: [f32; BAND_COUNT],
}

fn main() {
    pollster::block_on(unsafe { run() });
}

unsafe fn hwnd_to_raw(hwnd: HWND) -> RawWindowHandle {
    let handle = Win32WindowHandle::new(NonZeroIsize::new(hwnd as isize).unwrap());
    RawWindowHandle::Win32(handle)
}

/* ===========================
   WASAPI AUDIO
=========================== */

unsafe fn audio_init() -> (*mut WAVEFORMATEX, IAudioCaptureClient) {
    unsafe {
        //CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();

        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();

        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .unwrap();

        let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
        let pwfx = audio_client.GetMixFormat().unwrap();

        audio_client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                0,
                0,
                pwfx,
                None,
            )
            .unwrap();

        let capture: IAudioCaptureClient = audio_client.GetService().unwrap();
        audio_client.Start().unwrap();

        (pwfx, capture)
    }
}

/* ===========================
   FFT BAND ANALYZER
=========================== */

lazy_static::lazy_static! {
    static ref BANDS: Vec<(f32, f32)> = {
        let min_freq: f32 = 20.0;
        let max_freq: f32 = 20000.0;
        let ratio = (max_freq / min_freq).powf(1.0 / BAND_COUNT as f32);

        let mut v = Vec::new();
        let mut f = min_freq;
        for _ in 0..BAND_COUNT {
            let next = f * ratio;
            v.push((f, next));
            f = next;
        }
        v
    };
}

pub struct BandAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    fft_size: usize,
    sample_rate: f32,
    buf: Vec<Complex<f32>>,
    ring: Vec<f32>,
    ring_pos: usize,
}

impl BandAnalyzer {
    pub fn new(fft_size: usize, sample_rate: f32) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(fft_size);

        Self {
            fft,
            fft_size,
            sample_rate,
            buf: vec![Complex::ZERO; fft_size],
            ring: vec![0.0; fft_size],
            ring_pos: 0,
        }
    }

    pub fn push_samples(&mut self, samples: &[f32]) -> Option<[f32; BAND_COUNT]> {
        let mut last_result = None;
        for &s in samples {
            self.ring[self.ring_pos] = s;
            self.ring_pos += 1;

            if self.ring_pos >= self.fft_size {
                last_result = Some(self.compute());
                let half = self.fft_size / 2;
                self.ring.copy_within(half..self.fft_size, 0);
                self.ring_pos = half;
            }
        }
        last_result
    }

    fn compute(&mut self) -> [f32; BAND_COUNT] {
        for i in 0..self.fft_size {
            let w =
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / self.fft_size as f32).cos();
            self.buf[i].re = self.ring[i] * w;
            self.buf[i].im = 0.0;
        }

        self.fft.process(&mut self.buf);

        let bin_res = self.sample_rate / self.fft_size as f32;
        let norm = self.fft_size as f32;
        let mut out = [0.0f32; BAND_COUNT];

        for (i, &(lo, hi)) in BANDS.iter().enumerate() {
            let b0 = (lo / bin_res).ceil() as usize;
            let b1 = (hi / bin_res).floor() as usize;
            let b1 = b1.min(self.fft_size / 2).max(b0);

            let mut peak: f32 = 0.0;
            for b in b0..=b1 {
                peak = peak.max(self.buf[b].norm() / norm);
            }

            let db = 20.0 * peak.max(1e-6).log10();
            let v = (db + 90.0) / 90.0;

            out[i] = v.clamp(0.0, 1.0);
        }

        out
    }
}

unsafe fn get_audio_bands(
    capture: &IAudioCaptureClient,
    pwfx: *mut WAVEFORMATEX,
    analyzer: &mut BandAnalyzer,
) -> Option<[f32; BAND_COUNT]> {
    unsafe {
        let frames = capture.GetNextPacketSize().unwrap();
        if frames == 0 {
            let silence = vec![0.0f32; analyzer.fft_size / 4];
            return analyzer.push_samples(&silence);
        }

        let mut data = std::ptr::null_mut();
        let mut frames_read = 0;
        let mut flags = 0;

        capture
            .GetBuffer(&mut data, &mut frames_read, &mut flags, None, None)
            .unwrap();

        let ch = (*pwfx).nChannels as usize;
        let src = std::slice::from_raw_parts(data as *const f32, frames_read as usize * ch);

        let mut mono = Vec::with_capacity(frames_read as usize);
        for i in 0..frames_read as usize {
            let mut s = 0.0;
            for c in 0..ch {
                s += src[i * ch + c];
            }
            mono.push(s / ch as f32);
        }

        capture.ReleaseBuffer(frames_read).unwrap();
        analyzer.push_samples(&mono)
    }
}

/* ===========================
   MAIN / WGPU
=========================== */

async unsafe fn run() {
    let parent = unsafe { get_wallpaper_window().unwrap() };
    let parent_raw = unsafe { hwnd_to_raw(parent) };

    let event_loop = EventLoop::new().unwrap();
    let window = unsafe {
        WindowBuilder::new()
            .with_fullscreen(Some(winit::window::Fullscreen::Borderless(
                event_loop.primary_monitor(),
            )))
            .with_decorations(false)
            .with_parent_window(Some(parent_raw))
            .build(&event_loop)
            .unwrap()
    };

    let size = window.inner_size();
    let window = Arc::new(window);

    let instance = wgpu::Instance::default();
    let surface = instance.create_surface(&*window).unwrap();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
        })
        .await
        .unwrap();

    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default(), None)
        .await
        .unwrap();

    let caps = surface.get_capabilities(&adapter);
    surface.configure(
        &device,
        &wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: caps.formats[0],
            width: size.width,
            height: size.height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        },
    );

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(std::fs::read_to_string("shader.wgsl").unwrap().into()),
    });

    let param_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&Params {
            t: 0.0,
            w: size.width as f32,
            h: size.height as f32,
            audio: 0.0,
            bands: [0.0; BAND_COUNT],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bind_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: param_buf.as_entire_binding(),
        }],
    });

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[&bind_layout],
        push_constant_ranges: &[],
    });

    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: "vs",
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: "fs",
            targets: &[Some(wgpu::ColorTargetState {
                format: caps.formats[0],
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
    });

    let (pwfx, capture) = unsafe { audio_init() };
    let sample_rate = unsafe { (*pwfx).nSamplesPerSec as f32 };
    let mut analyzer = BandAnalyzer::new(2048, sample_rate);

    let start = Instant::now();
    let mut bands = [0.0f32; BAND_COUNT];

    let window_copy = window.clone();
    event_loop
        .run(move |event, _| {
            if let Event::AboutToWait = event {
                window_copy.request_redraw();
            }

            if let Event::WindowEvent {
                event: WindowEvent::RedrawRequested,
                ..
            } = event
            {
                let mut last_bands = None;
                while let Some(b) = unsafe { get_audio_bands(&capture, pwfx, &mut analyzer) } {
                    last_bands = Some(b);
                }
                if let Some(b) = last_bands {
                    for i in 0..32 {
                        bands[i] = bands[i] * 0.5 + b[i] * 0.5;
                    }
                }

                let overall_volume = bands.iter().map(|&v| v * v).sum::<f32>() / BAND_COUNT as f32;

                let frame = surface.get_current_texture().unwrap();
                let view = frame.texture.create_view(&Default::default());

                let params = Params {
                    t: start.elapsed().as_secs_f32(),
                    w: size.width as f32,
                    h: size.height as f32,
                    audio: overall_volume,
                    bands,
                };

                queue.write_buffer(&param_buf, 0, bytemuck::bytes_of(&params));
                let mut enc = device.create_command_encoder(&Default::default());

                {
                    let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });

                    rp.set_pipeline(&pipeline);
                    rp.set_bind_group(0, &bind_group, &[]);
                    rp.draw(0..4, 0..POINTS);
                }

                queue.submit(Some(enc.finish()));
                frame.present();
            }
        })
        .unwrap();
}
