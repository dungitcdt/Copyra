// The app icon, drawn in code. Shared with `build.rs`, so it stands alone.

/// RGBA pixels of two overlapping sheets on a rounded tile, antialiased by
/// supersampling.
pub fn draw(size: usize) -> Vec<u8> {
    const SUB: usize = 4;
    let inside = |x: f32, y: f32, [l, t, r, b]: [f32; 4], radius: f32| {
        let dx = (l + radius - x).max(x - (r - radius)).max(0.0);
        let dy = (t + radius - y).max(y - (b - radius)).max(0.0);
        x >= l && x <= r && y >= t && y <= b && dx.hypot(dy) <= radius
    };
    let scale = 64.0 / size as f32;
    let mut rgba = Vec::with_capacity(size * size * 4);
    for i in 0..size * size {
        let mut sum = [0u32; 4];
        for s in 0..SUB * SUB {
            let x = ((i % size) as f32 + ((s % SUB) as f32 + 0.5) / SUB as f32) * scale;
            let y = ((i / size) as f32 + ((s / SUB) as f32 + 0.5) / SUB as f32) * scale;
            let color: [u32; 3] = if inside(x, y, [25.0, 24.0, 49.0, 52.0], 4.0) {
                [46, 230, 197]
            } else if inside(x, y, [22.0, 21.0, 52.0, 55.0], 6.0) {
                [43, 43, 45]
            } else if inside(x, y, [15.0, 12.0, 39.0, 40.0], 4.0) {
                [240, 240, 242]
            } else if inside(x, y, [1.0, 1.0, 63.0, 63.0], 14.0) {
                [43, 43, 45]
            } else {
                continue;
            };
            for c in 0..3 {
                sum[c] += color[c];
            }
            sum[3] += 1;
        }
        let hits = sum[3].max(1);
        rgba.extend([sum[0] / hits, sum[1] / hits, sum[2] / hits].map(|c| c as u8));
        rgba.push((sum[3] * 255 / (SUB * SUB) as u32) as u8);
    }
    rgba
}
