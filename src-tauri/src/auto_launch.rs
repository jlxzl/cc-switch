use crate::error::AppError;
use auto_launch::{AutoLaunch, AutoLaunchBuilder};

const APP_NAME: &str = "CC Switch";

#[cfg(target_os = "windows")]
const WINDOWS_RUN_REGKEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";

/// 获取 macOS 上的 .app bundle 路径
/// 将 `/path/to/CC Switch.app/Contents/MacOS/CC Switch` 转换为 `/path/to/CC Switch.app`
#[cfg(target_os = "macos")]
fn get_macos_app_bundle_path(exe_path: &std::path::Path) -> Option<std::path::PathBuf> {
    let path_str = exe_path.to_string_lossy();
    // 查找 .app/Contents/MacOS/ 模式
    if let Some(app_pos) = path_str.find(".app/Contents/MacOS/") {
        let app_bundle_end = app_pos + 4; // ".app" 的结束位置
        Some(std::path::PathBuf::from(&path_str[..app_bundle_end]))
    } else {
        None
    }
}

/// 初始化 AutoLaunch 实例
fn get_auto_launch() -> Result<AutoLaunch, AppError> {
    let exe_path =
        std::env::current_exe().map_err(|e| AppError::Message(format!("无法获取应用路径: {e}")))?;

    // macOS 需要使用 .app bundle 路径，否则 AppleScript login item 会打开终端
    #[cfg(target_os = "macos")]
    let app_path = get_macos_app_bundle_path(&exe_path).unwrap_or(exe_path);

    #[cfg(not(target_os = "macos"))]
    let app_path = exe_path;

    // 使用 AutoLaunchBuilder 消除平台差异
    // macOS: 使用 AppleScript 方式（默认），需要 .app bundle 路径
    // Windows/Linux: 使用注册表/XDG autostart
    let auto_launch = AutoLaunchBuilder::new()
        .set_app_name(APP_NAME)
        .set_app_path(&app_path.to_string_lossy())
        .build()
        .map_err(|e| AppError::Message(format!("创建 AutoLaunch 失败: {e}")))?;

    Ok(auto_launch)
}

/// 启用开机自启
pub fn enable_auto_launch() -> Result<(), AppError> {
    let auto_launch = get_auto_launch()?;
    auto_launch
        .enable()
        .map_err(|e| AppError::Message(format!("启用开机自启失败: {e}")))?;
    log::info!("已启用开机自启");
    Ok(())
}

/// 禁用开机自启
pub fn disable_auto_launch() -> Result<(), AppError> {
    let auto_launch = get_auto_launch()?;
    auto_launch
        .disable()
        .map_err(|e| AppError::Message(format!("禁用开机自启失败: {e}")))?;
    log::info!("已禁用开机自启");
    Ok(())
}

/// 启动时自愈同步开机自启指向（仅 Windows 正式安装版）。
///
/// 适用场景：安装路径因迁移或更新发生变化，或卸载重装保留了 `settings.json`
/// 但清空了 `HKCU\...\Run` 项，导致开机仍启动旧路径二进制或自启失效。
///
/// 跳过条件：
/// - debug 构建与 `CC_SWITCH_TEST_HOME` 隔离实例，避免把正式版自启指向开发/测试二进制；
/// - 便携版（存在 `portable.ini`），避免临时运行便携版覆盖安装版的开机自启；
/// - 设置中未开启 `launch_on_startup`。
///
/// 非 Windows 平台不在此处自动改写：macOS 的 AppleScript login item 可能触发权限提示，
/// Linux AppImage 的 `current_exe()` 位于临时挂载点 `/tmp/.mount_*`。
pub fn sync_auto_launch_on_startup() {
    if cfg!(debug_assertions) {
        return;
    }
    if std::env::var_os("CC_SWITCH_TEST_HOME").is_some() {
        return;
    }
    if crate::app_update::is_portable() {
        return;
    }
    if !crate::settings::get_settings().launch_on_startup {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let current_exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(e) => {
                log::warn!("启动时同步开机自启路径失败，无法获取当前可执行文件路径: {e}");
                return;
            }
        };

        let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        match sync_windows_run_entry_in_key(
            &hkcu,
            WINDOWS_RUN_REGKEY,
            APP_NAME,
            &current_exe,
            || crate::settings::get_settings().launch_on_startup,
        ) {
            Ok(Some((Some(old_value), new_value))) => {
                log::info!("开机自启路径已同步更新: {old_value} -> {new_value}");
            }
            Ok(Some((None, new_value))) => {
                log::info!("开机自启注册表项缺失，已补写当前路径: {new_value}");
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("启动时同步开机自启路径失败: {e}");
            }
        }
    }
}

