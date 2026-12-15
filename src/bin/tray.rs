#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    TrayIconBuilder, TrayIconEvent,
};

/// 上次打开控制台的时间戳（毫秒），用于节流，防止一次点击打开多个标签页
static LAST_OPEN_MS: AtomicU64 = AtomicU64::new(0);

fn main() {
    let event_loop = EventLoopBuilder::new().build();

    // 创建托盘菜单
    let tray_menu = Menu::new();
    let open_item = MenuItem::new("Open Console", true, None);
    let _ = tray_menu.append(&open_item);
    let _ = tray_menu.append(&PredefinedMenuItem::separator());
    let quit_item = MenuItem::new("Quit", true, None);
    let _ = tray_menu.append(&quit_item);

    // 创建图标（32x32 绿色方块）
    let icon = create_icon();

    // 构建托盘图标
    let _tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("Vision Inspection Agent\nClick to open console")
        .with_icon(icon)
        .build()
        .expect("Failed to create tray icon");

    event_loop.run(move |_event, _event_loop, control_flow| {
        *control_flow = ControlFlow::Wait;

        // 一次点击可能投递多个事件，循环 drain 掉所有待处理事件
        // （若只 try_recv 一次，剩余事件会在后续回调里重复触发 open_browser）
        while let Ok(tray_event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: tray_icon::MouseButton::Left, .. } = tray_event {
                open_browser();
            }
        }

        while let Ok(menu_event) = MenuEvent::receiver().try_recv() {
            let id = menu_event.id;
            if id == open_item.id() {
                open_browser();
            } else if id == quit_item.id() {
                *control_flow = ControlFlow::Exit;
            }
        }
    });
}

/// 打开浏览器访问控制台（带节流：短时间内只打开一次）
fn open_browser() {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    // 左键点击与菜单项可能同时触发，且系统可能重复投递事件。
    // 1.5 秒内的重复调用直接忽略，避免一次操作打开一堆标签页。
    let last = LAST_OPEN_MS.load(Ordering::Relaxed);
    if last != 0 && now_ms.saturating_sub(last) < 1500 {
        return;
    }
    LAST_OPEN_MS.store(now_ms, Ordering::Relaxed);

    let _ = std::process::Command::new("cmd")
        .args(&["/c", "start", "", "http://127.0.0.1:8080"])
        .spawn();
}

/// 创建一个简单的 32x32 绿色图标 (#7CB342)
fn create_icon() -> tray_icon::Icon {
    let width = 32u32;
    let height = 32u32;
    let mut rgba = vec![0u8; (width * height * 4) as usize];

    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            // 外圈深绿，内圈浅绿，做出简单层次感
            let is_border = x == 0 || x == width - 1 || y == 0 || y == height - 1;
            if is_border {
                rgba[idx] = 0x5A;     // R
                rgba[idx + 1] = 0x8E; // G
                rgba[idx + 2] = 0x2E; // B
            } else {
                rgba[idx] = 0x7C;     // R
                rgba[idx + 1] = 0xB3; // G
                rgba[idx + 2] = 0x42; // B
            }
            rgba[idx + 3] = 0xFF; // A
        }
    }

    tray_icon::Icon::from_rgba(rgba, width, height).expect("Failed to create icon")
}
