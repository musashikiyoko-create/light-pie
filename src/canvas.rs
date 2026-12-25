use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, BitBlt, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, GetDC,
    GetTextExtentPoint32W, GdiFlush, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS, ReleaseDC,
    SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{PCWSTR, Result as WinResult};

use crate::config::Rgba;

/// Software 32-bit premultiplied BGRA canvas backed by a GDI DIB section.
pub struct Canvas {
    mem_dc: HDC,
    dib: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    pub phys_w: i32,
    pub phys_h: i32,

    scratch_dc: HDC,
    scratch_dib: HBITMAP,
    scratch_old: HGDIOBJ,
    scratch_bits: *mut u32,
    scratch_w: i32,
    scratch_h: i32,

    gamma_lut: [u8; 256],
}

impl Canvas {
    pub fn new(init_scratch_w: i32, init_scratch_h: i32) -> WinResult<Self> {
        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            let scratch_dc = CreateCompatibleDC(Some(screen_dc));
            ReleaseDC(None, screen_dc);

            let _ = SetBkMode(scratch_dc, TRANSPARENT);
            let _ = SetTextColor(scratch_dc, COLORREF(0x00FF_FFFF));

            let mut gamma_lut = [0u8; 256];
            for (i, slot) in gamma_lut.iter_mut().enumerate() {
                *slot = ((i as f32 / 255.0).powf(0.84) * 255.0).round() as u8;
            }

            let mut canvas = Self {
                mem_dc,
                dib: HBITMAP::default(),
                old_obj: HGDIOBJ::default(),
                bits: std::ptr::null_mut(),
                phys_w: 0,
                phys_h: 0,
                scratch_dc,
                scratch_dib: HBITMAP::default(),
                scratch_old: HGDIOBJ::default(),
                scratch_bits: std::ptr::null_mut(),
                scratch_w: 0,
                scratch_h: 0,
                gamma_lut,
            };
            canvas.ensure_scratch(init_scratch_w, init_scratch_h)?;
            Ok(canvas)
        }
    }

    pub fn ensure_size(&mut self, width: i32, height: i32) -> WinResult<()> {
        let w = width.max(1);
        let h = height.max(1);
        if self.phys_w == w && self.phys_h == h && !self.dib.0.is_null() {
            return Ok(());
        }
        unsafe {
            if !self.dib.0.is_null() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(HGDIOBJ(self.dib.0));
                self.dib = HBITMAP::default();
                self.bits = std::ptr::null_mut();
            }
            let (dib, bits) = create_top_down_dib(self.mem_dc, w, h)?;
            self.old_obj = SelectObject(self.mem_dc, HGDIOBJ(dib.0));
            self.dib = dib;
            self.bits = bits;
            self.phys_w = w;
            self.phys_h = h;
        }
        Ok(())
    }

    fn ensure_scratch(&mut self, min_w: i32, min_h: i32) -> WinResult<()> {
        if self.scratch_w >= min_w && self.scratch_h >= min_h && !self.scratch_dib.0.is_null() {
            return Ok(());
        }
        let nw = min_w.max(self.scratch_w).max(512);
        let nh = min_h.max(self.scratch_h).max(64);
        unsafe {
            if !self.scratch_dib.0.is_null() {
                SelectObject(self.scratch_dc, self.scratch_old);
                let _ = DeleteObject(HGDIOBJ(self.scratch_dib.0));
                self.scratch_dib = HBITMAP::default();
                self.scratch_bits = std::ptr::null_mut();
            }
            let (dib, bits) = create_top_down_dib(self.scratch_dc, nw, nh)?;
            self.scratch_old = SelectObject(self.scratch_dc, HGDIOBJ(dib.0));
            self.scratch_dib = dib;
            self.scratch_bits = bits;
            self.scratch_w = nw;
            self.scratch_h = nh;
            let _ = SetBkMode(self.scratch_dc, TRANSPARENT);
            let _ = SetTextColor(self.scratch_dc, COLORREF(0x00FF_FFFF));
        }
        Ok(())
    }

    pub fn is_ready(&self) -> bool {
        self.phys_w > 0 && self.phys_h > 0 && !self.bits.is_null()
    }

    pub fn clear(&mut self, premul_bgra: u32) {
        if !self.is_ready() {
            return;
        }
        let total = (self.phys_w as usize) * (self.phys_h as usize);
        unsafe {
            std::slice::from_raw_parts_mut(self.bits, total).fill(premul_bgra);
        }
    }

    pub fn blit_to(&self, target_hdc: HDC) {
        if self.phys_w <= 0 || self.phys_h <= 0 || self.dib.0.is_null() {
            return;
        }
        unsafe {
            let _ = BitBlt(
                target_hdc,
                0,
                0,
                self.phys_w,
                self.phys_h,
                Some(self.mem_dc),
                0,
                0,
                SRCCOPY,
            );
        }
    }

    /// Presents this premultiplied BGRA surface directly to a WS_EX_LAYERED window.
    pub fn present_layered(&self, hwnd: HWND, win_x: i32, win_y: i32) {
        if self.phys_w <= 0 || self.phys_h <= 0 || self.dib.0.is_null() {
            return;
        }
        let dst_pt = POINT { x: win_x, y: win_y };
        let src_pt = POINT { x: 0, y: 0 };
        let sz = SIZE {
            cx: self.phys_w,
            cy: self.phys_h,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let screen_dc = GetDC(None);
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                Some(&dst_pt),
                Some(&sz),
                Some(self.mem_dc),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen_dc);
        }
    }

    pub fn fill_rect(&mut self, l: f32, t: f32, r: f32, b: f32, col: Rgba, scale: f32) {
        if col.a == 0 || !self.is_ready() {
            return;
        }
        let x0 = (l * scale).floor().max(0.0) as i32;
        let y0 = (t * scale).floor().max(0.0) as i32;
        let x1 = (r * scale).ceil().min(self.phys_w as f32) as i32;
        let y1 = (b * scale).ceil().min(self.phys_h as f32) as i32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let w = self.phys_w as usize;
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, w * self.phys_h as usize) };
        for y in y0..y1 {
            let row = (y as usize) * w;
            for x in x0..x1 {
                let idx = row + x as usize;
                buf[idx] = src_over(buf[idx], col.r, col.g, col.b, col.a);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect(
        &mut self,
        l: f32,
        t: f32,
        r: f32,
        b: f32,
        radius: f32,
        col: Rgba,
        scale: f32,
    ) {
        if col.a == 0 || !self.is_ready() {
            return;
        }
        let pl = l * scale;
        let pt = t * scale;
        let pr = r * scale;
        let pb = b * scale;
        let hw = (pr - pl) * 0.5;
        let hh = (pb - pt) * 0.5;
        if hw <= 0.0 || hh <= 0.0 {
            return;
        }
        let rad = (radius * scale).min(hw).min(hh);
        let cx = pl + hw;
        let cy = pt + hh;
        let x0 = (pl.floor() as i32 - 1).max(0);
        let y0 = (pt.floor() as i32 - 1).max(0);
        let x1 = (pr.ceil() as i32 + 1).min(self.phys_w);
        let y1 = (pb.ceil() as i32 + 1).min(self.phys_h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let w = self.phys_w as usize;
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, w * self.phys_h as usize) };
        let ix = hw - rad;
        let iy = hh - rad;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - iy;
            let row = (py as usize) * w;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - ix;
                let dist = if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy) - rad
                } else {
                    dx.max(dy) - rad
                };
                if dist >= 0.5 {
                    continue;
                }
                let eff_a = if dist <= -0.5 {
                    col.a
                } else {
                    (col.a as f32 * (0.5 - dist).clamp(0.0, 1.0) + 0.5) as u8
                };
                if eff_a > 0 {
                    let idx = row + px as usize;
                    buf[idx] = src_over(buf[idx], col.r, col.g, col.b, eff_a);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect(
        &mut self,
        l: f32,
        t: f32,
        r: f32,
        b: f32,
        radius: f32,
        thickness: f32,
        col: Rgba,
        scale: f32,
    ) {
        if col.a == 0 || !self.is_ready() {
            return;
        }
        let pl = l * scale;
        let pt = t * scale;
        let pr = r * scale;
        let pb = b * scale;
        let hw = (pr - pl) * 0.5;
        let hh = (pb - pt) * 0.5;
        if hw <= 0.0 || hh <= 0.0 {
            return;
        }
        let rad = (radius * scale).min(hw).min(hh);
        let th = (thickness * scale).max(1.0);
        let cx = pl + hw;
        let cy = pt + hh;
        let x0 = (pl.floor() as i32 - 2).max(0);
        let y0 = (pt.floor() as i32 - 2).max(0);
        let x1 = (pr.ceil() as i32 + 2).min(self.phys_w);
        let y1 = (pb.ceil() as i32 + 2).min(self.phys_h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let w = self.phys_w as usize;
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, w * self.phys_h as usize) };
        let ix = hw - rad;
        let iy = hh - rad;
        let half_th = th * 0.5;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - iy;
            let row = (py as usize) * w;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - ix;
                let dist = if dx > 0.0 && dy > 0.0 {
                    dx.hypot(dy) - rad
                } else {
                    dx.max(dy) - rad
                };
                let sdist = (dist + half_th).abs() - half_th;
                if sdist >= 0.5 {
                    continue;
                }
                let eff_a = if sdist <= -0.5 {
                    col.a
                } else {
                    (col.a as f32 * (0.5 - sdist).clamp(0.0, 1.0) + 0.5) as u8
                };
                if eff_a > 0 {
                    let idx = row + px as usize;
                    buf[idx] = src_over(buf[idx], col.r, col.g, col.b, eff_a);
                }
            }
        }
    }

    /// Bilinearly scales and blends a premultiplied BGRA bitmap (e.g. a 48x48 app icon).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_bgra_scaled(
        &mut self,
        src: &[u32],
        sw: i32,
        sh: i32,
        lx: f32,
        ly: f32,
        lw: f32,
        lh: f32,
        scale: f32,
    ) {
        if sw <= 0 || sh <= 0 || lw <= 0.0 || lh <= 0.0 || !self.is_ready() {
            return;
        }
        let pl = lx * scale;
        let pt = ly * scale;
        let pw = (lw * scale).max(1.0);
        let ph = (lh * scale).max(1.0);

        let x0 = pl.floor().max(0.0) as i32;
        let y0 = pt.floor().max(0.0) as i32;
        let x1 = (pl + pw).ceil().min(self.phys_w as f32) as i32;
        let y1 = (pt + ph).ceil().min(self.phys_h as f32) as i32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let dst_w = self.phys_w as usize;
        let dst =
            unsafe { std::slice::from_raw_parts_mut(self.bits, dst_w * self.phys_h as usize) };
        let swu = sw as usize;
        let max_sx = (sw - 1) as f32;
        let max_sy = (sh - 1) as f32;

        for dy in y0..y1 {
            let v = ((dy as f32 + 0.5 - pt) / ph) * (sh as f32) - 0.5;
            let sy = v.clamp(0.0, max_sy);
            let sy0 = sy.floor() as usize;
            let sy1 = (sy0 + 1).min((sh - 1) as usize);
            let fy = sy - sy0 as f32;
            let drow = (dy as usize) * dst_w;

            for dx in x0..x1 {
                let u = ((dx as f32 + 0.5 - pl) / pw) * (sw as f32) - 0.5;
                let sx = u.clamp(0.0, max_sx);
                let sx0 = sx.floor() as usize;
                let sx1 = (sx0 + 1).min((sw - 1) as usize);
                let fx = sx - sx0 as f32;

                let p00 = src[sy0 * swu + sx0];
                let p10 = src[sy0 * swu + sx1];
                let p01 = src[sy1 * swu + sx0];
                let p11 = src[sy1 * swu + sx1];

                if (p00 | p10 | p01 | p11) == 0 {
                    continue;
                }

                let w00 = (1.0 - fx) * (1.0 - fy);
                let w10 = fx * (1.0 - fy);
                let w01 = (1.0 - fx) * fy;
                let w11 = fx * fy;

                let sa = ((((p00 >> 24) & 0xFF) as f32) * w00
                    + (((p10 >> 24) & 0xFF) as f32) * w10
                    + (((p01 >> 24) & 0xFF) as f32) * w01
                    + (((p11 >> 24) & 0xFF) as f32) * w11
                    + 0.5) as u32;
                if sa == 0 {
                    continue;
                }
                let sr = ((((p00 >> 16) & 0xFF) as f32) * w00
                    + (((p10 >> 16) & 0xFF) as f32) * w10
                    + (((p01 >> 16) & 0xFF) as f32) * w01
                    + (((p11 >> 16) & 0xFF) as f32) * w11
                    + 0.5) as u32;
                let sg = ((((p00 >> 8) & 0xFF) as f32) * w00
                    + (((p10 >> 8) & 0xFF) as f32) * w10
                    + (((p01 >> 8) & 0xFF) as f32) * w01
                    + (((p11 >> 8) & 0xFF) as f32) * w11
                    + 0.5) as u32;
                let sb = (((p00 & 0xFF) as f32) * w00
                    + ((p10 & 0xFF) as f32) * w10
                    + ((p01 & 0xFF) as f32) * w01
                    + ((p11 & 0xFF) as f32) * w11
                    + 0.5) as u32;

                let idx = drow + dx as usize;
                dst[idx] = src_over_premul(dst[idx], sr.min(sa), sg.min(sa), sb.min(sa), sa.min(255));
            }
        }
    }

    /// Draws an Argus-style filled sparkline graph (soft translucent fill + crisp anti-aliased top stroke).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_sparkline(
        &mut self,
        lx: f32,
        ly: f32,
        lw: f32,
        lh: f32,
        samples: &[f32],
        max_val: f32,
        line_col: Rgba,
        scale: f32,
    ) {
        if samples.len() < 2 || lw <= 2.0 || lh <= 2.0 || !self.is_ready() {
            return;
        }
        let x0 = (lx * scale).floor().max(0.0) as i32;
        let y0 = (ly * scale).floor().max(0.0) as i32;
        let x1 = ((lx + lw) * scale).ceil().min(self.phys_w as f32) as i32;
        let y1 = ((ly + lh) * scale).ceil().min(self.phys_h as f32) as i32;
        if x1 <= x0 + 1 || y1 <= y0 + 1 {
            return;
        }

        let pw = (x1 - x0) as f32;
        let ph = (y1 - y0) as f32;
        let max_v = max_val.max(1.0);
        let n = samples.len();
        let w = self.phys_w as usize;
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, w * self.phys_h as usize) };
        let stroke_half = (0.85 * scale).max(0.8);

        for px in x0..x1 {
            let t = ((px - x0) as f32 / (pw - 1.0).max(1.0)) * ((n - 1) as f32);
            let i0 = (t.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = t - i0 as f32;
            let val = samples[i0] * (1.0 - frac) + samples[i1] * frac;
            let norm = (val / max_v).clamp(0.0, 1.0);
            let curve_y = y1 as f32 - 1.0 - norm * (ph - 2.0);

            for py in y0..y1 {
                let pf = py as f32 + 0.5;
                let dist = (pf - curve_y).abs();
                let idx = (py as usize) * w + (px as usize);
                if dist <= stroke_half + 0.7 {
                    let cov = ((stroke_half + 0.7 - dist) / 1.2).clamp(0.0, 1.0);
                    let a = (line_col.a as f32 * cov + 0.5) as u8;
                    if a > 0 {
                        buf[idx] = src_over(buf[idx], line_col.r, line_col.g, line_col.b, a);
                    }
                } else if pf > curve_y {
                    // Subtle vertical gradient fill beneath the curve
                    let depth = ((y1 as f32 - pf) / ph).clamp(0.0, 1.0);
                    let a = (16.0 + depth * 42.0) as u8;
                    buf[idx] = src_over(buf[idx], line_col.r, line_col.g, line_col.b, a);
                }
            }
        }
    }

    pub fn measure_text(&self, text: &str, font: HFONT, scale: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let prev = SelectObject(self.scratch_dc, HGDIOBJ(font.0));
            let mut sz = SIZE::default();
            let ok = GetTextExtentPoint32W(self.scratch_dc, &wide, &mut sz).as_bool();
            SelectObject(self.scratch_dc, prev);
            if ok {
                (sz.cx as f32 / scale).ceil()
            } else {
                (text.chars().count() as f32) * 7.0
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        text: &str,
        font: HFONT,
        lx: f32,
        ly: f32,
        lw: f32,
        lh: f32,
        color: Rgba,
        center_x: bool,
        trim_ellipsis: bool,
        scale: f32,
    ) {
        if text.is_empty() || lw <= 0.0 || lh <= 0.0 || color.a == 0 || !self.is_ready() {
            return;
        }
        let px = (lx * scale).round() as i32;
        let py = (ly * scale).round() as i32;
        let pw = (lw * scale).ceil().max(1.0) as i32;
        let ph = (lh * scale).ceil().max(1.0) as i32;

        if self.ensure_scratch(pw, ph).is_err() {
            return;
        }

        let sw = self.scratch_w as usize;
        let sbuf = unsafe {
            std::slice::from_raw_parts_mut(self.scratch_bits, sw * self.scratch_h as usize)
        };
        for sy in 0..(ph as usize) {
            let start = sy * sw;
            sbuf[start..start + pw as usize].fill(0);
        }

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: pw,
            bottom: ph,
        };
        let mut flags = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;
        flags |= if center_x { DT_CENTER } else { DT_LEFT };
        if trim_ellipsis {
            flags |= DT_END_ELLIPSIS;
        }

        unsafe {
            let prev = SelectObject(self.scratch_dc, HGDIOBJ(font.0));
            let _ = DrawTextW(self.scratch_dc, &mut wide, &mut rc, flags);
            let _ = GdiFlush();
            SelectObject(self.scratch_dc, prev);
        }

        let mw = self.phys_w as usize;
        let mbuf = unsafe { std::slice::from_raw_parts_mut(self.bits, mw * self.phys_h as usize) };
        let sbuf = unsafe {
            std::slice::from_raw_parts(self.scratch_bits, sw * self.scratch_h as usize)
        };
        let use_gamma = !color.is_dark();
        let base_a = color.a as u32;

        for sy in 0..ph {
            let dy = py + sy;
            if dy < 0 || dy >= self.phys_h {
                continue;
            }
            let srow = (sy as usize) * sw;
            let drow = (dy as usize) * mw;
            for sx in 0..pw {
                let raw_cov = ((sbuf[srow + sx as usize] >> 8) & 0xFF) as usize;
                if raw_cov == 0 {
                    continue;
                }
                let dx = px + sx;
                if dx < 0 || dx >= self.phys_w {
                    continue;
                }
                let cov = if use_gamma {
                    self.gamma_lut[raw_cov] as u32
                } else {
                    raw_cov as u32
                };
                let eff_a = ((base_a * cov + 127) / 255) as u8;
                if eff_a > 0 {
                    let idx = drow + dx as usize;
                    mbuf[idx] = src_over(mbuf[idx], color.r, color.g, color.b, eff_a);
                }
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.dib.0.is_null() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(HGDIOBJ(self.dib.0));
            }
            if !self.mem_dc.0.is_null() {
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.scratch_dib.0.is_null() {
                SelectObject(self.scratch_dc, self.scratch_old);
                let _ = DeleteObject(HGDIOBJ(self.scratch_dib.0));
            }
            if !self.scratch_dc.0.is_null() {
                let _ = DeleteDC(self.scratch_dc);
            }
        }
    }
}

