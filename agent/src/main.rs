//! zaigan — 把 niri 当前聚焦窗口（过滤隐私后）推到 Cloudflare Worker。
//!
//!   zaigan run                      常驻（systemd 用）
//!   zaigan preview                  打印现在会发出去的内容，不发送
//!   zaigan note <留言> [--for 2h]   给朋友留一句话
//!   zaigan note --hidden [--for 2h]  服务器端隐身
//!   zaigan clear                    清掉手动状态
//!   zaigan hide / show              本地隐身：不再上传任何窗口信息
//!   zaigan status                   看看朋友那边看到的样子

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex_lite::Regex;

mod guard;
mod mask;
use serde::Deserialize;
use serde_json::{Value, json};

fn debug() -> bool {
    std::env::var_os("ZAIGAN_DEBUG").is_some_and(|v| v != "0")
}

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/* ---------------- 配置 ---------------- */

#[derive(Deserialize, Default)]
struct RawConfig {
    server: Option<String>,
    token: Option<String>,
    idle_seconds: Option<u32>,
    heartbeat_seconds: Option<u64>,
    debounce_ms: Option<u64>,
    music: Option<bool>,
    gamepad: Option<bool>,
    #[serde(default)]
    redact: Vec<String>,
    /// 自定义关键词（原样匹配、不分大小写），换成 ***
    #[serde(default)]
    mask: Vec<String>,
    /// 自定义正则，换成 ***
    #[serde(default)]
    mask_regex: Vec<String>,
    /// 按类型开关内置的学校 / 地名脱敏
    #[serde(default)]
    mask_kinds: HashMap<String, bool>,
    /// 永远原样放行的值
    #[serde(default)]
    mask_allow: Vec<String>,
    /// 本地模型脱敏：auto（找得到模型和 onnxruntime 就用）/ off
    guard: Option<String>,
    /// AstrLink Guard 模型目录，默认用 magpie 缓存里的
    guard_model: Option<PathBuf>,
    /// libonnxruntime.so 的路径，默认在系统常见位置找
    onnxruntime: Option<PathBuf>,
    /// 模型分数低于这个就不算（默认 0.8，模型发布者推荐值）
    guard_min_score: Option<f32>,
    #[serde(default)]
    names: HashMap<String, String>,
    #[serde(default)]
    rule: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    app_id: Option<String>,
    title: Option<String>,
    kind: String,
    app: Option<String>,
    show: Option<String>,
    strip: Option<String>,
}

struct Rule {
    app_id: Option<Regex>,
    title: Option<Regex>,
    kind: String,
    app: Option<String>,
    show: String,
    strip: Option<Regex>,
}

struct Config {
    server: String,
    token: String,
    idle_ms: u32,
    heartbeat: Duration,
    debounce: Duration,
    music: bool,
    gamepad: bool,
    redact: Vec<Regex>,
    masker: mask::Masker,
    guard_mode: String,
    guard_model: Option<PathBuf>,
    onnxruntime: Option<PathBuf>,
    guard_min_score: f32,
    rules: Vec<Rule>,
    names: HashMap<String, String>,
    browser_suffix: Regex,
    unread_prefix: Regex,
}

const MAX_DETAIL: usize = 60;

/// 脱敏：学校、地名、自定义关键词（见 mask.rs）。
/// model：是否也让本地模型找人名、地址、电话等（视频和音乐标题不用，见 classify）。
fn mask_text(cfg: &Config, s: &str, model: bool) -> String {
    let s = match guard::get() {
        Some(g) if model && !s.is_empty() => g.mask(s),
        _ => s.to_string(),
    };
    cfg.masker.mask(&s)
}

fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join("zaigan")
}

fn pause_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"))
        .join("zaigan/hidden")
}

fn re(s: &str) -> Res<Regex> {
    Regex::new(s).map_err(|e| format!("正则写错了 `{s}`: {e}").into())
}

fn compile(r: RawRule) -> Res<Rule> {
    Ok(Rule {
        app_id: r.app_id.as_deref().map(re).transpose()?,
        title: r.title.as_deref().map(re).transpose()?,
        kind: r.kind,
        app: r.app,
        show: r.show.unwrap_or_else(|| "title".into()),
        strip: r.strip.as_deref().map(re).transpose()?,
    })
}

