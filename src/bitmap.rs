pub fn read_rgba(png: &[u8]) -> anyhow::Result<(png::OutputInfo, Vec<u8>)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info()?;
    let mut source = vec![0; reader.output_buffer_size().unwrap_or_default()];
    let info = reader.next_frame(&mut source)?;
    anyhow::ensure!(
        info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
        "The image must be 8-bit RGBA"
    );
    Ok((info, source))
}

/// Average in premultiplied alpha to keep the edges of transparent art clean.
pub fn square(png: &[u8], size: usize) -> anyhow::Result<Vec<u8>> {
    let (info, source) = read_rgba(png)?;
    let (w, h) = (info.width as usize, info.height as usize);
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let rows = y * h / size..((y + 1) * h).div_ceil(size);
            let columns = x * w / size..((x + 1) * w).div_ceil(size);
            let area = (rows.len() * columns.len()) as f32;
            let mut sum = [0.; 4];
            for row in rows {
                for p in source[(row * w + columns.start) * 4..][..columns.len() * 4].chunks(4) {
                    let a = p[3] as f32 / 255.;
                    for k in 0..3 {
                        sum[k] += p[k] as f32 * a;
                    }
                    sum[3] += a;
                }
            }
            let a = sum[3].max(1e-6);
            out.extend([sum[0] / a, sum[1] / a, sum[2] / a].map(|v| v.round() as u8));
            out.push((sum[3] / area * 255.).round() as u8);
        }
    }
    Ok(out)
}