/// 解析 Windows `Run` 注册表命令字符串，分离出可执行文件路径与附加参数。
///
/// 兼容带双引号的标准命令行以及 `auto-launch` crate 写入的无引号含空格路径
/// （如 `D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe `）。
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
struct ParsedWindowsRunCommand {
    exe: String,
    args: String,
    malformed_quotes: bool,
}

#[cfg(any(target_os = "windows", test))]
fn parse_unquoted_windows_run_command(trimmed: &str) -> (String, String) {
    let lower = trimmed.to_ascii_lowercase();

    // 查找所有位于结尾或空白前的 `.exe` 边界
    let mut boundaries = Vec::new();
    let mut search_start = 0;
    while let Some(rel_idx) = lower[search_start..].find(".exe") {
        let exe_end = search_start + rel_idx + 4;
        let next_char = trimmed[exe_end..].chars().next();
        if next_char.is_none() || next_char.is_some_and(|c| c.is_ascii_whitespace()) {
            boundaries.push(exe_end);
        }
        search_start = exe_end;
    }

    for (idx, &exe_end) in boundaries.iter().enumerate() {
        let rest = trimmed[exe_end..].trim();
        // 若后续还有另一个 `.exe` 边界，且二者之间的片段包含路径分隔符且不含 `-`/`/` 选项标志，
        // 说明当前 `.exe` 属于父目录名（如 `App.exe My Folder\cc-switch.exe`），继续向后匹配。
        if let Some(&next_exe_end) = boundaries.get(idx + 1) {
            let between = trimmed[exe_end..next_exe_end].trim();
            let has_path_sep = between.contains('\\') || between.contains('/');
            let starts_or_contains_flag = between
                .split_whitespace()
                .any(|tok| tok.starts_with('-') || tok.starts_with('/'));
            if has_path_sep && !starts_or_contains_flag {
                continue;
            }
        }
        return (trimmed[..exe_end].trim().to_string(), rest.to_string());
    }

    (trimmed.to_string(), String::new())
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_run_command(raw: &str) -> ParsedWindowsRunCommand {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedWindowsRunCommand {
            exe: String::new(),
            args: String::new(),
            malformed_quotes: false,
        };
    }

    if let Some(after_open) = trimmed.strip_prefix('"') {
        if let Some(close_idx) = after_open.find('"') {
            return ParsedWindowsRunCommand {
                exe: after_open[..close_idx].trim().to_string(),
                args: after_open[close_idx + 1..].trim().to_string(),
                malformed_quotes: false,
            };
        }
        // 缺失闭合双引号：按无引号规则保留参数，并标记畸形以强制重写修复
        let (exe, args) = parse_unquoted_windows_run_command(after_open.trim());
        return ParsedWindowsRunCommand {
            exe,
            args,
            malformed_quotes: true,
        };
    }

    let (exe, args) = parse_unquoted_windows_run_command(trimmed);
    ParsedWindowsRunCommand {
        exe,
        args,
        malformed_quotes: false,
    }
}

