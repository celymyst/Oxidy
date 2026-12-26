use wgpu::{Device, CommandEncoder, TextureView, Queue};
use wgpu::util::StagingBelt;
use winit::dpi::PhysicalSize;
use wgpu_glyph::{GlyphBrushBuilder, Section, Text, GlyphBrush, Layout};
use wgpu_glyph::ab_glyph::{self, Font, FontArc, ScaleFont};

use super::{Layer, get_font};
use crate::plugins::config::Config;
use crate::core::editor::Editor;
use crate::ui::ui_manager::UiManager;
use crate::render::gui::utils::{hex_to_wgpu_color, calculate_gutter_width, status_bar_height, line_height};

pub struct GutterLayer {
    glyph_brush: GlyphBrush<()>,
    font: ab_glyph::FontArc,
    font_scale: f32,
    gutter_width_px: f32,
}


impl Layer for GutterLayer {
    fn new(device: &Device, render_format: wgpu::TextureFormat) -> Self {
        let font = get_font();
        let glyph_brush = GlyphBrushBuilder::using_font(font.clone())
            .build(device, render_format);

        Self {
            glyph_brush,
            font: font,
            font_scale: 26.0,
            gutter_width_px: 30.0,
        }
    }

    fn update(
        &mut self,
        editor: &Editor,
        _ui: &UiManager,
        config: &Config,
        _device: &Device,
        _queue: &Queue,
        surface_size: PhysicalSize<u32>,
    ) {
        let core = &editor.core;
        let window = core.w();
        let total = editor.line_count();
        let theme = config.current_theme();
        let current_line_color = hex_to_wgpu_color(&theme.Foreground.unwrap_or_default());
        let normal_line_color = hex_to_wgpu_color(&theme.Comment.unwrap_or_default());

        let layout = Layout::default_single_line().v_align(wgpu_glyph::VerticalAlign::Center);

        self.gutter_width_px = calculate_gutter_width(&self.font, &self.font_scale, total.max(1));

        let cursor_line = core.cursor_pos().line;
        let use_relative = config.opt.relative_numbers.unwrap_or(false);

        for i in 0..window.height {
            let buffer_row = i + window.top;
            if buffer_row >= total {
                break;
            }

            let mut color: [f32; 4] = [
                normal_line_color.r as f32,
                normal_line_color.g as f32,
                normal_line_color.b as f32,
                normal_line_color.a as f32,
            ];

            let line_number: usize = if use_relative {
                let dist = cursor_line.abs_diff(buffer_row);
                if dist == 0 {
                    color = [
                        current_line_color.r as f32,
                        current_line_color.g as f32,
                        current_line_color.b as f32,
                        current_line_color.a as f32,
                    ];
                    buffer_row + 1
                } else {
                    dist
                }
            } else {
                if buffer_row == cursor_line {
                    color = [
                        current_line_color.r as f32,
                        current_line_color.g as f32,
                        current_line_color.b as f32,
                        current_line_color.a as f32,
                    ];
                }
                buffer_row + 1
            };

            // Align to the right of the gutter
            let x_pos = self.gutter_width_px - 5.0; // 5px padding from right
            let y_pos = status_bar_height() + line_height() * i as f32 + (self.font_scale / 2.0); // Center text vertically in line

            self.glyph_brush.queue(Section {
                screen_position: (x_pos, y_pos),
                bounds: (self.gutter_width_px, surface_size.height as f32),
                layout: layout.h_align(wgpu_glyph::HorizontalAlign::Right),
                text: vec![
                    Text::new(&line_number.to_string())
                        .with_color(color)
                        .with_scale(self.font_scale),
                ],
                ..Section::default()
            });
        }
    }

    fn draw(
        &mut self,
        encoder: &mut CommandEncoder,
        view: &TextureView,
        device: &Device,
        _queue: &Queue,
        staging_belt: &mut StagingBelt,
        surface_size: PhysicalSize<u32>,
    ) {
        self.glyph_brush
            .draw_queued(
                device,
                staging_belt,
                encoder,
                view,
                surface_size.width,
                surface_size.height,
            )
            .expect("Draw queued for gutter");
    }
}
