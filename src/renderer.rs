use crate::audio::{AudioState, DeviceKind};
use crate::theme::{argb, Theme};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW,
    ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::Graphics::GdiPlus::{
    GdipAddPathArc, GdipAddPathLine, GdipClosePathFigure, GdipCreateBitmapFromHICON,
    GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
    GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDisposeImage, GdipDrawEllipse, GdipDrawImageRect, GdipDrawLine,
    GdipDrawPath, GdipDrawString, GdipFillEllipse, GdipFillPath, GdipGetImageGraphicsContext,
    GdipGraphicsClear, GdipSetCompositingMode, GdipSetCompositingQuality,
    GdipSetInterpolationMode, GdipSetPenEndCap, GdipSetPenLineJoin, GdipSetPenStartCap,
    GdipSetPixelOffsetMode, GdipSetSmoothingMode, GdipSetStringFormatAlign,
    GdipSetStringFormatFlags, GdipSetStringFormatLineAlign, GdipSetStringFormatTrimming,
    GdipSetTextRenderingHint, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput,
    CompositingModeSourceOver, CompositingQualityHighQuality, FillModeAlternate, FontStyleRegular,
    GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage, GpPath, GpPen, GpSolidFill,
    GpStringFormat, InterpolationModeHighQualityBicubic, LineCapRound, LineJoinRound,
    PixelOffsetModeHighQuality, RectF, SmoothingModeAntiAlias, StringAlignmentCenter,
    StringAlignmentFar, StringAlignmentNear, StringFormatFlagsNoWrap,
    StringTrimmingEllipsisCharacter, TextRenderingHintAntiAliasGridFit, UnitPixel,
};

