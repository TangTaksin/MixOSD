#![windows_subsystem = "windows"]

mod audio;
mod hook;
mod renderer;
mod theme;

use audio::{AudioBackend, AudioState};
use hook::{KeyboardHook, WM_APP_VOL_DOWN, WM_APP_VOL_MUTE, WM_APP_VOL_UP};
use renderer::{HitRect, RenderParams, Renderer, RowLayout, RowTarget, MAX_VISIBLE_DEVICES};
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use theme::Theme;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
    MonitorFromPoint, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, TrackPopupMenu,
    TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, HWND_TOPMOST,
    ICONINFO, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    MSG, SPI_GETWORKAREA, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NULL,
    WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_TRAY_ICON: u32 = WM_APP + 20;
const WM_APP_RESTORE_TRAY: u32 = WM_APP + 21;
const TIMER_ANIM_ID: usize = 1;
const TIMER_AUTO_HIDE_ID: usize = 2;

const MENU_SHOW: usize = 1001;
const MENU_PAUSE: usize = 1002;
const MENU_HIDE_TRAY: usize = 1003;
const MENU_AUTOSTART: usize = 1004;
const MENU_EXIT: usize = 1005;
const MENU_DEVICE_BASE: usize = 2000;
const MENU_DEVICE_MAX: usize = 2064;

const AUTO_HIDE_MS: u32 = 2600;
const VOL_STEP_PCT: f32 = 2.0;
const SESSION_REFRESH_THROTTLE: Duration = Duration::from_millis(750);
const FADE_IN_DURATION: Duration = Duration::from_millis(120);
const FADE_OUT_DURATION: Duration = Duration::from_millis(160);

const RUN_KEY_PATH: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: PCWSTR = w!("MixOSD");
const SETTINGS_KEY_PATH: PCWSTR = w!("SOFTWARE\\MixOSD");
const HIDE_TRAY_VALUE_NAME: PCWSTR = w!("HideTrayIcon");

static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisState {
    Hidden,
    FadingIn,
    Visible,
    FadingOut,
}

struct AppState {
    hwnd: HWND,
    audio: AudioBackend,
    renderer: Renderer,
    theme: Theme,
    audio_state: AudioState,
    last_session_refresh: Instant,
    rows: Vec<RowLayout>,
    device_panel_rect: HitRect,
    last_mouse_pos: Option<(f32, f32)>,
    hover_row: Option<RowTarget>,
    dragging_row: Option<RowTarget>,
    mouse_inside: bool,
    tracking_leave: bool,
    vis: VisState,
    alpha: f32,
    anim_start: Instant,
    anim_from: f32,
    tray_icon: Option<HICON>,
    tray_hidden: bool,
    menu_open: bool,
    device_picker_open: bool,
    device_scroll: usize,
    menu_device_ids: Vec<String>,
    last_w: i32,
    last_h: i32,
    scale: f32,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let args: Vec<String> = std::env::args().skip(1).collect();
        let arg_hide_tray = args.iter().any(|a| a.eq_ignore_ascii_case("--hide-tray"));
        let arg_show_tray = args.iter().any(|a| a.eq_ignore_ascii_case("--show-tray"));