fn load_config() -> Res<Config> {
    let path = config_dir().join("config.toml");
    let raw: RawConfig = match std::fs::read_to_string(&path) {
        Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(_) => RawConfig::default(),
    };
    let defaults: RawConfig = toml::from_str(include_str!("default_rules.toml"))?;
    let mut rules = Vec::new();
    for r in raw.rule.into_iter().chain(defaults.rule) {
        rules.push(compile(r)?);
    }
    let mut names = desktop_names();
    names.extend(raw.names.into_iter().map(|(k, v)| (k.to_lowercase(), v)));
    Ok(Config {
        server: raw.server.unwrap_or_default().trim_end_matches('/').to_string(),
        token: raw.token.unwrap_or_default(),
        idle_ms: raw.idle_seconds.unwrap_or(300) * 1000,
        heartbeat: Duration::from_secs(raw.heartbeat_seconds.unwrap_or(60)),
        debounce: Duration::from_millis(raw.debounce_ms.unwrap_or(3000)),
        music: raw.music.unwrap_or(true),
        gamepad: raw.gamepad.unwrap_or(true),
        redact: raw.redact.iter().map(|s| re(s)).collect::<Res<_>>()?,
        guard_mode: raw.guard.unwrap_or_else(|| "auto".into()),
        guard_model: raw.guard_model,
        onnxruntime: raw.onnxruntime,
        guard_min_score: raw.guard_min_score.unwrap_or(guard::DEFAULT_MIN_SCORE),
        masker: mask::Masker::new(
            &raw.mask,
            raw.mask_regex.iter().map(|s| re(s)).collect::<Res<_>>()?,
            &raw.mask_kinds,
            &raw.mask_allow,
        )?,
        rules,
        names,
        unread_prefix: re(r"^\(\d+\+?\)\s*")?,
        browser_suffix: re(
            r"\s+[—–-]\s+(Zen Browser|Mozilla Firefox|Firefox|LibreWolf|Floorp|Google Chrome|Chromium|Brave|Microsoft Edge|Vivaldi)$",
        )?,
    })
}

/* ---------------- 分类 ---------------- */

#[derive(Clone, PartialEq, Debug)]
struct Win {
    app_id: String,
    title: String,
}

#[derive(Clone, PartialEq, Debug)]
struct Music {
    title: String,
    artist: String,
}

/// 扫 .desktop 文件，把 app_id / StartupWMClass / steam_app_<id> 映射到（中文）应用名。
fn desktop_names() -> HashMap<String, String> {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut dirs = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(sys.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    dirs.push(home.join(".local/share/flatpak/exports/share"));

    let mut map = HashMap::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d.join("applications")) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let (mut name, mut zh, mut zh_cn, mut wm, mut steam) = (None, None, None, None, None);
            let mut in_entry = false;
            for line in text.lines() {
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                let Some((k, v)) = line.split_once('=') else { continue };
                let v = v.trim().to_string();
                match k.trim() {
                    "Name" => name = Some(v),
                    "Name[zh_CN]" => zh_cn = Some(v),
                    "Name[zh]" => zh = Some(v),
                    "StartupWMClass" => wm = Some(v),
                    "Exec" => {
                        steam = v.split("steam://rungameid/").nth(1).map(|r| r.chars().take_while(char::is_ascii_digit).collect::<String>())
                    }
                    _ => {}
                }
            }
            let Some(label) = zh_cn.or(zh).or(name).filter(|s| !s.is_empty()) else { continue };
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            let mut keys = vec![stem];
            keys.extend(wm.map(|w| w.to_lowercase()));
            keys.extend(steam.filter(|s| !s.is_empty()).map(|s| format!("steam_app_{s}")));
            for k in keys {
                map.entry(k).or_insert_with(|| label.clone()); // 前面的目录（用户自己的）优先
            }
        }
    }
    map
}

fn pretty_app(cfg: &Config, app_id: &str) -> String {
    if let Some(n) = cfg.names.get(&app_id.to_lowercase()) {
        return n.clone();
    }
    // Wine 程序：类名是 xxx.exe，直接去掉后缀
    let lower = app_id.to_lowercase();
    if lower.ends_with(".exe") && app_id.len() > 4 {
        return app_id[..app_id.len() - 4].to_string();
    }
    let last = app_id.rsplit('.').next().unwrap_or(app_id);
    let last = last.trim_start_matches("steam_app_");
    let mut c = last.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => "某个应用".into(),
    }
}

