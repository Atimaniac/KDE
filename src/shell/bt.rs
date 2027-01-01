//! Bluetooth for the panel: the paired devices, and connecting those that play
//! sound. (Others connect by themselves when they are switched on; pairing is
//! left to Windows.)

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
