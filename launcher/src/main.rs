//! AI Manager 启动器：托盘常驻的控制面板，只管后端服务的生命周期。
//!
//! 职责边界（核心原则）：不承载业务逻辑、不参与界面命令面，只做
//! 拉起 / 停止 / 重启 / 状态呈现。原 start.cmd 的「最小化控制台当日志窗口」
//! 由控制面板接替：后端 stdout/stderr 管道捕获 + app.jsonl 增量 tail 合并成
//! 一个「输出日志」窗格。
//!
//! 启动参数：
//! - 无参数（双击 / 桌面快捷方式）：显示面板并拉起后端；
//! - `--tray`：开机自启的静默档，只驻留托盘，不动后端；
//! - `--autostart`：开机自启且同时启动项目，同样不弹面板。
//!
//! 线程模型：
//! - UI 线程：消息泵 + 托盘/菜单/按钮事件 + 状态窗口，250ms 心跳消化全部事件；
//! - 编排线程：唯一持有子进程，串行执行启动/停止/重启；
//! - 两个管道读线程：后端 stdout/stderr 行级转发；
//! - 临时任务线程：检查更新（网络请求不阻塞界面）。

// 窗口子系统：双击启动不弹控制台（后端才是控制台子系统，契约 19 与它无关）。
// 所有输出都进控制面板，GUI 子系统下没有 stdout 可写也不会阻塞。
#![windows_subsystem = "windows"]

mod autostart;
mod backend;
mod config;
mod icons;
mod logsink;
mod orchestrator;
mod state;
mod tray;
mod win;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, MessageBoxW, PostQuitMessage, SetForegroundWindow, ShowWindow, IDYES,
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO, SW_RESTORE, SW_SHOW,
};

use crate::config::Config;
use crate::orchestrator::{Cmd, Event};
use crate::state::Phase;
use crate::win::Hooks;

const LAUNCHER_MUTEX: &str = "Local\\AIManager.Launcher";
/// 输出日志的环形缓冲上限
const LOG_CAP: usize = 2000;
/// 首次接入 app.jsonl 时回看的行数
const JSONL_SEED: usize = 200;

fn main() {
    unsafe { run() };
}

unsafe fn run() {
    // 高 DPI 屏幕上不做感知会被系统按位图拉伸，界面发虚；先声明按显示器 DPI 绘制
    let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
        windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    );

    let mutex = acquire_launcher_mutex();
    if matches!(mutex, Acquire::AlreadyRunning) {
        focus_existing_window();
        return;
    }
    // Failed = 锁拿不到但不硬退（与后端单实例锁同口径：留痕继续跑）
    let _keep = mutex;

    // 开机自启的两种档位都不弹面板：--tray 不启动项目，--autostart 启动项目
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args
        .iter()
        .any(|a| a == autostart::TRAY_ONLY_FLAG || a == autostart::AUTOSTART_FLAG);
    let start_now = !silent || args.iter().any(|a| a == autostart::AUTOSTART_FLAG);

    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<Event>();
    let cmd_tx = orchestrator::spawn(ev_tx);

    let tray = match tray::Tray::build() {
        Ok(tray) => tray,
        Err(e) => {
            fatal(&e);
            return;
        }
    };
    let widgets = match win::create() {
        Ok(widgets) => widgets,
        Err(e) => {
            fatal(&e);
            return;
        }
    };
    let (task_tx, task_rx) = std::sync::mpsc::channel::<TaskDone>();
    win::set_hooks(Hooks {
        tick: Some(Box::new(dispatch_tick)),
        close: Some(Box::new(dispatch_close)),
        session_end: Some(Box::new(dispatch_session_end)),
        layout: Some(Box::new(dispatch_layout)),
        command: Some(Box::new(dispatch_command)),
    });

    if !silent {
        win::show(&widgets);
    }
    // 手动双击等同 start.cmd 的默认行为；开机档位按参数决定是否拉起服务
    if start_now {
        let _ = cmd_tx.send(Cmd::Start);
    }

    let app = App::new(cmd_tx, ev_rx, task_tx, task_rx, tray, widgets);
    APP.with(|slot| *slot.borrow_mut() = Some(Box::new(app)));

    win::pump_until_quit();
    // 托盘图标随 Tray drop 移除；单实例锁随句柄 drop 释放
}

/// 后台任务的回执（网络请求不占 UI 线程）。
enum TaskDone {
    Update(Result<backend::UpdateOutcome, String>),
}