        // Single-instance guard: re-launching MixOSD.exe restores the tray icon & shows mixer
        let mutex = CreateMutexW(None, false, w!("Local\\MixOSD_SingleInstance_Mutex"));
        if let Ok(m) = &mutex {
            if windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(existing) = FindWindowW(w!("MixOSD_WindowClass"), w!("MixOSD")) {
                    if !existing.is_invalid() {
                        let flag = if arg_hide_tray { 0 } else { 1 };
                        let _ = PostMessageW(existing, WM_APP_RESTORE_TRAY, WPARAM(flag), LPARAM(0));
                    }
                }
                let _ = CloseHandle(*m);
                return;
            }
        }

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let Ok(renderer) = Renderer::new() else {
            CoUninitialize();
            return;
        };
        let Ok(mut audio) = AudioBackend::new() else {
            drop(renderer);
            CoUninitialize();
            return;
        };

        let tb_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        WM_TASKBAR_CREATED.store(tb_msg, Ordering::Release);

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("MixOSD_WindowClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("MixOSD"),
            WS_POPUP,
            0,
            0,
            360,
            80,
            None,
            None,
            hinstance,
            None,
        );
        let Ok(hwnd) = hwnd else {
            drop(audio);
            drop(renderer);
            CoUninitialize();
            return;
        };

        let theme = Theme::load();
        let audio_state = audio.refresh();
        let tray_icon = create_tray_icon(theme.accent);
        let scale = get_primary_scale();

        let tray_hidden = if arg_hide_tray {
            set_hide_tray_pref(true);
            true
        } else if arg_show_tray {
            set_hide_tray_pref(false);
            false
        } else {
            get_hide_tray_pref()
        };

        let state = AppState {
            hwnd,
            audio,
            renderer,
            theme,
            audio_state,
            last_session_refresh: Instant::now(),
            rows: Vec::new(),
            device_panel_rect: HitRect::ZERO,
            last_mouse_pos: None,
            hover_row: None,
            dragging_row: None,
            mouse_inside: false,
            tracking_leave: false,
            vis: VisState::Hidden,
            alpha: 0.0,
            anim_start: Instant::now(),
            anim_from: 0.0,
            tray_icon,
            tray_hidden,
            menu_open: false,
            device_picker_open: false,
            device_scroll: 0,
            menu_device_ids: Vec::new(),
            last_w: 0,
            last_h: 0,
            scale,
        };

        if !state.tray_hidden {
            add_tray_icon(hwnd, state.tray_icon);
        }
        APP.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let _hook = KeyboardHook::install(hwnd).ok();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Cleanup
        drop(_hook);
        remove_tray_icon(hwnd);
        APP.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                if let Some(ic) = st.tray_icon {
                    let _ = DestroyIcon(ic);
                }
            }
        });

        if let Ok(m) = mutex {
            let _ = CloseHandle(m);
        }
        CoUninitialize();
    }
}

impl AppState {
    fn maybe_refresh_sessions(&mut self, force: bool) {
        if self.dragging_row.is_some() {
            return;
        }
        let was_hidden = matches!(self.vis, VisState::Hidden | VisState::FadingOut);
        if force || was_hidden || self.last_session_refresh.elapsed() >= SESSION_REFRESH_THROTTLE {
            self.audio_state = self.audio.refresh();
            self.last_session_refresh = Instant::now();
        }
    }

    fn show_or_refresh(&mut self, force_refresh: bool) {
        self.scale = unsafe { get_primary_scale() };
        if force_refresh {
            self.audio_state = self.audio.refresh();
            self.last_session_refresh = Instant::now();
        }

        match self.vis {
            VisState::Hidden | VisState::FadingOut => {
                self.vis = VisState::FadingIn;
                self.anim_from = self.alpha;
                self.anim_start = Instant::now();
                // Draw initial frame before showing so there is zero flash.
                self.redraw();
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = SetTimer(self.hwnd, TIMER_ANIM_ID, 16, None);
                }
            }
            VisState::FadingIn | VisState::Visible => {
                self.redraw();
            }
        }

