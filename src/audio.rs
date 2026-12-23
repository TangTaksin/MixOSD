use std::collections::HashMap;
use std::path::Path;
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, MAX_PATH, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionStateActive, AudioSessionStateExpired,
    IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

pub const MAX_APP_ROWS: usize = 6;

pub struct AppSession {
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
    pub is_system: bool,
    pub icon: Option<HICON>,
    controls: Vec<ISimpleAudioVolume>,
}

pub struct AudioState {
    pub master_volume: f32,
    pub master_muted: bool,
    pub apps: Vec<AppSession>,
}

pub struct AudioBackend {
    enumerator: IMMDeviceEnumerator,
    endpoint: Option<IAudioEndpointVolume>,
    icon_cache: HashMap<String, Option<HICON>>,
}

impl AudioBackend {
    pub fn new() -> windows::core::Result<Self> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let endpoint = Self::acquire_endpoint(&enumerator).ok();
        Ok(Self {
            enumerator,
            endpoint,
            icon_cache: HashMap::new(),
        })
    }

    fn acquire_endpoint(enumerator: &IMMDeviceEnumerator) -> windows::core::Result<IAudioEndpointVolume> {
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }
    }

    fn acquire_session_manager(&self) -> windows::core::Result<IAudioSessionManager2> {
        let device = unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
        unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }
    }

    fn ensure_endpoint(&mut self) -> Option<&IAudioEndpointVolume> {
        if self.endpoint.is_none() {
            self.endpoint = Self::acquire_endpoint(&self.enumerator).ok();
        }
        self.endpoint.as_ref()
    }

    fn reset_endpoint(&mut self) {
        self.endpoint = Self::acquire_endpoint(&self.enumerator).ok();
    }

    pub fn refresh(&mut self) -> AudioState {
        // Always check default device so plugging in headphones updates cleanly.
        self.reset_endpoint();

        let (master_volume, master_muted) = match self.ensure_endpoint() {
            Some(ep) => {
                let vol = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.0) }.clamp(0.0, 1.0);
                let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                (vol, muted)
            }
            None => (0.0, false),
        };

        let apps = self.collect_sessions();
        AudioState {
            master_volume,
            master_muted,
            apps,
        }
    }

    pub fn adjust_master(&mut self, delta_pct: f32) -> (f32, bool) {
        self.reset_endpoint();
        if let Some(ep) = self.ensure_endpoint() {
            let cur = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.0) };
            let cur_pct = (cur * 100.0).round();
            let next = ((cur_pct + delta_pct).clamp(0.0, 100.0)) / 100.0;
            let _ = unsafe { ep.SetMasterVolumeLevelScalar(next, std::ptr::null()) };
            if delta_pct > 0.0 {
                let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                if muted {
                    let _ = unsafe { ep.SetMute(false, std::ptr::null()) };
                }
            }
            let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
            return (next, muted);
        }
        (0.0, false)
    }

    pub fn set_master(&mut self, level: f32) -> (f32, bool) {
        let clamped = level.clamp(0.0, 1.0);
        if self.endpoint.is_none() {
            self.reset_endpoint();
        }
        if let Some(ep) = self.ensure_endpoint() {
            let _ = unsafe { ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null()) };
            if clamped > 0.001 {
                let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
                if muted {
                    let _ = unsafe { ep.SetMute(false, std::ptr::null()) };
                }
            }
            let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
            return (clamped, muted);
        }
        (clamped, false)
    }

    pub fn toggle_master_mute(&mut self) -> (f32, bool) {
        self.reset_endpoint();
        if let Some(ep) = self.ensure_endpoint() {
            let muted = unsafe { ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) };
            let next = !muted;
            let _ = unsafe { ep.SetMute(next, std::ptr::null()) };
            let vol = unsafe { ep.GetMasterVolumeLevelScalar().unwrap_or(0.0) }.clamp(0.0, 1.0);
            return (vol, next);
        }
        (0.0, false)
    }

    pub fn set_app_volume(session: &mut AppSession, level: f32) {
        let clamped = level.clamp(0.0, 1.0);
        session.volume = clamped;
        let should_unmute = clamped > 0.001 && session.muted;
        if should_unmute {
            session.muted = false;
        }
        for ctrl in &session.controls {
            let _ = unsafe { ctrl.SetMasterVolume(clamped, std::ptr::null()) };
            if should_unmute {
                let _ = unsafe { ctrl.SetMute(false, std::ptr::null()) };
            }
        }
    }

    pub fn toggle_app_mute(session: &mut AppSession) {
        let next = !session.muted;
        session.muted = next;
        for ctrl in &session.controls {
            let _ = unsafe { ctrl.SetMute(next, std::ptr::null()) };
        }
    }

    fn collect_sessions(&mut self) -> Vec<AppSession> {
        let Ok(mgr) = self.acquire_session_manager() else {
            return Vec::new();
        };
        let Ok(enumerator) = (unsafe { mgr.GetSessionEnumerator() }) else {
            return Vec::new();
        };
        let Ok(count) = (unsafe { enumerator.GetCount() }) else {
            return Vec::new();
        };

        let mut grouped: HashMap<String, AppSession> = HashMap::new();
        let my_pid = std::process::id();

        for i in 0..count {
            let Ok(ctrl) = (unsafe { enumerator.GetSession(i) }) else {
                continue;
            };
            let Ok(state) = (unsafe { ctrl.GetState() }) else {
                continue;
            };
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(simple) = ctrl.cast::<ISimpleAudioVolume>() else {
                continue;
            };

            let is_system = unsafe { ctrl2.IsSystemSoundsSession() == S_OK };
            let pid = unsafe { ctrl2.GetProcessId().unwrap_or(0) };
            if pid == my_pid {
                continue;
            }
            if !is_system && pid == 0 {
                continue;
            }

            let active = state == AudioSessionStateActive;
            let volume = unsafe { simple.GetMasterVolume().unwrap_or(1.0) }.clamp(0.0, 1.0);
            let muted = unsafe { simple.GetMute().map(|b| b.as_bool()).unwrap_or(false) };

            let (id, name, icon_key) = if is_system {
                ("__system__".to_string(), "System".to_string(), None)
            } else {
                let exe_path = query_process_path(pid);
                let display = match exe_path.as_deref() {
                    Some(p) => friendly_name_from_path(p),
                    None => {
                        let raw = get_session_display_name(&ctrl2);
                        if !raw.is_empty() {
                            raw
                        } else {
                            continue;
                        }
                    }
                };
                let key = exe_path
                    .as_deref()
                    .map(|p| p.to_ascii_lowercase())
                    .unwrap_or_else(|| format!("pid:{pid}"));
                (key, display, exe_path)
            };

            if let Some(existing) = grouped.get_mut(&id) {
                existing.active |= active;
                if active {
                    existing.volume = volume;
                    existing.muted = muted;
                }
                existing.controls.push(simple);
            } else {
                let icon = icon_key.as_deref().and_then(|p| self.get_cached_icon(p));
                grouped.insert(
                    id.clone(),
                    AppSession {
                        name,
                        volume,
                        muted,
                        active,
                        is_system,
                        icon,
                        controls: vec![simple],
                    },
                );
            }
        }

        let mut list: Vec<AppSession> = grouped
            .into_values()
            // Show active apps always; keep inactive non-system apps so user can adjust paused media too.
            .filter(|s| s.active || !s.is_system)
            .collect();

        list.sort_by(|a, b| {
            // Active first, then non-system before system, then alphabetical.
            b.active
                .cmp(&a.active)
                .then_with(|| a.is_system.cmp(&b.is_system))
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        list.truncate(MAX_APP_ROWS);
        list
    }

    fn get_cached_icon(&mut self, exe_path: &str) -> Option<HICON> {
        let key = exe_path.to_ascii_lowercase();
        if let Some(&cached) = self.icon_cache.get(&key) {
            return cached;
        }
        let icon = load_exe_icon(exe_path);
        self.icon_cache.insert(key, icon);
        icon
    }
}

impl Drop for AudioBackend {
    fn drop(&mut self) {
        for icon in self.icon_cache.values().flatten() {
            unsafe {
                let _ = DestroyIcon(*icon);
            }
        }
    }
}

fn query_process_path(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
    let mut buf = vec![0u16; MAX_PATH as usize * 2];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .is_ok()
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

fn get_session_display_name(ctrl2: &IAudioSessionControl2) -> String {
    let Ok(pwstr) = (unsafe { ctrl2.GetDisplayName() }) else {
        return String::new();
    };
    let s = unsafe { pwstr.to_string().unwrap_or_default() };
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
    }
    if s.starts_with('@') {
        String::new()
    } else {
        s
    }
}

fn friendly_name_from_path(path: &str) -> String {
    let stem = Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("App");

    // Clean up common executable names slightly.
    let lower = stem.to_ascii_lowercase();
    match lower.as_str() {
        "chrome" => "Chrome".to_string(),
        "msedge" => "Edge".to_string(),
        "firefox" => "Firefox".to_string(),
        "brave" => "Brave".to_string(),
        "helium" => "Helium".to_string(),
        "spotify" => "Spotify".to_string(),
        "discord" => "Discord".to_string(),
        "steam" | "steamwebhelper" => "Steam".to_string(),
        "obs64" => "OBS".to_string(),
        "vlc" => "VLC".to_string(),
        "mpc-hc64" => "MPC-HC".to_string(),
        "resolve" => "Resolve".to_string(),
        "code" => "VS Code".to_string(),
        "explorer" => "Explorer".to_string(),
        "windowsterminal" => "Terminal".to_string(),
        "line" => "LINE".to_string(),
        "unity" => "Unity".to_string(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "App".to_string(),
            }
        }
    }
}

fn load_exe_icon(exe_path: &str) -> Option<HICON> {
    let wide = HSTRING::from(exe_path);
    let mut shfi = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            &wide,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res != 0 && !shfi.hIcon.is_invalid() {
        Some(shfi.hIcon)
    } else {
        None
    }
}