// Standard GDI+ PixelFormat32bppPARGB: (11 | (32 << 8) | PixelFormatAlpha | PixelFormatPAlpha | PixelFormatGDI)
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;
pub const MAX_VISIBLE_DEVICES: usize = 6;
use windows::Win32::UI::WindowsAndMessaging::{
    GetIconInfo, UpdateLayeredWindow, HICON, ICONINFO, ULW_ALPHA,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTarget {
    Master,
    App(usize),
    DeviceHeader,
    DeviceItem(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct HitRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl HitRect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px <= self.x + self.w
            && py >= self.y
            && py <= self.y + self.h
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RowLayout {
    pub target: RowTarget,
    pub row_rect: HitRect,
    pub icon_rect: HitRect,
    pub track_rect: HitRect,
    pub hit_track_rect: HitRect,
}

pub struct RenderParams<'a> {
    pub hwnd: HWND,
    pub screen_x: i32,
    pub screen_y: i32,
    pub alpha: f32,
    pub scale: f32,
    pub theme: &'a Theme,
    pub state: &'a AudioState,
    pub hover_row: Option<RowTarget>,
    pub dragging_row: Option<RowTarget>,
    pub device_picker_open: bool,
    pub device_scroll: usize,
}

pub struct RenderResult {
    pub rows: Vec<RowLayout>,
    pub device_panel_rect: HitRect,
}

pub struct Renderer {
    token: usize,
}

impl Renderer {
    pub fn new() -> Result<Self, ()> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: false.into(),
            SuppressExternalCodecs: false.into(),
        };
        let mut token: usize = 0;
        let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
        if status.0 == 0 {
            Ok(Self { token })
        } else {
            Err(())
        }
    }

    pub fn compute_size(
        app_count: usize,
        device_count: usize,
        device_picker_open: bool,
        scale: f32,
    ) -> (i32, i32) {
        let shadow_pad = 14.0 * scale;
        let card_w = 344.0 * scale;
        let pad_v = 8.0 * scale;
        let master_h = 44.0 * scale;
        let app_divider_h = if app_count > 0 { 9.0 * scale } else { 0.0 };
        let app_h = 34.0 * scale;

        let dev_divider_h = 9.0 * scale;
        let dev_header_h = 32.0 * scale;
        let dev_list_extra = if device_picker_open && device_count > 0 {
            let visible = device_count.min(MAX_VISIBLE_DEVICES) as f32;
            let panel_pad = 4.0 * scale;
            let item_h = 30.0 * scale;
            let gap = 6.0 * scale;
            panel_pad * 2.0 + visible * item_h + gap
        } else {
            0.0
        };

        let card_h = pad_v
            + master_h
            + app_divider_h
            + (app_count as f32 * app_h)
            + dev_divider_h
            + dev_list_extra
            + dev_header_h
            + pad_v;

        let total_w = (card_w + shadow_pad * 2.0).ceil() as i32;
        let total_h = (card_h + shadow_pad * 2.0).ceil() as i32;
        (total_w, total_h)
    }

    pub fn render(&self, params: &RenderParams) -> RenderResult {
        let RenderParams {
            hwnd,
            screen_x,
            screen_y,
            alpha,
            scale,
            theme,
            state,
            hover_row,
            dragging_row,
            device_picker_open,
            ..
        } = *params;

        let (width, height) = Self::compute_size(
            state.apps.len(),
            state.devices.len(),
            device_picker_open,
            scale,
        );
        let mut rows = Vec::with_capacity(2 + state.apps.len() + MAX_VISIBLE_DEVICES);
        let mut device_panel_rect = HitRect::ZERO;

        let shadow_pad = 14.0 * scale;
        let card_x = shadow_pad;
        let card_y = shadow_pad;
        let card_w = width as f32 - shadow_pad * 2.0;
        let card_h = height as f32 - shadow_pad * 2.0;
        let radius = 11.0 * scale;

        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            if let Ok(dib) = dib {
                let old_bmp = SelectObject(mem_dc, dib);

                // Wrap the top-down DIBSection buffer directly in a 32bpp PARGB GpBitmap
                // so GDI+ writes true premultiplied alpha bytes for UpdateLayeredWindow.
                let mut gp_bmp: *mut GpBitmap = std::ptr::null_mut();
                let mut g: *mut GpGraphics = std::ptr::null_mut();
                if !bits.is_null()
                    && GdipCreateBitmapFromScan0(
                        width,
                        height,
                        width * 4,
                        PIXEL_FORMAT_32BPP_PARGB,
                        Some(bits as *const u8),
                        &mut gp_bmp,
                    )
                    .0 == 0
                    && !gp_bmp.is_null()
                    && GdipGetImageGraphicsContext(gp_bmp as *mut GpImage, &mut g).0 == 0
                    && !g.is_null()
                {
                    let _ = GdipGraphicsClear(g, 0x0000_0000);
                    let _ = GdipSetCompositingMode(g, CompositingModeSourceOver);
                    let _ = GdipSetCompositingQuality(g, CompositingQualityHighQuality);
                    let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
                    let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
                    let _ = GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
                    let _ = GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);

                    // Soft drop shadow layers
                    for i in 0..4 {
                        let spread = (4 - i) as f32 * 2.4 * scale;
                        let y_off = (4 - i) as f32 * 1.1 * scale;
                        let a = match i {
                            0 => 14,
                            1 => 22,
                            2 => 30,
                            _ => 38,
                        };
                        fill_round_rect(
                            g,
                            card_x - spread * 0.6,
                            card_y - spread * 0.3 + y_off,
                            card_w + spread * 1.2,
                            card_h + spread * 0.9,
                            radius + spread * 0.5,
                            argb(a, 0, 0, 0),
                        );
                    }

                    // Main rounded pill background + subtle border
                    fill_round_rect(g, card_x, card_y, card_w, card_h, radius, theme.bg);
                    draw_round_rect(
                        g,
                        HitRect {
                            x: card_x + 0.5,
                            y: card_y + 0.5,
                            w: card_w - 1.0,
                            h: card_h - 1.0,
                        },
                        radius - 0.5,
                        1.0,
                        theme.border,
                    );

                    // Fonts
                    let font_family = create_font_family();
                    let font_master = create_font(font_family, 15.0 * scale, FontStyleRegular);
                    let font_app = create_font(font_family, 12.0 * scale, FontStyleRegular);
                    let font_pct = create_font(font_family, 12.5 * scale, FontStyleRegular);
                    let font_device = create_font(font_family, 11.5 * scale, FontStyleRegular);

                    let fmt_left = create_string_format(
                        StringAlignmentNear,
                        StringAlignmentCenter,
                        true,
                    );
                    let fmt_right = create_string_format(
                        StringAlignmentFar,
                        StringAlignmentCenter,
                        false,
                    );

                    let pad_x = 14.0 * scale;
                    let pad_v = 8.0 * scale;
                    let mut cur_y = card_y + pad_v;

                    // === Row 0: Master Volume ===
                    let master_h = 44.0 * scale;
                    let master_row = HitRect {
                        x: card_x + 6.0 * scale,
                        y: cur_y,
                        w: card_w - 12.0 * scale,
                        h: master_h,
                    };
                    let master_hover =
                        hover_row == Some(RowTarget::Master) || dragging_row == Some(RowTarget::Master);
                    if master_hover {
                        fill_round_rect(
                            g,
                            master_row.x,
                            master_row.y,
                            master_row.w,
                            master_row.h,
                            7.0 * scale,
                            theme.row_hover,
                        );
                    }

                    let icon_box = 28.0 * scale;
                    let icon_x = card_x + pad_x;
                    let icon_y = cur_y + (master_h - icon_box) * 0.5;
                    let icon_rect = HitRect {
                        x: icon_x - 2.0 * scale,
                        y: icon_y - 2.0 * scale,
                        w: icon_box + 4.0 * scale,
                        h: icon_box + 4.0 * scale,
                    };

                    let pct_w = 34.0 * scale;
                    let pct_x = card_x + card_w - pad_x - pct_w;

                    let track_x = icon_x + icon_box + 10.0 * scale;
                    let track_w = (pct_x - 10.0 * scale) - track_x;
                    let track_h = 4.5 * scale;
                    let track_y = cur_y + (master_h - track_h) * 0.5;

                    let track_rect = HitRect {
                        x: track_x,
                        y: track_y,
                        w: track_w,
                        h: track_h,
                    };
                    let hit_track_rect = HitRect {
                        x: track_x - 6.0 * scale,
                        y: cur_y,
                        w: track_w + 12.0 * scale,
                        h: master_h,
                    };

                    let master_color = if state.master_muted {
                        theme.muted_bar
                    } else if master_hover {
                        theme.accent_hover.argb(255)
                    } else {
                        theme.accent.argb(255)
                    };

                    // Speaker icon (vector)
                    draw_speaker_icon(
                        g,
                        HitRect {
                            x: icon_x,
                            y: icon_y,
                            w: icon_box,
                            h: icon_box,
                        },
                        state.master_volume,
                        state.master_muted,
                        theme.text_primary,
                        scale,
                    );

                    // Slider track + active fill + optional hover thumb
                    draw_slider(
                        g,
                        track_rect,
                        state.master_volume,
                        master_color,
                        master_hover,
                        theme,
                        scale,
                    );

                    // Master volume number
                    let master_num = ((state.master_volume * 100.0).round() as i32).clamp(0, 100);
                    draw_text(
                        g,
                        &format!("{master_num}"),
                        font_master,
                        fmt_right,
                        RectF {
                            X: pct_x,
                            Y: cur_y,
                            Width: pct_w,
                            Height: master_h,
                        },
                        if state.master_muted {
                            theme.text_muted
                        } else {
                            theme.text_primary
                        },
                    );

                    rows.push(RowLayout {
                        target: RowTarget::Master,
                        row_rect: master_row,
                        icon_rect,
                        track_rect,
                        hit_track_rect,
                    });

                    cur_y += master_h;

                    // === Divider + App Mixer Rows ===
                    if !state.apps.is_empty() {
                        let div_y = cur_y + 4.5 * scale;
                        draw_line(
                            g,
                            card_x + pad_x,
                            div_y,
                            card_x + card_w - pad_x,
                            div_y,
                            1.0,
                            theme.divider,
                        );
                        cur_y += 9.0 * scale;

                        let app_h = 34.0 * scale;
                        let app_icon_size = 18.0 * scale;
                        let name_w = 88.0 * scale;

                        for (idx, app) in state.apps.iter().enumerate() {
                            let target = RowTarget::App(idx);
                            let row_rect = HitRect {
                                x: card_x + 6.0 * scale,
                                y: cur_y,
                                w: card_w - 12.0 * scale,
                                h: app_h,
                            };
                            let is_hover =
                                hover_row == Some(target) || dragging_row == Some(target);
                            if is_hover {
                                fill_round_rect(
                                    g,
                                    row_rect.x,
                                    row_rect.y,
                                    row_rect.w,
                                    row_rect.h,
                                    6.0 * scale,
                                    theme.row_hover,
                                );
                            }

                            let a_icon_x = card_x + pad_x + 4.0 * scale;
                            let a_icon_y = cur_y + (app_h - app_icon_size) * 0.5;
                            let a_icon_rect = HitRect {
                                x: a_icon_x - 4.0 * scale,
                                y: cur_y + 3.0 * scale,
                                w: app_icon_size + 8.0 * scale,
                                h: app_h - 6.0 * scale,
                            };

                            if let Some(hicon) = app.icon {
                                draw_hicon(g, hicon, a_icon_x, a_icon_y, app_icon_size);
                            } else {
                                draw_speaker_icon(
                                    g,
                                    HitRect {
                                        x: a_icon_x - 1.0 * scale,
                                        y: a_icon_y - 1.0 * scale,
                                        w: app_icon_size + 2.0 * scale,
                                        h: app_icon_size + 2.0 * scale,
                                    },
                                    app.volume,
                                    app.muted,
                                    theme.text_secondary,
                                    scale,
                                );
                            }

                            if app.muted {
                                // Subtle red-ish mute indicator badge on bottom-right of icon
                                let dot = 7.0 * scale;
                                fill_ellipse(
                                    g,
                                    a_icon_x + app_icon_size - dot * 0.65,
                                    a_icon_y + app_icon_size - dot * 0.65,
                                    dot,
                                    dot,
                                    argb(245, 224, 92, 92),
                                );
                            }

                            let name_x = a_icon_x + app_icon_size + 8.0 * scale;
                            let name_color = if app.muted {
                                theme.text_muted
                            } else {
                                theme.text_secondary
                            };
                            draw_text(
                                g,
                                &app.name,
                                font_app,
                                fmt_left,
                                RectF {
                                    X: name_x,
                                    Y: cur_y,
                                    Width: name_w,
                                    Height: app_h,
                                },
                                name_color,
                            );

                            let a_pct_w = 34.0 * scale;
                            let a_pct_x = card_x + card_w - pad_x - a_pct_w;
                            let a_track_x = name_x + name_w + 8.0 * scale;
                            let a_track_w = (a_pct_x - 8.0 * scale) - a_track_x;
                            let a_track_h = 4.0 * scale;
                            let a_track_y = cur_y + (app_h - a_track_h) * 0.5;

                            let a_track_rect = HitRect {
                                x: a_track_x,
                                y: a_track_y,
                                w: a_track_w,
                                h: a_track_h,
                            };
                            let a_hit_track_rect = HitRect {
                                x: a_track_x - 6.0 * scale,
                                y: cur_y,
                                w: a_track_w + 12.0 * scale,
                                h: app_h,
                            };

                            let fill_color = if app.muted {
                                theme.muted_bar
                            } else if is_hover {
                                theme.accent_hover.argb(255)
                            } else {
                                theme.accent.argb(225)
                            };

                            draw_slider(
                                g,
                                a_track_rect,
                                app.volume,
                                fill_color,
                                is_hover,
                                theme,
                                scale,
                            );

                            let pct = ((app.volume * 100.0).round() as i32).clamp(0, 100);
                            draw_text(
                                g,
                                &format!("{pct}"),
                                font_pct,
                                fmt_right,
                                RectF {
                                    X: a_pct_x,
                                    Y: cur_y,
                                    Width: a_pct_w,
                                    Height: app_h,
                                },
                                if app.muted {
                                    theme.text_muted
                                } else {
                                    theme.text_secondary
                                },
                            );

                            rows.push(RowLayout {
                                target,
                                row_rect,
                                icon_rect: a_icon_rect,
                                track_rect: a_track_rect,
                                hit_track_rect: a_hit_track_rect,
                            });

                            cur_y += app_h;
                        }
                    }

                    // === Output Device Section (Drop-Up Picker + Active Device Bar) ===
                    device_panel_rect = draw_output_device_section(
                        g,
                        HitRect {
                            x: card_x,
                            y: cur_y,
                            w: card_w,
                            h: card_h,
                        },
                        pad_x,
                        font_device,
                        fmt_left,
                        params,
                        &mut rows,
                    );

                    // Cleanup fonts/formats
                    if !fmt_left.is_null() {
                        let _ = GdipDeleteStringFormat(fmt_left);
                    }
                    if !fmt_right.is_null() {
                        let _ = GdipDeleteStringFormat(fmt_right);
                    }
                    if !font_master.is_null() {
                        let _ = GdipDeleteFont(font_master);
                    }
                    if !font_app.is_null() {
                        let _ = GdipDeleteFont(font_app);
                    }
                    if !font_pct.is_null() {
                        let _ = GdipDeleteFont(font_pct);
                    }
                    if !font_device.is_null() {
                        let _ = GdipDeleteFont(font_device);
                    }
                    if !font_family.is_null() {
                        let _ = GdipDeleteFontFamily(font_family);
                    }
                    let _ = GdipDeleteGraphics(g);
                }
                if !gp_bmp.is_null() {
                    let _ = GdipDisposeImage(gp_bmp as *mut GpImage);
                }

                // Present layered window with per-pixel alpha + global fade alpha
                let dst_pt = POINT {
                    x: screen_x,
                    y: screen_y,
                };
                let wnd_size = SIZE {
                    cx: width,
                    cy: height,
                };
                let src_pt = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    hwnd,
                    None,
                    Some(&dst_pt),
                    Some(&wnd_size),
                    mem_dc,
                    Some(&src_pt),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );

                SelectObject(mem_dc, old_bmp);
                let _ = DeleteObject(dib);
            }

            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
        }

        RenderResult {
            rows,
            device_panel_rect,
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            GdiplusShutdown(self.token);
        }
    }
}