        self.reset_auto_hide();
    }

    fn arm_leave_tracking(&mut self) {
        if !self.tracking_leave {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut tme).is_ok() } {
                self.tracking_leave = true;
            }
        }
    }

    fn set_tray_hidden(&mut self, hide: bool) {
        if self.tray_hidden == hide {
            return;
        }
        self.tray_hidden = hide;
        set_hide_tray_pref(hide);
        unsafe {
            if hide {
                remove_tray_icon(self.hwnd);
            } else {
                add_tray_icon(self.hwnd, self.tray_icon);
            }
        }
    }

    fn reset_auto_hide(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_AUTO_HIDE_ID);
            if !self.mouse_inside && self.dragging_row.is_none() && !self.menu_open {
                let _ = SetTimer(self.hwnd, TIMER_AUTO_HIDE_ID, AUTO_HIDE_MS, None);
            }
        }
    }

    fn cancel_auto_hide(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_AUTO_HIDE_ID);
        }
    }

    fn start_fade_out(&mut self) {
        if self.vis == VisState::Hidden || self.vis == VisState::FadingOut {
            return;
        }
        self.vis = VisState::FadingOut;
        self.anim_from = self.alpha;
        self.anim_start = Instant::now();
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_AUTO_HIDE_ID);
            let _ = SetTimer(self.hwnd, TIMER_ANIM_ID, 16, None);
        }
    }

    fn tick_animation(&mut self) {
        match self.vis {
            VisState::FadingIn => {
                let t = (self.anim_start.elapsed().as_secs_f32() / FADE_IN_DURATION.as_secs_f32())
                    .clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                self.alpha = self.anim_from + (1.0 - self.anim_from) * eased;
                if t >= 1.0 {
                    self.alpha = 1.0;
                    self.vis = VisState::Visible;
                    unsafe {
                        let _ = KillTimer(self.hwnd, TIMER_ANIM_ID);
                    }
                }
                self.redraw();
            }
            VisState::FadingOut => {
                let t = (self.anim_start.elapsed().as_secs_f32() / FADE_OUT_DURATION.as_secs_f32())
                    .clamp(0.0, 1.0);
                let eased = t * t;
                self.alpha = self.anim_from * (1.0 - eased);
                if t >= 1.0 {
                    self.alpha = 0.0;
                    self.vis = VisState::Hidden;
                    self.hover_row = None;
                    self.dragging_row = None;
                    self.device_picker_open = false;
                    self.device_scroll = 0;
                    self.device_panel_rect = HitRect::ZERO;
                    self.last_mouse_pos = None;
                    self.mouse_inside = false;
                    self.tracking_leave = false;
                    unsafe {
                        let _ = KillTimer(self.hwnd, TIMER_ANIM_ID);
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                } else {
                    self.redraw();
                }
            }
            _ => unsafe {
                let _ = KillTimer(self.hwnd, TIMER_ANIM_ID);
            },
        }
    }

    fn compute_position(&self, w: i32, h: i32) -> (i32, i32) {
        let mut wa = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut wa as *mut RECT as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        let x = wa.left + (wa.right - wa.left - w) / 2;
        let bottom_margin = (10.0 * self.scale).round() as i32;
        let slide_offset = ((1.0 - self.alpha) * 10.0 * self.scale).round() as i32;
        let y = wa.bottom - h - bottom_margin + slide_offset;
        (x, y)
    }

    fn redraw(&mut self) {
        if self.audio_state.devices.is_empty() {
            self.device_picker_open = false;
            self.device_scroll = 0;
        } else {
            let max_scroll = self
                .audio_state
                .devices
                .len()
                .saturating_sub(MAX_VISIBLE_DEVICES);
            self.device_scroll = self.device_scroll.min(max_scroll);
        }

        let (w, h) = Renderer::compute_size(
            self.audio_state.apps.len(),
            self.audio_state.devices.len(),
            self.device_picker_open,
            self.scale,
        );
        let (x, y) = self.compute_position(w, h);
        self.last_w = w;
        self.last_h = h;
        let res = self.renderer.render(&RenderParams {
            hwnd: self.hwnd,
            screen_x: x,
            screen_y: y,
            alpha: self.alpha,
            scale: self.scale,
            theme: &self.theme,
            state: &self.audio_state,
            hover_row: self.hover_row,
            dragging_row: self.dragging_row,
            device_picker_open: self.device_picker_open,
            device_scroll: self.device_scroll,
        });
        self.rows = res.rows;
        self.device_panel_rect = res.device_panel_rect;
    }

    fn apply_drag(&mut self, px: f32) {
        let Some(target) = self.dragging_row else {
            return;
        };
        let Some(layout) = self.rows.iter().find(|r| r.target == target) else {
            return;
        };
        let t = ((px - layout.track_rect.x) / layout.track_rect.w).clamp(0.0, 1.0);
        match target {
            RowTarget::Master => {
                let (v, m) = self.audio.set_master(t);
                self.audio_state.master_volume = v;
                self.audio_state.master_muted = m;
            }
            RowTarget::App(idx) => {
                if let Some(app) = self.audio_state.apps.get_mut(idx) {
                    AudioBackend::set_app_volume(app, t);
                }
            }
            RowTarget::DeviceHeader | RowTarget::DeviceItem(_) => return,
        }
        self.redraw();
    }

    fn handle_mouse_move(&mut self, px: f32, py: f32) {
        self.mouse_inside = true;
        self.last_mouse_pos = Some((px, py));
        self.arm_leave_tracking();
        self.cancel_auto_hide();

        if self.dragging_row.is_some() {
            self.apply_drag(px);
            return;
        }

        let new_hover = self
            .rows
            .iter()
            .find(|r| r.row_rect.contains(px, py))
            .map(|r| r.target);

        if new_hover != self.hover_row {
            self.hover_row = new_hover;
            self.redraw();
        }
    }

    fn handle_mouse_down(&mut self, px: f32, py: f32) {
        self.mouse_inside = true;
        self.arm_leave_tracking();
        self.cancel_auto_hide();

        if let Some(hit) = self
            .rows
            .iter()
            .find(|r| r.row_rect.contains(px, py))
            .map(|r| r.target)
        {
            match hit {
                RowTarget::DeviceHeader => {
                    if self.device_picker_open {
                        self.device_picker_open = false;
                        self.device_scroll = 0;
                    } else {
                        self.audio_state = self.audio.refresh();
                        self.last_session_refresh = Instant::now();
                        if !self.audio_state.devices.is_empty() {
                            self.device_picker_open = true;
                            // Ensure the currently active device is visible in the scroll window.
                            let active_idx = self
                                .audio_state
                                .devices
                                .iter()
                                .position(|d| d.is_default)
                                .unwrap_or(0);
                            if active_idx >= MAX_VISIBLE_DEVICES {
                                self.device_scroll = active_idx + 1 - MAX_VISIBLE_DEVICES;
                            } else {
                                self.device_scroll = 0;
                            }
                        }
                    }
                    self.redraw();
                    return;
                }
                RowTarget::DeviceItem(idx) => {
                    if let Some(dev) = self.audio_state.devices.get(idx) {
                        let id = dev.id.clone();
                        let already_default = dev.is_default;
                        if !already_default {
                            self.audio.set_default_output_device(&id);
                        }
                    }
                    self.device_picker_open = false;
                    self.device_scroll = 0;
                    self.hover_row = None;
                    self.audio_state = self.audio.refresh();
                    self.last_session_refresh = Instant::now();
                    self.redraw();
                    return;
                }
                _ => {}
            }
        }

        if let Some(layout) = self.rows.iter().find(|r| r.icon_rect.contains(px, py)) {
            match layout.target {
                RowTarget::Master => {
                    let (v, m) = self.audio.toggle_master_mute();
                    self.audio_state.master_volume = v;
                    self.audio_state.master_muted = m;
                }
                RowTarget::App(idx) => {
                    if let Some(app) = self.audio_state.apps.get_mut(idx) {
                        AudioBackend::toggle_app_mute(app);
                    }
                }
                RowTarget::DeviceHeader | RowTarget::DeviceItem(_) => return,
            }
            self.redraw();
            return;
        }

        if let Some(layout) = self.rows.iter().find(|r| r.hit_track_rect.contains(px, py)) {
            self.dragging_row = Some(layout.target);
            unsafe {
                let _ = SetCapture(self.hwnd);
            }
            self.apply_drag(px);
        }
    }

    fn handle_mouse_up(&mut self) {
        if self.dragging_row.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            self.redraw();
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt).is_ok() } {
            let (x, y) = self.compute_position(self.last_w, self.last_h);
            let inside =
                pt.x >= x && pt.x <= x + self.last_w && pt.y >= y && pt.y <= y + self.last_h;
            self.mouse_inside = inside;
            if inside {
                self.tracking_leave = false;
                self.arm_leave_tracking();
            } else {
                self.tracking_leave = false;
                self.hover_row = None;
                self.redraw();
                self.reset_auto_hide();
            }
        }
    }

    fn handle_wheel(&mut self, delta: i16) {
        let in_device_area = matches!(
            self.hover_row,
            Some(RowTarget::DeviceHeader | RowTarget::DeviceItem(_))
        ) || (self.device_picker_open
            && self
                .last_mouse_pos
                .is_some_and(|(mx, my)| self.device_panel_rect.contains(mx, my)));

        if in_device_area {
            if self.device_picker_open && self.audio_state.devices.len() > MAX_VISIBLE_DEVICES {
                let max_scroll = self.audio_state.devices.len() - MAX_VISIBLE_DEVICES;
                if delta > 0 {
                    self.device_scroll = self.device_scroll.saturating_sub(1);
                } else {
                    self.device_scroll = (self.device_scroll + 1).min(max_scroll);
                }
                self.redraw();
            }
            self.reset_auto_hide();
            return;
        }

        let target = self.hover_row.unwrap_or(RowTarget::Master);
        let step_pct = if delta > 0 { VOL_STEP_PCT } else { -VOL_STEP_PCT };
        match target {
            RowTarget::Master => {
                let (v, m) = self.audio.adjust_master(step_pct);
                self.audio_state.master_volume = v;
                self.audio_state.master_muted = m;
            }
            RowTarget::App(idx) => {
                if let Some(app) = self.audio_state.apps.get_mut(idx) {
                    let cur_pct = (app.volume * 100.0).round();
                    let next = ((cur_pct + step_pct).clamp(0.0, 100.0)) / 100.0;
                    AudioBackend::set_app_volume(app, next);
                }
            }
            RowTarget::DeviceHeader | RowTarget::DeviceItem(_) => {}
        }
        self.reset_auto_hide();
        self.redraw();
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tb_msg = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if tb_msg != 0 && msg == tb_msg {
        APP.with(|cell| {
            if let Some(st) = cell.borrow().as_ref() {
                if !st.tray_hidden {
                    add_tray_icon(hwnd, st.tray_icon);
                }
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_NCCREATE => {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                cs.lpCreateParams as isize,
            );
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_CREATE => return LRESULT(0),
        WM_APP_VOL_UP => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let (v, m) = st.audio.adjust_master(VOL_STEP_PCT);
                    st.maybe_refresh_sessions(false);
                    st.audio_state.master_volume = v;
                    st.audio_state.master_muted = m;
                    st.show_or_refresh(false);
                }
            });
            return LRESULT(0);
        }
        WM_APP_VOL_DOWN => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let (v, m) = st.audio.adjust_master(-VOL_STEP_PCT);
                    st.maybe_refresh_sessions(false);
                    st.audio_state.master_volume = v;
                    st.audio_state.master_muted = m;
                    st.show_or_refresh(false);
                }
            });
            return LRESULT(0);
        }
        WM_APP_VOL_MUTE => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let (v, m) = st.audio.toggle_master_mute();
                    st.maybe_refresh_sessions(false);
                    st.audio_state.master_volume = v;
                    st.audio_state.master_muted = m;
                    st.show_or_refresh(false);
                }
            });
            return LRESULT(0);
        }
        WM_APP_RESTORE_TRAY => {
            let show_tray = wparam.0 != 0;
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.set_tray_hidden(!show_tray);
                    st.show_or_refresh(true);
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            let id = wparam.0;
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if id == TIMER_ANIM_ID {
                        st.tick_animation();
                    } else if id == TIMER_AUTO_HIDE_ID {
                        let mut pt = POINT::default();
                        if GetCursorPos(&mut pt).is_ok() {
                            let (x, y) = st.compute_position(st.last_w, st.last_h);
                            let inside = pt.x >= x
                                && pt.x <= x + st.last_w
                                && pt.y >= y
                                && pt.y <= y + st.last_h;
                            if inside {
                                // Keep hovering open AND ensure leave tracking is armed
                                st.mouse_inside = true;
                                st.arm_leave_tracking();
                                st.cancel_auto_hide();
                                return;
                            }
                        }
                        st.mouse_inside = false;
                        st.tracking_leave = false;
                        st.hover_row = None;
                        st.start_fade_out();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let px = (lparam.0 & 0xFFFF) as i16 as f32;
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.handle_mouse_move(px, py);
                }
            });
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_leave = false;
                    if st.dragging_row.is_none() {
                        st.mouse_inside = false;
                        st.last_mouse_pos = None;
                        st.hover_row = None;
                        st.redraw();
                        st.reset_auto_hide();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let px = (lparam.0 & 0xFFFF) as i16 as f32;
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.handle_mouse_down(px, py);
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.handle_mouse_up();
                }
            });
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            // Allow opening the context menu directly from the OSD pill (handy when tray icon is hidden)
            show_context_menu(hwnd);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.handle_wheel(delta);
                }
            });
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            APP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.theme = Theme::load();
                    if let Some(new_icon) = create_tray_icon(st.theme.accent) {
                        if let Some(old) = st.tray_icon.replace(new_icon) {
                            let _ = DestroyIcon(old);
                        }
                        if !st.tray_hidden {
                            update_tray_icon(hwnd, st.tray_icon);
                        }
                    }
                    if st.vis != VisState::Hidden {
                        st.redraw();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_TRAY_ICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                APP.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.vis == VisState::Visible || st.vis == VisState::FadingIn {
                            st.start_fade_out();
                        } else {
                            st.show_or_refresh(true);
                        }
                    }
                });
            } else if event == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                MENU_SHOW => {
                    APP.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.show_or_refresh(true);
                        }
                    });
                }
                MENU_PAUSE => {
                    let next = !KeyboardHook::is_paused();
                    KeyboardHook::set_paused(next);
                }
                MENU_HIDE_TRAY => {
                    APP.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            let next = !st.tray_hidden;
                            st.set_tray_hidden(next);
                        }
                    });
                }
                MENU_AUTOSTART => {
                    let enabled = is_autostart_enabled();
                    let _ = set_autostart(!enabled);
                }
                MENU_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                id if (MENU_DEVICE_BASE..MENU_DEVICE_MAX).contains(&id) => {
                    let idx = id - MENU_DEVICE_BASE;
                    APP.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if let Some(dev_id) = st.menu_device_ids.get(idx).cloned() {
                                st.audio.set_default_output_device(&dev_id);
                                st.device_picker_open = false;
                                st.device_scroll = 0;
                                st.show_or_refresh(true);
                            }
                        }
                    });
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn get_primary_scale() -> f32 {
    let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
        dpi_x as f32 / 96.0
    } else {
        1.0
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let (tray_hidden, devices_snapshot): (bool, Vec<(String, String, bool)>) = APP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.menu_open = true;
            st.cancel_auto_hide();
            st.audio_state = st.audio.refresh();
            st.last_session_refresh = Instant::now();
            let list: Vec<(String, String, bool)> = st
                .audio_state
                .devices
                .iter()
                .take(MENU_DEVICE_MAX - MENU_DEVICE_BASE)
                .map(|d| (d.id.clone(), d.name.clone(), d.is_default))
                .collect();
            st.menu_device_ids = list.iter().map(|(id, _, _)| id.clone()).collect();
            (st.tray_hidden, list)
        } else {
            (false, Vec::new())
        }
    });

    let Ok(menu) = CreatePopupMenu() else {
        APP.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.menu_open = false;
                st.reset_auto_hide();
            }
        });
        return;
    };
    let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, w!("Show Mixer"));

    if let Ok(dev_menu) = CreatePopupMenu() {
        if devices_snapshot.is_empty() {
            let _ = AppendMenuW(
                dev_menu,
                MF_STRING | MF_DISABLED | MF_GRAYED,
                0,
                w!("No output device"),
            );
        } else {
            for (i, (_, name, is_default)) in devices_snapshot.iter().enumerate() {
                let flags = if *is_default {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING | MF_UNCHECKED
                };
                let label = HSTRING::from(name.as_str());
                let _ = AppendMenuW(dev_menu, flags, MENU_DEVICE_BASE + i, &label);
            }
        }
        let _ = AppendMenuW(
            menu,
            MF_POPUP,
            dev_menu.0 as usize,
            w!("Output Device"),
        );
    }

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

    let pause_flags = if KeyboardHook::is_paused() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    let _ = AppendMenuW(menu, pause_flags, MENU_PAUSE, w!("Pause Hook (Windows OSD)"));

    let hide_tray_flags = if tray_hidden {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    let _ = AppendMenuW(menu, hide_tray_flags, MENU_HIDE_TRAY, w!("Hide Tray Icon"));

    let auto_flags = if is_autostart_enabled() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING | MF_UNCHECKED
    };
    let _ = AppendMenuW(menu, auto_flags, MENU_AUTOSTART, w!("Start with Windows"));

    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Exit"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        menu,
        TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    // Required by Windows so clicking outside dismisses cleanly on subsequent opens
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);

    APP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.menu_open = false;
            if st.vis == VisState::Visible || st.vis == VisState::FadingIn {
                st.reset_auto_hide();
            }
        }
    });
}