#[inline(always)]
pub fn src_over(dst: u32, r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 0 {
        return dst;
    }
    if a == 255 {
        return (255u32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    }
    let sa = a as u32;
    let sr = (r as u32 * sa + 127) / 255;
    let sg = (g as u32 * sa + 127) / 255;
    let sb = (b as u32 * sa + 127) / 255;
    src_over_premul(dst, sr, sg, sb, sa)
}

#[inline(always)]
pub fn src_over_premul(dst: u32, sr: u32, sg: u32, sb: u32, sa: u32) -> u32 {
    if sa == 0 {
        return dst;
    }
    if sa >= 255 {
        return (255u32 << 24) | (sr.min(255) << 16) | (sg.min(255) << 8) | sb.min(255);
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let oa = (sa + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(oa);
    let og = (sg + (dg * inv + 127) / 255).min(oa);
    let ob = (sb + (db * inv + 127) / 255).min(oa);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

pub fn make_font(face: &str, dip_size: f32, scale: f32, weight: i32) -> HFONT {
    let height = -((dip_size * scale).round() as i32).max(8);
    let wide: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(wide.as_ptr()),
        )
    }
}

pub fn resolve_gdi_ui_face(configured: &str, semibold: bool) -> String {
    if configured.eq_ignore_ascii_case("Segoe UI Variable") {
        if semibold {
            "Segoe UI Variable Text Semibold".into()
        } else {
            "Segoe UI Variable Text".into()
        }
    } else {
        configured.to_string()
    }
}

unsafe fn create_top_down_dib(dc: HDC, w: i32, h: i32) -> WinResult<(HBITMAP, *mut u32)> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let dib = unsafe { CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
    Ok((dib, bits as *mut u32))
}
