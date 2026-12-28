//! Multi-line fixed-width formatting with colorblind-accessible (Okabe-Ito) threshold colors.

use crate::collectors::Metrics;

/// ARGB8888 colors (full opacity) optimized for dark charcoal background
/// and colorblind accessibility (deuteranopia, protanopia, tritanopia).
pub const COLOR_NORMAL: u32 = 0xFF_F0_F2_F5; // Crisp soft white
pub const COLOR_WARN: u32 = 0xFF_56_B4_E9; // Okabe-Ito sky blue (attention)
pub const COLOR_CRIT: u32 = 0xFF_E6_9F_00; // Okabe-Ito amber/orange (critical)
pub const COLOR_LABEL: u32 = 0xFF_B0_B6_C0; // Muted light gray for labels

/// Semi-transparent dark charcoal background (premultiplied ARGB8888).
pub const BG_COLOR_PREMUL: u32 = {
    let a: u32 = 0xC8; // ~78% opacity
    let r: u32 = (0x12 * a) / 255;
    let g: u32 = (0x14 * a) / 255;
    let b: u32 = (0x18 * a) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub color: u32,
}

impl Span {
    fn new(text: String, color: u32) -> Self {
        Self { text, color }
    }
}

pub type Line = Vec<Span>;

fn color_for(pct: f64, warn: f64, crit: f64, use_color: bool) -> u32 {
    if !use_color {
        return COLOR_NORMAL;
    }
    if pct >= crit {
        COLOR_CRIT
    } else if pct >= warn {
        COLOR_WARN
    } else {
        COLOR_NORMAL
    }
}

/// Fixed-width GiB value without unit (e.g. " 1.3", "14.2").
fn format_gib_num(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:>4.1}")
}

/// Fixed 5-char formatted GiB (e.g. " 1.3G", "14.2G").
fn format_gib_fixed(bytes: u64) -> String {
    format!("{}G", format_gib_num(bytes))
}

/// Used/Total GiB (e.g. " 1.3/4.0G", " 9.3/15.5G").
fn format_gib_pair(used: u64, total: u64) -> String {
    let tot = total as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{}/{tot:.1}G", format_gib_num(used))
}

/// Fixed 4-char formatted rate (e.g. "  0K", "420K", "142M").
fn format_rate_fixed(bps: f64) -> String {
    let mib = bps / (1024.0 * 1024.0);
    if mib >= 1.0 {
        format!("{mib:>3.0}M")
    } else {
        let kib = (bps / 1024.0).max(0.0);
        format!("{kib:>3.0}K")
    }
}

pub fn format_metrics(m: &Metrics, use_color: bool) -> Vec<Line> {
    let label_color = if use_color { COLOR_LABEL } else { COLOR_NORMAL };

    // Line 1: GPU   0%  1.3G
    let mut gpu_line = Vec::with_capacity(4);
    gpu_line.push(Span::new("GPU ".to_string(), label_color));
    match m.gpu_pct {
        Some(pct) => {
            let c = color_for(pct as f64, 85.0, 95.0, use_color);
            gpu_line.push(Span::new(format!("{pct:>3}%"), c));
        }
        None => gpu_line.push(Span::new("  ?%".to_string(), label_color)),
    }
    gpu_line.push(Span::new("  ".to_string(), label_color));
    match (m.vram_used, m.vram_total) {
        (Some(used), Some(total)) if total > 0 => {
            let pct = (used as f64 / total as f64) * 100.0;
            let c = color_for(pct, 75.0, 90.0, use_color);
            gpu_line.push(Span::new(format_gib_pair(used, total), c));
        }
        (Some(used), _) => gpu_line.push(Span::new(format_gib_fixed(used), COLOR_NORMAL)),
        _ => gpu_line.push(Span::new("   ?G".to_string(), label_color)),
    }

    // Line 2: CPU   4%
    let mut cpu_line = Vec::with_capacity(2);
    cpu_line.push(Span::new("CPU ".to_string(), label_color));
    match m.cpu_pct {
        Some(pct) => {
            let c = color_for(pct, 75.0, 90.0, use_color);
            cpu_line.push(Span::new(format!("{pct:>3.0}%"), c));
        }
        None => cpu_line.push(Span::new(" --%".to_string(), label_color)),
    }

    // Line 3: RAM  9.1G
    let mut ram_line = Vec::with_capacity(2);
    ram_line.push(Span::new("RAM ".to_string(), label_color));
    match (m.ram_used, m.ram_total) {
        (Some(used), Some(total)) if total > 0 => {
            let pct = (used as f64 / total as f64) * 100.0;
            let c = color_for(pct, 80.0, 90.0, use_color);
            ram_line.push(Span::new(format_gib_pair(used, total), c));
        }
        (Some(used), _) => ram_line.push(Span::new(format_gib_fixed(used), COLOR_NORMAL)),
        _ => ram_line.push(Span::new("   ?G".to_string(), label_color)),
    }

    // Line 4: SSD R  0K W  0K   0%
    let mut ssd_line = Vec::with_capacity(6);
    ssd_line.push(Span::new("SSD ".to_string(), label_color));
    match (m.ssd_read_bps, m.ssd_write_bps) {
        (Some(r), Some(w)) => {
            let busy_color = m
                .ssd_busy_pct
                .map(|b| color_for(b, 60.0, 85.0, use_color))
                .unwrap_or(COLOR_NORMAL);
            ssd_line.push(Span::new("R".to_string(), label_color));
            ssd_line.push(Span::new(format_rate_fixed(r), COLOR_NORMAL));
            ssd_line.push(Span::new(" W".to_string(), label_color));
            ssd_line.push(Span::new(format_rate_fixed(w), COLOR_NORMAL));
            ssd_line.push(Span::new(" ".to_string(), label_color));
            match m.ssd_busy_pct {
                Some(b) => ssd_line.push(Span::new(format!("{b:>3.0}%"), busy_color)),
                None => ssd_line.push(Span::new(" --%".to_string(), label_color)),
            }
        }
        _ => ssd_line.push(Span::new("R --  W --   --%".to_string(), label_color)),
    }

    vec![gpu_line, cpu_line, ram_line, ssd_line]
}

pub fn lines_to_plain(lines: &[Line]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        for sp in line {
            out.push_str(&sp.text);
        }
    }
    out
}