#[cfg(any(target_os = "windows", test))]
fn is_absolute_windows_path(raw: &str) -> bool {
    let s = raw.trim().trim_matches('"').replace('/', "\\");
    if s.starts_with(r"\\") {
        // UNC 路径（\\server\share...）或扩展路径（\\?\C:\...、\\?\UNC\...）
        return s.len() > 2;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

#[cfg(any(target_os = "windows", test))]
fn normalize_windows_path_for_compare(raw: &str) -> String {
    let mut s = raw.trim().trim_matches('"').replace('/', "\\").to_lowercase();
    if let Some(unc) = s.strip_prefix(r"\\?\unc\") {
        s = format!(r"\\{unc}");
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

#[cfg(any(target_os = "windows", test))]
fn windows_paths_equivalent(recorded: &str, current_exe: &std::path::Path) -> bool {
    // 相对路径或半相对路径（如 `cc-switch.exe`、`.\cc-switch.exe`、`\dir\cc-switch.exe`、
    // `C:cc-switch.exe`）一律视为不等价，避免在当前工作目录恰为安装目录时被 canonicalize 误放过。
    if !is_absolute_windows_path(recorded) {
        return false;
    }

    let current_simplified = dunce::simplified(current_exe);
    let current_norm = normalize_windows_path_for_compare(&current_simplified.to_string_lossy());
    let recorded_norm = normalize_windows_path_for_compare(recorded);
    if recorded_norm == current_norm {
        return true;
    }

    #[cfg(target_os = "windows")]
    {
        if let (Ok(rec_canon), Ok(cur_canon)) = (
            std::fs::canonicalize(recorded),
            std::fs::canonicalize(current_exe),
        ) {
            let rec_s = dunce::simplified(&rec_canon).to_string_lossy().into_owned();
            let cur_s = dunce::simplified(&cur_canon).to_string_lossy().into_owned();
            return normalize_windows_path_for_compare(&rec_s)
                == normalize_windows_path_for_compare(&cur_s);
        }
    }

    false
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_run_command(current_exe: &std::path::Path, extra_args: &str) -> String {
    let simplified = dunce::simplified(current_exe).to_string_lossy();
    let args = extra_args.trim();
    if args.is_empty() {
        format!("\"{simplified}\"")
    } else {
        format!("\"{simplified}\" {args}")
    }
}

/// 决定是否需要重写 Windows `Run` 注册表项。
///
/// 返回 `Some(new_value)` 表示需要更新，`None` 表示已指向当前可执行文件无需写入。
#[cfg(any(target_os = "windows", test))]
fn plan_windows_run_sync(
    existing: Option<&str>,
    current_exe: &std::path::Path,
) -> Option<String> {
    match existing {
        None => Some(format_windows_run_command(current_exe, "")),
        Some(raw) => {
            let parsed = parse_windows_run_command(raw);
            if !parsed.malformed_quotes
                && !parsed.exe.is_empty()
                && windows_paths_equivalent(&parsed.exe, current_exe)
            {
                None
            } else {
                Some(format_windows_run_command(current_exe, &parsed.args))
            }
        }
    }
}

/// 在指定注册表子键中同步开机自启路径。
///
/// 仅修改 `Run` 值本身，不触碰 `StartupApproved\Run`，从而保留用户在任务管理器中
/// 手动设置的禁用状态。
#[cfg(target_os = "windows")]
fn sync_windows_run_entry_in_key(
    root: &winreg::RegKey,
    subkey: &str,
    value_name: &str,
    current_exe: &std::path::Path,
    should_write: impl FnOnce() -> bool,
) -> Result<Option<(Option<String>, String)>, AppError> {
    use std::io::ErrorKind;
    use winreg::enums::KEY_READ;

    let existing = match root.open_subkey_with_flags(subkey, KEY_READ) {
        Ok(key) => match key.get_value::<String, _>(value_name) {
            Ok(val) => Some(val),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(AppError::Message(format!("读取开机自启注册表值失败: {e}"))),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(AppError::Message(format!("打开开机自启注册表键失败: {e}"))),
    };

    let Some(updated) = plan_windows_run_sync(existing.as_deref(), current_exe) else {
        return Ok(None);
    };

    // 写入前二次核对开关状态：避免异步线程在 canonicalize 阻塞期间用户关闭自启后被写回
    if !should_write() {
        return Ok(None);
    }

    let (write_key, _) = root
        .create_subkey(subkey)
        .map_err(|e| AppError::Message(format!("打开开机自启注册表键写入权限失败: {e}")))?;
    write_key
        .set_value(value_name, &updated)
        .map_err(|e| AppError::Message(format!("写入开机自启注册表值失败: {e}")))?;

    Ok(Some((existing, updated)))
}

#[cfg(test)]
mod tests {
    #[allow(unused_imports)]
    use super::*;

    #[test]
    fn parse_windows_run_command_handles_unquoted_path_with_spaces_and_trailing_space() {
        let parsed =
            parse_windows_run_command(r"D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe ");
        assert_eq!(
            parsed,
            ParsedWindowsRunCommand {
                exe: r"D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe".to_string(),
                args: String::new(),
                malformed_quotes: false,
            }
        );
    }

    #[test]
    fn parse_windows_run_command_handles_quoted_path_and_args() {
        let parsed = parse_windows_run_command(
            r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe" --minimized"#,
        );
        assert_eq!(
            parsed,
            ParsedWindowsRunCommand {
                exe: r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe".to_string(),
                args: "--minimized".to_string(),
                malformed_quotes: false,
            }
        );
    }

    #[test]
    fn parse_windows_run_command_handles_unquoted_path_with_args() {
        let parsed = parse_windows_run_command(
            r"D:\Program Files\CC Switch\cc-switch.exe --silent --profile work",
        );
        assert_eq!(
            parsed,
            ParsedWindowsRunCommand {
                exe: r"D:\Program Files\CC Switch\cc-switch.exe".to_string(),
                args: "--silent --profile work".to_string(),
                malformed_quotes: false,
            }
        );
    }

    #[test]
    fn parse_windows_run_command_handles_dir_containing_exe_and_non_ascii() {
        // 无参数：目录名含 `.exe `（含多段空格）不应误切
        let no_args =
            parse_windows_run_command(r"C:\Users\Alice\App.exe My Folder\cc-switch.exe ");
        assert_eq!(
            no_args.exe,
            r"C:\Users\Alice\App.exe My Folder\cc-switch.exe"
        );
        assert_eq!(no_args.args, "");

        // 带参数（且参数含 `.exe` 路径）：目录名含 `.exe ` 仍应识别真实 exe 与参数
        let with_args = parse_windows_run_command(
            r"D:\工具\App.exe My Folder\cc-switch.exe --minimized --helper C:\tools\other.exe",
        );
        assert_eq!(
            with_args.exe,
            r"D:\工具\App.exe My Folder\cc-switch.exe"
        );
        assert_eq!(with_args.args, "--minimized --helper C:\\tools\\other.exe");
    }

    #[test]
    fn plan_windows_run_sync_skips_when_already_pointing_to_current_exe() {
        let current = std::path::Path::new(r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe");

        // auto-launch crate 写入的无引号尾随空格格式且大小写不同，不应重复写入
        assert_eq!(
            plan_windows_run_sync(
                Some(r"c:\users\alice\appdata\local\cc switch\cc-switch.exe "),
                current
            ),
            None
        );

        // 带引号格式同样视为一致
        assert_eq!(
            plan_windows_run_sync(
                Some(r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#),
                current
            ),
            None
        );

        // 小写/混写 \\?\unc\ 与普通 UNC 路径应判定等价
        let unc_current = std::path::Path::new(r"\\server\share\CC Switch\cc-switch.exe");
        assert_eq!(
            plan_windows_run_sync(
                Some(r"\\?\unc\Server\Share\CC Switch\cc-switch.exe "),
                unc_current
            ),
            None
        );
    }

    #[test]
    fn plan_windows_run_sync_updates_stale_path_and_preserves_args() {
        let current = std::path::Path::new(r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe");

        assert_eq!(
            plan_windows_run_sync(
                Some(r"D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe "),
                current
            ),
            Some(r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#.to_string())
        );

        assert_eq!(
            plan_windows_run_sync(
                Some(r#""D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe" --minimized"#),
                current
            ),
            Some(
                r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe" --minimized"#.to_string()
            )
        );
    }

    #[test]
    fn plan_windows_run_sync_repairs_malformed_quotes_empty_and_relative_paths() {
        let current = std::path::Path::new(r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe");
        let expected_quoted = r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#.to_string();

        // 空值 / 空引号应补写
        for empty in ["", "   ", r#""""#] {
            assert_eq!(
                plan_windows_run_sync(Some(empty), current),
                Some(expected_quoted.clone())
            );
        }

        // 无闭合双引号：即使路径相同也修复引号；异路径且带参数时保留参数
        assert_eq!(
            plan_windows_run_sync(
                Some(r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe"#),
                current
            ),
            Some(expected_quoted.clone())
        );
        assert_eq!(
            plan_windows_run_sync(Some(r#""D:\old\cc-switch.exe --minimized"#), current),
            Some(
                r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe" --minimized"#.to_string()
            )
        );

        // 相对 / 半相对路径一律判不等并自愈为绝对路径
        for relative in [
            "cc-switch.exe",
            r".\cc-switch.exe",
            r"\AppData\Local\CC Switch\cc-switch.exe",
            "C:cc-switch.exe",
        ] {
            assert_eq!(
                plan_windows_run_sync(Some(relative), current),
                Some(expected_quoted.clone()),
                "relative path should be repaired: {relative}"
            );
        }
    }

    #[test]
    fn plan_windows_run_sync_fills_missing_entry() {
        let current = std::path::Path::new(r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe");
        assert_eq!(
            plan_windows_run_sync(None, current),
            Some(r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#.to_string())
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn sync_windows_run_entry_in_isolated_registry_subkey() {
        use std::time::{SystemTime, UNIX_EPOCH};
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
        use winreg::RegKey;

        const TEST_PARENT_KEY: &str = r"SOFTWARE\CC Switch Test";

        struct RegKeyGuard {
            subkey: String,
        }
        impl Drop for RegKeyGuard {
            fn drop(&mut self) {
                let hkcu = RegKey::predef(HKEY_CURRENT_USER);
                let _ = hkcu.delete_subkey_all(&self.subkey);
                // 仅当父键为空时非递归删除，避免在 HKCU\SOFTWARE 下残留空目录
                let _ = hkcu.delete_subkey(TEST_PARENT_KEY);
            }
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let test_subkey = format!(
            r"{TEST_PARENT_KEY}\AutoLaunchSync_{}_{}",
            std::process::id(),
            nanos
        );
        let _guard = RegKeyGuard {
            subkey: test_subkey.clone(),
        };

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let current = std::path::Path::new(r"C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe");

        // 1. 缺失时补写（若写入前开关已被关闭则放弃写入，防 TOCTOU）
        let aborted = sync_windows_run_entry_in_key(&hkcu, &test_subkey, APP_NAME, current, || false)
            .expect("aborted write should succeed with None");
        assert_eq!(aborted, None);
        assert!(hkcu.open_subkey_with_flags(&test_subkey, KEY_READ).is_err());

        let first = sync_windows_run_entry_in_key(&hkcu, &test_subkey, APP_NAME, current, || true)
            .expect("missing entry should be created");
        assert_eq!(
            first,
            Some((
                None,
                r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#.to_string()
            ))
        );

        // 2. 已一致时不再写入
        let second = sync_windows_run_entry_in_key(&hkcu, &test_subkey, APP_NAME, current, || true)
            .expect("matching entry should succeed");
        assert_eq!(second, None);

        // 3. 写入旧 D 盘路径（模拟 auto-launch crate 尾随空格格式），应自愈为 C 盘路径
        let (write_key, _) = hkcu.create_subkey(&test_subkey).unwrap();
        write_key
            .set_value(
                APP_NAME,
                &r"D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe ",
            )
            .unwrap();

        let third = sync_windows_run_entry_in_key(&hkcu, &test_subkey, APP_NAME, current, || true)
            .expect("stale entry should be updated");
        assert_eq!(
            third,
            Some((
                Some(r"D:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe ".to_string()),
                r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#.to_string()
            ))
        );

        let read_key = hkcu.open_subkey_with_flags(&test_subkey, KEY_READ).unwrap();
        let stored: String = read_key.get_value(APP_NAME).unwrap();
        assert_eq!(
            stored,
            r#""C:\Users\Alice\AppData\Local\CC Switch\cc-switch.exe""#
        );

        // 4. 损坏值类型（REG_DWORD）应返回 Err 而非 panic
        write_key.set_value(APP_NAME, &1u32).unwrap();
        let fourth = sync_windows_run_entry_in_key(&hkcu, &test_subkey, APP_NAME, current, || true);
        assert!(fourth.is_err(), "REG_DWORD value should return Err");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_valid() {
        let exe_path = std::path::Path::new("/Applications/CC Switch.app/Contents/MacOS/CC Switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(
            result,
            Some(std::path::PathBuf::from("/Applications/CC Switch.app"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_with_spaces() {
        let exe_path =
            std::path::Path::new("/Users/test/My Apps/CC Switch.app/Contents/MacOS/CC Switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(
            result,
            Some(std::path::PathBuf::from(
                "/Users/test/My Apps/CC Switch.app"
            ))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_not_in_bundle() {
        let exe_path = std::path::Path::new("/usr/local/bin/cc-switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(result, None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_macos_app_bundle_path_dev_build() {
        // 开发环境下的路径通常不在 .app bundle 内
        let exe_path = std::path::Path::new("/Users/dev/project/target/debug/cc-switch");
        let result = get_macos_app_bundle_path(exe_path);
        assert_eq!(result, None);
    }
}
