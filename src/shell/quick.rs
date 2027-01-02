//! Quick Settings panel: volume, brightness, media keys, Wi-Fi, battery.
//! Works without Explorer (talks to the Windows APIs directly).

use super::win::wide;

fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::WiFi::*;

// ------------------------------------------------------------------ COM helpers

unsafe fn vfn<T>(obj: *mut c_void, index: usize) -> T {
    let vtbl = *(obj as *const *const usize);
    std::mem::transmute_copy(&*vtbl.add(index))
}

unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = vfn(obj, 2);
        f(obj);
    }
}

// ------------------------------------------------------------------ volume (Core Audio)

const CLSID_MMDEVICEENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IMMDEVICEENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_IAUDIOENDPOINTVOLUME: GUID = GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);

/// The default speakers' volume control (IAudioEndpointVolume).
pub struct Volume(*mut c_void);

impl Volume {
    pub fn open() -> Option<Self> {
        Self::of(0)
    }

    /// The default microphone's.
    pub fn open_input() -> Option<Self> {
        Self::of(1)
    }

    fn of(flow: i32) -> Option<Self> {
        unsafe {
            use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx};
            CoInitializeEx(null(), 0x2);
            let mut en: *mut c_void = null_mut();
            if CoCreateInstance(&CLSID_MMDEVICEENUMERATOR, null_mut(), 23, &IID_IMMDEVICEENUMERATOR, &mut en) < 0 || en.is_null() {
                return None;
            }
            // IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eMultimedia)
            let get_default: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = vfn(en, 4);
            let mut dev: *mut c_void = null_mut();
            let hr = get_default(en, flow, 1, &mut dev);
            release(en);
            if hr < 0 || dev.is_null() {
                return None;
            }
            // IMMDevice::Activate
            let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = vfn(dev, 3);
            let mut vol: *mut c_void = null_mut();
            let hr = activate(dev, &IID_IAUDIOENDPOINTVOLUME, 23, null(), &mut vol);
            release(dev);
            (hr >= 0 && !vol.is_null()).then_some(Volume(vol))
        }
    }

    /// 0.0 ..= 1.0
    pub fn level(&self) -> f32 {
        let mut v = 0.0f32;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = vfn(self.0, 9);
            f(self.0, &mut v);
        }
        v
    }

    pub fn set_level(&self, v: f32) {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32 = vfn(self.0, 7);
            f(self.0, v.clamp(0.0, 1.0), null());
        }
    }

    /// -1 left only … 1 right only. None: not two channels.
    pub fn balance(&self) -> Option<f32> {
        unsafe {
            let count: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = vfn(self.0, 5);
            let get: unsafe extern "system" fn(*mut c_void, u32, *mut f32) -> i32 = vfn(self.0, 13);
            let (mut n, mut l, mut r) = (0, 0.0f32, 0.0f32);
            if count(self.0, &mut n) < 0 || n != 2 || get(self.0, 0, &mut l) < 0 || get(self.0, 1, &mut r) < 0 {
                return None;
            }
            let most = l.max(r);
            Some(if most <= 0.0 { 0.0 } else { (r - l) / most })
        }
    }

    pub fn set_balance(&self, b: f32) {
        unsafe {
            let set: unsafe extern "system" fn(*mut c_void, u32, f32, *const GUID) -> i32 = vfn(self.0, 11);
            let v = self.level();
            set(self.0, 0, v * (1.0 - b.max(0.0)), null());
            set(self.0, 1, v * (1.0 + b.min(0.0)), null());
        }
    }

    pub fn muted(&self) -> bool {
        let mut m = 0i32;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = vfn(self.0, 15);
            f(self.0, &mut m);
        }
        m != 0
    }

    pub fn set_muted(&self, m: bool) {
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> i32 = vfn(self.0, 14);
            f(self.0, m as i32, null());
        }
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        unsafe { release(self.0) };
    }
}

// ------------------------------------------------------------------ media keys, battery

pub fn battery() -> Option<(u8, bool)> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { zeroed() };
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 || s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some((s.BatteryLifePercent, s.ACLineStatus == 1))
}

/// How long the battery will last, in seconds (if Windows knows yet).
pub fn battery_left() -> Option<u32> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s: SYSTEM_POWER_STATUS = unsafe { zeroed() };
    (unsafe { GetSystemPowerStatus(&mut s) } != 0 && s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime)
}

// ------------------------------------------------------------------ brightness

/// Monitor brightness, read and set on a background thread because the
/// monitor (DDC/CI) or WMI can take a while to answer.
pub struct Brightness {
    tx: Sender<u32>,
    pub value: Arc<Mutex<Option<u32>>>,
}

enum BrightMode {
    Ddc(Vec<HANDLE>),
    Wmi,
}

