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
use crate::render::gui::utils::{hex_to_wgpu_color, glyph_advance, bottom_bar_height, rgb_to_hex};
use crate::ui::status_bar::StatusBar;
use crate::ui::command_line::Command;

pub struct UiLayer {
    glyph_brush: GlyphBrush<()>,
    font: ab_glyph::FontArc,
    font_scale: f32,
}

impl Layer for UiLayer {
    fn new(device: &Device, render_format: wgpu::TextureFormat) -> Self where Self: Sized {
        let font = get_font();
        let glyph_brush = GlyphBrushBuilder::using_font(font.clone())
            .build(device, render_format);

        Self {
            glyph_brush,
            font: font,
            font_scale: 26.0,
        }
    }

    fn resize(&mut self, _new_size: PhysicalSize<u32>) {}

    fn update(
        &mut self,
        _editor: &Editor,
        ui: &UiManager,
        config: &Config,
        _device: &Device,
        _queue: &Queue,
        surface_size: PhysicalSize<u32>,
    ) {
        let theme = config.current_theme();
        let fg = hex_to_wgpu_color(&theme.Foreground.unwrap_or_default());
        let fg = [fg.r as f32, fg.g as f32, fg.b as f32, fg.a as f32];
        let layout = Layout::default_single_line();
        let advance = glyph_advance(&self.font);
        let bounds = (surface_size.width as f32, surface_size.height as f32);
        let top = 20.0 + 8.0;

        let tint = |rgb: (u8, u8, u8)| {
            let c = hex_to_wgpu_color(&rgb_to_hex(rgb));
            [c.r as f32, c.g as f32, c.b as f32, 1.0]
        };

        let mut x = 20.0 + 8.0;
        let mut put = |glyph_brush: &mut GlyphBrush<()>, text: &str, color: [f32; 4], x: f32| {
            glyph_brush.queue(Section {
                screen_position: (x, top),
                bounds,
                layout,
                text: vec![Text::new(text).with_color(color).with_scale(self.font_scale)],
                ..Section::default()
            });
        };

        if let Some(status) = ui.get::<StatusBar>() {
            put(&mut self.glyph_brush, &status.name, fg, x);
            x += advance * (status.name.chars().count() as f32 + 2.0);

            let mode_color = match status.mode_color {
                crossterm::style::Color::Rgb { r, g, b } => tint((r, g, b)),
                _ => fg,
            };
            put(&mut self.glyph_brush, &status.mode_label, mode_color, x);
            x += advance * (status.mode_label.chars().count() as f32 + 2.0);

            let file = if status.modified { format!("{} [+]", status.file) } else { status.file.clone() };
            put(&mut self.glyph_brush, &file, fg, x);

            let mut right = format!("{}:{}", status.pos.row + 1, status.pos.col + 1);
            if !status.hint.is_empty() {
                right = format!("{}   {}", status.hint, right);
            }
            self.glyph_brush.queue(Section {
                screen_position: (surface_size.width as f32 - 28.0, top),
                bounds,
                layout: layout.h_align(wgpu_glyph::HorizontalAlign::Right),
                text: vec![Text::new(&right).with_color(fg).with_scale(self.font_scale)],
                ..Section::default()
            });
        }

        if let Some(command) = ui.get::<Command>() {
            let bottom = surface_size.height as f32 - bottom_bar_height() + 8.0;
            let amber = tint((0xE3, 0xB0, 0x62));
            let red = tint((224, 108, 117));

            if command.shown {
                let line = format!("{}{}", command.prompt, command.command);
                self.glyph_brush.queue(Section {
                    screen_position: (20.0, bottom),
                    bounds,
                    layout,
                    text: vec![
                        Text::new(&command.prompt.to_string()).with_color(amber).with_scale(self.font_scale),
                        Text::new(&command.command).with_color(fg).with_scale(self.font_scale),
                    ],
                    ..Section::default()
                });
                let _ = line;
            } else if let Some((message, is_error)) = &command.message {
                self.glyph_brush.queue(Section {
                    screen_position: (20.0, bottom),
                    bounds,
                    layout,
                    text: vec![Text::new(message).with_color(if *is_error { red } else { fg }).with_scale(self.font_scale)],
                    ..Section::default()
                });
            }
        }
    }

    fn draw(
        &mut self,
        encoder: &mut CommandEncoder,
        view: &TextureView,
        device: &Device,
        queue: &Queue,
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
            .expect("Draw queued for ui");

    }
}
