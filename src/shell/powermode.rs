//! Saving energy, balanced, fast: Windows' "power mode", or the power plan
//! where another plan than Balanced is in use.

use windows_sys::core::GUID;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Saver,
    Balanced,
    Fast,
}

const BALANCED_PLAN: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const PLANS: [(Mode, GUID); 3] = [
    (Mode::Saver, GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a)),
    (Mode::Balanced, BALANCED_PLAN),
    (Mode::Fast, GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c)),
];
const OVERLAYS: [(Mode, GUID); 3] = [
    (Mode::Saver, GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a)),
    (Mode::Balanced, GUID::from_u128(0)),
    (Mode::Fast, GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238)),
];

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

fn function(name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let lib = LoadLibraryW(super::win::wide("powrprof.dll").as_ptr());
        if lib.is_null() { None } else { GetProcAddress(lib, name.as_ptr()) }
    }
}

fn plan() -> Option<GUID> {
    crate::settings::sys::plans().into_iter().find(|p| p.active).map(|p| p.guid)
}

pub fn get() -> Option<Mode> {
    let plan = plan()?;
    if same(&plan, &BALANCED_PLAN) {
        if let Some(f) = function(b"PowerGetEffectiveOverlayScheme\0") {
            let mut g = GUID::from_u128(0);
            let f: unsafe extern "system" fn(*mut GUID) -> u32 = unsafe { std::mem::transmute(f) };
            if unsafe { f(&mut g) } == 0 {
                return OVERLAYS.iter().find(|o| same(&o.1, &g)).map(|o| o.0);
            }
        }
    }
    PLANS.iter().find(|p| same(&p.1, &plan)).map(|p| p.0)
}

/// False when Windows has no such plan.
pub fn set(mode: Mode) -> bool {
    let on_balanced = plan().is_some_and(|p| same(&p, &BALANCED_PLAN));
    if on_balanced {
        if let (Some(f), Some(o)) = (function(b"PowerSetActiveOverlayScheme\0"), OVERLAYS.iter().find(|o| o.0 == mode)) {
            let f: unsafe extern "system" fn(GUID) -> u32 = unsafe { std::mem::transmute(f) };
            if unsafe { f(o.1) } == 0 {
                return true;
            }
        }
    }
    let known = crate::settings::sys::plans();
    PLANS.iter().find(|p| p.0 == mode && known.iter().any(|k| same(&k.guid, &p.1))).is_some_and(|p| crate::settings::sys::set_plan(&p.1))
}
