//! BGRA <-> YUV420 (NV12 / I420) conversion helpers for Android MediaCodec buffers.

pub const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
pub const COLOR_FORMAT_YUV420_SEMIPLANAR: i32 = 21;

pub(crate) fn bgra_to_yuv420(
    bgra: &[u8],
    width: usize,
    height: usize,
    color_format: i32,
    out: &mut [u8],
) -> usize {
    let y_size = width * height;
    let uv_size = (width / 2) * (height / 2);
    let total = y_size + uv_size * 2;
    let dst = &mut out[..total];
    let (y_plane, uv_planes) = dst.split_at_mut(y_size);
    let semi_planar = color_format == COLOR_FORMAT_YUV420_SEMIPLANAR;

    for y in 0..height {
        let row = &bgra[y * width * 4..(y + 1) * width * 4];
        let y_row = &mut y_plane[y * width..(y + 1) * width];
        for x in 0..width {
            let p = &row[x * 4..x * 4 + 4];
            let (b, g, r) = (p[0] as i32, p[1] as i32, p[2] as i32);
            let luma = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
            y_row[x] = luma.clamp(0, 255) as u8;
        }
    }

    let half_w = width / 2;
    let half_h = height / 2;
    for cy in 0..half_h {
        let y0 = cy * 2 * width * 4;
        let y1 = (cy * 2 + 1) * width * 4;
        for cx in 0..half_w {
            let x0 = cx * 2 * 4;
            let (mut sum_r, mut sum_g, mut sum_b) = (0i32, 0i32, 0i32);
            for base in [y0 + x0, y0 + x0 + 4, y1 + x0, y1 + x0 + 4] {
                sum_b += bgra[base] as i32;
                sum_g += bgra[base + 1] as i32;
                sum_r += bgra[base + 2] as i32;
            }
            let (r, g, b) = (sum_r >> 2, sum_g >> 2, sum_b >> 2);
            let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128).clamp(0, 255) as u8;
            let idx = cy * half_w + cx;
            if semi_planar {
                uv_planes[idx * 2] = u;
                uv_planes[idx * 2 + 1] = v;
            } else {
                uv_planes[idx] = u;
                uv_planes[uv_size + idx] = v;
            }
        }
    }
    total
}

pub(crate) fn yuv420_to_bgra(
    src: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice_height: usize,
    color_format: i32,
) -> Vec<u8> {
    let mut bgra = vec![255u8; width * height * 4];
    let uv_offset = stride.saturating_mul(slice_height);
    if uv_offset >= src.len() {
        return bgra;
    }
    let semi_planar = color_format != COLOR_FORMAT_YUV420_PLANAR;
    let uv_stride = if semi_planar {
        stride
    } else {
        (stride + 1) / 2
    };
    let v_offset = uv_offset + uv_stride.saturating_mul((slice_height + 1) / 2);

    for y in 0..height {
        let y_row_off = y * stride;
        let cy = y / 2;
        for x in 0..width {
            let y_val = *src.get(y_row_off + x).unwrap_or(&16) as i32 - 16;
            let cx = x / 2;
            let (u_raw, v_raw) = if semi_planar {
                let off = uv_offset + cy * uv_stride + cx * 2;
                (
                    *src.get(off).unwrap_or(&128) as i32,
                    *src.get(off + 1).unwrap_or(&128) as i32,
                )
            } else {
                (
                    *src.get(uv_offset + cy * uv_stride + cx).unwrap_or(&128) as i32,
                    *src.get(v_offset + cy * uv_stride + cx).unwrap_or(&128) as i32,
                )
            };
            let d = u_raw - 128;
            let e = v_raw - 128;
            let c = y_val.max(0) * 298;
            let r = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;
            let dst = (y * width + x) * 4;
            bgra[dst] = b;
            bgra[dst + 1] = g;
            bgra[dst + 2] = r;
            bgra[dst + 3] = 255;
        }
    }
    bgra
}
