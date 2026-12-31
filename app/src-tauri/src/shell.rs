//! 트레이, 알림, 창을 숨기고 띄우는 일. 무엇을 보일지는 view.rs가 정하고 여기서는 그대로 옮긴다.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::view::{self, Action, Toast, Tray};
use crate::{Message, Shared};

const TRAY_ID: &str = "main";
/// 디버그 빌드의 알림과 풍선 글은 진짜 경고로 오해하지 않게 따로 표시한다.
const BUILD_MARK: &str = if cfg!(debug_assertions) {
    "[개발] "
} else {
    ""
};
/// 알림을 보내는 앱의 ID와 Windows가 보일 이름. 개발 빌드는 설치된 앱과 섞이지 않게 따로 둔다.
/// ID는 시작 시 실행의 값 이름으로도 쓴다(registry.rs). 바꾸면 옛 이름의 등록이 남는다.
pub const APP_ID: &str = if cfg!(debug_assertions) {
    "HomeVPN.Dev"
} else {
    "HomeVPN"
};
pub const APP_NAME: &str = if cfg!(debug_assertions) {
    "HomeVPN (개발 빌드)"
} else {
    "HomeVPN"
};

macro_rules! icons {
    ($($name:literal),*) => {
        &[$((
            $name,
            include_bytes!(concat!("../icons/tray/", $name, "-light-32.png")),
            include_bytes!(concat!("../icons/tray/", $name, "-dark-32.png")),
        )),*]
    };
}
/// (이름, 밝은 작업 표시줄용, 어두운 작업 표시줄용).
const ICONS: &[(&str, &[u8], &[u8])] = icons!(
    "off",
    "working",
    "protected",
    "blocked",
    "unprotected",
    "unknown"
);

#[derive(Default)]
pub struct Shell {
    /// 지금 트레이에 그려 둔 것. 메뉴의 항목을 눌렀을 때 무엇인지 여기서 찾는다.
    shown: Mutex<(Tray, bool)>,
    /// 창이 메인 화면을 보이고 있다(설정이나 연결 상세가 아니다).
    pub main_screen: AtomicBool,
    closed_told: AtomicBool,
}

/// 메뉴 항목의 id. 메뉴가 열린 동안 상태가 바뀌어도 누른 항목이 다른 일을 하지 않게, 하는 일 자체로 짓는다.
fn item_id(action: &Action) -> String {
    format!(
        "{} {}",
        action.act,
        action.argument.as_deref().unwrap_or("")
    )
}

fn items(tray: &Tray) -> impl Iterator<Item = &Action> {
    tray.items.iter().chain(std::iter::once(&tray.quit))
}