unsafe fn build_nid(hwnd: HWND, icon: Option<HICON>) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_TIP | if icon.is_some() { NIF_ICON } else { Default::default() },
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: icon.unwrap_or_default(),
        ..Default::default()
    };
    let tip = "MixOSD — Volume Mixer";
    for (i, ch) in tip.encode_utf16().enumerate().take(nid.szTip.len() - 1) {
        nid.szTip[i] = ch;
    }
    nid
}

unsafe fn add_tray_icon(hwnd: HWND, icon: Option<HICON>) {
    let nid = build_nid(hwnd, icon);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn update_tray_icon(hwnd: HWND, icon: Option<HICON>) {
    let nid = build_nid(hwnd, icon);
    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn create_tray_icon(accent: theme::Rgb) -> Option<HICON> {
    // 32x32 DIBSection with real 32-bit BGRA alpha + proper AND mask for sharp high-DPI tray icon
    let size = 32usize;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let screen_dc = GetDC(None);
    let mem_dc = CreateCompatibleDC(screen_dc);
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(color_bmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        return None;
    };

    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, size * size);
    pixels.fill(0);

    // 1bpp AND mask: 1 = transparent, 0 = opaque
    let mask_stride = size / 8;
    let mut mask = vec![0xFFu8; size * mask_stride];

    let fg = accent.argb(255);
    let mut draw_bar = |x0: usize, y0: usize, w: usize, h: usize| {
        for y in y0..(y0 + h).min(size) {
            for x in x0..(x0 + w).min(size) {
                // Soften the 4 corner pixels slightly for rounded look
                let is_corner =
                    (x == x0 || x + 1 == x0 + w) && (y == y0 || y + 1 == y0 + h);
                if is_corner {
                    continue;
                }
                pixels[y * size + x] = fg;
                mask[y * mask_stride + (x / 8)] &= !(0x80 >> (x % 8));
            }
        }
    };
    draw_bar(4, 14, 6, 14);
    draw_bar(13, 5, 6, 23);
    draw_bar(22, 10, 6, 18);

    let mask_bmp = CreateBitmap(
        size as i32,
        size as i32,
        1,
        1,
        Some(mask.as_ptr() as *const c_void),
    );
    let ii = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let icon = CreateIconIndirect(&ii).ok();
    let _ = DeleteObject(color_bmp);
    let _ = DeleteObject(mask_bmp);
    let _ = DeleteDC(mem_dc);
    ReleaseDC(None, screen_dc);
    icon
}

fn get_hide_tray_pref() -> bool {
    let mut val: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            SETTINGS_KEY_PATH,
            HIDE_TRAY_VALUE_NAME,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    status.is_ok() && val != 0
}

fn set_hide_tray_pref(hide: bool) {
    let mut hkey = HKEY::default();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            SETTINGS_KEY_PATH,
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if res.is_ok() {
        let val: u32 = if hide { 1 } else { 0 };
        let bytes = val.to_le_bytes();
        unsafe {
            let _ = RegSetValueExW(hkey, HIDE_TRAY_VALUE_NAME, 0, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn is_autostart_enabled() -> bool {
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY_PATH,
            RUN_VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    status.is_ok()
}

fn set_autostart(enable: bool) -> bool {
    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY_PATH,
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open.is_err() {
        return false;
    }

    let ok = if enable {
        let exe = match std::env::current_exe() {
            Ok(p) => format!("\"{}\"", p.display()),
            Err(_) => {
                unsafe {
                    let _ = RegCloseKey(hkey);
                }
                return false;
            }
        };
        let wide: Vec<u16> = HSTRING::from(exe)
            .as_wide()
            .iter()
            .copied()
            .chain(std::iter::once(0))
            .collect();
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        unsafe { RegSetValueExW(hkey, RUN_VALUE_NAME, 0, REG_SZ, Some(bytes)).is_ok() }
    } else {
        unsafe { RegDeleteValueW(hkey, RUN_VALUE_NAME).is_ok() }
    };

    unsafe {
        let _ = RegCloseKey(hkey);
    }
    ok
}