unsafe fn draw_output_device_section(
    g: *mut GpGraphics,
    card: HitRect,
    pad_x: f32,
    font_device: *mut GpFont,
    fmt_left: *mut GpStringFormat,
    params: &RenderParams,
    rows: &mut Vec<RowLayout>,
) -> HitRect {
    let scale = params.scale;
    let theme = params.theme;
    let state = params.state;
    let mut cur_y = card.y;
    let mut device_panel_rect = HitRect::ZERO;

    let dev_div_y = cur_y + 4.5 * scale;
    draw_line(
        g,
        card.x + pad_x,
        dev_div_y,
        card.x + card.w - pad_x,
        dev_div_y,
        1.0,
        theme.divider,
    );
    cur_y += 9.0 * scale;

    if params.device_picker_open && !state.devices.is_empty() {
        let total_devs = state.devices.len();
        let visible_count = total_devs.min(MAX_VISIBLE_DEVICES);
        let max_scroll = total_devs.saturating_sub(visible_count);
        let start = params.device_scroll.min(max_scroll);
        let end = (start + visible_count).min(total_devs);
        let has_scroll = total_devs > MAX_VISIBLE_DEVICES;

        let panel_pad = 4.0 * scale;
        let item_h = 30.0 * scale;
        let panel_rect = HitRect {
            x: card.x + 8.0 * scale,
            y: cur_y,
            w: card.w - 16.0 * scale,
            h: panel_pad * 2.0 + visible_count as f32 * item_h,
        };
        device_panel_rect = panel_rect;

        fill_round_rect(
            g,
            panel_rect.x,
            panel_rect.y,
            panel_rect.w,
            panel_rect.h,
            8.0 * scale,
            theme.panel_bg,
        );
        draw_round_rect(
            g,
            HitRect {
                x: panel_rect.x + 0.5,
                y: panel_rect.y + 0.5,
                w: panel_rect.w - 1.0,
                h: panel_rect.h - 1.0,
            },
            7.5 * scale,
            1.0,
            theme.divider,
        );

        let scroll_gutter = if has_scroll { 8.0 * scale } else { 0.0 };
        let mut item_y = cur_y + panel_pad;
        let dev_icon_size = 16.0 * scale;
        let check_size = 12.0 * scale;

        for (idx, dev) in state.devices.iter().enumerate().take(end).skip(start) {
            let target = RowTarget::DeviceItem(idx);
            let row_rect = HitRect {
                x: panel_rect.x + 4.0 * scale,
                y: item_y,
                w: panel_rect.w - 8.0 * scale - scroll_gutter,
                h: item_h,
            };
            let is_hover = params.hover_row == Some(target);
            if is_hover {
                fill_round_rect(
                    g,
                    row_rect.x,
                    row_rect.y,
                    row_rect.w,
                    row_rect.h,
                    6.0 * scale,
                    theme.row_hover,
                );
            } else if dev.is_default {
                fill_round_rect(
                    g,
                    row_rect.x,
                    row_rect.y,
                    row_rect.w,
                    row_rect.h,
                    6.0 * scale,
                    theme.row_active,
                );
            }

            if dev.is_default {
                let pill_w = 3.0 * scale;
                let pill_h = 14.0 * scale;
                fill_round_rect(
                    g,
                    row_rect.x + 2.0 * scale,
                    item_y + (item_h - pill_h) * 0.5,
                    pill_w,
                    pill_h,
                    pill_w * 0.5,
                    theme.accent.argb(255),
                );
            }

            let d_icon_x = row_rect.x + 10.0 * scale;
            let d_icon_y = item_y + (item_h - dev_icon_size) * 0.5;
            let icon_color = if dev.is_default {
                theme.accent.argb(255)
            } else if is_hover {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            draw_device_icon(
                g,
                dev.kind,
                d_icon_x,
                d_icon_y,
                dev_icon_size,
                icon_color,
                scale,
            );

            let d_name_x = d_icon_x + dev_icon_size + 8.0 * scale;
            let check_area_w = if dev.is_default { 22.0 * scale } else { 8.0 * scale };
            let d_name_w = (row_rect.x + row_rect.w - check_area_w - d_name_x).max(0.0);
            let name_color = if dev.is_default || is_hover {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            draw_text(
                g,
                &dev.name,
                font_device,
                fmt_left,
                RectF {
                    X: d_name_x,
                    Y: item_y,
                    Width: d_name_w,
                    Height: item_h,
                },
                name_color,
            );

            if dev.is_default {
                let check_cx = row_rect.x + row_rect.w - 12.0 * scale;
                let check_cy = item_y + item_h * 0.5;
                draw_checkmark(
                    g,
                    check_cx,
                    check_cy,
                    check_size,
                    theme.accent.argb(255),
                    scale,
                );
            }

            rows.push(RowLayout {
                target,
                row_rect,
                icon_rect: HitRect::ZERO,
                track_rect: HitRect::ZERO,
                hit_track_rect: HitRect::ZERO,
            });

            item_y += item_h;
        }

        if has_scroll {
            let track_x = panel_rect.x + panel_rect.w - 6.0 * scale;
            let track_y = cur_y + panel_pad + 2.0 * scale;
            let track_h = (panel_rect.h - panel_pad * 2.0 - 4.0 * scale).max(8.0 * scale);
            let thumb_h =
                (track_h * (visible_count as f32 / total_devs as f32)).max(16.0 * scale);
            let ratio = if max_scroll > 0 {
                start as f32 / max_scroll as f32
            } else {
                0.0
            };
            let thumb_y = track_y + (track_h - thumb_h) * ratio;
            fill_round_rect(
                g,
                track_x,
                thumb_y,
                3.0 * scale,
                thumb_h,
                1.5 * scale,
                theme.text_muted,
            );
        }

        cur_y += panel_rect.h + 6.0 * scale;
    }

    // Active output device toggle row (anchored at bottom)
    let dev_header_h = 32.0 * scale;
    let header_row = HitRect {
        x: card.x + 6.0 * scale,
        y: cur_y,
        w: card.w - 12.0 * scale,
        h: dev_header_h,
    };
    let header_hover = params.hover_row == Some(RowTarget::DeviceHeader);
    if header_hover {
        fill_round_rect(
            g,
            header_row.x,
            header_row.y,
            header_row.w,
            header_row.h,
            6.0 * scale,
            theme.row_hover,
        );
    } else if params.device_picker_open {
        fill_round_rect(
            g,
            header_row.x,
            header_row.y,
            header_row.w,
            header_row.h,
            6.0 * scale,
            theme.row_active,
        );
    }

    let active_dev = state.active_device();
    let h_icon_size = 16.0 * scale;
    let h_icon_x = card.x + pad_x + 5.0 * scale;
    let h_icon_y = cur_y + (dev_header_h - h_icon_size) * 0.5;
    let h_icon_color = if params.device_picker_open {
        theme.accent.argb(255)
    } else if header_hover {
        theme.text_primary
    } else {
        theme.text_secondary
    };
    draw_device_icon(
        g,
        active_dev.map(|d| d.kind).unwrap_or(DeviceKind::Speakers),
        h_icon_x,
        h_icon_y,
        h_icon_size,
        h_icon_color,
        scale,
    );

    let chevron_area_w = 24.0 * scale;
    let h_name_x = h_icon_x + h_icon_size + 9.0 * scale;
    let h_name_w = (card.x + card.w - pad_x - chevron_area_w - h_name_x).max(0.0);
    let h_label = active_dev
        .map(|d| d.name.as_str())
        .unwrap_or("No output device");
    let h_text_color = if header_hover || params.device_picker_open {
        theme.text_primary
    } else if active_dev.is_some() {
        theme.text_secondary
    } else {
        theme.text_muted
    };
    draw_text(
        g,
        h_label,
        font_device,
        fmt_left,
        RectF {
            X: h_name_x,
            Y: cur_y,
            Width: h_name_w,
            Height: dev_header_h,
        },
        h_text_color,
    );

    if !state.devices.is_empty() {
        let chev_cx = card.x + card.w - pad_x - 8.0 * scale;
        let chev_cy = cur_y + dev_header_h * 0.5;
        let chev_color = if params.device_picker_open {
            theme.accent.argb(255)
        } else if header_hover {
            theme.text_primary
        } else {
            theme.text_muted
        };
        draw_chevron(
            g,
            chev_cx,
            chev_cy,
            10.0 * scale,
            !params.device_picker_open,
            chev_color,
            scale,
        );
    }

    rows.push(RowLayout {
        target: RowTarget::DeviceHeader,
        row_rect: header_row,
        icon_rect: HitRect::ZERO,
        track_rect: HitRect::ZERO,
        hit_track_rect: HitRect::ZERO,
    });

    device_panel_rect
}

unsafe fn create_round_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path).0 != 0 || path.is_null() {
        return std::ptr::null_mut();
    }
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let d = rad * 2.0;
    let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    let _ = GdipClosePathFigure(path);
    path
}