/// `first`는 서비스의 첫 답을 받기 전의 모습이다. 답이 늦어도 아이콘과 끝내기는 있어야 한다.
pub fn setup(app: &AppHandle, first: &Tray) -> tauri::Result<()> {
    app.manage(Shell {
        main_screen: AtomicBool::new(true),
        ..Shell::default()
    });
    TrayIconBuilder::with_id(TRAY_ID)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let shown = app.state::<Shell>().shown.lock().unwrap().0.clone();
            // 그릴 때의 항목이 지금은 없으면 버린다(다시 열면 지금의 메뉴가 나온다).
            let chosen = items(&shown).find(|item| item_id(item) == event.id().as_ref());
            if let Some(action) = chosen {
                choose(app, action);
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    update(app, first, crate::registry::light_taskbar());
    Ok(())
}

/// 트레이를 화면 값에 맞춘다. 알림이 꺼져 있거나 실패해도 아이콘은 실제 상태를 보인다.
pub fn update(app: &AppHandle, tray: &Tray, light_taskbar: bool) {
    {
        // 잠금은 비교와 교체에만 쥔다. 아래의 Tauri 호출은 메인 스레드의 답을 기다리고,
        // 메인 스레드는 메뉴를 누른 때 이 잠금을 기다린다.
        let shell = app.state::<Shell>();
        let mut shown = shell.shown.lock().unwrap();
        if shown.0 == *tray && shown.1 == light_taskbar {
            return;
        }
        *shown = (tray.clone(), light_taskbar);
    }
    let Some(icon) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let bytes = ICONS
        .iter()
        .find(|(name, ..)| *name == tray.icon)
        .map(|(_, light, dark)| if light_taskbar { *light } else { *dark });
    if let Some(Ok(image)) = bytes.map(Image::from_bytes) {
        let _ = icon.set_icon(Some(image));
    }
    let _ = icon.set_tooltip(Some(format!("{BUILD_MARK}HomeVPN: {}", tray.first)));
    if let Ok(menu) = menu(app, tray) {
        let _ = icon.set_menu(Some(menu));
    }
}

fn menu(app: &AppHandle, tray: &Tray) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::new(app, &tray.first, false, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    for item in &tray.items {
        menu.append(&MenuItem::with_id(
            app,
            item_id(item),
            &item.label,
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let quit = &tray.quit;
    menu.append(&MenuItem::with_id(
        app,
        item_id(quit),
        &quit.label,
        true,
        None::<&str>,
    )?)?;
    Ok(menu)
}

/// 트레이의 항목을 골랐다. 확인이 필요한 것은 창을 열어 그 안에서 묻는다(메뉴에는 결과 문장을 둘 자리가 없다).
fn choose(app: &AppHandle, action: &Action) {
    match action.act {
        "open" => show(app),
        "quit" => app.exit(0),
        "askRelease" | "askQuit" => {
            show(app);
            let _ = app.emit("ask", action.act);
        }
        act => {
            let _ = app.state::<Shared>().messages.send(Message::Act {
                name: act.into(),
                argument: action.argument.clone(),
            });
        }
    }
}

/// 가짜 서비스의 `tray <항목의 글>` 명령. 실제 메뉴를 누른 것과 같은 길을 탄다.
/// `tray (창 닫기)`는 창의 닫기 단추를 누른 것과 같은 길을 탄다.
#[cfg(feature = "fake")]
pub fn press(app: &AppHandle, label: &str) {
    if label == "(창 닫기)" {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.close();
        }
        return;
    }
    let shown = app.state::<Shell>().shown.lock().unwrap().0.clone();
    let chosen = items(&shown).find(|item| item.label == label);
    if let Some(action) = chosen {
        choose(app, action);
    }
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 창을 닫으면 트레이에 남는다. 처음 한 번만 알린다(명세 15.14절).
pub fn closed(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    let shell = app.state::<Shell>();
    let marker = app
        .path()
        .app_local_data_dir()
        .map(|folder| folder.join("closed-once"));
    let told_before = shell.closed_told.swap(true, Ordering::Relaxed)
        || marker.as_ref().is_ok_and(|marker| marker.exists());
    if told_before {
        return;
    }
    // 적어 두지 못하면 앱을 켤 때마다 한 번 알리게 된다.
    if let Ok(marker) = marker {
        let _ = marker.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(marker, "");
    }
    notify(app, &view::closed_toast());
}

/// 창이 숨지도 최소화되지도 않았다.
pub fn visible(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(true)
    })
}

/// 알리지 않는 때: 창이 보이고, 최소화되지 않았고, 초점이 있고, 메인 화면일 때.
pub fn foreground(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    visible(app)
        && window.is_focused().unwrap_or(false)
        && app.state::<Shell>().main_screen.load(Ordering::Relaxed)
}

pub fn notify(app: &AppHandle, toast: &Toast) {
    // 자동으로 눌러 보는 동안에는 실제 알림을 띄우지 않는다(tools/press.mjs). 디버그 빌드에서만.
    let quiet = cfg!(debug_assertions) && std::env::var_os("HOMEVPN_QUIET_TOASTS").is_some();
    let opener = app.clone();
    // 알림이 실패해도 멈추지 않는다. 트레이 아이콘이 실제 상태를 보인다.
    let sent = quiet
        || tauri_winrt_notification::Toast::new(APP_ID)
            .title(&format!("{BUILD_MARK}{}", toast.title))
            .text1(&toast.text)
            .add_button(view::TOAST_BUTTON, "open")
            .on_activated(move |_| {
                show(&opener);
                let _ = opener.emit("ask", "home");
                Ok(())
            })
            .show()
            .is_ok();
    if cfg!(debug_assertions) {
        // 보낸 알림의 횟수와 중복을 셀 수 있게 남긴다. 본문은 남기지 않는다.
        use std::io::Write;
        let log = std::env::temp_dir().join("homevpn-toasts.log");
        let outcome = match (quiet, sent) {
            (true, _) => "quiet",
            (false, true) => "sent",
            (false, false) => "failed",
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log);
        if let Ok(mut file) = file {
            let _ = writeln!(
                file,
                "{}\t{}\t{}\t{outcome}",
                crate::now(),
                toast.kind,
                toast.title
            );
        }
    }
}
