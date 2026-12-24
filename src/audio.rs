use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use windows::core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, MAX_PATH, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
    AudioSessionStateExpired, ERole, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

pub const MAX_APP_ROWS: usize = 6;

// {870af99c-171d-4f9e-af0d-e63df40c2bc9}
const CLSID_POLICY_CONFIG_CLIENT: GUID =
    GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
// {f8679f50-850a-41cf-9c72-430f290290c8}
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
// {568b9108-44bf-40b4-9006-86afe5b5a620}
const IID_IPOLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);

type SetDefaultEndpointFn =
    unsafe extern "system" fn(this: *mut c_void, device_id: PCWSTR, role: ERole) -> HRESULT;

#[repr(C)]
struct IPolicyConfigVtbl {
    base: IUnknown_Vtbl,
    _get_mix_format: *const c_void,
    _get_device_format: *const c_void,
    _reset_device_format: *const c_void,
    _set_device_format: *const c_void,
    _get_processing_period: *const c_void,
    _set_processing_period: *const c_void,
    _get_share_mode: *const c_void,
    _set_share_mode: *const c_void,
    _get_property_value: *const c_void,
    _set_property_value: *const c_void,
    set_default_endpoint: SetDefaultEndpointFn,
    _set_endpoint_visibility: *const c_void,
}

#[repr(C)]
struct IPolicyConfigVistaVtbl {
    base: IUnknown_Vtbl,
    _get_mix_format: *const c_void,
    _get_device_format: *const c_void,
    _set_device_format: *const c_void,
    _get_processing_period: *const c_void,
    _set_processing_period: *const c_void,
    _get_share_mode: *const c_void,
    _set_share_mode: *const c_void,
    _get_property_value: *const c_void,
    _set_property_value: *const c_void,
    set_default_endpoint: SetDefaultEndpointFn,
    _set_endpoint_visibility: *const c_void,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Speakers,
    Headphones,
    Monitor,
}

#[derive(Clone, Debug)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub is_default: bool,
}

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
    pub devices: Vec<OutputDevice>,
}

impl AudioState {
    pub fn active_device(&self) -> Option<&OutputDevice> {
        self.devices
            .iter()
            .find(|d| d.is_default)
            .or_else(|| self.devices.first())
    }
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
        let devices = self.collect_output_devices();
        AudioState {
            master_volume,
            master_muted,
            apps,
            devices,
        }
    }

    pub fn set_default_output_device(&mut self, device_id: &str) -> bool {
        let wide = HSTRING::from(device_id);
        let ptr = PCWSTR(wide.as_ptr());

        let switched = unsafe {
            let Ok(unknown) =
                CoCreateInstance::<_, IUnknown>(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
            else {
                return false;
            };

            let mut raw: *mut c_void = std::ptr::null_mut();
            if unknown.query(&IID_IPOLICY_CONFIG, &mut raw).is_ok() && !raw.is_null() {
                let vtbl = &*(*(raw as *const *const IPolicyConfigVtbl));
                apply_default_endpoint(raw, vtbl.set_default_endpoint, vtbl.base.Release, ptr)
            } else if unknown.query(&IID_IPOLICY_CONFIG_VISTA, &mut raw).is_ok() && !raw.is_null() {
                let vtbl = &*(*(raw as *const *const IPolicyConfigVistaVtbl));
                apply_default_endpoint(raw, vtbl.set_default_endpoint, vtbl.base.Release, ptr)
            } else {
                false
            }
        };

        if switched {
            self.reset_endpoint();
        }
        switched
    }

    fn collect_output_devices(&self) -> Vec<OutputDevice> {
        let default_id = unsafe {
            self.enumerator
                .GetDefaultAudioEndpoint(eRender, eMultimedia)
                .ok()
                .and_then(|d| get_device_id(&d))
        };

        let Ok(collection) = (unsafe {
            self.enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        }) else {
            return Vec::new();
        };
        let Ok(count) = (unsafe { collection.GetCount() }) else {
            return Vec::new();
        };

        let mut devices = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(device) = (unsafe { collection.Item(i) }) else {
                continue;
            };
            let Some(id) = get_device_id(&device) else {
                continue;
            };
            let (name, kind) = read_device_properties(&device);
            let is_default = default_id.as_deref() == Some(id.as_str());
            devices.push(OutputDevice {
                id,
                name,
                kind,
                is_default,
            });
        }

        // Stable alphabetical ordering so device positions stay predictable when switching.
        devices.sort_by_key(|a| a.name.to_ascii_lowercase());
        devices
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

unsafe fn apply_default_endpoint(
    raw: *mut c_void,
    set_fn: SetDefaultEndpointFn,
    release_fn: unsafe extern "system" fn(*mut c_void) -> u32,
    device_id: PCWSTR,
) -> bool {
    let r1 = set_fn(raw, device_id, eConsole).is_ok();
    let r2 = set_fn(raw, device_id, eMultimedia).is_ok();
    let _ = set_fn(raw, device_id, eCommunications);
    release_fn(raw);
    r1 || r2
}

fn get_device_id(device: &IMMDevice) -> Option<String> {
    let pwstr = unsafe { device.GetId().ok()? };
    let id = unsafe { pwstr.to_string().ok() };
    unsafe {
        CoTaskMemFree(Some(pwstr.0 as *const _));
    }
    id.filter(|s| !s.is_empty())
}

fn read_device_properties(device: &IMMDevice) -> (String, DeviceKind) {
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return ("Output Device".to_string(), DeviceKind::Speakers);
    };

    let name = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }
        .ok()
        .map(|pv| pv.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Output Device".to_string());

    let form_factor = unsafe { store.GetValue(&PKEY_AudioEndpoint_FormFactor) }
        .ok()
        .and_then(|pv| u32::try_from(&pv).ok())
        .unwrap_or(1);

    let kind = match form_factor {
        3 | 5 => DeviceKind::Headphones, // Headphones, Headset
        9 => DeviceKind::Monitor,        // DigitalAudioDisplayDevice (HDMI / DisplayPort)
        _ => DeviceKind::Speakers,
    };

    (name, kind)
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
        CoTaskMemFree(Some(pwstr.0 as *const _));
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

    #[test]
    fn enumerate_and_reselect_current_default_output_device() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut backend = AudioBackend::new().expect("AudioBackend::new failed");
        let state = backend.refresh();
        // Print devices for inspection with --nocapture
        for d in &state.devices {
            println!(
                "device: [{}] {:?} {} ({})",
                if d.is_default { "*" } else { " " },
                d.kind,
                d.name,
                d.id
            );
        }
        if let Some(active) = state.active_device() {
            // Re-selecting the already-active default device verifies IPolicyConfig
            // without changing the user's chosen audio output.
            assert!(
                backend.set_default_output_device(&active.id),
                "IPolicyConfig::SetDefaultEndpoint failed for active device"
            );
        }
        drop(backend);
        unsafe {
            CoUninitialize();
        }
    }
}
