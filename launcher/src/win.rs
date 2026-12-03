//! 控制面板窗口：状态、面板地址、操作按钮、监听配置、开机启动、输出日志。
//! 点 X 隐藏回托盘（不退出），窗口回调只做转发，业务在 main.rs 的 App 里。
//!
//! 布局照「项目服务控制台」的形态固定分区：上半是状态与操作，下半是日志；
//! 只有日志区跟随窗口高度伸缩，按钮与输入框保持原生尺寸（不随 DPI 缩放失配）。

use std::cell::Cell;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, GetSysColorBrush, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_WINDOW, DEFAULT_CHARSET, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_NORMAL, FW_SEMIBOLD, HDC,
    HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT, VARIABLE_PITCH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, EM_REPLACESEL, EM_SCROLLCARET, EM_SETLIMITTEXT, EM_SETSEL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowTextLengthW, GetWindowTextW, IsIconic, LoadCursorW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_GROUPBOX, BS_PUSHBUTTON,
    CW_USEDEFAULT, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_NUMBER, ES_READONLY, HCURSOR,
    IDC_ARROW, MSG, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE,
    SW_RESTORE, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED,
    WM_ENDSESSION, WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CHILD, WS_HSCROLL,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

use crate::state::Phase;

/// 控件 ID：WM_COMMAND 的 LOWORD 就是它。
pub const ID_START: i32 = 1001;
pub const ID_RESTART: i32 = 1002;
pub const ID_STOP: i32 = 1003;
pub const ID_OPEN: i32 = 1004;
pub const ID_SAVE: i32 = 1005;
pub const ID_AUTOSTART: i32 = 1006;
pub const ID_AUTOSTART_START: i32 = 1007;
pub const ID_UPDATE: i32 = 1008;

#[derive(Clone, Copy)]
pub struct Widgets {
    pub main: HWND,
    pub status: HWND,
    pub address: HWND,
    pub start: HWND,
    pub restart: HWND,
    pub stop: HWND,
    pub open: HWND,
    pub group: HWND,
    pub label_ip: HWND,
    pub edit_ip: HWND,
    pub label_port: HWND,
    pub edit_port: HWND,
    pub save: HWND,
    pub autostart: HWND,
    pub autostart_start: HWND,
    pub update: HWND,
    pub label_log: HWND,
    pub log: HWND,
}

/// 窗口回调只做转发：tick / close / session_end / layout / command 的实际逻辑由 main.rs 注入。
pub(crate) struct Hooks {
    pub tick: Option<Box<dyn FnMut()>>,
    pub close: Option<Box<dyn FnMut()>>,
    pub session_end: Option<Box<dyn FnMut()>>,
    pub layout: Option<Box<dyn FnMut(i32, i32)>>,
    pub command: Option<Box<dyn FnMut(i32)>>,
}

thread_local! {
    static HOOKS: std::cell::RefCell<Hooks> = std::cell::RefCell::new(Hooks {
        tick: None,
        close: None,
        session_end: None,
        layout: None,
        command: None,
    });
    /// 状态行的句柄与文字色：WM_CTLCOLORSTATIC 要按状态换色
    static STATUS_CTL: Cell<isize> = const { Cell::new(0) };
    static STATUS_COLOR: Cell<u32> = const { Cell::new(0) };
}

pub fn set_hooks(hooks: Hooks) {
    HOOKS.with(|slot| *slot.borrow_mut() = hooks);
}

fn run_tick() {
    HOOKS.with(|slot| {
        if let Ok(mut hooks) = slot.try_borrow_mut() {
            if let Some(hook) = hooks.tick.as_mut() {
                hook();
            }
        }
    });
}

fn run_close() {
    HOOKS.with(|slot| {
        if let Ok(mut hooks) = slot.try_borrow_mut() {
            if let Some(hook) = hooks.close.as_mut() {
                hook();
            }
        }
    });
}

fn run_session_end() {
    HOOKS.with(|slot| {
        if let Ok(mut hooks) = slot.try_borrow_mut() {
            if let Some(hook) = hooks.session_end.as_mut() {
                hook();
            }
        }
    });
}

fn run_layout(cx: i32, cy: i32) {
    HOOKS.with(|slot| {
        if let Ok(mut hooks) = slot.try_borrow_mut() {
            if let Some(hook) = hooks.layout.as_mut() {
                hook(cx, cy);
            }
        }
    });
}