unsafe fn fill_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
) {
    let path = create_round_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
        let _ = GdipFillPath(g, brush as *mut GpBrush, path);
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
    let _ = GdipDeletePath(path);
}

unsafe fn create_round_pen(color: u32, stroke: f32) -> *mut GpPen {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(color, stroke, UnitPixel, &mut pen).0 != 0 || pen.is_null() {
        return std::ptr::null_mut();
    }
    let _ = GdipSetPenStartCap(pen, LineCapRound);
    let _ = GdipSetPenEndCap(pen, LineCapRound);
    let _ = GdipSetPenLineJoin(pen, LineJoinRound);
    pen
}

unsafe fn draw_round_rect(g: *mut GpGraphics, rect: HitRect, r: f32, stroke: f32, color: u32) {
    let path = create_round_path(rect.x, rect.y, rect.w, rect.h, r);
    if path.is_null() {
        return;
    }
    let mut pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(color, stroke, UnitPixel, &mut pen).0 == 0 && !pen.is_null() {
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePen(pen);
    }
    let _ = GdipDeletePath(path);
}

unsafe fn fill_ellipse(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, color: u32) {
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
        let _ = GdipFillEllipse(g, brush as *mut GpBrush, x, y, w, h);
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
}

unsafe fn draw_line(
    g: *mut GpGraphics,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    stroke: f32,
    color: u32,
) {
    let pen = create_round_pen(color, stroke);
    if !pen.is_null() {
        let _ = GdipDrawLine(g, pen, x1, y1, x2, y2);
        let _ = GdipDeletePen(pen);
    }
}

