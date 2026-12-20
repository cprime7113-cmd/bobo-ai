use std::{env, fs, io::Cursor, path::PathBuf};

// An original geometric chart tile; no prebuilt artwork is included.
fn neutral_icon() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    const SIDES: [u8; 10] = [16, 20, 24, 28, 32, 36, 40, 48, 56, 64];
    let mut frames = Vec::new();
    for side in SIDES {
        let n = usize::from(side);
        let mut rgba = Vec::with_capacity(n * n * 4);
        for y in 0..n {
            for x in 0..n {
                let u = x * 32 / n;
                let v = y * 32 / n;
                let tile = (3..29).contains(&u) && (3..29).contains(&v)
                    && ((5..27).contains(&u) || (5..27).contains(&v));
                let bar = ((8..11).contains(&u) && (17..23).contains(&v))
                    || ((14..17).contains(&u) && (13..23).contains(&v))
                    || ((20..23).contains(&u) && (9..23).contains(&v));
                rgba.extend_from_slice(if !tile {
                    &[0, 0, 0, 0]
                } else if bar {
                    &[246, 186, 84, 255]
                } else {
                    &[34, 52, 75, 255]
                });
            }
        }
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(Cursor::new(&mut png), u32::from(side), u32::from(side));
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header()?.write_image_data(&rgba)?;
        frames.push(png);
    }
    let mut ico = vec![0, 0, 1, 0, SIDES.len() as u8, 0];
    let mut offset = 6 + 16 * SIDES.len() as u32;
    for (side, frame) in SIDES.into_iter().zip(&frames) {
        ico.extend_from_slice(&[side, side, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += frame.len() as u32;
    }
    for frame in frames {
        ico.extend_from_slice(&frame);
    }
    Ok(ico)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR ausente")?);
    let icon = out.join("bobo-neutral.ico");
    fs::write(&icon, neutral_icon()?)?;
    let icon = icon.to_str().ok_or("Caminho de recurso inválido")?;
    winresource::WindowsResource::new()
        .set_icon(icon)
        .set_icon_with_id(icon, "2")
        .set("ProductName", "Bobo AI")
        .set("FileDescription", "Assistente e Agente Local de Programação")
        .set("CompanyName", "Bobo AI")
        .set("FileVersion", env!("CARGO_PKG_VERSION"))
        .set("ProductVersion", env!("CARGO_PKG_VERSION"))
        .set("LegalCopyright", "Copyright © 2026 cprime7113-cmd")
        .compile()?;
    Ok(())
}