fn run_command(id: i32) {
    HOOKS.with(|slot| {
        if let Ok(mut hooks) = slot.try_borrow_mut() {
            if let Some(hook) = hooks.command.as_mut() {
                hook(id);
            }
        }
    });
}

pub fn create() -> Result<Widgets, String> {
    unsafe { create_inner() }
}

/// 窗口所在显示器的 DPI 缩放（100% = 1.0）：窗口、布局与字体都按它放大。
/// 用 GetDpiForWindow 而不是 GetDpiForSystem——系统 DPI 与实际缩放不一致时
/// （例如系统 100% + 显示器 150%），只有前者是真实值。
fn scale_of(hwnd: HWND) -> f32 {
    unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) as f32 / 96.0 }
}

unsafe fn create_inner() -> Result<Widgets, String> {
    let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW 失败：{e}"))?;
    let class_name: PCWSTR = w!("AIMANAGER_LAUNCHER_WINDOW");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance.into(),
        hCursor: load_arrow_cursor(),
        hbrBackground: GetSysColorBrush(COLOR_WINDOW),
        lpszClassName: class_name,
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err("RegisterClassW 失败".to_string());
    }

    // 不带 WS_VISIBLE：开机静默驻留时由 main 决定是否 ShowWindow
    let main = CreateWindowExW(
        windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
        class_name,
        w!("AI Manager 启动器"),
        WS_OVERLAPPEDWINDOW,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        580,
        660,
        None,
        None,
        None,
        None,
    )
    .map_err(|e| format!("CreateWindowExW 失败：{e}"))?;

    // 创建时按 96 DPI 的基准尺寸，随后按窗口实际所在显示器放大：
    // 150% 屏上若不放大，界面只占应有面积的三分之二。
    let scale = scale_of(main);
    if (scale - 1.0).abs() > 0.01 {
        let _ = SetWindowPos(
            main,
            None,
            0,
            0,
            (580.0 * scale) as i32,
            (660.0 * scale) as i32,
            SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOZORDER.0 | SWP_NOACTIVATE.0),
        );
    }

    let status = child(main, 0, w!("STATIC"), w!("● 未运行"), static_style())?;
    let address = child(main, 0, w!("STATIC"), w!("面板地址："), static_style())?;

    let start = child(main, ID_START, w!("BUTTON"), w!("启动项目"), button_style())?;
    let restart = child(
        main,
        ID_RESTART,
        w!("BUTTON"),
        w!("重启项目"),
        button_style(),
    )?;
    let stop = child(main, ID_STOP, w!("BUTTON"), w!("关闭项目"), button_style())?;
    let open = child(main, ID_OPEN, w!("BUTTON"), w!("打开面板"), button_style())?;

    let group = child(
        main,
        0,
        w!("BUTTON"),
        w!("监听配置（保存后重启项目生效）"),
        group_style(),
    )?;
    let label_ip = child(main, 0, w!("STATIC"), w!("IP 地址"), static_style())?;
    let edit_ip = child(main, 0, w!("EDIT"), w!("127.0.0.1"), edit_style(true))?;
    let label_port = child(main, 0, w!("STATIC"), w!("端口"), static_style())?;
    let edit_port = child(main, 0, w!("EDIT"), w!(""), port_style())?;
    let save = child(main, ID_SAVE, w!("BUTTON"), w!("保存配置"), button_style())?;

    let autostart = child(
        main,
        ID_AUTOSTART,
        w!("BUTTON"),
        w!("开机启动（静默驻留托盘）"),
        check_style(),
    )?;
    let autostart_start = child(
        main,
        ID_AUTOSTART_START,
        w!("BUTTON"),
        w!("开机启动同时启动项目"),
        check_style(),
    )?;
    let update = child(main, ID_UPDATE, w!("BUTTON"), w!("检查更新"), button_style())?;

    let label_log = child(main, 0, w!("STATIC"), w!("输出日志"), static_style())?;
    let log = child(main, 0, w!("EDIT"), w!(""), log_style())?;

    // 字体：状态行用大字半粗，其余界面文字 12px，日志等宽
    let status_font = make_font(
        (-21.0 * scale) as i32,
        FW_SEMIBOLD.0 as i32,
        w!("Segoe UI"),
        false,
    );
    let ui_font = make_font(
        (-13.0 * scale) as i32,
        FW_NORMAL.0 as i32,
        w!("Segoe UI"),
        false,
    );
    let mono_font = make_font(
        (-13.0 * scale) as i32,
        FW_NORMAL.0 as i32,
        w!("Consolas"),
        true,
    );
    set_font(status, status_font);
    for hwnd in [
        address, label_ip, label_port, label_log, group, autostart, autostart_start,
    ] {
        set_font(hwnd, ui_font);
    }
    for hwnd in [start, restart, stop, open, save, update, edit_ip, edit_port] {
        set_font(hwnd, ui_font);
    }
    set_font(log, mono_font);
    // 默认上限 32k 字符会静默截断长日志；放宽到 1MB 防极端刷屏吃内存
    SendMessageW(
        log,
        EM_SETLIMITTEXT,
        Some(WPARAM(1_000_000)),
        Some(LPARAM(0)),
    );

    STATUS_CTL.with(|slot| slot.set(status.0 as isize));
    set_status_color(0x808080);

    // 状态机心跳：按钮/托盘/编排事件/日志 tail 都在 tick 里消化
    SetTimer(Some(main), 1, 250, None);

    let widgets = Widgets {
        main,
        status,
        address,
        start,
        restart,
        stop,
        open,
        group,
        label_ip,
        edit_ip,
        label_port,
        edit_port,
        save,
        autostart,
        autostart_start,
        update,
        label_log,
        log,
    };
    // 创建后立刻摆一次：窗口带 WS_VISIBLE 之前不一定收到 WM_SIZE，
    // 否则所有控件会叠在左上角的默认 10×10 位置。
    let mut rc = RECT::default();
    if GetClientRect(main, &mut rc).is_ok() {
        layout(&widgets, rc.right - rc.left, rc.bottom - rc.top);
    }
    Ok(widgets)
}