unsafe fn draw_slider(
    g: *mut GpGraphics,
    rect: HitRect,
    value: f32,
    fill_color: u32,
    show_thumb: bool,
    theme: &Theme,
    scale: f32,
) {
    let r = rect.h * 0.5;
    fill_round_rect(g, rect.x, rect.y, rect.w, rect.h, r, theme.track_bg);

    let v = value.clamp(0.0, 1.0);
    let fill_w = (rect.w * v).max(if v > 0.0 { rect.h } else { 0.0 });
    if fill_w > 0.0 {
        fill_round_rect(g, rect.x, rect.y, fill_w, rect.h, r, fill_color);
    }

    if show_thumb {
        let thumb_d = 12.0 * scale;
        let cx = rect.x + rect.w * v;
        let cy = rect.y + rect.h * 0.5;
        fill_ellipse(
            g,
            cx - thumb_d * 0.5,
            cy - thumb_d * 0.5,
            thumb_d,
            thumb_d,
            theme.text_primary,
        );
        let inner_d = 6.0 * scale;
        fill_ellipse(
            g,
            cx - inner_d * 0.5,
            cy - inner_d * 0.5,
            inner_d,
            inner_d,
            fill_color,
        );
    }
}

unsafe fn draw_speaker_icon(
    g: *mut GpGraphics,
    rect: HitRect,
    volume: f32,
    muted: bool,
    color: u32,
    scale: f32,
) {
    let pen = create_round_pen(color, 1.55 * scale);
    if pen.is_null() {
        return;
    }

    // Speaker body polygon outline (clean Fluent-inspired stroke icon)
    let size = rect.w;
    let sx = |t: f32| rect.x + size * t;
    let sy = |t: f32| rect.y + size * t;

    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path).0 == 0 && !path.is_null() {
        let _ = GdipAddPathLine(path, sx(0.20), sy(0.40), sx(0.34), sy(0.40));
        let _ = GdipAddPathLine(path, sx(0.34), sy(0.40), sx(0.52), sy(0.24));
        let _ = GdipAddPathLine(path, sx(0.52), sy(0.24), sx(0.52), sy(0.76));
        let _ = GdipAddPathLine(path, sx(0.52), sy(0.76), sx(0.34), sy(0.60));
        let _ = GdipAddPathLine(path, sx(0.34), sy(0.60), sx(0.20), sy(0.60));
        let _ = GdipClosePathFigure(path);
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePath(path);
    }

    if muted || volume <= 0.001 {
        let _ = GdipDrawLine(g, pen, sx(0.66), sy(0.40), sx(0.86), sy(0.60));
        let _ = GdipDrawLine(g, pen, sx(0.86), sy(0.40), sx(0.66), sy(0.60));
    } else {
        // Wave 1
        let mut w1: *mut GpPath = std::ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut w1).0 == 0 && !w1.is_null() {
            let _ = GdipAddPathArc(w1, sx(0.50), sy(0.36), size * 0.22, size * 0.28, -50.0, 100.0);
            let _ = GdipDrawPath(g, pen, w1);
            let _ = GdipDeletePath(w1);
        }
        // Wave 2
        if volume > 0.35 {
            let mut w2: *mut GpPath = std::ptr::null_mut();
            if GdipCreatePath(FillModeAlternate, &mut w2).0 == 0 && !w2.is_null() {
                let _ = GdipAddPathArc(w2, sx(0.50), sy(0.23), size * 0.38, size * 0.54, -52.0, 104.0);
                let _ = GdipDrawPath(g, pen, w2);
                let _ = GdipDeletePath(w2);
            }
        }
    }

    let _ = GdipDeletePen(pen);
}