impl Brightness {
    pub fn start() -> Self {
        let (tx, rx) = channel::<u32>();
        let value = Arc::new(Mutex::new(None));
        let v = value.clone();
        std::thread::spawn(move || brightness_thread(rx, v));
        Self { tx, value }
    }

    pub fn set(&self, percent: u32) {
        *self.value.lock().unwrap_or_else(|p| p.into_inner()) = Some(percent);
        let _ = self.tx.send(percent);
    }
}

fn brightness_thread(rx: Receiver<u32>, value: Arc<Mutex<Option<u32>>>) {
    let mut mode = None;
    // External monitors: DDC/CI.
    unsafe {
        use windows_sys::Win32::Devices::Display::*;
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut n = 0u32;
        if GetNumberOfPhysicalMonitorsFromHMONITOR(mon, &mut n) != 0 && n > 0 {
            let mut list: Vec<PHYSICAL_MONITOR> = vec![zeroed(); n as usize];
            if GetPhysicalMonitorsFromHMONITOR(mon, n, list.as_mut_ptr()) != 0 {
                let (mut lo, mut cur, mut hi) = (0u32, 0u32, 0u32);
                let h = list[0].hPhysicalMonitor;
                if GetMonitorBrightness(h, &mut lo, &mut cur, &mut hi) != 0 && hi > lo {
                    *value.lock().unwrap_or_else(|p| p.into_inner()) = Some((cur - lo) * 100 / (hi - lo));
                    mode = Some(BrightMode::Ddc(list.iter().map(|m| m.hPhysicalMonitor).collect()));
                }
            }
        }
    }
    // Laptop screens: WMI.
    if mode.is_none() {
        if let Some(v) = powershell("(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1).CurrentBrightness") {
            if let Ok(p) = v.trim().parse::<u32>() {
                *value.lock().unwrap_or_else(|p| p.into_inner()) = Some(p.min(100));
                mode = Some(BrightMode::Wmi);
            }
        }
    }
    let Some(mode) = mode else { return };
    while let Ok(mut p) = rx.recv() {
        // Only the latest value matters while the slider is being dragged.
        while let Ok(newer) = rx.try_recv() {
            p = newer;
        }
        match &mode {
            BrightMode::Ddc(handles) => unsafe {
                use windows_sys::Win32::Devices::Display::{GetMonitorBrightness, SetMonitorBrightness};
                for &h in handles {
                    let (mut lo, mut cur, mut hi) = (0u32, 0u32, 0u32);
                    if GetMonitorBrightness(h, &mut lo, &mut cur, &mut hi) != 0 && hi > lo {
                        SetMonitorBrightness(h, lo + (hi - lo) * p / 100);
                    }
                }
            },
            BrightMode::Wmi => {
                powershell(&format!(
                    "Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=1;Brightness={p}}} | Out-Null"
                ));
            }
        }
    }
}