unsafe fn make_font(height: i32, weight: i32, face: PCWSTR, fixed: bool) -> HFONT {
    CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        if fixed {
            FIXED_PITCH.0 as u32 | FF_MODERN.0 as u32
        } else {
            VARIABLE_PITCH.0 as u32 | FF_SWISS.0 as u32
        },
        face,
    )
}

unsafe fn set_font(hwnd: HWND, font: HFONT) {
    SendMessageW(
        hwnd,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
}

unsafe fn load_arrow_cursor() -> HCURSOR {
    LoadCursorW(None, IDC_ARROW).unwrap_or_default()
}

unsafe fn child(
    parent: HWND,
    id: i32,
    class: PCWSTR,
    text: PCWSTR,
    style: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE,
) -> Result<HWND, String> {
    // hmenu 就是控件 ID：WM_COMMAND 的 LOWORD 靠它区分按钮，传 None 会全变成 0
    let menu = windows::Win32::UI::WindowsAndMessaging::HMENU(id as isize as *mut core::ffi::c_void);
    CreateWindowExW(
        windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
        class,
        text,
        style,
        0,
        0,
        10,
        10,
        Some(parent),
        Some(menu),
        None,
        None,
    )
    .map_err(|e| format!("创建控件失败：{e}"))
}

fn static_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0)
}

fn button_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_CHILD.0 | WS_VISIBLE.0 | BS_PUSHBUTTON as u32,
    )
}

fn check_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32,
    )
}

fn group_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_CHILD.0 | WS_VISIBLE.0 | BS_GROUPBOX as u32,
    )
}

fn edit_style(readonly: bool) -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    let mut style = WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32;
    if readonly {
        style |= ES_READONLY as u32;
    }
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(style)
}

fn port_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32 | ES_NUMBER as u32,
    )
}

