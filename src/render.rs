//! Multi-line software renderer into a premultiplied ARGB8888 buffer (0 MB GPU/VRAM).

use crate::font::{self, GLYPH_ADVANCE, GLYPH_H, GLYPH_W};
use crate::format::{Line, BG_COLOR_PREMUL};

pub struct RenderedFrame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

pub fn render_lines(lines: &[Line], scale: usize) -> RenderedFrame {
    let scale = scale.max(1);
    let pad_x = 6 * scale;
    let pad_y = 4 * scale;
    let line_gap = 3 * scale;

    let max_chars = lines
        .iter()
        .map(|l| l.iter().map(|s| s.text.chars().count()).sum::<usize>())
        .max()
        .unwrap_or(0);
    // Keep a fixed minimum width so the box never shifts horizontally on digit changes.
    let cols = max_chars.max(20);
    let text_w = cols.saturating_mul(GLYPH_ADVANCE) * scale;
    let line_count = lines.len().max(1);
    let line_h = GLYPH_H * scale;
    let text_h = line_count * line_h + line_count.saturating_sub(1) * line_gap;

    let width = (pad_x * 2 + text_w).max(1);
    let height = (pad_y * 2 + text_h).max(1);

    let mut pixels = vec![0u8; width * height * 4];

    // Fill background with premultiplied dark charcoal.
    let bg_bytes = BG_COLOR_PREMUL.to_le_bytes();
    for chunk in pixels.chunks_exact_mut(4) {
        chunk.copy_from_slice(&bg_bytes);
    }

    // Draw bitmap glyphs line by line.
    for (li, line) in lines.iter().enumerate() {
        let cursor_y = pad_y + li * (line_h + line_gap);
        let mut cursor_x = pad_x;
        for span in line {
            let fg_bytes = span.color.to_le_bytes();
            for ch in span.text.chars() {
                let rows = font::glyph(ch);
                for (gy, row) in rows.iter().enumerate() {
                    for gx in 0..GLYPH_W {
                        if (row >> (GLYPH_W - 1 - gx)) & 1 == 1 {
                            for sy in 0..scale {
                                let py = cursor_y + gy * scale + sy;
                                for sx in 0..scale {
                                    let px = cursor_x + gx * scale + sx;
                                    if px < width && py < height {
                                        let idx = (py * width + px) * 4;
                                        pixels[idx..idx + 4].copy_from_slice(&fg_bytes);
                                    }
                                }
                            }
                        }
                    }
                }
                cursor_x += GLYPH_ADVANCE * scale;
            }
        }
    }

    RenderedFrame {
        width,
        height,
        pixels,
    }
}
