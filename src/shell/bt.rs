//! Bluetooth for the panel: the paired devices, and connecting those that play
//! sound. (Others connect by themselves when they are switched on.) New ones
//! are looked for while the pop-up is open, and paired from there: `pair`.

use windows_sys::Win32::Devices::Bluetooth::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    /// An icon of ui/cosmic/icons.slint.
    pub sign: &'static str,
}

/// The major class of device, in bits 8 to 12.
fn sign(class: u32) -> &'static str {
    match class >> 8 & 0x1F {
        2 => "Phone",
        4 => "Headphones",
        5 if class & 0x80 != 0 => "Mouse",
        5 => "Keyboard",
        _ => "Bluetooth",
    }
}

/// The paired devices, connected ones first. Takes a moment: not for the UI thread.
pub fn devices() -> Vec<Device> {
    type First = unsafe extern "system" fn(*const BLUETOOTH_DEVICE_SEARCH_PARAMS, *mut BLUETOOTH_DEVICE_INFO) -> isize;
    type Next = unsafe extern "system" fn(isize, *mut BLUETOOTH_DEVICE_INFO) -> i32;
    type Close = unsafe extern "system" fn(isize) -> i32;
    let mut out: Vec<Device> = Vec::new();
    unsafe {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        // (Not every edition of Windows has it.)
        let lib = LoadLibraryW(super::win::wide("bluetoothapis.dll").as_ptr());
        if lib.is_null() {
            return out;
        }
        let f = |name: &[u8]| GetProcAddress(lib, name.as_ptr());
        let (Some(first), Some(next), Some(close)) = (f(b"BluetoothFindFirstDevice\0"), f(b"BluetoothFindNextDevice\0"), f(b"BluetoothFindDeviceClose\0")) else { return out };
        let (first, next, close) = (std::mem::transmute::<_, First>(first), std::mem::transmute::<_, Next>(next), std::mem::transmute::<_, Close>(close));
        let mut p: BLUETOOTH_DEVICE_SEARCH_PARAMS = std::mem::zeroed();
        p.dwSize = std::mem::size_of_val(&p) as u32;
        (p.fReturnAuthenticated, p.fReturnRemembered, p.fReturnConnected) = (1, 1, 1);
        let mut d: BLUETOOTH_DEVICE_INFO = std::mem::zeroed();
        d.dwSize = std::mem::size_of_val(&d) as u32;
        let h = first(&p, &mut d);
        if h == 0 {
            return out;
        }
        loop {
            let n = d.szName.iter().position(|c| *c == 0).unwrap_or(d.szName.len());
            let name = String::from_utf16_lossy(&d.szName[..n]);
            if !name.trim().is_empty() {
                out.push(Device { name, connected: d.fConnected != 0, sign: sign(d.ulClassofDevice) });
            }
            if out.len() > 50 || next(h, &mut d) == 0 {
                break;
            }
        }
        close(h);
    }
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Connect or disconnect headphones and speakers: Windows' sound drivers for
/// Bluetooth do that when asked. False for anything else.
pub fn connect(name: &str, on: bool) -> bool {
    try_connect(name, on).unwrap_or(false)
}

fn try_connect(name: &str, on: bool) -> windows::core::Result<bool> {
    use windows::core::GUID;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::KernelStreaming::{IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
    /// KSPROPSETID_BtAudio: one-shot reconnect, one-shot disconnect.
    const BT_AUDIO: GUID = GUID::from_u128(0x7fa06c40_b8f6_4c7e_8556_e8c33a12e54d);
    let wanted = name.to_lowercase();
    let mut done = false;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        // (Out of reach they are "unplugged".)
        let list = all.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0))?;
        for i in 0..list.GetCount()? {
            let one = || -> windows::core::Result<bool> {
                let d = list.Item(i)?;
                // "Headphones (WH-1000XM5)"
                let shown = d.OpenPropertyStore(STGM_READ)?.GetValue(&windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName)?.to_string().to_lowercase();
                if !shown.contains(&wanted) {
                    return Ok(false);
                }
                let parts: IDeviceTopology = d.Activate(CLSCTX_ALL, None)?;
                let id = parts.GetConnector(0)?.GetDeviceIdConnectedTo()?;
                let filter = all.GetDevice(windows::core::PCWSTR(id.0));
                CoTaskMemFree(Some(id.0 as _));
                let control: IKsControl = filter?.Activate(CLSCTX_ALL, None)?;
                let ask = KSIDENTIFIER { Anonymous: KSIDENTIFIER_0 { Anonymous: KSIDENTIFIER_0_0 { Set: BT_AUDIO, Id: !on as u32, Flags: 1 /* KSPROPERTY_TYPE_GET */ } } };
                let mut n = 0;
                control.KsProperty(&ask, std::mem::size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut n)?;
                Ok(true)
            };
            done |= one().unwrap_or(false);
        }
    }
    Ok(done)
}

/// A device nearby that isn't paired.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// Windows' name for it.
    pub id: String,
    pub name: String,
}

/// What a device that is being paired wants to know.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// The same number is on both?
    Same(String),
    /// This number is to be typed on the device.
    Type(String),
    /// The number the device shows, or its booklet.
    Enter,
}

pub enum Answer {
    No,
    Yes,
    Pin(String),
}

#[derive(Default)]
struct Pairing {
    found: Vec<Found>,
    /// The device, and what it asks.
    asks: Option<(String, Ask)>,
    answer: Option<std::sync::mpsc::Sender<Answer>>,
}