unsafe fn draw_device_icon(
    g: *mut GpGraphics,
    kind: DeviceKind,
    x: f32,
    y: f32,
    size: f32,
    color: u32,
    scale: f32,
) {
    let pen = create_round_pen(color, 1.35 * scale);
    if pen.is_null() {
        return;
    }

    let sx = |t: f32| x + size * t;
    let sy = |t: f32| y + size * t;

    match kind {
        DeviceKind::Headphones => {
            // Headband arc
            let mut band: *mut GpPath = std::ptr::null_mut();
            if GdipCreatePath(FillModeAlternate, &mut band).0 == 0 && !band.is_null() {
                let _ = GdipAddPathArc(band, sx(0.14), sy(0.14), size * 0.72, size * 0.72, 180.0, 180.0);
                let _ = GdipDrawPath(g, pen, band);
                let _ = GdipDeletePath(band);
            }
            // Left and right earcups
            let left_cup = create_round_path(sx(0.10), sy(0.50), size * 0.21, size * 0.36, 2.0 * scale);
            if !left_cup.is_null() {
                let _ = GdipDrawPath(g, pen, left_cup);
                let _ = GdipDeletePath(left_cup);
            }
            let right_cup = create_round_path(sx(0.69), sy(0.50), size * 0.21, size * 0.36, 2.0 * scale);
            if !right_cup.is_null() {
                let _ = GdipDrawPath(g, pen, right_cup);
                let _ = GdipDeletePath(right_cup);
            }
        }
        DeviceKind::Monitor => {
            // Screen bezel
            let screen = create_round_path(sx(0.08), sy(0.14), size * 0.84, size * 0.56, 2.0 * scale);
            if !screen.is_null() {
                let _ = GdipDrawPath(g, pen, screen);
                let _ = GdipDeletePath(screen);
            }
            // Stand stem + base
            let _ = GdipDrawLine(g, pen, sx(0.50), sy(0.70), sx(0.50), sy(0.86));
            let _ = GdipDrawLine(g, pen, sx(0.28), sy(0.86), sx(0.72), sy(0.86));
        }
        DeviceKind::Speakers => {
            // Speaker cabinet
            let box_path = create_round_path(sx(0.21), sy(0.10), size * 0.58, size * 0.80, 2.2 * scale);
            if !box_path.is_null() {
                let _ = GdipDrawPath(g, pen, box_path);
                let _ = GdipDeletePath(box_path);
            }
            // Tweeter dot
            let tweeter_d = (size * 0.14).max(2.0 * scale);
            fill_ellipse(
                g,
                sx(0.50) - tweeter_d * 0.5,
                sy(0.30) - tweeter_d * 0.5,
                tweeter_d,
                tweeter_d,
                color,
            );
            // Woofer ring
            let woofer_d = size * 0.30;
            let _ = GdipDrawEllipse(
                g,
                pen,
                sx(0.50) - woofer_d * 0.5,
                sy(0.63) - woofer_d * 0.5,
                woofer_d,
                woofer_d,
            );
        }
    }

    let _ = GdipDeletePen(pen);
}

