//! What used to open Windows' old Control Panel windows: keyboard, pointers,
//! power buttons, the clock, formats, IP settings, proxy, firewall, printers,
//! saved passwords and environment variables.
//!
//! What needs administrator rights is done by `delfin.exe --settings-do …`,
//! started through Windows' prompt; its arguments are in hex, so nothing in
//! them can be taken for something else.

use super::rows::{Ev, Rows};
use super::{ico, sys, take, Page, Settings, Slot};
use crate::i18n::{tr, trf};
use crate::ui::SetRow;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use winreg::enums::{RegType, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

const NO_WINDOW: u32 = 0x0800_0000;
const ENV_USER: &str = "Environment";
const ENV_SYSTEM: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const INTERNET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const FIREWALL: &str = r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy";

fn from_wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    unsafe {
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

// ---------------------------------------------------------------- as administrator

fn hex(s: &str) -> String {
    // ("-" keeps an empty one from getting lost.)
    if s.is_empty() { "-".into() } else { s.bytes().map(|b| format!("{b:02x}")).collect() }
}

fn unhex(s: &str) -> Option<String> {
    if s == "-" {
        return Some(String::new());
    }
    let b: Option<Vec<u8>> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(b?).ok()
}

/// Windows asks, then this program does it with the rights of an administrator.
pub fn elevated(parts: &[&str]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = parts.iter().map(|p| hex(p)).collect();
    match sys::run_elevated_wait(&exe.to_string_lossy(), &format!("--settings-do {}", args.join(" "))) {
        Some(0) => Ok(()),
        None => Err(tr("Administrator rights are needed.").into()),
        Some(_) => Err(tr("The setting could not be changed.").into()),
    }
}

fn quiet(exe: &str, args: &[&str]) -> bool {
    Command::new(exe).args(args).creation_flags(NO_WINDOW).status().is_ok_and(|s| s.success())
}

/// `--settings-do`: one change, with administrator rights. The exit code.
pub fn run_do(args: &[String]) -> i32 {
    let Some(a) = args.iter().map(|s| unhex(s)).collect::<Option<Vec<String>>>() else { return 2 };
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    let ok = match a.as_slice() {
        ["time", t] => parse_time(t).is_some_and(set_clock),
        ["autotime", on] => {
            let set = RegKey::predef(HKEY_LOCAL_MACHINE)
                .open_subkey_with_flags(r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters", KEY_SET_VALUE)
                .and_then(|k| k.set_value("Type", &if *on == "1" { "NTP" } else { "NoSync" }))
                .is_ok();
            if set && *on == "1" {
                quiet("sc.exe", &["config", "w32time", "start=", "demand"]);
                quiet("net.exe", &["start", "w32time"]);
            }
            quiet("w32tm.exe", &["/config", "/update"]);
            if *on == "1" {
                quiet("w32tm.exe", &["/resync", "/force"]);
            }
            set
        }
        ["var", name, value] => write_var(true, name, Some(value)).is_ok(),
        ["unvar", name] => write_var(true, name, None).is_ok(),
        ["ip", adapter, rest @ ..] => set_ip(adapter, rest),
        ["firewall", profile, on] if PROFILES.iter().any(|p| p.1 == *profile) => {
            quiet("netsh.exe", &["advfirewall", "set", profile, "state", if *on == "1" { "on" } else { "off" }])
        }
        ["search", "1"] => crate::search::service::install().is_some(),
        ["search", "0"] => crate::search::service::remove().is_some(),
        ["optimize"] => quiet("defrag.exe", &["/C", "/O"]),
        _ => return 2,
    };
    !ok as i32
}

// ---------------------------------------------------------------- the clock

fn parse_time(t: &str) -> Option<chrono::NaiveDateTime> {
    let t = t.trim();
    ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%d.%m.%Y %H:%M:%S", "%d.%m.%Y %H:%M"]
        .iter()
        .find_map(|f| chrono::NaiveDateTime::parse_from_str(t, f).ok())
        .filter(|d| (2000..2100).contains(&chrono::Datelike::year(d)))
}

fn set_clock(t: chrono::NaiveDateTime) -> bool {
    use chrono::{Datelike, Timelike};
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetLocalTime(t: *const SYSTEMTIME) -> i32;
    }
    let s = SYSTEMTIME {
        wYear: t.year() as u16,
        wMonth: t.month() as u16,
        wDayOfWeek: 0,
        wDay: t.day() as u16,
        wHour: t.hour() as u16,
        wMinute: t.minute() as u16,
        wSecond: t.second() as u16,
        wMilliseconds: 0,
    };
    // Twice: the first may go by the summer time that counted before.
    unsafe { SetLocalTime(&s) != 0 && SetLocalTime(&s) != 0 }
}

// ---------------------------------------------------------------- environment variables

#[derive(Clone, PartialEq)]
pub struct Var {
    pub name: String,
    pub value: String,
}

fn env_key(system: bool, access: u32) -> std::io::Result<RegKey> {
    let (hive, path) = if system { (HKEY_LOCAL_MACHINE, ENV_SYSTEM) } else { (HKEY_CURRENT_USER, ENV_USER) };
    RegKey::predef(hive).open_subkey_with_flags(path, access)
}

pub fn vars(system: bool) -> Vec<Var> {
    let Ok(k) = env_key(system, KEY_READ) else { return Vec::new() };
    let mut v: Vec<Var> = k.enum_values().flatten().filter_map(|(name, _)| Some(Var { value: k.get_value::<String, _>(&name).ok()?, name })).collect();
    v.sort_by_key(|x| x.name.to_lowercase());
    v
}

fn valid_var(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains(['=', '\0'])
}

/// None removes it. The kind (with `%VARIABLES%` in it or not) is kept.
fn write_var(system: bool, name: &str, value: Option<&str>) -> std::io::Result<()> {
    if !valid_var(name) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let k = env_key(system, KEY_READ | KEY_SET_VALUE)?;
    match value {
        None => k.delete_value(name)?,
        Some(v) => {
            let expands = v.contains('%') || k.get_raw_value(name).is_ok_and(|r| r.vtype == RegType::REG_EXPAND_SZ);
            let bytes = v.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
            k.set_raw_value(name, &winreg::RegValue { bytes, vtype: if expands { RegType::REG_EXPAND_SZ } else { RegType::REG_SZ } })?;
        }
    }
    // Programs started from now on get the new ones.
    sys::broadcast("Environment");
    Ok(())
}

// ---------------------------------------------------------------- IP settings

fn mask_of(prefix: u8) -> String {
    let m = u32::MAX.checked_shl(32 - prefix.min(32) as u32).unwrap_or(0);
    std::net::Ipv4Addr::from(m).to_string()
}

/// "192.168.1.10/24" or "192.168.1.10 255.255.255.0"
fn parse_ip(s: &str) -> Option<(std::net::Ipv4Addr, u8)> {
    let (ip, rest) = s.trim().split_once(['/', ' '])?;
    let rest = rest.trim();
    let prefix = match rest.parse::<u8>() {
        Ok(p) => p,
        Err(_) => {
            let m = u32::from(rest.parse::<std::net::Ipv4Addr>().ok()?);
            (m.leading_ones() + m.trailing_zeros() == 32).then_some(m.leading_ones() as u8)?
        }
    };
    Some((ip.trim().parse().ok()?, prefix)).filter(|x| (1..=32).contains(&x.1))
}

fn parse_dns(s: &str) -> Option<Vec<std::net::Ipv4Addr>> {
    s.split([',', ' ', ';']).filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect()
}

/// `rest`: "dhcp", or address/prefix, gateway, DNS servers (the last two may be empty).
fn set_ip(adapter: &str, rest: &[&str]) -> bool {
    if adapter.is_empty() || adapter.contains('"') {
        return false;
    }
    let name = format!("name={adapter}");
    let netsh = |what: &str, more: &[&str]| quiet("netsh.exe", &[&["interface", "ipv4", if what == "add" { "add" } else { "set" }], more].concat());
    match rest {
        ["dhcp"] => {
            // (It says no when it is on already: what counts is the second.)
            netsh("set", &["address", &name, "source=dhcp"]);
            netsh("set", &["dnsservers", &name, "source=dhcp"])
        }
        [ip, gateway, dns] => {
            let (Some((ip, prefix)), Some(dns)) = (parse_ip(ip), parse_dns(dns)) else { return false };
            let (a, m) = (format!("address={ip}"), format!("mask={}", mask_of(prefix)));
            let g = match gateway.trim() {
                "" => "gateway=none".to_string(),
                g => match g.parse::<std::net::Ipv4Addr>() {
                    Ok(g) => format!("gateway={g}"),
                    Err(_) => return false,
                },
            };
            if !netsh("set", &["address", &name, "source=static", &a, &m, &g]) {
                return false;
            }
            match dns.split_first() {
                None => netsh("set", &["dnsservers", &name, "source=dhcp"]),
                Some((first, others)) => {
                    let mut ok = netsh("set", &["dnsservers", &name, "source=static", &format!("address={first}"), "validate=no"]);
                    for (i, d) in others.iter().enumerate() {
                        ok &= netsh("add", &["dnsservers", &name, &format!("address={d}"), &format!("index={}", i + 2), "validate=no"]);
                    }
                    ok
                }
            }
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- proxy and firewall

#[derive(Clone, Default, PartialEq)]
struct Proxy {
    on: bool,
    server: String,
    script: String,
}

fn proxy() -> Proxy {
    let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(INTERNET) else { return Proxy::default() };
    Proxy {
        on: k.get_value::<u32, _>("ProxyEnable").is_ok_and(|v| v != 0),
        server: k.get_value("ProxyServer").unwrap_or_default(),
        script: k.get_value("AutoConfigURL").unwrap_or_default(),
    }
}

fn set_proxy(p: &Proxy) -> bool {
    let write = || -> std::io::Result<()> {
        let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(INTERNET)?;
        k.set_value("ProxyEnable", &(p.on as u32))?;
        k.set_value("ProxyServer", &p.server)?;
        if p.script.is_empty() {
            let _ = k.delete_value("AutoConfigURL");
            Ok(())
        } else {
            k.set_value("AutoConfigURL", &p.script)
        }
    };
    let ok = write().is_ok();
    unsafe {
        use windows_sys::Win32::Networking::WinInet::{InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED};
        InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
        InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
    }
    ok
}

/// Windows' key, what `netsh` calls it, for people.
const PROFILES: [(&str, &str, &str); 3] =
    [("StandardProfile", "privateprofile", "Private networks"), ("PublicProfile", "publicprofile", "Public networks"), ("DomainProfile", "domainprofile", "Work networks (domain)")];

fn firewall() -> [bool; 3] {
    PROFILES.map(|p| {
        RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(format!(r"{FIREWALL}\{}", p.0)).and_then(|k| k.get_value::<u32, _>("EnableFirewall")).is_ok_and(|v| v != 0)
    })
}

// ---------------------------------------------------------------- keyboard and pointers

/// Delay 0 (short) … 3 (long), speed 0 (slow) … 31 (fast).
fn repeat() -> (u32, u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
    let (mut d, mut s) = (1u32, 31u32);
    unsafe {
        SystemParametersInfoW(0x0016, 0, &mut d as *mut _ as *mut _, 0);
        SystemParametersInfoW(0x000A, 0, &mut s as *mut _ as *mut _, 0);
    }
    (d, s)
}

fn spi(what: u32, value: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
    // Keep it and tell the programs.
    unsafe { SystemParametersInfoW(what, value, null_mut(), 0x1 | 0x2) };
}

fn trails() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
    let mut n = 0u32;
    unsafe { SystemParametersInfoW(0x005E, 0, &mut n as *mut _ as *mut _, 0) };
    n
}

const CURSORS: &str = r"Control Panel\Cursors";
const ROLES: [&str; 17] = [
    "Arrow", "Help", "AppStarting", "Wait", "Crosshair", "IBeam", "NWPen", "No", "SizeNS", "SizeWE", "SizeNWSE", "SizeNESW", "SizeAll", "UpArrow", "Hand", "Pin", "Person",
];

/// Name, its files, whether it is the user's own.
type Scheme = (String, String, bool);

fn schemes() -> Vec<Scheme> {
    let read = |hive, path: &str, own: bool| -> Vec<Scheme> {
        RegKey::predef(hive)
            .open_subkey(path)
            .map(|k| k.enum_values().flatten().filter_map(|(n, _)| Some((n.clone(), k.get_value::<String, _>(&n).ok()?, own))).collect())
            .unwrap_or_default()
    };
    let mut v = read(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\Cursors\Schemes", false);
    v.extend(read(HKEY_CURRENT_USER, r"Control Panel\Cursors\Schemes", true));
    v.sort_by_key(|s| s.0.to_lowercase());
    v
}

fn scheme_now() -> String {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(CURSORS).and_then(|k| k.get_value("")).unwrap_or_default()
}

fn set_scheme(s: &Scheme) -> bool {
    let write = || -> std::io::Result<()> {
        let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(CURSORS)?;
        let files: Vec<&str> = s.1.split(',').collect();
        for (i, role) in ROLES.iter().enumerate() {
            let f = files.get(i).map_or("", |f| f.trim());
            let bytes = f.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
            k.set_raw_value(role, &winreg::RegValue { bytes, vtype: RegType::REG_EXPAND_SZ })?;
        }
        k.set_value("", &s.0)?;
        k.set_value("Scheme Source", &if s.2 { 1u32 } else { 2u32 })
    };
    let ok = write().is_ok();
    spi(0x0057 /* SPI_SETCURSORS */, 0);
    ok
}

/// Keyboards in use ("0415:00000415" and a name), and all there are.
#[derive(Clone, Default)]
pub struct Keyboards {
    used: Vec<(String, String)>,
    all: Vec<(String, String)>,
}

fn all_layouts() -> Vec<(String, String)> {
    let path = r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts";
    let Ok(k) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path) else { return Vec::new() };
    let mut v: Vec<(String, String)> = k
        .enum_keys()
        .flatten()
        .filter(|id| id.len() == 8)
        .filter_map(|id| {
            let k = k.open_subkey(&id).ok()?;
            // In the language of Windows: "@%SystemRoot%\system32\input.dll,-5035"
            let name = k.get_value::<String, _>("Layout Display Name").ok().and_then(|n| indirect(&n)).or_else(|| k.get_value("Layout Text").ok())?;
            Some((id, name))
        })
        .collect();
    v.sort_by_key(|x| x.1.to_lowercase());
    v
}

fn indirect(s: &str) -> Option<String> {
    use windows_sys::Win32::UI::Shell::SHLoadIndirectString;
    let mut buf = [0u16; 260];
    let r = unsafe { SHLoadIndirectString(sys::wide(s).as_ptr(), buf.as_mut_ptr(), buf.len() as u32, null()) };
    (r >= 0).then(|| from_wide(buf.as_ptr())).filter(|s| !s.is_empty())
}

/// The languages' keyboards as Windows keeps them (PowerShell has the only way to them).
fn keyboards() -> Keyboards {
    let all = all_layouts();
    let tips = sys::powershell("(Get-WinUserLanguageList).InputMethodTips").unwrap_or_default();
    let used = tips
        .lines()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            let id = t.rsplit(':').next().unwrap_or_default();
            (t.to_string(), all.iter().find(|a| a.0.eq_ignore_ascii_case(id)).map_or_else(|| t.to_string(), |a| a.1.clone()))
        })
        .collect();
    Keyboards { used, all }
}

/// Is it really a keyboard's id ("0415:00000415")?
fn is_tip(t: &str) -> bool {
    t.len() == 13 && t.as_bytes()[4] == b':' && t.bytes().enumerate().all(|(i, b)| i == 4 || b.is_ascii_hexdigit())
}

/// Add a keyboard to the language of Windows, or take one away.
fn change_keyboards(tip: &str, add: bool) -> bool {
    if !is_tip(tip) {
        return false;
    }
    let script = if add {
        // (Under the first language: the keyboard's own would be added to Windows as a whole.)
        format!("$l = Get-WinUserLanguageList; if (-not ($l.InputMethodTips -contains '{tip}')) {{ $l[0].InputMethodTips.Add('{tip}') }}; Set-WinUserLanguageList $l -Force; 'ok'")
    } else {
        format!("$l = Get-WinUserLanguageList; foreach ($x in $l) {{ [void]$x.InputMethodTips.Remove('{tip}') }}; Set-WinUserLanguageList $l -Force; 'ok'")
    };
    sys::powershell(&script).is_some_and(|o| o.contains("ok"))
}

// ---------------------------------------------------------------- formats

fn locale_text(locale: &str, what: u32) -> String {
    use windows_sys::Win32::Globalization::GetLocaleInfoEx;
    let mut buf = [0u16; 200];
    unsafe { GetLocaleInfoEx(sys::wide(locale).as_ptr(), what, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(buf.as_ptr())
}

/// Language and country ("pl-PL") with their names.
fn locales() -> Vec<(String, String)> {
    use windows_sys::Win32::Globalization::EnumSystemLocalesEx;
    unsafe extern "system" fn cb(name: *const u16, _: u32, l: isize) -> i32 {
        (*(l as *mut Vec<String>)).push(from_wide(name));
        1
    }
    let mut ids: Vec<String> = Vec::new();
    unsafe { EnumSystemLocalesEx(Some(cb), 0x20 /* LOCALE_SPECIFICDATA */, &mut ids as *mut _ as isize, null()) };
    let mut v: Vec<(String, String)> = ids.into_iter().filter(|i| !i.is_empty()).map(|i| (i.clone(), locale_text(&i, 0x2))).collect();
    v.sort_by_key(|x| x.1.to_lowercase());
    v
}

/// Today, as that language writes it.
fn short_date(locale: &str) -> String {
    use windows_sys::Win32::Globalization::{GetDateFormatEx, DATE_SHORTDATE};
    let mut buf = [0u16; 100];
    unsafe { GetDateFormatEx(sys::wide(locale).as_ptr(), DATE_SHORTDATE, null(), null(), buf.as_mut_ptr(), buf.len() as i32, null()) };
    from_wide(buf.as_ptr())
}

fn locale_now() -> String {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(buf.as_ptr())
}

// ---------------------------------------------------------------- power buttons

const BUTTONS: u128 = 0x4f971e89_eebd_4455_a8de_9e59040e7347;
/// The power button, the sleep button, the lid.
const WHICH: [u128; 3] = [0x7648efa3_dd9c_4e3e_b566_50f929386280, 0x96996bc0_ad50_47ec_923b_6f41874dd9eb, 0x5ca83367_6e45_459f_a27b_476b1d01c936];

/// (plugged in, on battery): 0 nothing, 1 sleep, 2 hibernate, 3 shut down, 4 turn off the screen.
fn buttons() -> [(u32, u32); 3] {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Power::{PowerReadACValueIndex, PowerReadDCValueIndex};
    let Some(s) = sys::active_scheme() else { return [(0, 0); 3] };
    WHICH.map(|w| {
        let (mut a, mut d) = (0, 0);
        unsafe {
            PowerReadACValueIndex(null_mut(), &s, &GUID::from_u128(BUTTONS), &GUID::from_u128(w), &mut a);
            PowerReadDCValueIndex(null_mut(), &s, &GUID::from_u128(BUTTONS), &GUID::from_u128(w), &mut d);
        }
        (a, d)
    })
}

fn set_button(which: usize, battery: bool, to: u32) -> bool {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Power::{PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex};
    let Some(s) = sys::active_scheme() else { return false };
    let (sub, set) = (GUID::from_u128(BUTTONS), GUID::from_u128(WHICH[which]));
    unsafe {
        let r = if battery { PowerWriteDCValueIndex(null_mut(), &s, &sub, &set, to) } else { PowerWriteACValueIndex(null_mut(), &s, &sub, &set, to) };
        r == 0 && PowerSetActiveScheme(null_mut(), &s) == 0
    }
}

// ---------------------------------------------------------------- printers

#[derive(Clone)]
pub struct Printer {
    name: String,
    state: String,
    default: bool,
}

fn printers() -> Vec<Printer> {
    use windows_sys::Win32::Graphics::Printing::{EnumPrintersW, GetDefaultPrinterW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_2W};
    unsafe {
        let mut buf = [0u16; 300];
        let mut n = buf.len() as u32;
        let default = if GetDefaultPrinterW(buf.as_mut_ptr(), &mut n) != 0 { from_wide(buf.as_ptr()) } else { String::new() };
        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let (mut need, mut count) = (0u32, 0u32);
        EnumPrintersW(flags, null(), 2, null_mut(), 0, &mut need, &mut count);
        let mut data: Vec<u64> = vec![0; need as usize / 8 + 1];
        if need == 0 || EnumPrintersW(flags, null(), 2, data.as_mut_ptr() as *mut u8, need, &mut need, &mut count) == 0 {
            return Vec::new();
        }
        let list = std::slice::from_raw_parts(data.as_ptr() as *const PRINTER_INFO_2W, count as usize);
        list.iter()
            .map(|p| {
                let name = from_wide(p.pPrinterName);
                // Attribute 0x400: works offline.
                let state = if p.Attributes & 0x400 != 0 || p.Status & 0x80 != 0 {
                    tr("Offline")
                } else if p.Status & 0x1 != 0 {
                    tr("Paused")
                } else if p.Status & (0x2 | 0x8 | 0x10 | 0x400000) != 0 {
                    tr("Needs attention")
                } else {
                    tr("Ready")
                };
                let jobs = if p.cJobs > 0 { format!("  ·  {}", trf("{} waiting", &[&p.cJobs])) } else { String::new() };
                Printer { default: name == default, state: format!("{state}{jobs}"), name }
            })
            .collect()
    }
}

fn set_default_printer(name: &str) -> bool {
    unsafe { windows_sys::Win32::Graphics::Printing::SetDefaultPrinterW(sys::wide(name).as_ptr()) != 0 }
}

fn delete_printer(name: &str) -> bool {
    use windows_sys::Win32::Graphics::Printing::{ClosePrinter, DeletePrinter, OpenPrinterW, PRINTER_DEFAULTSW};
    unsafe {
        let mut h = std::mem::zeroed();
        let d = PRINTER_DEFAULTSW { pDatatype: null_mut(), pDevMode: null_mut(), DesiredAccess: 0x000F_000C /* PRINTER_ALL_ACCESS */ };
        if OpenPrinterW(sys::wide(name).as_ptr(), &mut h, &d) == 0 {
            return false;
        }
        let ok = DeletePrinter(h) != 0;
        ClosePrinter(h);
        ok
    }
}

// ---------------------------------------------------------------- saved passwords

/// Never the password itself.
#[derive(Clone)]
pub struct Saved {
    target: String,
    user: String,
    kind: u32,
}

fn saved() -> Vec<Saved> {
    use windows_sys::Win32::Security::Credentials::{CredEnumerateW, CredFree, CREDENTIALW};
    unsafe {
        let (mut n, mut list) = (0u32, null_mut::<*mut CREDENTIALW>());
        if CredEnumerateW(null(), 0, &mut n, &mut list) == 0 {
            return Vec::new();
        }
        let mut v: Vec<Saved> = std::slice::from_raw_parts(list, n as usize)
            .iter()
            .map(|&c| Saved { target: from_wide((*c).TargetName), user: from_wide((*c).UserName), kind: (*c).Type })
            .collect();
        CredFree(list as *const _);
        v.sort_by_key(|c| c.target.to_lowercase());
        v
    }
}

fn forget(c: &Saved) -> bool {
    unsafe { windows_sys::Win32::Security::Credentials::CredDeleteW(sys::wide(&c.target).as_ptr(), c.kind, 0) != 0 }
}

// ---------------------------------------------------------------- the pages

#[derive(Default)]
pub struct More {
    /// The file search: is it installed, what it says about itself.
    search: Slot<(bool, Option<crate::search::Info>)>,
    search_v: Option<(bool, Option<crate::search::Info>)>,
    search_at: Option<std::time::Instant>,
    /// What is being typed, by field.
    pub(super) form: HashMap<&'static str, String>,
    /// What is open for changing: a variable ("u:PATH"), an adapter, the clock.
    open: Option<String>,
    repeat: (u32, u32),
    keyboards: Slot<Keyboards>,
    keyboards_v: Option<Keyboards>,
    schemes: Vec<Scheme>,
    scheme: String,
    trails: u32,
    double: u32,
    buttons: [(u32, u32); 3],
    locales: Vec<(String, String)>,
    locale: String,
    printers: Slot<Vec<Printer>>,
    printers_v: Option<Vec<Printer>>,
    saved: Vec<Saved>,
    user_vars: Vec<Var>,
    system_vars: Vec<Var>,
    proxy: Proxy,
    firewall: [bool; 3],
}

impl More {
    pub(super) fn field(&self, k: &'static str) -> String {
        self.form.get(k).cloned().unwrap_or_default()
    }

    /// Pick up what was read in the background.
    pub fn poll(&mut self) {
        if let Some(v) = take(&self.search) {
            self.search_v = Some(v);
            self.search_at = Some(std::time::Instant::now());
        }
        // Still reading the drives: how far is it?
        if matches!(&self.search_v, Some((true, i)) if !i.as_ref().is_some_and(|i| i.ready)) && self.search_at.is_some_and(|t| t.elapsed().as_secs() >= 2) {
            self.search_at = None;
            self.ask_search();
        }
        if let Some(v) = take(&self.keyboards) {
            self.keyboards_v = Some(v);
        }
        if let Some(v) = take(&self.printers) {
            self.printers_v = Some(v);
        }
    }

    fn ask_search(&mut self) {
        self.search = super::spawn(|| {
            let there = crate::search::service::installed();
            (there, if there { crate::search::info() } else { None })
        });
    }

    /// Read what a page shows.
    pub fn enter(&mut self, page: Page) {
        self.open = None;
        self.form.clear();
        match page {
            Page::Keyboard => {
                self.repeat = repeat();
                self.keyboards = super::spawn(keyboards);
            }
            Page::Mouse => {
                self.schemes = schemes();
                self.scheme = scheme_now();
                self.trails = trails();
                self.double = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
            }
            Page::Storage | Page::Personalization => self.ask_search(),
            Page::Power => self.buttons = buttons(),
            Page::Time => {
                if self.locales.is_empty() {
                    self.locales = locales();
                }
                self.locale = locale_now();
            }
            Page::Printers => self.printers = super::spawn(printers),
            Page::Passwords => self.saved = saved(),
            Page::Variables => (self.user_vars, self.system_vars) = (vars(false), vars(true)),
            Page::Network => (self.proxy, self.firewall) = (proxy(), firewall()),
            _ => {}
        }
    }
}

/// A text field of a form.
fn field(b: &mut Rows, s: &Settings, key: &'static str, hint: &str) {
    let r = SetRow { kind: 6, title: hint.into(), value_text: s.more.field(key).into(), enabled: true, ..Default::default() };
    b.push(r, move |s, e| {
        if let Ev::Text(t) = e {
            s.more.form.insert(key, t);
        }
    });
}

impl Settings {
    fn done(&mut self, r: Result<(), String>) {
        match r {
            Ok(()) => self.say(tr("Saved"), false),
            Err(e) => self.say(e, true),
        }
    }

    // ------------------------------------------------------------ keyboard

    pub(super) fn keyboard_page(&mut self, b: &mut Rows) {
        let (delay, speed) = self.more.repeat;
        b.section(tr("Keys held down"));
        let names = ["Short", "Medium", "Long", "Very long"].map(|n| tr(n).to_string()).to_vec();
        b.choice(ico::KEYBOARD, tr("Wait before repeating"), "", names, delay.min(3) as usize, true, |s, i| {
            spi(0x0017, i as u32);
            s.more.repeat.0 = i as u32;
        });
        b.slider(ico::KEYBOARD, tr("How fast it repeats"), "", speed as i32, (0, 31), "", |s, v, _| {
            spi(0x000B, v as u32);
            s.more.repeat.1 = v as u32;
        });
        field(b, self, "try", tr("Try it here"));

        b.section(tr("Keyboard layouts"));
        let Some(k) = self.more.keyboards_v.clone() else { return b.text(tr("Loading…"), false) };
        for (tip, name) in &k.used {
            let key = format!("kbd:{tip}");
            let label = if self.is_armed(&key) { tr("Click again to remove") } else { tr("Remove") };
            let tip = tip.clone();
            b.button(ico::KEYBOARD, name, "", label, k.used.len() > 1 && is_tip(&tip), false, move |s| {
                if s.confirm(&key) {
                    let tip = tip.clone();
                    s.more.keyboards_v = None;
                    s.job(Page::Keyboard, move || answer(change_keyboards(&tip, false)));
                }
            });
        }
        let free: Vec<(String, String)> = k.all.iter().filter(|a| !k.used.iter().any(|u| u.0.ends_with(&a.0))).cloned().collect();
        let mut names = vec![tr("Choose…").to_string()];
        names.extend(free.iter().map(|f| f.1.clone()));
        b.choice(ico::PLUS, tr("Add a keyboard layout"), tr("Win+Space switches between them"), names, 0, true, move |s, i| {
            let Some(f) = i.checked_sub(1).and_then(|i| free.get(i)) else { return };
            let tip = format!("{}:{}", &f.0[4..], f.0);
            s.more.keyboards_v = None;
            s.job(Page::Keyboard, move || answer(change_keyboards(&tip, true)));
        });
    }

    // ------------------------------------------------------------ mouse

    pub(super) fn pointer_rows(&mut self, b: &mut Rows) {
        b.section(tr("Pointer"));
        if !self.more.schemes.is_empty() {
            let list = self.more.schemes.clone();
            let mut names: Vec<String> = list.iter().map(|s| s.0.clone()).collect();
            let now = names.iter().position(|n| *n == self.more.scheme).unwrap_or_else(|| {
                // (Windows' own one has a name in the language of Windows only.)
                names.push(if self.more.scheme.is_empty() { tr("Other").into() } else { self.more.scheme.clone() });
                names.len() - 1
            });
            b.choice(ico::MOUSE, tr("Mouse pointers"), tr("The look of the pointer"), names, now, true, move |s, i| {
                let Some(x) = list.get(i) else { return };
                if set_scheme(x) {
                    s.more.scheme = x.0.clone();
                }
            });
        }
        let lengths = ["Off", "Short", "Medium", "Long"].map(|n| tr(n).to_string()).to_vec();
        let now = match self.more.trails {
            0 | 1 => 0,
            2..=3 => 1,
            4..=5 => 2,
            _ => 3,
        };
        b.choice(ico::MOUSE, tr("Pointer trails"), "", lengths, now, true, |s, i| {
            let n = [0, 3, 5, 7][i.min(3)];
            spi(0x005D, n);
            s.more.trails = n;
        });
        // Fast on the right: less time between the clicks.
        b.slider(ico::MOUSE, tr("Double-click speed"), tr("Further right: the two clicks have to be faster"), (1100 - self.more.double as i32) / 10, (20, 90), "", |s, v, last| {
            s.more.double = (1100 - v * 10) as u32;
            if last {
                spi(0x0020 /* SPI_SETDOUBLECLICKTIME */, s.more.double);
            }
        });
    }

    // ------------------------------------------------------------ power

    pub(super) fn button_rows(&mut self, b: &mut Rows, battery: bool) {
        b.section(tr("Buttons and lid"));
        let what = [(0, tr("Do nothing")), (1, tr("Sleep")), (2, tr("Hibernate")), (3, tr("Shut Down")), (4, tr("Turn off the screen"))];
        let rows: &[(usize, &str)] = if battery { &[(0, "Power button"), (1, "Sleep button"), (2, "Closing the lid")] } else { &[(0, "Power button"), (1, "Sleep button")] };
        for &(i, label) in rows {
            for on_battery in [false, true].into_iter().filter(|x| battery || !x) {
                let v = if on_battery { self.more.buttons[i].1 } else { self.more.buttons[i].0 };
                let sub = match (battery, on_battery) {
                    (false, _) => "",
                    (_, true) => tr("On battery"),
                    _ => tr("Plugged in"),
                };
                let names = what.iter().map(|w| w.1.to_string()).collect();
                b.choice(ico::POWER, tr(label), sub, names, what.iter().position(|w| w.0 == v).unwrap_or(0), true, move |s, n| {
                    if !set_button(i, on_battery, n as u32) {
                        s.say(tr("The setting could not be changed."), true);
                    }
                    s.more.buttons = buttons();
                });
            }
        }
    }

    // ------------------------------------------------------------ time, formats

    pub(super) fn clock_rows(&mut self, b: &mut Rows) {
        b.switch(ico::CLOCK, tr("Keep the clock right over the internet"), tr("Needs administrator rights"), self.cached.auto_time, |s, on| {
            s.job(Page::Time, move || match elevated(&["autotime", if on { "1" } else { "0" }]) {
                Ok(()) => (String::new(), false),
                Err(e) => (e, true),
            });
        });
        if self.more.open.as_deref() != Some("clock") {
            return b.button(ico::CLOCK, tr("Set the date and time manually"), "", tr("Change"), true, false, |s| {
                s.more.open = Some("clock".into());
                s.more.form.insert("clock", chrono::Local::now().format("%Y-%m-%d %H:%M").to_string());
            });
        }
        let r = SetRow {
            kind: 6,
            title: tr("Year-month-day hour:minute").into(),
            value_text: self.more.field("clock").into(),
            button: tr("Set").into(),
            primary: true,
            enabled: parse_time(&self.more.field("clock")).is_some(),
            button2: tr("Cancel").into(),
            ..Default::default()
        };
        b.push(r, |s, e| match e {
            Ev::Text(t) => {
                s.more.form.insert("clock", t);
            }
            Ev::Button | Ev::Enter(_) if parse_time(&s.more.field("clock")).is_some() => {
                let t = s.more.field("clock");
                s.more.open = None;
                s.job(Page::Time, move || match elevated(&["time", t.trim()]) {
                    Ok(()) => (tr("The clock was set.").into(), false),
                    Err(e) => (e, true),
                });
            }
            Ev::Button2 => s.more.open = None,
            _ => {}
        });
    }

    pub(super) fn format_rows(&mut self, b: &mut Rows) {
        let list = self.more.locales.clone();
        let Some(now) = list.iter().position(|l| l.0.eq_ignore_ascii_case(&self.more.locale)) else { return };
        let l = &self.more.locale;
        let sample = format!("{}  ·  1{}234{}5", short_date(l), locale_text(l, 0xF), locale_text(l, 0xE));
        let names = list.iter().map(|l| l.1.clone()).collect();
        b.choice(ico::GLOBE, tr("Formats of dates, times and numbers"), &sample, names, now, true, move |s, i| {
            let Some(l) = list.get(i).map(|l| l.0.clone()) else { return };
            // (Only letters, digits and hyphens: it goes into a command.)
            if !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                return;
            }
            s.job(Page::Time, move || {
                let ok = sys::powershell(&format!("Set-Culture '{l}'; 'ok'")).is_some_and(|o| o.contains("ok"));
                sys::broadcast("intl");
                if ok { (tr("Programs use the new formats after they are started again.").into(), false) } else { (tr("The setting could not be changed.").into(), true) }
            });
        });
    }

    // ------------------------------------------------------------ network

    /// Under an opened adapter: where its address comes from.
    pub(super) fn ip_rows(&mut self, b: &mut Rows, a: &sys::Adapter) {
        let name = a.name.clone();
        let editing = self.more.open.as_deref() == Some(&format!("ip:{name}"));
        let manual = editing || !a.dhcp;
        let (n, first) = (name.clone(), a.clone());
        b.switch(ico::ETHERNET, tr("Get the address automatically (DHCP)"), tr("Needs administrator rights"), !manual, move |s, on| {
            if on {
                s.more.open = None;
                if !first.dhcp {
                    let n = n.clone();
                    s.job(Page::Network, move || ip_answer(elevated(&["ip", &n, "dhcp"])));
                }
            } else {
                s.fill_ip(&first);
            }
        });
        if !manual {
            return;
        }
        if !editing {
            let first = a.clone();
            return b.button(ico::ETHERNET, tr("Address, gateway and DNS"), "", tr("Change"), true, false, move |s| s.fill_ip(&first));
        }
        field(b, self, "ip", tr("Address, such as 192.168.1.10/24"));
        field(b, self, "gateway", tr("Gateway, such as 192.168.1.1 (may be empty)"));
        field(b, self, "dns", tr("DNS servers, such as 1.1.1.1, 8.8.8.8 (may be empty)"));
        let gateway_ok = { self.more.field("gateway").trim().is_empty() || self.more.field("gateway").trim().parse::<std::net::Ipv4Addr>().is_ok() };
        let ok = parse_ip(&self.more.field("ip")).is_some() && parse_dns(&self.more.field("dns")).is_some() && gateway_ok;
        b.button(ico::ETHERNET, tr("Use these settings"), if ok { "" } else { tr("Something in them isn't an address yet") }, tr("Save"), ok, true, move |s| {
            let (n, ip, g, d) = (name.clone(), s.more.field("ip"), s.more.field("gateway"), s.more.field("dns"));
            s.more.open = None;
            s.job(Page::Network, move || ip_answer(elevated(&["ip", &n, &ip, &g, &d])));
        });
    }

    fn fill_ip(&mut self, a: &sys::Adapter) {
        self.more.open = Some(format!("ip:{}", a.name));
        self.more.form.insert("ip", a.ipv4.first().map(|i| format!("{i}/{}", a.prefix)).unwrap_or_default());
        self.more.form.insert("gateway", a.gateway.iter().find(|g| !g.contains(':')).cloned().unwrap_or_default());
        self.more.form.insert("dns", a.dns.iter().filter(|d| !d.contains(':')).cloned().collect::<Vec<_>>().join(", "));
    }

    pub(super) fn proxy_rows(&mut self, b: &mut Rows) {
        b.section(tr("Proxy"));
        let p = self.more.proxy.clone();
        let script = p.script.clone();
        b.switch(ico::GLOBE, tr("Use a proxy server"), &p.server, p.on, |s, on| {
            if on && s.more.proxy.server.trim().is_empty() {
                s.more.open = Some("proxy".into());
                return;
            }
            s.more.proxy.on = on;
            let p = s.more.proxy.clone();
            if !set_proxy(&p) {
                s.say(tr("The setting could not be changed."), true);
            }
        });
        if self.more.open.as_deref() != Some("proxy") {
            return b.button(ico::GLOBE, tr("Proxy server and script"), &script, tr("Change"), true, false, move |s| {
                s.more.open = Some("proxy".into());
                s.more.form.insert("server", p.server.clone());
                s.more.form.insert("script", p.script.clone());
            });
        }
        field(b, self, "server", tr("Server and port, such as 10.0.0.1:8080"));
        field(b, self, "script", tr("Address of a setup script (may be empty)"));
        b.button(ico::GLOBE, tr("Use these settings"), "", tr("Save"), true, true, |s| {
            let server = s.more.field("server").trim().to_string();
            s.more.proxy = Proxy { on: !server.is_empty(), server, script: s.more.field("script").trim().to_string() };
            s.more.open = None;
            let ok = set_proxy(&s.more.proxy);
            s.done(if ok { Ok(()) } else { Err(tr("The setting could not be changed.").into()) });
        });
    }

    pub(super) fn firewall_rows(&mut self, b: &mut Rows) {
        b.section(tr("Windows Firewall"));
        for (i, &(_, id, label)) in PROFILES.iter().enumerate() {
            let on = self.more.firewall[i];
            let key = format!("fw:{id}");
            let sub = if self.is_armed(&key) {
                tr("Other computers could reach this one. Switch again to turn it off.")
            } else if on {
                tr("On: connections from outside are checked")
            } else {
                tr("Off: this computer isn't protected")
            };
            b.switch(ico::SHIELD, tr(label), sub, on, move |s, on| {
                // Turning protection off is asked twice.
                if !on && !s.confirm(&key) {
                    return;
                }
                s.job(Page::Network, move || ip_answer(elevated(&["firewall", id, if on { "1" } else { "0" }])));
            });
        }
        b.outside(ico::SHIELD, tr("Firewall rules"), tr("Which programs may be reached from outside"), |_| sys::start("wf.msc"));
    }

    // ------------------------------------------------------------ printers

    pub(super) fn printers_page(&mut self, b: &mut Rows) {
        b.outside(ico::PLUS, tr("Add a printer"), "", |_| sys::start("rundll32.exe printui.dll,PrintUIEntry /il"));
        let Some(list) = self.more.printers_v.clone() else { return b.text(tr("Loading…"), false) };
        if list.is_empty() {
            return b.text(tr("No printers are installed."), false);
        }
        b.section(tr("Printers"));
        for p in list {
            let sub = if p.default { format!("{}  ·  {}", tr("Default printer"), p.state) } else { p.state.clone() };
            let key = format!("pr:{}", p.name);
            let r = SetRow {
                kind: 1,
                control: 6,
                icon: ico::PRINTER.into(),
                title: p.name.as_str().into(),
                sub: sub.into(),
                button2: if p.default { tr("Waiting documents").into() } else { tr("Make default").into() },
                button: if self.is_armed(&key) { tr("Click again to remove").into() } else { tr("Remove").into() },
                enabled: true,
                ..Default::default()
            };
            b.push(r, move |s, e| match e {
                Ev::Button2 if p.default => {
                    // Windows' list of what is being printed.
                    let _ = Command::new("rundll32.exe").args(["printui.dll,PrintUIEntry", "/o", "/n", &p.name]).spawn();
                }
                Ev::Button2 => {
                    if !set_default_printer(&p.name) {
                        s.say(tr("The setting could not be changed."), true);
                    }
                    s.more.enter(Page::Printers);
                }
                Ev::Button if s.confirm(&key) => {
                    let name = p.name.clone();
                    s.job(Page::Printers, move || answer(delete_printer(&name)));
                }
                _ => {}
            });
        }
    }

    // ------------------------------------------------------------ saved passwords

    pub(super) fn passwords_page(&mut self, b: &mut Rows) {
        b.text(tr("Names and passwords Windows keeps for programs, websites and other computers. Delfin never shows the passwords."), false);
        if self.more.saved.is_empty() {
            return b.text(tr("Nothing is saved."), false);
        }
        for c in self.more.saved.clone() {
            let key = format!("cr:{}:{}", c.kind, c.target);
            let label = if self.is_armed(&key) { tr("Click again to remove") } else { tr("Remove") };
            let (title, sub) = (c.target.clone(), c.user.clone());
            b.button(ico::LOCK, &title, &sub, label, true, false, move |s| {
                if s.confirm(&key) {
                    let ok = forget(&c);
                    s.more.saved = saved();
                    s.say(if ok { tr("Removed.") } else { tr("It could not be removed.") }, !ok);
                }
            });
        }
    }

    // ------------------------------------------------------------ environment variables

    pub(super) fn variables_page(&mut self, b: &mut Rows) {
        b.text(tr("Programs read them when they start. Several folders in one value are separated with semicolons."), false);
        for system in [false, true] {
            b.section(if system { tr("For everyone (needs administrator rights)") } else { tr("For you") });
            let list = if system { self.more.system_vars.clone() } else { self.more.user_vars.clone() };
            let tag = if system { "s" } else { "u" };
            for v in list {
                let id = format!("{tag}:{}", v.name);
                let (name, value) = (v.name.clone(), v.value.clone());
                let open = self.more.open.as_deref() == Some(&id);
                b.link(ico::SLIDERS, &name, &value, move |s| {
                    if s.more.open.as_deref() == Some(&id) {
                        s.more.open = None;
                    } else {
                        s.more.open = Some(id.clone());
                        s.more.form.insert("value", v.value.clone());
                    }
                });
                if open {
                    self.value_row(b, system, Some(name));
                }
            }
            if self.more.open.as_deref() == Some(&format!("{tag}+")) {
                field(b, self, "name", tr("Name"));
                self.value_row(b, system, None);
            } else {
                b.button(ico::PLUS, tr("New variable"), "", tr("Add"), true, false, move |s| {
                    s.more.open = Some(format!("{tag}+"));
                    s.more.form.clear();
                });
            }
        }
    }

    /// The value of a variable (`name`: None for a new one), with its buttons.
    fn value_row(&mut self, b: &mut Rows, system: bool, name: Option<String>) {
        let key = format!("var:{system}:{}", name.clone().unwrap_or_default());
        let r = SetRow {
            kind: 6,
            title: tr("Value").into(),
            value_text: self.more.field("value").into(),
            button: tr("Save").into(),
            primary: true,
            enabled: name.is_some() || valid_var(&self.more.field("name")),
            button2: match &name {
                None => tr("Cancel"),
                Some(_) if self.is_armed(&key) => tr("Click again to remove"),
                Some(_) => tr("Remove"),
            }
            .into(),
            ..Default::default()
        };
        b.push(r, move |s, e| {
            let n = name.clone().unwrap_or_else(|| s.more.field("name").trim().to_string());
            let r = match e {
                Ev::Text(t) => {
                    s.more.form.insert("value", t);
                    return;
                }
                Ev::Button | Ev::Enter(_) if valid_var(&n) => {
                    let v = s.more.field("value");
                    if system { elevated(&["var", &n, &v]) } else { write_var(false, &n, Some(&v)).map_err(|e| e.to_string()) }
                }
                Ev::Button2 if name.is_none() => {
                    s.more.open = None;
                    return;
                }
                Ev::Button2 if s.confirm(&key) => {
                    if system { elevated(&["unvar", &n]) } else { write_var(false, &n, None).map_err(|e| e.to_string()) }
                }
                _ => return,
            };
            if r.is_ok() {
                s.more.enter(Page::Variables);
            }
            s.done(r);
        });
    }

    pub(super) fn optimize_row(&mut self, b: &mut Rows) {
        b.button(ico::DRIVE, tr("Drive optimization"), tr("Tells SSDs what is free, puts files on hard disks together. Takes a few minutes."), tr("Optimize"), true, false, |s| {
            s.say(tr("Optimizing the drives…"), false);
            s.job(Page::Storage, || match elevated(&["optimize"]) {
                Ok(()) => (tr("The drives are optimized.").into(), false),
                Err(e) => (e, true),
            });
        });
    }
}

impl Settings {
    /// The search for files on the whole PC.
    pub(super) fn search_row(&self, b: &mut Rows) {
        let Some((there, info)) = self.more.search_v.clone() else { return };
        let page = self.page;
        let old = there && info.as_ref().is_some_and(|i| i.version != crate::search::VERSION);
        let sub = match &info {
            _ if !there => tr("Files in the COSMIC launcher while you type. Installs a service (asks for administrator rights).").to_string(),
            Some(i) if i.ready && i.files == 0 => tr("No NTFS drive could be read.").to_string(),
            Some(i) if i.ready => trf("{} files and folders are ready to be found", &[&i.files]),
            Some(i) => trf("Reading the drives… {} so far", &[&i.files]),
            None => tr("The service doesn't answer. Switch it off and on again.").to_string(),
        };
        let change = move |s: &mut Settings, on: bool| {
            s.job(page, move || match elevated(&["search", if on { "1" } else { "0" }]) {
                Ok(()) => (String::new(), false),
                Err(e) => (e, true),
            });
        };
        b.switch(ico::FOLDER, tr("Search files on the whole PC"), &sub, there, change);
        if old {
            b.button(ico::FOLDER, tr("The file search has a newer version"), tr("Needs administrator rights"), tr("Update"), true, true, move |s| change(s, true));
        }
    }
}

fn answer(ok: bool) -> (String, bool) {
    if ok { (String::new(), false) } else { (tr("The setting could not be changed.").into(), true) }
}

fn ip_answer(r: Result<(), String>) -> (String, bool) {
    match r {
        Ok(()) => (tr("Saved").into(), false),
        Err(e) => (e, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        for s in ["", "zażółć \" & | %PATH% \\", "-"] {
            assert_eq!(unhex(&hex(s)).as_deref(), Some(s));
            assert!(!hex(s).contains([' ', '"']));
        }
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("abc"), None);
        // Nothing unknown is done.
        assert_eq!(run_do(&[hex("format"), hex("c:")]), 2);
        assert_eq!(run_do(&[hex("firewall"), hex("allprofiles & calc"), hex("0")]), 2);
    }

    #[test]
    fn addresses() {
        assert_eq!(parse_ip("192.168.1.10/24"), Some(("192.168.1.10".parse().unwrap(), 24)));
        assert_eq!(parse_ip("10.0.0.1 255.255.0.0"), Some(("10.0.0.1".parse().unwrap(), 16)));
        for bad in ["192.168.1.10", "1.2.3/24", "1.2.3.4/33", "1.2.3.4 255.0.255.0", "1.2.3.4/0"] {
            assert_eq!(parse_ip(bad), None, "{bad}");
        }
        assert_eq!((mask_of(24).as_str(), mask_of(32).as_str(), mask_of(1).as_str()), ("255.255.255.0", "255.255.255.255", "128.0.0.0"));
        assert_eq!(parse_dns("1.1.1.1, 8.8.8.8").map(|d| d.len()), Some(2));
        assert_eq!(parse_dns("").map(|d| d.len()), Some(0));
        assert_eq!(parse_dns("one"), None);
    }

    #[test]
    fn clock() {
        assert!(parse_time("2026-12-15 01:02").is_some());
        assert!(parse_time("15.12.2026 01:02:03").is_some());
        for bad in ["", "tomorrow", "2026-13-01 00:00", "1999-01-01 00:00"] {
            assert!(parse_time(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn keyboards_and_names() {
        assert!(is_tip("0415:00000415"));
        assert!(!is_tip("0415:0000041'") && !is_tip("") && !is_tip("0415{81D4E9C9}"));
        assert!(valid_var("PATH") && !valid_var("A=B") && !valid_var(" "));
        assert!(crate::shell::win::wine() || !all_layouts().is_empty());
        assert!(locales().iter().any(|l| l.0 == "pl-PL"));
    }
}
