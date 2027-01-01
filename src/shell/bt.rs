//! Bluetooth for the panel: the radio and the paired devices. (Connecting and
//! pairing are left to Windows: programs aren't offered a way to do that for
//! every kind of device.)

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