enum Acquire {
    /// 持有句柄活到进程结束：提前 Drop 会放进第二个实例
    Acquired(#[allow(dead_code)] HANDLE),
    AlreadyRunning,
    Failed,
}

unsafe fn acquire_launcher_mutex() -> Acquire {
    let name = HSTRING::from(LAUNCHER_MUTEX);
    match CreateMutexW(None, false, &name) {
        Ok(handle) => {
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                Acquire::AlreadyRunning
            } else {
                Acquire::Acquired(handle)
            }
        }
        Err(_) => Acquire::Failed,
    }
}

/// 二次启动：唤出已有面板后退出，不出现第二个托盘图标。
unsafe fn focus_existing_window() {
    if let Ok(hwnd) = FindWindowW(None, w!("AI Manager 启动器")) {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

unsafe fn fatal(message: &str) {
    MessageBoxW(
        None,
        &HSTRING::from(message),
        w!("AI Manager 启动器"),
        MB_ICONERROR | MB_OK,
    );
}

// ---------------------------------------------------------------- App

struct App {
    cmd_tx: Sender<Cmd>,
    ev_rx: Receiver<Event>,
    task_tx: Sender<TaskDone>,
    task_rx: Receiver<TaskDone>,
    tray: tray::Tray,
    widgets: win::Widgets,
    phase: Phase,
    detail: String,
    since_running: Option<Instant>,
    /// 当前（或即将）使用的端口：运行中改配置不追溯，重启才生效
    port: u16,
    log: logsink::Ring,
    tailer: logsink::JsonlTail,
    tail_tick: u32,
    status_tick: u32,
}

thread_local! {
    static APP: RefCell<Option<Box<App>>> = const { RefCell::new(None) };
}

pub(crate) fn dispatch_tick() {
    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                unsafe { app.tick() };
            }
        }
    });
}

pub(crate) fn dispatch_close() {
    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                unsafe { win::hide(&app.widgets) };
            }
        }
    });
}

pub(crate) fn dispatch_session_end() {
    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                app.session_end();
            }
        }
    });
}

pub(crate) fn dispatch_layout(cx: i32, cy: i32) {
    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                win::layout(&app.widgets, cx, cy);
            }
        }
    });
}

pub(crate) fn dispatch_command(id: i32) {
    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                unsafe { app.command(id) };
            }
        }
    });
}

impl App {
    fn new(
        cmd_tx: Sender<Cmd>,
        ev_rx: Receiver<Event>,
        task_tx: Sender<TaskDone>,
        task_rx: Receiver<TaskDone>,
        tray: tray::Tray,
        widgets: win::Widgets,
    ) -> App {
        let cfg = Config::load();
        let mut app = App {
            cmd_tx,
            ev_rx,
            task_tx,
            task_rx,
            tray,
            widgets,
            phase: Phase::Stopped,
            detail: String::new(),
            since_running: None,
            port: cfg.port,
            log: logsink::Ring::new(LOG_CAP),
            tailer: logsink::JsonlTail::open(PathBuf::new()),
            tail_tick: 0,
            status_tick: 0,
        };
        unsafe {
            win::set_text(widgets.edit_port, &cfg.port.to_string());
            win::set_phase(&widgets, Phase::Stopped);
            app.refresh_address();

            let autostart_on = autostart::enabled();
            let autostart_start = autostart::starts_project();
            win::set_checked(widgets.autostart, autostart_on);
            win::set_checked(widgets.autostart_start, autostart_on && autostart_start);
            win::enable(widgets.autostart_start, autostart_on);

            app.push_log(format!(
                "AI Manager 启动器 v{} 就绪 · 托盘右键可启停，关面板不退出。",
                env!("CARGO_PKG_VERSION")
            ));
            match backend::resolve() {
                Ok(layout) => {
                    app.push_log(format!(
                        "后端落点：{}（{:?}布局）",
                        layout.exe.display(),
                        layout.kind
                    ));
                    app.tailer = logsink::JsonlTail::open(layout.app_jsonl());
                    let seed = app.tailer.seed(JSONL_SEED);
                    if seed.is_empty() {
                        app.push_log("业务日志：data/logs/app.jsonl 暂无内容，后端启动后自动跟随。");
                    } else {
                        for line in seed {
                            let trimmed = app.log.push(line.clone());
                            if trimmed {
                                win::set_text(widgets.log, &app.log.render());
                            } else {
                                win::append_line(widgets.log, &line);
                            }
                        }
                    }
                }
                Err(e) => app.push_log(e),
            }
        }
        app
    }

