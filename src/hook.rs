use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK,
    KBDLLHOOKSTRUCT, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const WM_APP_VOL_UP: u32 = WM_APP + 10;
pub const WM_APP_VOL_DOWN: u32 = WM_APP + 11;
pub const WM_APP_VOL_MUTE: u32 = WM_APP + 12;

static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);

pub struct KeyboardHook;

impl KeyboardHook {
    pub fn install(hwnd: HWND) -> windows::core::Result<Self> {
        TARGET_HWND.store(hwnd.0 as isize, Ordering::Release);
        PAUSED.store(false, Ordering::Release);
        let hhook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0)? };
        HOOK_HANDLE.store(hhook.0 as isize, Ordering::Release);
        Ok(Self)
    }

    pub fn set_paused(paused: bool) {
        PAUSED.store(paused, Ordering::Release);
    }

    pub fn is_paused() -> bool {
        PAUSED.load(Ordering::Acquire)
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        let raw = HOOK_HANDLE.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(raw as *mut _));
            }
        }
        TARGET_HWND.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn ll_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && !PAUSED.load(Ordering::Relaxed) {
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_down || is_up {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as u16;
            let post_msg = if vk == VK_VOLUME_UP.0 {
                Some(WM_APP_VOL_UP)
            } else if vk == VK_VOLUME_DOWN.0 {
                Some(WM_APP_VOL_DOWN)
            } else if vk == VK_VOLUME_MUTE.0 {
                Some(WM_APP_VOL_MUTE)
            } else {
                None
            };

            if let Some(app_msg) = post_msg {
                let raw_hwnd = TARGET_HWND.load(Ordering::Acquire);
                if raw_hwnd != 0 {
                    if is_down {
                        let hwnd = HWND(raw_hwnd as *mut _);
                        let _ = PostMessageW(hwnd, app_msg, WPARAM(0), LPARAM(0));
                    }
                    // Swallow both keydown and keyup so Windows does not get orphaned events
                    // or pop up the single-bar OSD.
                    return LRESULT(1);
                }
            }
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}