fn powershell(cmd: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", cmd])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

// ------------------------------------------------------------------ Wi-Fi (WLAN API)

#[derive(Clone, Debug)]
pub struct Net {
    pub ssid: String,
    pub profile: String,
    pub signal: u32,
    pub secured: bool,
    pub connected: bool,
    pub auth: i32,
    pub cipher: i32,
}

impl Net {
    /// Profile <authentication>/<encryption> for networks we can join with a password.
    pub fn security(&self) -> Option<(&'static str, &'static str)> {
        if !self.secured {
            return Some(("open", "none"));
        }
        let enc = if self.cipher == 2 { "TKIP" } else { "AES" };
        match self.auth {
            4 => Some(("WPAPSK", enc)),
            7 => Some(("WPA2PSK", enc)),
            9 => Some(("WPA3SAE", "AES")),
            _ => None, // enterprise / WEP: leave it to Windows Settings
        }
    }
}

#[derive(Default)]
pub struct WifiState {
    pub present: bool,
    pub radio_on: bool,
    pub networks: Vec<Net>,
    pub status: String,
}

enum WifiCmd {
    Scan,
    Connect { net: Net, password: Option<String> },
    Disconnect,
    Radio(bool),
}

pub struct Wifi {
    tx: Sender<WifiCmd>,
    pub state: Arc<Mutex<WifiState>>,
    active: Arc<AtomicBool>,
}

impl Wifi {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(WifiState::default()));
        let active = Arc::new(AtomicBool::new(false));
        let (s, a) = (state.clone(), active.clone());
        std::thread::Builder::new()
            .name("delfin-wifi".into())
            .spawn(move || unsafe { wifi_thread(rx, s, a) })
            .ok();
        Self { tx, state, active }
    }

    /// The panel is open: refresh often and scan now.
    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
        if on {
            let _ = self.tx.send(WifiCmd::Scan);
        }
    }

    pub fn connect(&self, net: Net, password: Option<String>) {
        let _ = self.tx.send(WifiCmd::Connect { net, password });
    }

    pub fn disconnect(&self) {
        let _ = self.tx.send(WifiCmd::Disconnect);
    }

    pub fn set_radio(&self, on: bool) {
        let _ = self.tx.send(WifiCmd::Radio(on));
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn profile_xml(net: &Net, password: Option<&str>) -> Option<String> {
    let (auth, enc) = net.security()?;
    let hex: String = net.ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let name = xml_escape(&net.ssid);
    let key = match password {
        Some(p) if auth != "open" => format!(
            "<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            xml_escape(p)
        ),
        _ => String::new(),
    };
    Some(format!(
        "<?xml version=\"1.0\"?>\
<WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
<name>{name}</name>\
<SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
<connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
<MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption>{key}</security></MSM>\
</WLANProfile>"
    ))
}

unsafe fn wifi_thread(rx: Receiver<WifiCmd>, state: Arc<Mutex<WifiState>>, active: Arc<AtomicBool>) {
    let mut ver = 0u32;
    let mut h: HANDLE = null_mut();
    if WlanOpenHandle(2, null(), &mut ver, &mut h) != 0 {
        return;
    }
    let mut pending: Option<(String, Instant)> = None;
    let mut first_round = true;
    loop {
        // Find the (first) wireless adapter each round: it can come and go.
        let mut ifs: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
        let guid = if WlanEnumInterfaces(h, null(), &mut ifs) == 0 && !ifs.is_null() && (*ifs).dwNumberOfItems > 0 {
            let g = (*ifs).InterfaceInfo[0].InterfaceGuid;
            WlanFreeMemory(ifs as *const c_void);
            Some(g)
        } else {
            if !ifs.is_null() {
                WlanFreeMemory(ifs as *const c_void);
            }
            None
        };

        let mut status: Option<String> = None;
        let timeout = if active.load(Ordering::Relaxed) || pending.is_some() { 2 } else { 15 };
        let cmd = if std::mem::take(&mut first_round) {
            None // read the state right away at start-up
        } else {
            match rx.recv_timeout(Duration::from_secs(timeout)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        if let (Some(g), Some(cmd)) = (guid, cmd) {
            match cmd {
                WifiCmd::Scan => {
                    WlanScan(h, &g, null(), null(), null());
                }
                WifiCmd::Disconnect => {
                    WlanDisconnect(h, &g, null());
                }
                WifiCmd::Radio(on) => {
                    let st = WLAN_PHY_RADIO_STATE {
                        dwPhyIndex: 0,
                        dot11SoftwareRadioState: if on { 1 } else { 2 },
                        dot11HardwareRadioState: if on { 1 } else { 2 },
                    };
                    let r = WlanSetInterface(h, &g, 4, size_of::<WLAN_PHY_RADIO_STATE>() as u32, &st as *const _ as *const c_void, null());
                    if r != 0 {
                        status = Some(crate::i18n::tr("Windows didn't allow switching Wi-Fi (try Settings).").into());
                    }
                }
                WifiCmd::Connect { net, password } => {
                    let mut profile = net.profile.clone();
                    let mut ok = true;
                    if profile.is_empty() || password.is_some() {
                        match profile_xml(&net, password.as_deref()) {
                            Some(xml) => {
                                let x = wide(&xml);
                                let mut reason = 0u32;
                                if WlanSetProfile(h, &g, 0, x.as_ptr(), null(), 1, null(), &mut reason) == 0 {
                                    profile = net.ssid.clone();
                                } else {
                                    ok = false;
                                    status = Some(crate::i18n::trf("Couldn't save the settings for {}.", &[&net.ssid]));
                                }
                            }
                            None => {
                                ok = false;
                                status = Some(crate::i18n::trf("{} needs Windows Settings to connect.", &[&net.ssid]));
                            }
                        }
                    }
                    if ok {
                        let p = wide(&profile);
                        let params = WLAN_CONNECTION_PARAMETERS {
                            wlanConnectionMode: 0, // wlan_connection_mode_profile
                            strProfile: p.as_ptr(),
                            pDot11Ssid: null_mut(),
                            pDesiredBssidList: null_mut(),
                            dot11BssType: 1, // infrastructure
                            dwFlags: 0,
                        };
                        if WlanConnect(h, &g, &params, null()) == 0 {
                            status = Some(crate::i18n::trf("Connecting to {}…", &[&net.ssid]));
                            pending = Some((net.ssid.clone(), Instant::now()));
                        } else {
                            status = Some(crate::i18n::trf("Couldn't connect to {}.", &[&net.ssid]));
                        }
                    }
                }
            }
        }

        // Refresh the network list and radio state.
        let mut networks: Vec<Net> = Vec::new();
        let mut radio_on = false;
        if let Some(g) = guid {
            let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
            if WlanGetAvailableNetworkList(h, &g, 0, null(), &mut list) == 0 && !list.is_null() {
                let n = (*list).dwNumberOfItems as usize;
                let items = std::slice::from_raw_parts((*list).Network.as_ptr(), n);
                for it in items {
                    let len = (it.dot11Ssid.uSSIDLength as usize).min(32);
                    let ssid = String::from_utf8_lossy(&it.dot11Ssid.ucSSID[..len]).to_string();
                    if ssid.is_empty() {
                        continue; // hidden network
                    }
                    let net = Net {
                        ssid,
                        profile: from_wide(&it.strProfileName),
                        signal: it.wlanSignalQuality,
                        secured: it.bSecurityEnabled != 0,
                        connected: it.dwFlags & 1 != 0,
                        auth: it.dot11DefaultAuthAlgorithm,
                        cipher: it.dot11DefaultCipherAlgorithm,
                    };
                    // The same network can be listed with and without a saved profile.
                    if let Some(old) = networks.iter_mut().find(|x| x.ssid == net.ssid) {
                        if net.connected || (old.profile.is_empty() && !net.profile.is_empty()) {
                            *old = Net { signal: old.signal.max(net.signal), ..net };
                        }
                    } else {
                        networks.push(net);
                    }
                }
                WlanFreeMemory(list as *const c_void);
            }
            let mut size = 0u32;
            let mut data: *mut c_void = null_mut();
            if WlanQueryInterface(h, &g, 4, null(), &mut size, &mut data, null_mut()) == 0 && !data.is_null() {
                let rs = &*(data as *const WLAN_RADIO_STATE);
                radio_on = (0..rs.dwNumberOfPhys.min(64) as usize)
                    .any(|i| rs.PhyRadioState[i].dot11SoftwareRadioState == 1 && rs.PhyRadioState[i].dot11HardwareRadioState == 1);
                WlanFreeMemory(data);
            }
        }
        networks.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));

        if let Some((ssid, t)) = &pending {
            if networks.iter().any(|n| n.connected && n.ssid == *ssid) {
                status = Some(String::new());
                pending = None;
            } else if t.elapsed() > Duration::from_secs(20) {
                status = Some(crate::i18n::trf("Couldn't connect to {}. Check the password.", &[ssid]));
                pending = None;
            }
        }

        // Wake the UI only when something it shows changed.
        let changed = {
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            let same_nets = s.networks.len() == networks.len()
                && s.networks
                    .iter()
                    .zip(&networks)
                    .all(|(a, b)| a.ssid == b.ssid && a.signal == b.signal && a.connected == b.connected && a.profile == b.profile);
            let changed = s.present != guid.is_some() || s.radio_on != radio_on || !same_nets || status.is_some();
            s.present = guid.is_some();
            s.radio_on = radio_on;
            s.networks = networks;
            if let Some(st) = status {
                s.status = st;
            }
            changed
        };
        if changed {
        }
    }
}

/// Name of the wired (Ethernet) adapter that is up and routed (it has a gateway).
pub fn wired_name() -> Option<String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
    const GAA_FLAG_INCLUDE_GATEWAYS: u32 = 0x80;
    const SKIP: u32 = 0x2 | 0x4 | 0x8; // no anycast, multicast, DNS servers
    unsafe {
        let mut size = 16 * 1024u32;
        let mut buf: Vec<u64> = vec![0; size as usize / 8];
        let mut r = GetAdaptersAddresses(0, GAA_FLAG_INCLUDE_GATEWAYS | SKIP, null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size);
        if r == 111 {
            // ERROR_BUFFER_OVERFLOW: retry with the size Windows asked for
            buf = vec![0; size as usize / 8 + 1];
            r = GetAdaptersAddresses(0, GAA_FLAG_INCLUDE_GATEWAYS | SKIP, null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut size);
        }
        if r != 0 {
            return None;
        }
        let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !a.is_null() {
            let ad = &*a;
            // 6 = Ethernet, OperStatus 1 = up
            if ad.IfType == 6 && ad.OperStatus == 1 && !ad.FirstGatewayAddress.is_null() {
                let mut n = 0;
                while !ad.FriendlyName.is_null() && *ad.FriendlyName.add(n) != 0 {
                    n += 1;
                }
                if n == 0 {
                    return Some("Ethernet".into());
                }
                return Some(String::from_utf16_lossy(std::slice::from_raw_parts(ad.FriendlyName, n)));
            }
            a = ad.Next;
        }
    }
    None
}