fn classify(cfg: &Config, win: Option<&Win>, idle: bool, hidden: bool, music: Option<&Music>) -> Value {
    if hidden {
        return json!({ "kind": "hidden", "app": "", "detail": "" });
    }
    if idle {
        return json!({ "kind": "idle", "app": "", "detail": "" });
    }
    let (kind, app, mut detail) = match win {
        // 什么窗口都没开：多半在发呆，或者人不在电脑边
        None => ("blank".to_string(), String::new(), String::new()),
        Some(w) => {
            let title = cfg.browser_suffix.replace(w.title.trim(), "");
            // 去掉标题前面的未读数，比如「(5) 主页 / X」
            let title = cfg.unread_prefix.replace(&title, "").to_string();
            let rule = cfg.rules.iter().find(|r| {
                r.app_id.as_ref().is_none_or(|x| x.is_match(&w.app_id))
                    && r.title.as_ref().is_none_or(|x| x.is_match(&title))
            });
            let (kind, app, show, title) = match rule {
                Some(r) => {
                    // app 里可以用 $1 之类引用 title 正则的捕获组，比如从「xxx - Grok」取出 Grok
                    let app = match &r.app {
                        Some(a) if a.contains('$') => {
                            let mut out = String::new();
                            if let Some(c) = r.title.as_ref().and_then(|re| re.captures(&title)) {
                                c.expand(a, &mut out);
                            }
                            if out.trim().is_empty() { pretty_app(cfg, &w.app_id) } else { out.trim().to_string() }
                        }
                        Some(a) => a.clone(),
                        None => pretty_app(cfg, &w.app_id),
                    };
                    let t = match &r.strip {
                        Some(s) => s.replace_all(&title, "").trim().to_string(),
                        None => title,
                    };
                    (r.kind.clone(), app, r.show.as_str(), t)
                }
                None => ("other".into(), pretty_app(cfg, &w.app_id), "title", title),
            };
            let redacted = cfg.redact.iter().any(|r| r.is_match(&title));
            match show {
                "none" => (kind, "某个应用".into(), String::new()),
                "app" => (kind, app, String::new()),
                _ if redacted => (kind, app, String::new()),
                _ => (kind, app, title),
            }
        }
    };
    if detail.to_lowercase() == app.to_lowercase() {
        detail.clear();
    }
    // 视频、音乐的标题是公开内容，里面的名字多半是明星、UP 主，不交给模型（否则「周杰伦 - 晴天」会变成「某人 - 晴天」）
    let detail = mask_text(cfg, &detail, !matches!(kind.as_str(), "media" | "music"));
    let music = music
        .filter(|m| !cfg.redact.iter().any(|r| r.is_match(&m.title)))
        .map(|m| (mask_text(cfg, &m.title, false), mask_text(cfg, &m.artist, false)))
        // 浏览器里放的视频也会出现在 MPRIS，跟窗口标题重复就不再单独显示
        .filter(|(t, _)| detail.is_empty() || !(detail.contains(t.as_str()) || t.contains(detail.as_str())))
        .map(|(t, a)| json!({ "title": t, "artist": a }));
    // 太长的标题截短（推文、文章标题动辄上百字）
    let detail = if detail.chars().count() > MAX_DETAIL {
        detail.chars().take(MAX_DETAIL - 1).collect::<String>() + "…"
    } else {
        detail
    };
    let kind = if (kind == "other" || kind == "blank") && music.is_some() { "music".to_string() } else { kind };
    json!({ "kind": kind, "app": app, "detail": detail, "music": music })
}

/* ---------------- 数据源 ---------------- */

enum Ev {
    Focus(Option<Win>),
    Idle(bool),
    /// 手柄有动作（合成器看不到手柄输入，要自己读）
    Pad,
    /// config.toml 被改了
    Config,
    /// 本地隐身开关变了（zaigan hide / show）
    Pause,
    /// 播放器状态可能变了（MPRIS 信号）
    Music,
}

fn win_of(v: &Value) -> Option<(u64, Win, bool)> {
    Some((
        v.get("id")?.as_u64()?,
        Win {
            app_id: v.get("app_id").and_then(Value::as_str).unwrap_or("").to_string(),
            title: v.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
        },
        v.get("is_focused").and_then(Value::as_bool).unwrap_or(false),
    ))
}

