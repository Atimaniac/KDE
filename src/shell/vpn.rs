//! The VPN connections set up in Windows: which there are, which are up, and
//! bringing them up and down. (Programs with a VPN of their own aren't here.)

use windows_sys::Win32::NetworkManagement::Rras::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Vpn {
    pub name: String,
    pub connected: bool,
}

fn text(t: &[u16]) -> String {
    String::from_utf16_lossy(&t[..t.iter().position(|c| *c == 0).unwrap_or(t.len())])
}

/// Ask as often as the list doesn't fit.
fn list<T: Clone>(empty: T, ask: impl Fn(*mut T, *mut u32, *mut u32) -> u32) -> Vec<T> {
    const TOO_SMALL: u32 = 603;
    let mut all = vec![empty.clone(); 8];
    for _ in 0..3 {
        let (mut bytes, mut n) = ((all.len() * std::mem::size_of::<T>()) as u32, 0u32);
        match ask(all.as_mut_ptr(), &mut bytes, &mut n) {
            0 => {
                all.truncate(n as usize);
                return all;
            }
            TOO_SMALL | 122 => all.resize(bytes as usize / std::mem::size_of::<T>() + 4, empty.clone()),
            _ => break,
        }
    }
    Vec::new()
}

fn up() -> Vec<RASCONNW> {
    let mut c: RASCONNW = unsafe { std::mem::zeroed() };
    c.dwSize = std::mem::size_of::<RASCONNW>() as u32;
    list(c, |p, b, n| unsafe { RasEnumConnectionsW(p, b, n) })
}

pub fn all() -> Vec<Vpn> {
    let mut e: RASENTRYNAMEW = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<RASENTRYNAMEW>() as u32;
    let up: Vec<String> = up().iter().map(|c| text(&c.szEntryName)).collect();
    let mut all: Vec<Vpn> = list(e, |p, b, n| unsafe { RasEnumEntriesW(std::ptr::null(), std::ptr::null(), p, b, n) })
        .iter()
        .map(|e| text(&e.szEntryName))
        .map(|name| Vpn { connected: up.contains(&name), name })
        .collect();
    all.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    all.dedup();
    all
}

/// Takes seconds. False: Windows needs to ask for something (a password).
pub fn connect(name: &str) -> bool {
    use std::os::windows::process::CommandExt;
    // (With what Windows keeps for it. The name is one argument, whatever is in it.)
    std::process::Command::new(system_file("rasdial.exe")).arg(name).creation_flags(0x0800_0000).status().is_ok_and(|s| s.success())
}

pub fn disconnect(name: &str) {
    for c in up().iter().filter(|c| text(&c.szEntryName) == name) {
        unsafe { RasHangUpW(c.hrasconn) };
    }
}

fn system_file(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32").join(name)
}
