use wgpu::{Device, CommandEncoder, TextureView, Queue};
use wgpu::util::StagingBelt;
use winit::dpi::PhysicalSize;
use wgpu_glyph::{GlyphBrushBuilder, Section, Text, ab_glyph, GlyphBrush, Layout};
use wgpu_glyph::ab_glyph::FontArc;

use super::{Layer, get_font};
use super::gutter::GutterLayer;
use crate::plugins::config::Config;
use crate::core::editor::Editor;
use crate::ui::ui_manager::UiManager;
use crate::render::gui::utils::{hex_to_wgpu_color, status_bar_height, line_height, text_origin_x};
use crate::render::line::expand_tabs;

pub struct TextLayer {
    font: FontArc,
    glyph_brush: GlyphBrush<()>,
    font_scale: f32,
}

impl Layer for TextLayer {
    fn new(device: &Device, render_format: wgpu::TextureFormat) -> Self {
        let font = get_font();
        let glyph_brush = GlyphBrushBuilder::using_font(font.clone())
            .build(device, render_format);

        Self {
            font,
            glyph_brush,
            font_scale: 26.0,        
        }
    }

    fn update(
        &mut self,
        editor: &Editor,
        _ui: &UiManager,
        config: &Config,
        _device: &Device,
        _queue: &Queue,
        _surface_size: PhysicalSize<u32>,
    ) {
        let core = &editor.core;
        let window = core.w();
        let total = editor.line_count();
        let theme = config.current_theme();
        let fg = hex_to_wgpu_color(&theme.Foreground.unwrap_or_default());
        let color = [fg.r as f32, fg.g as f32, fg.b as f32, fg.a as f32];

        let layout = Layout::default_single_line();
        let tab = core.opts.tab_width;
        let start_x = text_origin_x(&self.font, total);

        for i in 0..window.height {
            let row = window.top + i;
            if row >= total {
                break;
            }

            // one character is one cell, so scrolling sideways drops whole characters
            let line = expand_tabs(&editor.line(row), tab);
            let visible: String = line.chars().skip(window.left).collect();

            self.glyph_brush.queue(Section {
                screen_position: (start_x, status_bar_height() + line_height() * i as f32),
                bounds: (_surface_size.width as f32, _surface_size.height as f32),
                layout,
                text: vec![
                    Text::new(&visible)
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
            .expect("Draw queued");
    }
}
