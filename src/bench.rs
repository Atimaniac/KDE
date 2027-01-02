//! What drawing costs, without a screen: `DELFIN_BENCH=1 cargo test --release bench -- --nocapture`.

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, PhysicalSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

thread_local!(static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) });

struct NoScreen(Instant);

impl Platform for NoScreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        LAST.with(|l| *l.borrow_mut() = Some(w.clone()));
        Ok(w)
    }
    fn duration_since_start(&self) -> Duration {
        self.0.elapsed()
    }
}

/// The first picture, all of it again, and what follows the pointer: milliseconds.
fn measure<T: ComponentHandle>(name: &str, w: u32, h: u32, make: impl FnOnce() -> T, fill: impl FnOnce(&T)) {
    let t = Instant::now();
    let ui = make();
    fill(&ui);
    let made = t.elapsed();
    let win = LAST.with(|l| l.borrow().clone()).unwrap();
    win.set_size(PhysicalSize::new(w, h));
    ui.show().unwrap();
    let mut buf = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
    let mut draw = |all: bool| {
        if all {
            win.request_redraw();
        }
        let t = Instant::now();
        let mut px = 0;
        win.draw_if_needed(|r| {
            if all {
                // (Another size of the buffer: everything is dirty.)
                r.set_repaint_buffer_type(RepaintBufferType::NewBuffer);
            }
            let d = r.render(&mut buf, w as usize);
            px = d.bounding_box_size().width * d.bounding_box_size().height;
            r.set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
        });
        (t.elapsed().as_secs_f64() * 1000.0, px)
    };
    let first = draw(true).0;
    let mut all: Vec<f64> = (0..15).map(|_| draw(true).0).collect();
    all.sort_by(f64::total_cmp);
    let mut small = Vec::new();
    let mut px = 0u64;
    for i in 0..60u32 {
        let p = slint::LogicalPosition::new((w * (i * 7 % 60) / 60) as f32, (h * (i * 11 % 60) / 60) as f32);
        win.dispatch_event(WindowEvent::PointerMoved { position: p });
        slint::platform::update_timers_and_animations();
        let d = draw(false);
        if d.1 > 0 {
            small.push(d.0);
            px += d.1 as u64;
        }
    }
    small.sort_by(f64::total_cmp);
    let n = small.len();
    println!("{name:<16} {w}x{h}  made {:5.1}  first {first:6.1}  all {:6.2}  pointer: {n} frames, middle {:5.2}, worst {:5.2}, {} kpx", made.as_secs_f64() * 1000.0, all[7], small.get(n / 2).unwrap_or(&0.0), small.last().unwrap_or(&0.0), px / n.max(1) as u64 / 1000);
    win.dispatch_event(WindowEvent::PointerPressed { position: Default::default(), button: PointerEventButton::Other });
    let _ = ui.hide();
}

#[test]
fn bench() {
    if std::env::var_os("DELFIN_BENCH").is_none() {
        return;
    }
    use crate::ui::*;
    slint::platform::set_platform(Box::new(NoScreen(Instant::now()))).unwrap();
    measure("Calculator", 400, 560, || Calculator::new().unwrap(), |_| {});
    measure("Editor", 1280, 800, || Editor::new().unwrap(), |u| u.set_text("The quick brown fox jumps over the lazy dog, again and again.\n".repeat(200).into()));
    let noise = |w: u32, h: u32| {
        let mut b = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
        for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
            let i = i as u32;
            *p = slint::Rgba8Pixel { r: (i * 7) as u8, g: (i / w) as u8, b: (i % w) as u8, a: if i % 9 == 0 { 120 } else { 255 } };
        }
        slint::Image::from_rgba8(b)
    };
    let paper = |w: u32, h: u32| {
        let mut b = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(w, h);
        b.make_mut_slice().iter_mut().enumerate().for_each(|(i, p)| *p = slint::Rgb8Pixel { r: i as u8, g: (i / 997) as u8, b: 90 });
        slint::Image::from_rgb8(b)
    };
    let (icon, wall) = (noise(96, 96), paper(1920, 1080));
    for glass in [false, true] {
        let dress = |t: Theme| {
            if glass {
                t.set_picture(paper(480, 270));
                t.set_screen_width(1920.0);
                t.set_screen_height(1080.0);
                t.set_glass(true);
            }
        };
        let tag = if glass { "+glass" } else { "" };
        let items = || {
            let v: Vec<FileItem> = (0..70)
                .map(|i| FileItem {
                    x: (i % 9) as f32 * 112.0 + 8.0, y: (i / 9) as f32 * 112.0 + 8.0, w: 108.0, h: 108.0, name: format!("Dokument {i}.txt").into(),
                    icon: FileIconData { kind: (i % 5 == 0) as i32 * 4 + (i % 5 != 0) as i32 * (i % 2), ink: slint::Color::from_rgb_u8(60, 170, 230), label: "TXT".into(), sign: "".into(), image: icon.clone() },
                    ..Default::default()
                })
                .collect();
            list(vec![PaneData { items: list(v), icon_size: 64.0, content_height: 900.0, ..Default::default() }])
        };
        measure(&format!("FileManager{tag}"), 1280, 800, || FileManager::new().unwrap(), |u| { dress(u.global()); u.set_panes(items()); });
        measure(&format!("Settings{tag}"), 1280, 800, || SettingsWindow::new().unwrap(), |u| dress(u.global()));
        measure(&format!("TaskManager{tag}"), 1280, 800, || TaskManager::new().unwrap(), |u| dress(u.global()));
    }
    let found = |n: usize| list((0..n).map(|i| FoundItem { name: format!("Program {i}").into(), desc: "Opis programu".into(), icon: icon.clone(), has_icon: true, ..Default::default() }).collect());
    let tasks = || list((0..12).map(|i| TaskItem { id: i, title: "Okno".into(), icon: icon.clone(), has_icon: true, running: i % 2 == 0, count: 1, progress: -1.0, ..Default::default() }).collect());
    measure("Panel", 1920, 32, || Panel::new().unwrap(), |_| {});
    measure("Dock", 1000, 96, || CosmicDock::new().unwrap(), |u| { u.set_tasks(tasks()); u.set_pins(6); });
    measure("Launcher", 664, 600, || CosmicLauncher::new().unwrap(), |u| u.set_items(found(8)));
    measure("Library", 1200, 700, || CosmicLibrary::new().unwrap(), |u| u.set_apps(found(60)));
    measure("Workspaces", 1920, 1080, || CosmicWorkspaces::new().unwrap(), |u| {
        u.set_paper(wall.clone());
        u.set_desks(list((0..3).map(|i| DeskItem { name: format!("Obszar {i}").into(), pinned: false, windows: list(vec![DeskWindow { x: 0.1, y: 0.1, w: 0.6, h: 0.6, picture: wall.clone(), has_picture: true }]) }).collect()));
        u.set_windows(list((0..4).map(|i| ViewItem { x: 300.0 + 700.0 * (i % 2) as f32, y: 80.0 + 450.0 * (i / 2) as f32, w: 640.0, h: 360.0, title: "Okno".into(), icon: icon.clone(), has_icon: true, picture: wall.clone(), has_picture: true, active: false }).collect()));
    });
    measure("Applet", 360, 600, || CosmicApplet::new().unwrap(), |_| {});
    measure("Toasts", 380, 400, || CosmicToasts::new().unwrap(), |_| {});
}