fn log_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE {
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_CHILD.0
            | WS_VISIBLE.0
            | WS_BORDER.0
            | WS_VSCROLL.0
            | WS_HSCROLL.0
            | ES_MULTILINE as u32
            | ES_READONLY as u32
            | ES_AUTOVSCROLL as u32
            | ES_AUTOHSCROLL as u32,
    )
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            run_tick();
            LRESULT(0)
        }
        WM_SIZE => {
            let cx = (lparam.0 & 0xFFFF) as u16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as u16 as i32;
            run_layout(cx, cy);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // 按钮与复选框：BN_CLICKED = 0；EDIT 的 EN_CHANGE 不会走到这里
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == 0 {
                run_command(id);
            }
            LRESULT(0)
        }
        // 状态行按状态换色，其余 STATIC 走系统默认
        WM_CTLCOLORSTATIC => {
            let is_status = lparam.0 == STATUS_CTL.with(|slot| slot.get());
            if is_status {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                SetTextColor(hdc, COLORREF(STATUS_COLOR.with(|slot| slot.get())));
                SetBkMode(hdc, TRANSPARENT);
                return LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // 拖到不同缩放的显示器：按系统建议的矩形调整，WM_SIZE 随后重排
        // 拖到不同缩放的显示器：按系统建议的矩形调整，WM_SIZE 随后重排
        WM_DPICHANGED => {
            let rect = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SET_WINDOW_POS_FLAGS(SWP_NOZORDER.0 | SWP_NOACTIVATE.0),
            );
            LRESULT(0)
        }
        // 点 X = 隐藏回托盘，不销毁窗口、不退出进程
        WM_CLOSE => {
            run_close();
            LRESULT(0)
        }
        // 注销/关机：按既定策略停掉自己拉起的服务（尽力而为）
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                run_session_end();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 追加文本到只读 EDIT：caret 移到末尾再替换，不整窗重置（保持滚动位置语义）。
pub unsafe fn append(hwnd: HWND, text: &str) {
    let len = GetWindowTextLengthW(hwnd);
    SendMessageW(
        hwnd,
        EM_SETSEL,
        Some(WPARAM(len as usize)),
        Some(LPARAM(len as isize)),
    );
    let wide = HSTRING::from(text);
    SendMessageW(
        hwnd,
        EM_REPLACESEL,
        Some(WPARAM(0)),
        Some(LPARAM(wide.as_ptr() as isize)),
    );
    SendMessageW(hwnd, EM_SCROLLCARET, Some(WPARAM(0)), Some(LPARAM(0)));
}

pub unsafe fn set_text(hwnd: HWND, text: &str) {
    let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
}

pub unsafe fn text_of(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let read = GetWindowTextW(hwnd, &mut buf);
    String::from_utf16_lossy(&buf[..read as usize])
}

/// 追加一行：非空窗格自动补换行，保持每行一条。
pub unsafe fn append_line(hwnd: HWND, line: &str) {
    let prefix = if GetWindowTextLengthW(hwnd) == 0 {
        ""
    } else {
        "\n"
    };
    append(hwnd, &format!("{prefix}{line}"));
}

pub unsafe fn show(widgets: &Widgets) {
    let _ = ShowWindow(widgets.main, SW_SHOW);
    if IsIconic(widgets.main).as_bool() {
        let _ = ShowWindow(widgets.main, SW_RESTORE);
    }
    let _ = SetForegroundWindow(widgets.main);
}

pub unsafe fn hide(widgets: &Widgets) {
    let _ = ShowWindow(widgets.main, SW_HIDE);
}

pub fn set_status_color(rgb: u32) {
    // 调用方传 0xRRGGBB，COLORREF 要 0x00BBGGRR
    let r = (rgb >> 16) & 0xFF;
    let g = (rgb >> 8) & 0xFF;
    let b = rgb & 0xFF;
    STATUS_COLOR.with(|slot| slot.set((b << 16) | (g << 8) | r));
}

/// 状态行文字与颜色（绿=运行、灰=停止、黄=切换中、红=失败）。
pub unsafe fn set_phase(widgets: &Widgets, phase: Phase) {
    let (text, rgb) = match phase {
        Phase::Stopped => ("● 未运行", 0x6B7280u32),
        Phase::Starting => ("● 启动中…", 0xCA8A04),
        Phase::Running { owned: true } => ("● 运行中", 0x16A34A),
        Phase::Running { owned: false } => ("● 运行中（外部启动）", 0x16A34A),
        Phase::Stopping => ("● 停止中…", 0xCA8A04),
        Phase::Failed => ("● 启动失败", 0xDC2626),
    };
    set_text(widgets.status, text);
    set_status_color(rgb);
    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(widgets.status), None, true);
    let _ = EnableWindow(widgets.start, phase.can_start());
    let _ = EnableWindow(widgets.restart, phase.can_restart());
    let _ = EnableWindow(widgets.stop, phase.can_stop());
}