fn niri_thread(tx: Sender<Ev>) {
    loop {
        if let Err(e) = niri_stream(&tx) {
            eprintln!("niri: {e}");
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn niri_stream(tx: &Sender<Ev>) -> Res<()> {
    // 直接连 niri 的 IPC socket 订阅事件流，不用再挂一个 `niri msg` 子进程（那个要占十几 MB）
    let path = std::env::var_os("NIRI_SOCKET").ok_or("没有 NIRI_SOCKET 环境变量（niri 没在运行？）")?;
    let mut sock = std::os::unix::net::UnixStream::connect(path)?;
    std::io::Write::write_all(&mut sock, b"\"EventStream\"\n")?;
    let out = BufReader::new(sock); // 第一行是 {"Ok":"Handled"}，后面每行一个事件
    let mut wins: HashMap<u64, Win> = HashMap::new();
    let mut focused: Option<u64> = None;
    let mut last: Option<Option<Win>> = None;
    for line in out.lines() {
        let line = line?;
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let Some((name, ev)) = v.as_object().and_then(|o| o.iter().next()) else { continue };
        match name.as_str() {
            "WindowsChanged" => {
                wins.clear();
                focused = None;
                for w in ev["windows"].as_array().into_iter().flatten() {
                    if let Some((id, w, f)) = win_of(w) {
                        if f {
                            focused = Some(id);
                        }
                        wins.insert(id, w);
                    }
                }
            }
            "WindowOpenedOrChanged" => {
                if let Some((id, w, f)) = win_of(&ev["window"]) {
                    if f {
                        focused = Some(id);
                    }
                    wins.insert(id, w);
                }
            }
            "WindowClosed" => {
                if let Some(id) = ev["id"].as_u64() {
                    wins.remove(&id);
                    if focused == Some(id) {
                        focused = None;
                    }
                }
            }
            "WindowFocusChanged" => focused = ev["id"].as_u64(),
            _ => continue,
        }
        let cur = focused.and_then(|id| wins.get(&id).cloned());
        if last.as_ref() != Some(&cur) {
            last = Some(cur.clone());
            if tx.send(Ev::Focus(cur)).is_err() {
                break;
            }
        }
    }
    Err("niri 事件流断开了".into())
}

/// 用 inotify 等某个目录里的文件变化，阻塞等待，不轮询。
/// `only` 给了文件名就只关心这个文件（编辑器的临时文件不会触发）。
mod notify {
    use std::ffi::CString;
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub fn watch(dir: &Path, mask: u32, only: Option<&str>, mut on_change: impl FnMut()) -> std::io::Result<()> {
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut f = unsafe { File::from_raw_fd(fd) }; // 交给 File，drop 时自动 close
        let c = CString::new(dir.as_os_str().as_bytes())?;
        if unsafe { libc::inotify_add_watch(fd, c.as_ptr(), mask) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut buf = [0u8; 4096];
        loop {
            let n = f.read(&mut buf)?;
            // struct inotify_event { int wd; u32 mask, cookie, len; char name[len]; }
            let (mut i, mut hit) = (0, false);
            while i + 16 <= n {
                let len = u32::from_ne_bytes(buf[i + 12..i + 16].try_into().unwrap()) as usize;
                let name = &buf[(i + 16).min(n)..(i + 16 + len).min(n)];
                let name = name.split(|&b| b == 0).next().unwrap_or(&[]);
                hit |= only.is_none_or(|o| name == o.as_bytes());
                i += 16 + len;
            }
            if hit {
                on_change();
            }
        }
    }
}

/// 订阅 MPRIS 的 D-Bus 信号（播放状态 / 曲目变化、播放器启动退出），有变化才去查，不定时轮询。
fn music_thread(tx: Sender<Ev>) {
    loop {
        let child = Command::new("busctl")
            .args([
                "--user",
                "--json=short",
                "monitor",
                "--match",
                "type='signal',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged',path='/org/mpris/MediaPlayer2'",
                "--match",
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(out) = child.stdout.take() {
                for line in BufReader::new(out).lines() {
                    if line.is_err() || tx.send(Ev::Music).is_err() {
                        break;
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        if tx.send(Ev::Music).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// 手柄活动检测。
///
/// niri 不处理手柄，游戏自己读设备，所以手柄输入不会重置 Wayland 的空闲计时。
/// 这里只读 udev 标记为 ID_INPUT_JOYSTICK 的设备（systemd 默认给当前用户 uaccess），
/// 只判断“有没有动作”，不记录任何按键内容；键盘鼠标设备一律不碰。
mod gamepad {
    use super::Ev;
    use std::collections::{HashMap, HashSet};
    use std::io::Read;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const EV_KEY: u16 = 1;
    const EV_ABS: u16 = 3;
    const ABS_HAT0X: u16 = 0x10;
    const ABS_HAT3Y: u16 = 0x17;
    const EVENT_SIZE: usize = 24; // struct input_event（64 位）

    fn joysticks() -> Vec<String> {
        let Ok(rd) = std::fs::read_dir("/sys/class/input") else { return vec![] };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("event") {
                continue;
            }
            let Ok(dev) = std::fs::read_to_string(e.path().join("dev")) else { continue };
            let Ok(udev) = std::fs::read_to_string(format!("/run/udev/data/c{}", dev.trim())) else { continue };
            if udev.lines().any(|l| l == "E:ID_INPUT_JOYSTICK=1") {
                out.push(name);
            }
        }
        out
    }

    /// 问内核某个轴的真实范围（EVIOCGABS），拿不到就返回 None。
    fn abs_range(f: &std::fs::File, code: u16) -> Option<(i32, i32)> {
        use std::os::fd::AsRawFd;
        // struct input_absinfo { value, minimum, maximum, fuzz, flat, resolution }
        let mut info = [0i32; 6];
        let req = 0x8018_4540u64 + code as u64; // _IOR('E', 0x40 + code, input_absinfo)
        let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, info.as_mut_ptr()) };
        (r >= 0 && info[2] > info[1]).then_some((info[1], info[2]))
    }

    /// 读一个设备直到它被拔掉。
    /// 按键、十字键算活动；摇杆和扳机要移动超过量程的 1/8 才算，避免漂移一直“在玩”。
    fn watch(name: String, tx: Sender<Ev>) {
        let Ok(mut f) = std::fs::File::open(format!("/dev/input/{name}")) else { return };
        if super::debug() {
            eprintln!("[debug] 开始监听手柄 {name}");
        }
        let mut buf = [0u8; EVENT_SIZE * 64];
        let mut axes: HashMap<u16, Option<(i32, i32)>> = HashMap::new(); // code -> (步长, 上次算作活动时的值)
        let mut last_sent = Instant::now() - Duration::from_secs(60);
        loop {
            let n = match f.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            let mut active = false;
            for ev in buf[..n].chunks_exact(EVENT_SIZE) {
                let ty = u16::from_ne_bytes([ev[16], ev[17]]);
                let code = u16::from_ne_bytes([ev[18], ev[19]]);
                let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                match ty {
                    EV_KEY => active = true,
                    EV_ABS if (ABS_HAT0X..=ABS_HAT3Y).contains(&code) => active |= value != 0,
                    EV_ABS => {
                        let axis = axes
                            .entry(code)
                            .or_insert_with(|| abs_range(&f, code).map(|(lo, hi)| ((hi - lo) / 8, value)));
                        if let Some((step, last)) = axis {
                            if (value - *last).abs() >= (*step).max(1) {
                                *last = value;
                                active = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if active && last_sent.elapsed() >= Duration::from_secs(1) {
                last_sent = Instant::now();
                if tx.send(Ev::Pad).is_err() {
                    return;
                }
                // 只需要知道“这一秒有没有在玩”，先歇一秒；期间的事件留在内核缓冲区里，满了丢掉也无所谓
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }

    fn scan(tx: &Sender<Ev>, watching: &Arc<Mutex<HashSet<String>>>) {
        for name in joysticks() {
            if watching.lock().unwrap().insert(name.clone()) {
                let (tx, watching) = (tx.clone(), watching.clone());
                std::thread::spawn(move || {
                    watch(name.clone(), tx);
                    watching.lock().unwrap().remove(&name);
                });
            }
        }
    }

    /// 启动时扫一次，之后靠 inotify 等 /dev/input 里出现新设备（热插拔、蓝牙、Steam 虚拟手柄）。
    /// udev 打标签和设权限要一点时间，所以新设备出现后隔 1 秒、3 秒各扫一次。
    pub fn run(tx: Sender<Ev>) {
        let watching: Arc<Mutex<HashSet<String>>> = Arc::default();
        scan(&tx, &watching);
        let res = super::notify::watch(std::path::Path::new("/dev/input"), libc::IN_CREATE, None, || {
            std::thread::sleep(Duration::from_secs(1));
            scan(&tx, &watching);
            std::thread::sleep(Duration::from_secs(2));
            scan(&tx, &watching);
        });
        if let Err(e) = res {
            eprintln!("手柄热插拔检测不可用，只认启动时已经插着的手柄: {e}");
        }
    }
}

mod idle {
    use super::{Ev, Res};
    use std::sync::mpsc::Sender;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
    use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
    use wayland_protocols::ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    };

    struct St(Sender<Ev>);

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for St {
        fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }
    delegate_noop!(St: ignore WlSeat);
    delegate_noop!(St: ExtIdleNotifierV1);

    impl Dispatch<ExtIdleNotificationV1, ()> for St {
        fn event(st: &mut Self, _: &ExtIdleNotificationV1, ev: ext_idle_notification_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            let _ = match ev {
                ext_idle_notification_v1::Event::Idled => st.0.send(Ev::Idle(true)),
                ext_idle_notification_v1::Event::Resumed => st.0.send(Ev::Idle(false)),
                _ => Ok(()),
            };
        }
    }

    /// 用 ext-idle-notify-v1：超过 timeout 没有键鼠输入就报 idle。
    /// 视频播放器设置的 idle inhibitor 会被尊重，所以看视频不会被当成离开。
    pub fn run(timeout_ms: u32, tx: Sender<Ev>) -> Res<()> {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<St>(&conn)?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
        let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=1, ())?;
        let _n = notifier.get_idle_notification(timeout_ms, &seat, &qh, ());
        let mut st = St(tx);
        loop {
            queue.blocking_dispatch(&mut st)?;
        }
    }
}

/// 通过 busctl 读 MPRIS，只取正在播放的那个；不发送 URL 等其他字段。
fn now_playing() -> Option<Music> {
    let out = Command::new("busctl").args(["--user", "list", "--no-legend"]).output().ok()?;
    let list = String::from_utf8_lossy(&out.stdout);
    let get = |svc: &str, prop: &str| -> Option<Value> {
        let o = Command::new("busctl")
            .args(["--user", "--json=short", "get-property", svc, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player", prop])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        serde_json::from_slice::<Value>(&o.stdout).ok()
    };
    for svc in list.lines().filter_map(|l| l.split_whitespace().next()) {
        if !svc.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        if get(svc, "PlaybackStatus")?.get("data")?.as_str() != Some("Playing") {
            continue;
        }
        let md = get(svc, "Metadata")?;
        let d = md.get("data")?;
        let title = d.pointer("/xesam:title/data").and_then(Value::as_str).unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }
        let artist = d
            .pointer("/xesam:artist/data")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" / "))
            .unwrap_or_default();
        return Some(Music { title: title.to_string(), artist });
    }
    None
}

/* ---------------- 网络 ---------------- */

/// 全局复用一个 HTTP 客户端，保持连接，省掉每次推送的 TLS 握手。
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .user_agent(concat!("zaigan-agent/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn post(cfg: &Config, path: &str, body: &Value) -> Res<String> {
    if cfg.server.is_empty() || cfg.token.is_empty() {
        return Err(format!("先在 {} 里填 server 和 token", config_dir().join("config.toml").display()).into());
    }
    let mut r = agent()
        .post(format!("{}{}", cfg.server, path))
        .header("authorization", format!("Bearer {}", cfg.token))
        .send_json(body)?;
    Ok(r.body_mut().read_to_string()?)
}

/* ---------------- 主循环 ---------------- */

fn init_guard(cfg: &Config) -> String {
    guard::init(&cfg.guard_mode, cfg.guard_model.as_deref(), cfg.onnxruntime.as_deref(), cfg.guard_min_score)
}

fn run(mut cfg: Config) -> Res<()> {
    let (tx, rx) = mpsc::channel();
    {
        let tx = tx.clone();
        std::thread::spawn(move || niri_thread(tx));
    }
    {
        let tx = tx.clone();
        let ms = cfg.idle_ms;
        // 开机时 Wayland 可能还没准备好，失败了就过一会儿重试
        std::thread::spawn(move || loop {
            if let Err(e) = idle::run(ms, tx.clone()) {
                eprintln!("空闲检测不可用，10 秒后重试: {e}");
            }
            if tx.send(Ev::Idle(false)).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(10));
        });
    }
    if cfg.gamepad {
        let tx = tx.clone();
        std::thread::spawn(move || gamepad::run(tx));
    }
    if cfg.music {
        let tx = tx.clone();
        std::thread::spawn(move || music_thread(tx));
    }
    {
        // config.toml 改了就自动重新加载
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE;
            if let Err(e) = notify::watch(&config_dir(), mask, Some("config.toml"), || {
                let _ = tx.send(Ev::Config);
            }) {
                eprintln!("配置自动重载不可用（改完需要重启服务）: {e}");
            }
        });
    }
    let pause = pause_file();
    {
        // zaigan hide / show 是另一个进程，靠文件变化通知这边
        let tx = tx.clone();
        let dir = pause.parent().unwrap().to_path_buf();
        let _ = std::fs::create_dir_all(&dir);
        std::thread::spawn(move || {
            let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_MOVED_FROM;
            if let Err(e) = notify::watch(&dir, mask, Some("hidden"), || {
                let _ = tx.send(Ev::Pause);
            }) {
                eprintln!("隐身开关监听不可用: {e}");
            }
        });
    }
    drop(tx);
    mask::persist_known(true);
    eprintln!("{}", init_guard(&cfg));

    let idle_dur = |cfg: &Config| Duration::from_millis(cfg.idle_ms as u64);
    let mut win: Option<Win> = None;
    let mut idle = false;
    let mut pad_at: Option<Instant> = None;
    let mut music: Option<Music> = None;
    let mut music_due: Option<Instant> = cfg.music.then(Instant::now);
    let mut sent: Option<Value> = None;
    let mut pending: Option<(Value, Instant)> = None;
    let mut next_beat = Instant::now();
    let mut reloaded = Instant::now();

    eprintln!("zaigan 启动，推送到 {}", cfg.server);
    loop {
        // 没有事件时一直睡到下一个确实要做事的时间点：心跳、防抖到期、音乐信号合并完、手柄活动过期
        let now = Instant::now();
        let mut deadline = next_beat;
        if let Some((_, t)) = &pending {
            deadline = deadline.min(*t + cfg.debounce);
        }
        if let Some(t) = music_due {
            deadline = deadline.min(t);
        }
        if let (true, Some(t)) = (idle, pad_at) {
            if t + idle_dur(&cfg) > now {
                deadline = deadline.min(t + idle_dur(&cfg));
            }
        }
        match rx.recv_timeout(deadline.saturating_duration_since(now)) {
            Ok(Ev::Focus(w)) => {
                // 新装的应用 / 新游戏：.desktop 里还没读到名字，重新扫一遍（最多 30 秒一次）
                if let Some(w) = &w {
                    if !cfg.names.contains_key(&w.app_id.to_lowercase()) && reloaded.elapsed() > Duration::from_secs(30) {
                        match load_config() {
                            Ok(c) => cfg = c,
                            Err(e) => eprintln!("重新加载失败: {e}"),
                        }
                        reloaded = Instant::now();
                    }
                }
                win = w;
            }
            Ok(Ev::Idle(b)) => idle = b,
            Ok(Ev::Pad) => {
                if debug() && pad_at.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                    eprintln!("[debug] 手柄有动作");
                }
                pad_at = Some(Instant::now());
            }
            Ok(Ev::Config) => match load_config() {
                Ok(c) => {
                    cfg = c;
                    reloaded = Instant::now();
                    eprintln!("配置已重新加载");
                }
                Err(e) => eprintln!("配置有错，继续用旧配置: {e}"),
            },
            Ok(Ev::Pause) => {}
            // 一次切歌会连着来好几个信号，攒 300 毫秒再查一次
            Ok(Ev::Music) => {
                music_due.get_or_insert(Instant::now() + Duration::from_millis(300));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("数据源线程全挂了".into()),
        }

        let hidden = pause.exists();
        if music_due.is_some_and(|t| Instant::now() >= t) {
            music_due = None;
            music = if cfg.music && !hidden { now_playing() } else { None };
        }
        // 键鼠空闲了，但手柄还在动，就不算离开
        let pad_active = pad_at.is_some_and(|t| t.elapsed() < idle_dur(&cfg));
        let payload = classify(&cfg, win.as_ref(), idle && !pad_active, hidden, music.as_ref());

        let due = if sent.as_ref() != Some(&payload) {
            match &pending {
                Some((p, t)) if *p == payload => t.elapsed() >= cfg.debounce,
                _ => {
                    // 切到 idle / 隐身 立刻发，其他变化等稳定下来
                    let urgent = matches!(payload["kind"].as_str(), Some("idle" | "hidden"));
                    pending = Some((payload.clone(), Instant::now()));
                    urgent
                }
            }
        } else {
            pending = None;
            false
        };

        if due || Instant::now() >= next_beat {
            if debug() {
                eprintln!("[debug] 推送 {payload}");
            }
            match post(&cfg, "/api/push", &payload) {
                Ok(_) => {
                    sent = Some(payload);
                    pending = None;
                    next_beat = Instant::now() + cfg.heartbeat;
                }
                Err(e) => {
                    eprintln!("推送失败: {e}");
                    next_beat = Instant::now() + Duration::from_secs(15);
                    pending = None;
                    sent = None;
                }
            }
        }
    }
}

fn parse_dur(s: &str) -> Option<u64> {
    let (mut total, mut num) = (0u64, String::new());
    for c in s.chars() {
        match c {
            '0'..='9' => num.push(c),
            'h' | 'm' | 's' | 'd' => {
                let n: u64 = num.parse().ok()?;
                num.clear();
                total += n * match c { 'd' => 86400, 'h' => 3600, 'm' => 60, _ => 1 };
            }
            _ => return None,
        }
    }
    if !num.is_empty() {
        total += num.parse::<u64>().ok()? * 60; // 纯数字按分钟
    }
    (total > 0).then_some(total * 1000)
}

fn usage() -> ! {
    eprintln!(
        "用法:
  zaigan run                               常驻运行
  zaigan preview                           打印现在会发出去的内容（不发送）
  zaigan test <app_id> [标题]              测试某个窗口会被分成什么类
  zaigan test -                            从 stdin 批量测，一行一个「app_id<Tab>标题」
  zaigan note <留言> [--for 2h]             给朋友留一句话
  zaigan note --hidden [--for 2h]          服务器端隐身（窗口仍上传，只是不展示）
  zaigan clear                             清掉手动状态
  zaigan hide | show                       本地隐身 / 取消
  zaigan status                            看朋友看到的样子
配置: {}",
        config_dir().join("config.toml").display()
    );
    std::process::exit(2)
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("zaigan: {e}");
        std::process::exit(1);
    }
}

fn real_main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 模型 helper 不需要读配置、扫应用列表，直接进去
    if args.first().map(String::as_str) == Some("guard-helper") {
        guard::helper_main(&args[1..]);
    }
    let cfg = load_config()?;
    match args.first().map(String::as_str).unwrap_or("run") {
        "run" => run(cfg),
        "preview" => {
            eprintln!("{}", init_guard(&cfg));
            let o = Command::new("niri").args(["msg", "--json", "focused-window"]).output()?;
            let v: Value = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
            let win = win_of(&v).map(|(_, w, _)| w);
            if let Some(w) = &win {
                println!("原始: [{}] {}", w.app_id, w.title);
            }
            let p = classify(&cfg, win.as_ref(), false, pause_file().exists(), now_playing().as_ref());
            println!("发送: {}", serde_json::to_string_pretty(&p)?);
            Ok(())
        }
        "test" => {
            eprintln!("{}", init_guard(&cfg));
            // zaigan test <app_id> [标题]：看某个窗口会被分成什么类
            // zaigan test -：从 stdin 一行一个「app_id<Tab>标题」，批量测
            let one = |app_id: String, title: String| {
                let w = Win { app_id, title };
                let r = classify(&cfg, Some(&w), false, false, None);
                println!("{}\t{}\t{}\t{}", w.app_id, r["kind"].as_str().unwrap_or(""), r["app"].as_str().unwrap_or(""), r["detail"].as_str().unwrap_or(""));
            };
            let app_id = args.get(1).cloned().unwrap_or_else(|| usage());
            if app_id == "-" {
                for line in std::io::stdin().lock().lines() {
                    let line = line?;
                    let (a, t) = line.split_once('\t').unwrap_or((line.as_str(), ""));
                    one(a.to_string(), t.to_string());
                }
            } else {
                one(app_id, args.get(2..).map(|t| t.join(" ")).unwrap_or_default());
            }
            Ok(())
        }
        "note" | "set" => {
            let mut state = "note";
            let mut text = Vec::new();
            let mut until = Value::Null;
            let mut it = args[1..].iter().peekable();
            // 兼容旧写法 zaigan set free/busy/dnd/hidden ...
            if let Some(first) = it.peek().map(|s| s.as_str()) {
                if ["free", "busy", "dnd"].contains(&first) {
                    it.next();
                } else if first == "hidden" {
                    state = "hidden";
                    it.next();
                }
            }
            while let Some(a) = it.next() {
                if a == "--hidden" {
                    state = "hidden";
                } else if a == "--for" {
                    let ms = it.next().and_then(|d| parse_dur(d)).ok_or("--for 后面写时长，比如 30m / 2h / 1h30m")?;
                    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
                    until = json!(now + ms);
                } else {
                    text.push(a.as_str());
                }
            }
            if state == "note" && text.is_empty() {
                usage();
            }
            println!("{}", post(&cfg, "/api/manual", &json!({ "state": state, "text": text.join(" "), "until": until }))?);
            Ok(())
        }
        "clear" => {
            println!("{}", post(&cfg, "/api/manual", &json!({ "clear": true }))?);
            Ok(())
        }
        "hide" => {
            let p = pause_file();
            std::fs::create_dir_all(p.parent().unwrap())?;
            std::fs::write(&p, "")?;
            println!("已隐身：不再上传窗口信息（zaigan show 恢复）");
            Ok(())
        }
        "show" => {
            let _ = std::fs::remove_file(pause_file());
            println!("已恢复上传");
            Ok(())
        }
        "status" => {
            let mut r = agent()
                .get(format!("{}/txt", cfg.server))
                .header("authorization", format!("Bearer {}", cfg.token))
                .call()?;
            print!("{}", r.body_mut().read_to_string()?);
            Ok(())
        }
        _ => usage(),
    }
}
