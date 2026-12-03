//! 开机自启：HKCU Run 键的读写，菜单勾选即写、取消即删。
//! 只写本启动器自己的值名，不碰安装包/旧桌面版留下的其他 Run 项。
//!
//! 值里带不带 `--tray` 区分两种自启：带参数只驻留托盘（不拉起后端），
//! 不带参数等同双击（启动项目）。用户可能在别处改过，读取一律以注册表为准。

use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "AIManagerLauncher";
/// 静默驻留参数：启动器看到它就只进托盘，不拉起后端
pub const TRAY_ONLY_FLAG: &str = "--tray";
/// 静默启动参数：不弹面板但拉起后端（开机自启 + 同时启动项目）
pub const AUTOSTART_FLAG: &str = "--autostart";

fn open_key(write: bool) -> Result<HKEY, String> {
    let mut key = HKEY::default();
    let flags = if write {
        KEY_QUERY_VALUE | KEY_SET_VALUE
    } else {
        KEY_QUERY_VALUE
    };
    let subkey = HSTRING::from(RUN_KEY);
    let err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), flags, &mut key) };
    if err != ERROR_SUCCESS {
        return Err(format!("打开注册表 Run 键失败（{err:?}）"));
    }
    Ok(key)
}

/// 当前是否已设置开机自启。
pub fn enabled() -> bool {
    let Ok(key) = open_key(false) else {
        return false;
    };
    let value = HSTRING::from(VALUE_NAME);
    let err = unsafe { RegQueryValueExW(key, &value, None, None, None, None) };
    let _ = unsafe { RegCloseKey(key) };
    err == ERROR_SUCCESS
}

/// 自启项是否带「同时启动项目」：读不到值就当静默驻留（保守，不会意外拉起服务）。
pub fn starts_project() -> bool {
    read_value()
        .map(|text| text.contains(AUTOSTART_FLAG))
        .unwrap_or(false)
}

fn read_value() -> Option<String> {
    let key = open_key(false).ok()?;
    let value = HSTRING::from(VALUE_NAME);
    let mut size = 0u32;
    let err = unsafe { RegQueryValueExW(key, &value, None, None, None, Some(&mut size)) };
    if err != ERROR_SUCCESS || size == 0 {
        let _ = unsafe { RegCloseKey(key) };
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let err = unsafe {
        RegQueryValueExW(
            key,
            &value,
            None,
            None,
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    if err != ERROR_SUCCESS {
        return None;
    }
    let wide: Vec<u16> = buf[..size as usize]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|ch| *ch != 0)
        .collect();
    Some(String::from_utf16_lossy(&wide))
}

/// 自启命令行：默认带 `--tray`（静默驻留），勾了「同时启动项目」则带 `--autostart`。
fn command_line(start_project: bool) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("定位启动器失败：{e}"))?;
    let quoted = format!("\"{}\"", exe.display());
    Ok(if start_project {
        format!("{quoted} {AUTOSTART_FLAG}")
    } else {
        format!("{quoted} {TRAY_ONLY_FLAG}")
    })
}

/// 写/删自启项。路径含空格也安全（值整体带引号）。
pub fn set(on: bool, start_project: bool) -> Result<(), String> {
    let key = open_key(true)?;
    let value = HSTRING::from(VALUE_NAME);
    let result = (|| {
        if on {
            let text = command_line(start_project)?;
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: bytes 指向 wide 的内存，调用期间 wide 未被移动
            let bytes =
                unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
            let err = unsafe { RegSetValueExW(key, &value, None, REG_SZ, Some(bytes)) };
            if err != ERROR_SUCCESS {
                return Err(format!("写入自启项失败（{err:?}）"));
            }
            Ok(())
        } else {
            let err = unsafe { RegDeleteValueW(key, &value) };
            if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
                return Err(format!("删除自启项失败（{err:?}）"));
            }
            Ok(())
        }
    })();
    let _ = unsafe { RegCloseKey(key) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_and_clear_roundtrip() {
        // 直接操作真实 HKCU：这是用户级配置键，读写不破坏其他值。
        // 一个测试里覆盖两种参数，避免并行测试互相覆盖同一个值。
        let before = enabled();
        let before_starts = starts_project();

        set(true, false).expect("写自启项应成功");
        assert!(enabled(), "写入后应读到");
        assert!(!starts_project(), "带 --tray 时不应自动启动项目");

        set(true, true).expect("写自启项应成功");
        assert!(starts_project(), "不带参数时应自动启动项目");

        set(false, false).expect("删自启项应成功");
        assert!(!enabled(), "删除后应读不到");

        // 恢复测试前的状态，不改变用户的既有选择
        if before {
            set(true, before_starts).unwrap();
        }
        // 重复删除不报错（幂等）
        set(false, false).unwrap();
        if before {
            set(true, before_starts).unwrap();
        }
    }

    #[test]
    fn command_line_carries_tray_flag_only_when_silent() {
        let silent = command_line(false).unwrap();
        assert!(silent.ends_with(TRAY_ONLY_FLAG), "{silent}");
        assert!(silent.starts_with('"'), "{silent}");
        let launch = command_line(true).unwrap();
        assert!(!launch.contains(TRAY_ONLY_FLAG), "{launch}");
    }
}