unsafe fn draw_chevron(
    g: *mut GpGraphics,
    cx: f32,
    cy: f32,
    size: f32,
    up: bool,
    color: u32,
    scale: f32,
) {
    let pen = create_round_pen(color, 1.5 * scale);
    if pen.is_null() {
        return;
    }

    let hw = size * 0.38;
    let hh = size * 0.20;
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path).0 == 0 && !path.is_null() {
        if up {
            let _ = GdipAddPathLine(path, cx - hw, cy + hh, cx, cy - hh);
            let _ = GdipAddPathLine(path, cx, cy - hh, cx + hw, cy + hh);
        } else {
            let _ = GdipAddPathLine(path, cx - hw, cy - hh, cx, cy + hh);
            let _ = GdipAddPathLine(path, cx, cy + hh, cx + hw, cy - hh);
        }
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePath(path);
    }
    let _ = GdipDeletePen(pen);
}

unsafe fn draw_checkmark(
    g: *mut GpGraphics,
    cx: f32,
    cy: f32,
    size: f32,
    color: u32,
    scale: f32,
) {
    let pen = create_round_pen(color, 1.7 * scale);
    if pen.is_null() {
        return;
    }

    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path).0 == 0 && !path.is_null() {
        let _ = GdipAddPathLine(
            path,
            cx - size * 0.36,
            cy + size * 0.02,
            cx - size * 0.08,
            cy + size * 0.30,
        );
        let _ = GdipAddPathLine(
            path,
            cx - size * 0.08,
            cy + size * 0.30,
            cx + size * 0.40,
            cy - size * 0.28,
        );
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePath(path);
    }
    let _ = GdipDeletePen(pen);
}