    unsafe fn tick(&mut self) {
        // 菜单事件 → 编排命令 / 窗口动作
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            match event.id.0.as_str() {
                "start" => {
                    let _ = self.cmd_tx.send(Cmd::Start);
                }
                "stop" => {
                    let _ = self.cmd_tx.send(Cmd::Stop);
                }
                "restart" => {
                    let _ = self.cmd_tx.send(Cmd::Restart);
                }
                "open" => {
                    if let Err(e) = backend::open_ui(self.port) {
                        self.push_log(stamp(format!("打开界面失败：{e}")));
                    }
                }
                "logs" => self.open_logs(),
                "autostart" => self.toggle_autostart(),
                "quit" => {
                    let _ = self.cmd_tx.send(Cmd::Shutdown);
                }
                _ => {}
            }
        }
        // 托盘左键 = 查看状态（右键菜单由 tray-icon 处理）
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                win::show(&self.widgets);
            }
        }
        // 编排线程的结论
        while let Ok(event) = self.ev_rx.try_recv() {
            match event {
                Event::Phase {
                    phase,
                    detail,
                    port,
                } => self.on_phase(phase, detail, port),
                Event::Console(line) => self.push_log(line),
                Event::QuitNow => {
                    PostQuitMessage(0);
                    return;
                }
            }
        }
        // 后台任务（检查更新）
        while let Ok(done) = self.task_rx.try_recv() {
            match done {
                TaskDone::Update(Ok(info)) => self.on_update(info),
                TaskDone::Update(Err(e)) => self.push_log(stamp(e)),
            }
        }
        // 业务调用链日志：1s 一轮增量，与后端输出合并在同一个窗格
        self.tail_tick += 1;
        if self.tail_tick.is_multiple_of(4) {
            for line in self.tailer.poll() {
                self.push_log(line);
            }
        }
        // 运行时长每 2s 刷新一次
        self.status_tick += 1;
        if self.status_tick.is_multiple_of(8) && matches!(self.phase, Phase::Running { .. }) {
            self.refresh_address();
        }
    }

    unsafe fn on_phase(&mut self, phase: Phase, detail: String, port: u16) {
        self.phase = phase;
        self.detail = detail;
        self.port = port;
        self.since_running = match phase {
            Phase::Running { owned: true } => Some(Instant::now()),
            _ => None,
        };
        self.tray.apply(phase, &self.detail);
        win::set_phase(&self.widgets, phase);
        self.refresh_address();
    }

    unsafe fn command(&mut self, id: i32) {
        match id {
            win::ID_START => {
                let _ = self.cmd_tx.send(Cmd::Start);
            }
            win::ID_RESTART => {
                let _ = self.cmd_tx.send(Cmd::Restart);
            }
            win::ID_STOP => {
                let _ = self.cmd_tx.send(Cmd::Stop);
            }
            win::ID_OPEN => {
                if let Err(e) = backend::open_ui(self.port) {
                    self.push_log(stamp(format!("打开界面失败：{e}")));
                }
            }
            win::ID_SAVE => self.save_config(),
            win::ID_AUTOSTART => {
                let next = !autostart::enabled();
                let start_project = autostart::starts_project();
                self.apply_autostart(next, start_project);
            }
            win::ID_AUTOSTART_START => {
                let checked = win::checked(self.widgets.autostart_start);
                // 子项勾上时父项必须一起开：只驻留却不自启的「同时启动」没有意义
                let on = checked || autostart::enabled();
                self.apply_autostart(on, checked);
            }
            win::ID_UPDATE => self.check_update(),
            _ => {}
        }
    }

    unsafe fn push_log(&mut self, line: impl Into<String>) {
        let line = line.into();
        let trimmed = self.log.push(line.clone());
        if trimmed {
            win::set_text(self.widgets.log, &self.log.render());
        } else {
            win::append_line(self.widgets.log, &line);
        }
    }

    /// 面板地址：运行中显示实际端口与运行时长，未运行显示待用端口。
    unsafe fn refresh_address(&self) {
        let mut text = format!("面板地址：http://127.0.0.1:{}/", self.port);
        if matches!(self.phase, Phase::Running { .. }) {
            if let Some(since) = self.since_running {
                text.push_str("  ·  已运行 ");
                text.push_str(&fmt_uptime(since.elapsed().as_secs()));
            }
        } else {
            text.push_str("  ·  未运行");
        }
        win::set_text(self.widgets.address, &text);
    }

    unsafe fn save_config(&mut self) {
        let raw = win::text_of(self.widgets.edit_port);
        let port = match raw.trim().parse::<u16>() {
            Ok(port) if port != 0 => port,
            _ => {
                self.push_log(stamp("端口必须是 1–65535 之间的数字，配置未保存"));
                return;
            }
        };
        let cfg = Config { port };
        match cfg.save() {
            Ok(()) => {
                let running = matches!(self.phase, Phase::Running { .. });
                self.push_log(stamp(if running {
                    format!("监听端口已保存为 {port}；当前实例仍在旧端口，重启项目后生效")
                } else {
                    format!("监听端口已保存为 {port}")
                }));
                if !running {
                    self.port = port;
                    self.refresh_address();
                }
            }
            Err(e) => self.push_log(stamp(e)),
        }
    }

    unsafe fn apply_autostart(&mut self, on: bool, start_project: bool) {
        match autostart::set(on, start_project) {
            Ok(()) => {
                win::set_checked(self.widgets.autostart, on);
                win::set_checked(self.widgets.autostart_start, on && start_project);
                win::enable(self.widgets.autostart_start, on);
                self.tray.autostart_item.set_checked(on);
                let detail = if !on {
                    "开机自启已关闭".to_string()
                } else if start_project {
                    "开机自启已开启：登录后静默启动项目（不弹面板）".to_string()
                } else {
                    "开机自启已开启：登录后只驻留托盘，不启动项目".to_string()
                };
                self.push_log(stamp(detail));
            }
            Err(e) => {
                // 回滚到注册表真实状态，避免界面与系统不一致
                let real = autostart::enabled();
                let real_start = autostart::starts_project();
                win::set_checked(self.widgets.autostart, real);
                win::set_checked(self.widgets.autostart_start, real && real_start);
                win::enable(self.widgets.autostart_start, real);
                self.tray.autostart_item.set_checked(real);
                self.push_log(stamp(format!("开机自启设置失败：{e}")));
            }
        }
    }

    fn check_update(&mut self) {
        if !matches!(self.phase, Phase::Running { .. }) {
            unsafe { self.push_log(stamp("检查更新需要后端在运行：请先启动项目")) };
            return;
        }
        unsafe { self.push_log(stamp("正在检查更新…")) };
        let tx = self.task_tx.clone();
        let port = self.port;
        let _ = std::thread::Builder::new()
            .name("aim-update".into())
            .spawn(move || {
                let _ = tx.send(TaskDone::Update(backend::check_update(port)));
            });
    }

    unsafe fn on_update(&mut self, info: backend::UpdateOutcome) {
        if !info.has_update {
            self.push_log(stamp(format!("已是最新版本（{}）", info.current)));
            return;
        }
        self.push_log(stamp(format!(
            "发现新版本 {}（当前 {}）：{}",
            info.latest, info.current, info.url
        )));
        let text = format!(
            "发现新版本 {}（当前 {}）。\n\n是否打开发布页查看？",
            info.latest, info.current
        );
        let answer = MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("检查更新"),
            MB_YESNO | MB_ICONINFORMATION,
        );
        if answer == IDYES {
            let _ = backend::open_target(&info.url);
        }
    }

    unsafe fn open_logs(&mut self) {
        match backend::resolve() {
            Ok(layout) => {
                let _ = std::fs::create_dir_all(layout.logs_dir());
                let dir = layout.logs_dir().display().to_string();
                if let Err(e) = backend::open_target(&dir) {
                    self.push_log(stamp(format!("打开日志目录失败：{e}")));
                }
            }
            Err(e) => self.push_log(stamp(e)),
        }
    }

    unsafe fn toggle_autostart(&mut self) {
        let next = !autostart::enabled();
        let start_project = autostart::starts_project();
        self.apply_autostart(next, start_project);
    }

    /// 注销/关机：按既定策略停掉自己拉起的服务（尽力而为，时间有限）。
    fn session_end(&mut self) {
        let _ = self.cmd_tx.send(Cmd::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match self.ev_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Event::QuitNow) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }
}

/// 本地时间 HH:MM:SS（GetLocalTime，不引 chrono）。
fn now_hms() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
}

fn stamp(text: impl Into<String>) -> String {
    format!("{} {}", now_hms(), text.into())
}

fn fmt_uptime(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} 秒")
    } else {
        format!("{} 分 {} 秒", secs / 60, secs % 60)
    }
}
