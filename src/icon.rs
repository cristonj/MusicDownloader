//! A plain down arrow, to tell the app apart in the taskbar. Drawn here once,
//! for the window and, by build.rs, for the program file.

/// A square of red, green, blue, and opacity bytes.
pub fn pixels(size: usize) -> Vec<u8> {
    const FINE: usize = 4;
    let scale = 32.0 / (size * FINE) as f32;
    let filled = |x: usize, y: usize| {
        let (across, y) = (((x as f32 + 0.5) * scale - 16.0).abs(), (y as f32 + 0.5) * scale);
        let stem = (2.5..15.0).contains(&y) && across < 3.0;
        let head = (13.0..24.0).contains(&y) && across < 24.0 - y;
        let tray = (26.5..30.0).contains(&y) && across < 12.5;
        stem || head || tray
    };
    let mut rgba = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let inside = (0..FINE * FINE).filter(|part| filled(x * FINE + part % FINE, y * FINE + part / FINE)).count();
            rgba.extend([58, 134, 230, (inside * 255 / (FINE * FINE)) as u8]);
        }
    }
    rgba
}
