//! Minimal binary PPM (P6) writer: `P6\n<w> <h>\n255\n` + RGB bytes.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::render::unpack;

/// Encode pixels (`0x00RRGGBB`) as a P6 PPM image.
pub fn encode_ppm(w: u32, h: u32, px: &[u32]) -> Vec<u8> {
    let header = format!("P6\n{} {}\n255\n", w, h);
    let mut out = Vec::with_capacity(header.len() + px.len() * 3);
    out.extend_from_slice(header.as_bytes());
    for &p in px {
        let (r, g, b) = unpack(p);
        out.push(r);
        out.push(g);
        out.push(b);
    }
    out
}

/// Write a P6 PPM image to `path`.
pub fn write_ppm(path: &Path, w: u32, h: u32, px: &[u32]) -> io::Result<()> {
    let file = File::create(path)?;
    let mut wtr = BufWriter::new(file);
    wtr.write_all(&encode_ppm(w, h, px))?;
    wtr.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::pack;

    #[test]
    fn ppm_header_and_payload() {
        let px = [pack(1, 2, 3), pack(250, 0, 128), pack(0, 255, 0), pack(9, 9, 9)];
        let bytes = encode_ppm(2, 2, &px);
        let header = b"P6\n2 2\n255\n";
        assert!(bytes.starts_with(header));
        assert_eq!(bytes.len(), header.len() + 2 * 2 * 3);
        assert_eq!(&bytes[header.len()..header.len() + 3], &[1, 2, 3]);
        assert_eq!(&bytes[header.len() + 3..header.len() + 6], &[250, 0, 128]);
    }

    #[test]
    fn write_ppm_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("tadterm-ppm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.ppm");
        let px = vec![pack(16, 18, 20); 3 * 2];
        write_ppm(&path, 3, 2, &px).unwrap();
        let data = std::fs::read(&path).unwrap();
        assert!(data.starts_with(b"P6\n3 2\n255\n"));
        assert_eq!(data.len(), 11 + 18);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
