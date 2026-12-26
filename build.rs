//! Gives the Windows program its icon, which Explorer, the Start menu, and the
//! taskbar read from the file itself.
#[cfg(windows)]
#[path = "src/icon.rs"]
mod icon;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    let path = std::path::Path::new(&std::env::var("OUT_DIR").expect("set by cargo")).join("icon.ico");
    std::fs::write(&path, ico(&[16, 20, 24, 32, 40, 48, 64, 256]))?;
    winresource::WindowsResource::new().set_icon(&path.to_string_lossy()).compile()
}
/// The Windows icon format: a list of sizes, then each as a bitmap.
#[cfg(windows)]
fn ico(sizes: &[usize]) -> Vec<u8> {
    let mut list = [0u16, 1, sizes.len() as u16].map(u16::to_le_bytes).concat();
    let mut images = Vec::new();
    for &size in sizes {
        // Rows run upwards, and an unused one-bit mask follows the colours.
        let mask = size.div_ceil(32) * 4 * size;
        let start = 6 + 16 * sizes.len() + images.len();
        images
            .extend([40, size as u32, size as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].map(u32::to_le_bytes).concat());
        for row in icon::pixels(size).chunks(size * 4).rev() {
            images.extend(row.chunks(4).flat_map(|dot| [dot[2], dot[1], dot[0], dot[3]]));
        }
        images.extend(vec![0; mask]);
        let length = 40 + size * size * 4 + mask;
        // A side of 256 is written as 0.
        list.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        list.extend([length as u32, start as u32].map(u32::to_le_bytes).concat());
    }
    list.extend(images);
    list
}