static PAIRING: std::sync::Mutex<Pairing> = std::sync::Mutex::new(Pairing { found: Vec::new(), asks: None, answer: None });
static LOOKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LOOKER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn pairing() -> std::sync::MutexGuard<'static, Pairing> {
    PAIRING.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn found() -> Vec<Found> {
    let mut f = pairing().found.clone();
    f.sort_by_key(|d| d.name.to_lowercase());
    f
}

pub fn asks() -> Option<(String, Ask)> {
    pairing().asks.clone()
}

pub fn answer(a: Answer) {
    let mut p = pairing();
    p.asks = None;
    if let Some(tx) = p.answer.take() {
        let _ = tx.send(a);
    }
}

/// Look for new devices, or stop (that takes power, and slows down what is connected).
pub fn look(on: bool) {
    use std::sync::atomic::Ordering;
    LOOKING.store(on, Ordering::Relaxed);
    if !on {
        answer(Answer::No);
        return;
    }
    if LOOKER.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = std::thread::Builder::new().name("delfin-bluetooth".into()).spawn(|| {
        if let Err(e) = watch() {
            super::shell_log(&format!("bluetooth: {e}"));
        }
        pairing().found.clear();
        LOOKER.store(false, Ordering::Release);
    });
}

fn watch() -> windows::core::Result<()> {
    use windows::core::HSTRING;
    use windows::Devices::Bluetooth::{BluetoothDevice, BluetoothLEDevice};
    use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher};
    use windows::Foundation::TypedEventHandler;
    unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED).ok()? };
    let mut watchers = Vec::new();
    for which in [BluetoothDevice::GetDeviceSelectorFromPairingState(false), BluetoothLEDevice::GetDeviceSelectorFromPairingState(false)] {
        let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&which?, None, DeviceInformationKind::AssociationEndpoint)?;
        // (Devices that don't say what they are called can't be told apart: they stay out.)
        w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(|_, d| {
            if let Some(d) = d.as_ref() {
                let (id, name) = (d.Id()?.to_string(), d.Name()?.to_string());
                let mut p = pairing();
                if !name.trim().is_empty() && !p.found.iter().any(|f| f.id == id || f.name == name) {
                    p.found.push(Found { id, name });
                }
            }
            Ok(())
        }))?;
        // (Somebody has to listen to these, or the watcher ends after the first round.)
        w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, _| Ok(())))?;
        w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(|_, d| {
            if let Some(d) = d.as_ref() {
                let id: HSTRING = d.Id()?;
                pairing().found.retain(|f| id != f.id.as_str());
            }
            Ok(())
        }))?;
        w.Start()?;
        watchers.push(w);
    }
    while LOOKING.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    for w in watchers {
        let _ = w.Stop();
    }
    Ok(())
}

/// Takes as long as the person needs to answer. False: it didn't work.
pub fn pair(id: &str) -> bool {
    let ok = try_pair(id).unwrap_or_else(|e| {
        super::shell_log(&format!("pairing: {e}"));
        false
    });
    let mut p = pairing();
    p.asks = None;
    p.answer = None;
    if ok {
        p.found.retain(|f| f.id != id);
    }
    ok
}

fn try_pair(id: &str) -> windows::core::Result<bool> {
    use windows::core::HSTRING;
    use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationCustomPairing, DevicePairingKinds as Kinds, DevicePairingRequestedEventArgs, DevicePairingResultStatus as Status};
    use windows::Foundation::TypedEventHandler;
    unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED).ok()? };
    let d = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?;
    let name = d.Name()?.to_string();
    let custom = d.Pairing()?.Custom()?;
    custom.PairingRequested(&TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(move |_, a| {
        let Some(a) = a.as_ref() else { return Ok(()) };
        let ask = match a.PairingKind()? {
            Kinds::ConfirmOnly => return a.Accept(),
            Kinds::DisplayPin => {
                // It is the device that answers.
                pairing().asks = Some((name.clone(), Ask::Type(a.Pin()?.to_string())));
                return a.Accept();
            }
            Kinds::ConfirmPinMatch => Ask::Same(a.Pin()?.to_string()),
            Kinds::ProvidePin => Ask::Enter,
            _ => return Ok(()),
        };
        let wait = a.GetDeferral()?;
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut p = pairing();
            p.asks = Some((name.clone(), ask));
            p.answer = Some(tx);
        }
        // (Not accepting it is a no.)
        let r = match rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(Answer::Yes) => a.Accept(),
            Ok(Answer::Pin(pin)) => a.AcceptWithPin(&HSTRING::from(pin.trim())),
            _ => Ok(()),
        };
        pairing().asks = None;
        wait.Complete()?;
        r
    }))?;
    let kinds = Kinds::ConfirmOnly | Kinds::DisplayPin | Kinds::ProvidePin | Kinds::ConfirmPinMatch;
    let s = custom.PairAsync(kinds)?.join()?.Status()?;
    Ok(s == Status::Paired || s == Status::AlreadyPaired)
}

#[cfg(test)]
mod tests {
    #[test]
    fn signs() {
        assert_eq!(super::sign(0x240404), "Headphones");
        assert_eq!(super::sign(0x002580), "Mouse");
        assert_eq!(super::sign(0x002540), "Keyboard");
        assert_eq!(super::sign(0x5A020C), "Phone");
        assert_eq!(super::sign(0), "Bluetooth");
    }
}
