use wgpu::{Device, CommandEncoder, TextureView, Queue};
use wgpu::util::StagingBelt;
use winit::dpi::PhysicalSize;
use wgpu_glyph::ab_glyph::FontArc;

use super::{Layer, get_font};
use crate::plugins::config::Config;
use crate::core::editor::Editor;
use crate::ui::ui_manager::UiManager;
use crate::render::gui::utils::{
    glyph_advance, hex_to_wgpu_color, line_height, status_bar_height, text_origin_x,
};

/// Rectangles painted under the text: the visual selection and search matches.
pub struct HighlightLayer {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    font: FontArc,
    vertex_count: u32,
}

/// Position (x, y) in clip space, then color (r, g, b, a).
const FLOATS_PER_VERTEX: usize = 6;
const VERTICES_PER_RECT: usize = 6;
const MAX_RECTS: usize = 4096;

pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: [f32; 4],
}

/// Turns pixel rectangles into triangles in clip space, as raw vertex bytes.
pub fn rects_to_bytes(rects: &[Rect], surface: (f32, f32)) -> Vec<u8> {
    let (w, h) = surface;
    let mut bytes = Vec::with_capacity(rects.len() * VERTICES_PER_RECT * FLOATS_PER_VERTEX * 4);
    for r in rects.iter().take(MAX_RECTS) {
        let x0 = (r.x0 / w) * 2.0 - 1.0;
        let x1 = (r.x1 / w) * 2.0 - 1.0;
        let y0 = 1.0 - (r.y0 / h) * 2.0;
        let y1 = 1.0 - (r.y1 / h) * 2.0;
        for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x0, y1), (x1, y0), (x1, y1)] {
            for f in [x, y, r.color[0], r.color[1], r.color[2], r.color[3]] {
                bytes.extend_from_slice(&f.to_ne_bytes());
            }
        }
    }
    bytes
}

impl HighlightLayer {
    fn create_pipeline(device: &Device, surface_format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Highlight shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/highlight.wgsl").into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Highlight pipeline layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Highlight pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: (FLOATS_PER_VERTEX * std::mem::size_of::<f32>()) as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            offset: 0,
                            shader_location: 0,
                            format: wgpu::VertexFormat::Float32x2,
                        },
                        wgpu::VertexAttribute {
                            offset: (2 * std::mem::size_of::<f32>()) as wgpu::BufferAddress,
                            shader_location: 1,
                            format: wgpu::VertexFormat::Float32x4,
                        },
                    ],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default()
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    }

    fn color(hex: &Option<String>, fallback: &str, alpha: f32) -> [f32; 4] {
        let c = hex_to_wgpu_color(hex.as_deref().filter(|h| h.len() >= 7).unwrap_or(fallback));
        [c.r as f32, c.g as f32, c.b as f32, alpha]
    }
}

impl Layer for HighlightLayer {
    fn new(device: &Device, render_format: wgpu::TextureFormat) -> Self {
        let pipeline = Self::create_pipeline(device, render_format);

        let size = (MAX_RECTS * VERTICES_PER_RECT * FLOATS_PER_VERTEX * std::mem::size_of::<f32>()) as wgpu::BufferAddress;
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Highlight VB"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            vertex_buffer,
            font: get_font(),
            vertex_count: 0,
        }
    }

    fn update(
        &mut self,
        editor: &Editor,
        _ui: &UiManager,
        config: &Config,
        _device: &Device,
        queue: &Queue,
        surface_size: PhysicalSize<u32>,
    ) {
        let theme = config.current_theme();
        let selection = Self::color(&theme.Selection, "#2e2850", 1.0);
        let found = Self::color(&theme.SearchMatch, "#2b2416", 1.0);
        let current = Self::color(&theme.SearchCurrent, "#e3b062", 0.55);

        let core = &editor.core;
        let window = core.w();
        let tab = core.opts.tab_width;
        let cursor = core.cursor_pos();
        let text = core.text();

        let advance = glyph_advance(&self.font);
        let start_x = text_origin_x(&self.font, editor.line_count());
        let total = editor.line_count();

        // screen x of a char column on a line; columns past the end count as blank cells
        let x_of = |row: usize, col: usize| -> f32 {
            let len = text.line_len(row);
            let cells = text.display_col(row, col.min(len), tab) + col.saturating_sub(len);
            start_x + (cells as f32 - window.left as f32) * advance
        };

        let mut rects: Vec<Rect> = Vec::new();

        for i in 0..window.height {
            let row = window.top + i;
            if row >= total {
                break;
            }
            let y0 = status_bar_height() + line_height() * i as f32;
            let y1 = y0 + line_height();

            for (s, e) in core.search_matches(row) {
                let is_current = row == cursor.line && cursor.col >= s && cursor.col < e;
                rects.push(Rect {
                    x0: x_of(row, s),
                    y0,
                    x1: x_of(row, e),
                    y1,
                    color: if is_current { current } else { found },
                });
            }

            if let Some((s, e)) = core.visual_span(row) {
                rects.push(Rect { x0: x_of(row, s), y0, x1: x_of(row, e), y1, color: selection });
            }
        }

        let bytes = rects_to_bytes(&rects, (surface_size.width as f32, surface_size.height as f32));
        self.vertex_count = (bytes.len() / (FLOATS_PER_VERTEX * std::mem::size_of::<f32>())) as u32;
        if !bytes.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, &bytes);
        }
    }

    fn draw(
        &mut self,
        encoder: &mut CommandEncoder,
        view: &TextureView,
        _device: &Device,
        _queue: &Queue,
        _staging_belt: &mut StagingBelt,
        _surface_size: PhysicalSize<u32>,
    ) {
        if self.vertex_count == 0 {
            return;
        }

        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Highlight pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        rpass.set_pipeline(&self.pipeline);
        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        rpass.draw(0..self.vertex_count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_is_valid_wgsl() {
        let source = include_str!("../shaders/highlight.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("highlight.wgsl parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .expect("highlight.wgsl validates");
    }

    #[test]
    fn cursor_shader_is_valid_wgsl() {
        let source = include_str!("../shaders/cursor.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("cursor.wgsl parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .expect("cursor.wgsl validates");
    }

    #[test]
    fn one_rect_is_six_vertices() {
        let rects = [Rect { x0: 0.0, y0: 0.0, x1: 100.0, y1: 50.0, color: [1.0, 0.0, 0.0, 1.0] }];
        let bytes = rects_to_bytes(&rects, (200.0, 100.0));
        assert_eq!(bytes.len(), 6 * FLOATS_PER_VERTEX * 4);
        let first = f32::from_ne_bytes(bytes[0..4].try_into().unwrap());
        let second = f32::from_ne_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!((first, second), (-1.0, 1.0));
    }
}
