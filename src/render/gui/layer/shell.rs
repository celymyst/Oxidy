//! Draws a `shell::Frame` with the GPU. The grid gives the text and the cell
//! backgrounds. Strips with a base color (tab line, status rows, the tree)
//! and floating boxes turn their differently colored runs into rounded chips.
//! Dividers are one pixel wide.

use crossterm::style::Color;
use wgpu::util::StagingBelt;
use wgpu::{CommandEncoder, Device, Queue, TextureView};
use wgpu_glyph::ab_glyph::FontArc;
use crossterm::style::Attribute;
use wgpu_glyph::{FontId, GlyphBrush, GlyphBrushBuilder, Layout, Section, Text};
use winit::dpi::PhysicalSize;

use super::{get_bold_font, get_font};
use crate::render::gui::utils::{glyph_advance, line_height, srgb_to_linear, FONT_SCALE};
use crate::render::line::WIDE_TAIL;
use crate::render::shell::{self, Frame};
use oxidy_core::CursorStyle;

/// Blank pixels left and right of the cell grid.
pub const PAD_X: f32 = 10.0;

/// Position (x, y) in clip space, color, local position, half size, radius and softness.
const FLOATS_PER_VERTEX: usize = 12;
const VERTICES_PER_RECT: usize = 6;
const MAX_RECTS: usize = 8192;

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub color: [f32; 4],
    pub radius: f32,
    /// Width of the soft edge in pixels. 0 gives a crisp edge.
    pub soft: f32,
}

impl Rect {
    fn flat(x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) -> Rect {
        Rect { x0, y0, x1, y1, color, radius: 0.0, soft: 0.0 }
    }

    fn round(x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4], radius: f32) -> Rect {
        Rect { x0, y0, x1, y1, color, radius, soft: 0.0 }
    }
}

/// Turns pixel rectangles into triangles in clip space, as raw vertex bytes.
pub fn rects_to_bytes(rects: &[Rect], surface: (f32, f32)) -> Vec<u8> {
    let (w, h) = surface;
    let mut bytes = Vec::with_capacity(rects.len() * VERTICES_PER_RECT * FLOATS_PER_VERTEX * 4);
    for r in rects.iter().take(MAX_RECTS) {
        let half = ((r.x1 - r.x0) / 2.0, (r.y1 - r.y0) / 2.0);
        // the quad is grown by the soft edge so the fade is not cut off
        let grow = r.soft;
        let (x0, x1, y0, y1) = (r.x0 - grow, r.x1 + grow, r.y0 - grow, r.y1 + grow);
        let corners = [
            (x0, y0), (x1, y0), (x0, y1),
            (x0, y1), (x1, y0), (x1, y1),
        ];
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        for (px, py) in corners {
            let clip = ((px / w) * 2.0 - 1.0, 1.0 - (py / h) * 2.0);
            let v = [
                clip.0, clip.1,
                r.color[0], r.color[1], r.color[2], r.color[3],
                px - cx, py - cy,
                half.0, half.1,
                r.radius, r.soft,
            ];
            for f in v {
                bytes.extend_from_slice(&f.to_ne_bytes());
            }
        }
    }
    bytes
}

fn linear(c: Color) -> [f32; 4] {
    let (r, g, b) = match c {
        Color::Rgb { r, g, b } => (r, g, b),
        _ => (0xd2, 0xd9, 0xe3),
    };
    [
        srgb_to_linear(r as f32 / 255.0),
        srgb_to_linear(g as f32 / 255.0),
        srgb_to_linear(b as f32 / 255.0),
        1.0,
    ]
}

pub struct ShellLayer {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    glyph_brush: GlyphBrush<()>,
    font: FontArc,
    advance: f32,
    vertex_count: u32,
}