unsafe fn draw_hicon(g: *mut GpGraphics, hicon: HICON, x: f32, y: f32, size: f32) {
    let mut ii = ICONINFO::default();
    if GetIconInfo(hicon, &mut ii).is_err() {
        return;
    }

    let mut bmp_info = BITMAP::default();
    let got_obj = if !ii.hbmColor.is_invalid() {
        GetObjectW(
            ii.hbmColor,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp_info as *mut BITMAP as *mut std::ffi::c_void),
        ) != 0
    } else {
        false
    };

    if got_obj && bmp_info.bmWidth > 0 && bmp_info.bmHeight > 0 {
        let w = bmp_info.bmWidth;
        let h = bmp_info.bmHeight;
        let mut bmi = BITMAPINFO {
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

        let mut pixels = vec![0u32; (w * h) as usize];
        let screen_dc = GetDC(None);
        let lines = GetDIBits(
            screen_dc,
            ii.hbmColor,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut std::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        if lines > 0 {
            let has_alpha = pixels.iter().any(|&p| (p >> 24) != 0);
            if !has_alpha && !ii.hbmMask.is_invalid() {
                let mut mask_pixels = vec![0u32; (w * h) as usize];
                let mut mask_bmi = bmi;
                if GetDIBits(
                    screen_dc,
                    ii.hbmMask,
                    0,
                    h as u32,
                    Some(mask_pixels.as_mut_ptr() as *mut std::ffi::c_void),
                    &mut mask_bmi,
                    DIB_RGB_COLORS,
                ) > 0
                {
                    for (px, &m) in pixels.iter_mut().zip(mask_pixels.iter()) {
                        if (m & 0x00FF_FFFF) == 0 {
                            *px |= 0xFF00_0000;
                        } else {
                            *px = 0;
                        }
                    }
                }
            } else {
                for px in &mut pixels {
                    let a = (*px >> 24) & 0xFF;
                    let r = ((*px >> 16) & 0xFF) * a / 255;
                    let gr = ((*px >> 8) & 0xFF) * a / 255;
                    let b = (*px & 0xFF) * a / 255;
                    *px = (a << 24) | (r << 16) | (gr << 8) | b;
                }
            }

            let mut gp_bmp: *mut GpBitmap = std::ptr::null_mut();
            if GdipCreateBitmapFromScan0(
                w,
                h,
                w * 4,
                PIXEL_FORMAT_32BPP_PARGB,
                Some(pixels.as_ptr() as *const u8),
                &mut gp_bmp,
            )
            .0 == 0
                && !gp_bmp.is_null()
            {
                let _ = GdipDrawImageRect(g, gp_bmp as *mut GpImage, x, y, size, size);
                let _ = GdipDisposeImage(gp_bmp as *mut GpImage);
            }
        }
        ReleaseDC(None, screen_dc);
    } else {
        let mut img: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromHICON(hicon, &mut img).0 == 0 && !img.is_null() {
            let _ = GdipDrawImageRect(g, img as *mut GpImage, x, y, size, size);
            let _ = GdipDisposeImage(img as *mut GpImage);
        }
    }

    if !ii.hbmColor.is_invalid() {
        let _ = DeleteObject(ii.hbmColor);
    }
    if !ii.hbmMask.is_invalid() {
        let _ = DeleteObject(ii.hbmMask);
    }
}

unsafe fn create_font_family() -> *mut GpFontFamily {
    let mut fam: *mut GpFontFamily = std::ptr::null_mut();
    let _ = GdipCreateFontFamilyFromName(w!("Segoe UI Variable Text"), std::ptr::null_mut(), &mut fam);
    if !fam.is_null() {
        return fam;
    }
    let _ = GdipCreateFontFamilyFromName(w!("Segoe UI"), std::ptr::null_mut(), &mut fam);
    fam
}

unsafe fn create_font(family: *mut GpFontFamily, size: f32, style: windows::Win32::Graphics::GdiPlus::FontStyle) -> *mut GpFont {
    if family.is_null() {
        return std::ptr::null_mut();
    }
    let mut font: *mut GpFont = std::ptr::null_mut();
    let _ = GdipCreateFont(family, size, style.0, UnitPixel, &mut font);
    font
}

unsafe fn create_string_format(
    align: windows::Win32::Graphics::GdiPlus::StringAlignment,
    line_align: windows::Win32::Graphics::GdiPlus::StringAlignment,
    ellipsis: bool,
) -> *mut GpStringFormat {
    let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
    if GdipCreateStringFormat(StringFormatFlagsNoWrap.0, 0, &mut fmt).0 != 0 || fmt.is_null() {
        return std::ptr::null_mut();
    }
    let _ = GdipSetStringFormatAlign(fmt, align);
    let _ = GdipSetStringFormatLineAlign(fmt, line_align);
    let _ = GdipSetStringFormatFlags(fmt, StringFormatFlagsNoWrap.0);
    if ellipsis {
        let _ = GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter);
    }
    fmt
}

unsafe fn draw_text(
    g: *mut GpGraphics,
    text: &str,
    font: *mut GpFont,
    fmt: *mut GpStringFormat,
    rect: RectF,
    color: u32,
) {
    if font.is_null() || fmt.is_null() {
        return;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
        let _ = GdipDrawString(
            g,
            windows::core::PCWSTR(wide.as_ptr()),
            wide.len() as i32,
            font,
            &rect,
            fmt,
            brush as *mut GpBrush,
        );
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
}