pub unsafe fn set_checked(hwnd: HWND, on: bool) {
    let state = if on { BST_CHECKED } else { BST_UNCHECKED };
    SendMessageW(
        hwnd,
        BM_SETCHECK,
        Some(WPARAM(state.0 as usize)),
        Some(LPARAM(0)),
    );
}

pub unsafe fn checked(hwnd: HWND) -> bool {
    SendMessageW(hwnd, BM_GETCHECK, Some(WPARAM(0)), Some(LPARAM(0))).0
        == BST_CHECKED.0 as isize
}

pub unsafe fn enable(hwnd: HWND, on: bool) {
    let _ = EnableWindow(hwnd, on);
}

/// 布局：上半固定分区，日志区吃满剩余高度。所有尺寸按 DPI 缩放。
pub fn layout(widgets: &Widgets, cx: i32, cy: i32) {
    unsafe {
        let s = scale_of(widgets.main);
        let px = |v: f32| (v * s) as i32;

        let m = px(18.0);
        let width = (cx - 2 * m).max(px(240.0));
        let button_gap = px(8.0);
        let button_w = (width - 3 * button_gap) / 4;

        let y_status = px(14.0);
        let h_status = px(34.0);
        let y_address = px(50.0);
        let h_address = px(18.0);
        let y_buttons = px(78.0);
        let h_buttons = px(34.0);
        let y_group = px(126.0);
        let h_group = px(84.0);
        let y_check = px(224.0);
        let h_check = px(24.0);
        let y_sub = px(252.0);
        let y_log_label = px(288.0);
        let h_log_label = px(18.0);
        let y_log = px(310.0);

        let _ = place(widgets.status, m, y_status, width, h_status);
        let _ = place(widgets.address, m, y_address, width, h_address);

        let _ = place(widgets.start, m, y_buttons, button_w, h_buttons);
        let _ = place(
            widgets.restart,
            m + button_w + button_gap,
            y_buttons,
            button_w,
            h_buttons,
        );
        let _ = place(
            widgets.stop,
            m + 2 * (button_w + button_gap),
            y_buttons,
            button_w,
            h_buttons,
        );
        let _ = place(
            widgets.open,
            m + 3 * (button_w + button_gap),
            y_buttons,
            button_w,
            h_buttons,
        );

        let _ = place(widgets.group, m, y_group, width, h_group);
        let inner = m + px(12.0);
        let y_row = y_group + px(28.0);
        let _ = place(widgets.label_ip, inner, y_row + px(3.0), px(48.0), px(20.0));
        let _ = place(widgets.edit_ip, inner + px(52.0), y_row, px(116.0), px(26.0));
        let _ = place(
            widgets.label_port,
            inner + px(180.0),
            y_row + px(3.0),
            px(36.0),
            px(20.0),
        );
        let _ = place(
            widgets.edit_port,
            inner + px(220.0),
            y_row,
            px(76.0),
            px(26.0),
        );
        let save_w = px(96.0);
        let _ = place(
            widgets.save,
            m + width - px(12.0) - save_w,
            y_row,
            save_w,
            px(26.0),
        );

        let _ = place(widgets.autostart, m, y_check, px(260.0), h_check);
        let update_w = px(96.0);
        let _ = place(
            widgets.update,
            m + width - update_w,
            y_check - px(1.0),
            update_w,
            px(26.0),
        );
        let _ = place(
            widgets.autostart_start,
            m + px(20.0),
            y_sub,
            px(280.0),
            h_check,
        );

        let _ = place(widgets.label_log, m, y_log_label, width, h_log_label);
        let log_h = (cy - y_log - m).max(px(120.0));
        let _ = place(widgets.log, m, y_log, width, log_h);
    }
}

unsafe fn place(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) -> windows::core::Result<()> {
    SetWindowPos(
        hwnd,
        None,
        x,
        y,
        w,
        h,
        SET_WINDOW_POS_FLAGS(SWP_NOZORDER.0 | SWP_NOACTIVATE.0),
    )
}

/// 消息泵：GetMessage 返回 0（收到 WM_QUIT）即结束。
pub fn pump_until_quit() {
    unsafe {
        let mut msg: MSG = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