impl ShellLayer {
    pub fn new(device: &Device, render_format: wgpu::TextureFormat) -> Self {
        let font = get_font();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shapes shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/shapes.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Shapes pipeline layout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let f = std::mem::size_of::<f32>() as wgpu::BufferAddress;
        let attr = |offset: u64, location: u32, format| wgpu::VertexAttribute { offset: offset * f, shader_location: location, format };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Shapes pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: FLOATS_PER_VERTEX as wgpu::BufferAddress * f,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        attr(0, 0, wgpu::VertexFormat::Float32x2),
                        attr(2, 1, wgpu::VertexFormat::Float32x4),
                        attr(6, 2, wgpu::VertexFormat::Float32x2),
                        attr(8, 3, wgpu::VertexFormat::Float32x2),
                        attr(10, 4, wgpu::VertexFormat::Float32x2),
                    ],
                }],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: render_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let size = (MAX_RECTS * VERTICES_PER_RECT * FLOATS_PER_VERTEX * std::mem::size_of::<f32>()) as wgpu::BufferAddress;
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Shapes VB"),
            size,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glyph_brush = GlyphBrushBuilder::using_fonts(vec![font.clone(), get_bold_font()]).build(device, render_format);
        let advance = glyph_advance(&font);
        Self { pipeline, vertex_buffer, glyph_brush, font, advance, vertex_count: 0 }
    }

    pub fn advance(&self) -> f32 {
        self.advance
    }

    pub fn font(&self) -> &FontArc {
        &self.font
    }

    /// Cells that fit in a surface of this size, as (rows, cols).
    pub fn area(&self, size: PhysicalSize<u32>) -> (usize, usize) {
        let rows = (size.height as f32 / line_height()).floor().max(1.0) as usize;
        let cols = ((size.width as f32 - 2.0 * PAD_X) / self.advance).floor().max(1.0) as usize;
        (rows, cols)
    }

    pub fn update(&mut self, frame: &Frame, theme_bg: Color, theme_fg: Color, queue: &Queue, size: PhysicalSize<u32>) {
        let adv = self.advance;
        let lh = line_height();
        let surface = (size.width as f32, size.height as f32);
        let cx = |col: usize| (PAD_X + col as f32 * adv).round();
        let cells = &frame.grid.cells;
        let rows = cells.len();
        let cols = cells.first().map(|r| r.len()).unwrap_or(0);

        // what each cell sits on: a strip, a floating box, or the window
        let mut base: Vec<Vec<(Option<Color>, bool)>> = vec![vec![(None, false); cols]; rows];
        for b in &frame.bars {
            for x in b.x..(b.x + b.w).min(cols) {
                if b.y < rows {
                    base[b.y][x] = (Some(b.bg), false);
                }
            }
        }
        for p in &frame.panels {
            for y in p.y..(p.y + p.h).min(rows) {
                for x in p.x..(p.x + p.w).min(cols) {
                    base[y][x] = (Some(p.bg), true);
                }
            }
        }

        let mut rects: Vec<Rect> = Vec::new();

        // strips whose color differs from the window
        for b in &frame.bars {
            if b.bg == theme_bg {
                continue;
            }
            let x0 = if b.x == 0 { 0.0 } else { cx(b.x) };
            let x1 = if b.x + b.w >= cols { surface.0 } else { cx(b.x + b.w) };
            rects.push(Rect::flat(x0, b.y as f32 * lh, x1, (b.y + 1) as f32 * lh, linear(b.bg)));
        }

        // runs of cells with their own background, outside floating boxes
        self.push_runs(&mut rects, frame, theme_bg, &base, false);

        for r in &frame.rules {
            let x = (cx(r.x) + (adv / 2.0).floor()).round();
            rects.push(Rect::flat(x, r.y as f32 * lh, x + 1.0, (r.y + r.len) as f32 * lh, linear(frame.rule)));
        }

        for p in &frame.panels {
            // a little air above; the bottom stops at the status row under it
            let (x0, y0) = (cx(p.x) - 4.0, p.y as f32 * lh - 5.0);
            let (x1, y1) = (cx(p.x + p.w) + 4.0, (p.y + p.h) as f32 * lh);
            let mut shadow = linear(Color::Rgb { r: 0, g: 0, b: 0 });
            shadow[3] = 0.45;
            rects.push(Rect { x0: x0 - 2.0, y0: y0 + 4.0, x1: x1 + 2.0, y1: y1 + 2.0, color: shadow, radius: 12.0, soft: 9.0 });
            rects.push(Rect::round(x0, y0, x1, y1, linear(frame.rule), 9.0));
            rects.push(Rect::round(x0 + 1.0, y0 + 1.0, x1 - 1.0, y1 - 1.0, linear(p.bg), 8.0));
        }
        self.push_runs(&mut rects, frame, theme_bg, &base, true);

        // cursor, drawn under the text so a block keeps its character
        let mut block_at: Option<(usize, usize)> = None;
        if let Some(c) = &frame.cursor {
            let (col, row) = (c.col as usize, c.row as usize);
            let color = linear(Color::Rgb { r: c.rgb.0, g: c.rgb.1, b: c.rgb.2 });
            let (x0, y0) = (cx(col), row as f32 * lh);
            match c.style {
                CursorStyle::Block => {
                    rects.push(Rect::round(x0, y0 + 1.0, cx(col + 1), y0 + lh - 1.0, color, 3.0));
                    block_at = Some((row, col));
                }
                CursorStyle::Bar => rects.push(Rect::flat(x0, y0 + 2.0, x0 + 2.0, y0 + lh - 2.0, color)),
                CursorStyle::Underline => rects.push(Rect::flat(x0, y0 + lh - 4.0, cx(col + 1), y0 + lh - 2.0, color)),
            }
        }

        if let Some(c) = &frame.cursor {
            let color = linear(Color::Rgb { r: c.rgb.0, g: c.rgb.1, b: c.rgb.2 });
            for &(col, row) in &frame.extras {
                let (col, row) = (col as usize, row as usize);
                let (x0, y0) = (cx(col), row as f32 * lh);
                match c.style {
                    CursorStyle::Bar => rects.push(Rect::flat(x0, y0 + 2.0, x0 + 2.0, y0 + lh - 2.0, color)),
                    CursorStyle::Underline => rects.push(Rect::flat(x0, y0 + lh - 4.0, cx(col + 1), y0 + lh - 2.0, color)),
                    CursorStyle::Block => {}
                }
            }
        }

        let bytes = rects_to_bytes(&rects, surface);
        self.vertex_count = (bytes.len() / (FLOATS_PER_VERTEX * std::mem::size_of::<f32>())) as u32;
        if !bytes.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, &bytes);
        }

        self.queue_text(frame, theme_fg, block_at, size);
    }

    /// Adds a rectangle for each run of cells whose background is not the one underneath.
    fn push_runs(&self, rects: &mut Vec<Rect>, frame: &Frame, theme_bg: Color, base: &[Vec<(Option<Color>, bool)>], in_panel: bool) {
        let adv = self.advance;
        let lh = line_height();
        let cx = |col: usize| (PAD_X + col as f32 * adv).round();
        for (y, row) in frame.grid.cells.iter().enumerate() {
            let mut x = 0;
            while x < row.len() {
                let (under, panel) = base[y][x];
                let bg = row[x].style.background_color.unwrap_or(theme_bg);
                let differs = panel == in_panel && bg != under.unwrap_or(theme_bg);
                if !differs {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < row.len()
                    && base[y][x] == (under, panel)
                    && row[x].style.background_color.unwrap_or(theme_bg) == bg
                {
                    x += 1;
                }
                let (x0, x1) = (cx(start), cx(x));
                let (y0, y1) = (y as f32 * lh, (y + 1) as f32 * lh);
                match under {
                    None => rects.push(Rect::flat(x0, y0, x1, y1, linear(bg))),
                    Some(_) => {
                        let inset = if panel { 3.0 } else { 0.0 };
                        rects.push(Rect::round(x0 + inset, y0 + 2.0, x1 - inset, y1 - 2.0, linear(bg), 7.0));
                    }
                }
            }
        }
    }

    fn queue_text(&mut self, frame: &Frame, theme_fg: Color, block_at: Option<(usize, usize)>, size: PhysicalSize<u32>) {
        let adv = self.advance;
        let lh = line_height();
        let bounds = (size.width as f32, size.height as f32);
        let on_block = Color::Rgb { r: 0x0b, g: 0x0e, b: 0x12 };

        for (y, row) in frame.grid.cells.iter().enumerate() {
            let fg_of = |x: usize| {
                if block_at == Some((y, x)) {
                    on_block
                } else {
                    row[x].style.foreground_color.unwrap_or(theme_fg)
                }
            };
            let mut run = String::new();
            let mut run_x = 0;
            let mut run_fg = theme_fg;
            let mut run_bold = false;
            let mut spaces = 0;

            let mut flush = |run: &mut String, run_x: usize, fg: Color, bold: bool, glyph_brush: &mut GlyphBrush<()>| {
                if !run.is_empty() {
                    glyph_brush.queue(Section {
                        screen_position: (PAD_X + run_x as f32 * adv, y as f32 * lh + 1.0),
                        bounds,
                        layout: Layout::default_single_line(),
                        text: vec![Text::new(run).with_color(linear(fg)).with_scale(FONT_SCALE).with_font_id(FontId(bold as usize))],
                        ..Section::default()
                    });
                    run.clear();
                }
            };

            for x in 0..row.len() {
                let ch = row[x].ch;
                if ch == WIDE_TAIL {
                    continue;
                }
                if ch == ' ' {
                    if !run.is_empty() {
                        spaces += 1;
                    }
                    continue;
                }
                let fg = fg_of(x);
                let bold = row[x].style.attributes.has(Attribute::Bold);
                if !run.is_empty() && (fg != run_fg || bold != run_bold) {
                    flush(&mut run, run_x, run_fg, run_bold, &mut self.glyph_brush);
                    spaces = 0;
                }
                if run.is_empty() {
                    run_x = x;
                    run_fg = fg;
                    run_bold = bold;
                } else {
                    run.extend(std::iter::repeat(' ').take(spaces));
                }
                spaces = 0;
                run.push(ch);
                // a wide character is wider than the font's cell, so nothing may follow it in the run
                if unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1) == 2 {
                    flush(&mut run, run_x, run_fg, run_bold, &mut self.glyph_brush);
                }
            }
            flush(&mut run, run_x, run_fg, run_bold, &mut self.glyph_brush);
        }
    }

    pub fn draw(&mut self, encoder: &mut CommandEncoder, view: &TextureView, device: &Device, staging_belt: &mut StagingBelt, size: PhysicalSize<u32>) {
        if self.vertex_count > 0 {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Shapes pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rpass.set_pipeline(&self.pipeline);
            rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            rpass.draw(0..self.vertex_count, 0..1);
        }
        self.glyph_brush
            .draw_queued(device, staging_belt, encoder, view, size.width, size.height)
            .expect("Draw queued");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_is_valid_wgsl() {
        let source = include_str!("../shaders/shapes.wgsl");
        let module = naga::front::wgsl::parse_str(source).expect("shapes.wgsl parses");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .expect("shapes.wgsl validates");
    }

    #[test]
    fn one_rect_is_six_vertices() {
        let rects = [Rect::flat(0.0, 0.0, 100.0, 50.0, [1.0, 0.0, 0.0, 1.0])];
        let bytes = rects_to_bytes(&rects, (200.0, 100.0));
        assert_eq!(bytes.len(), 6 * FLOATS_PER_VERTEX * 4);
        let first = f32::from_ne_bytes(bytes[0..4].try_into().unwrap());
        let second = f32::from_ne_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!((first, second), (-1.0, 1.0));
    }

    #[test]
    fn soft_edge_grows_the_quad_but_not_the_shape() {
        let rects = [Rect { x0: 10.0, y0: 10.0, x1: 20.0, y1: 20.0, color: [0.0; 4], radius: 2.0, soft: 4.0 }];
        let bytes = rects_to_bytes(&rects, (100.0, 100.0));
        let f = |i: usize| f32::from_ne_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
        // first vertex: local position is (-9, -9) from the center, half size stays 5
        assert_eq!((f(6), f(7)), (-9.0, -9.0));
        assert_eq!((f(8), f(9)), (5.0, 5.0));
    }

    #[test]
    fn colors_are_converted_to_linear() {
        let c = linear(Color::Rgb { r: 255, g: 255, b: 255 });
        assert_eq!(c, [1.0, 1.0, 1.0, 1.0]);
        let dark = linear(Color::Rgb { r: 0x0b, g: 0x0e, b: 0x12 });
        assert!(dark[0] < 0.01);
    }
}
