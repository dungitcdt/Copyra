//! Puts the icon and version details into the executable.

use std::path::Path;

#[path = "src/icon.rs"]
mod icon;

/// An `.ico` file with one uncompressed 32-bit image per size.
fn ico(sizes: &[usize]) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for &size in sizes {
        // One transparency bit per pixel, rows padded to 32 bits; left empty
        // because the alpha channel decides.
        let mask = size.div_ceil(32) * 4 * size;
        let length = 40 + size * size * 4 + mask;
        let offset = 6 + 16 * sizes.len() + images.len();
        // 256 is written as 0.
        out.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((length as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());

        images.extend(40u32.to_le_bytes());
        images.extend((size as u32).to_le_bytes());
        // Twice the height, for the image and its mask.
        images.extend((2 * size as u32).to_le_bytes());
        images.extend([1, 0, 32, 0]);
        images.extend([0; 24]);
        for row in icon::draw(size).chunks(size * 4).rev() {
            for p in row.chunks(4) {
                images.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        images.resize(images.len() + mask, 0);
    }
    out.extend(images);
    out
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/icon.rs");
    let file = Path::new(&std::env::var("OUT_DIR").unwrap()).join("copyra.ico");
    std::fs::write(&file, ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();
    winresource::WindowsResource::new()
        .set_icon(file.to_str().unwrap())
        .set("FileDescription", "Copyra")
        .set("ProductName", "Copyra")
        .compile()
        .unwrap();
}
