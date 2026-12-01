//! 可选：用本地的 AstrLink Guard 模型找标题里的人名、地址、电话、邮箱、生日。
//!
//! 模型是 QuantumNous/astrlink-guard（Apache-2.0），37 MB 的 int8 词元分类器，中英文都认。
//! 推理用 nowledge-co/astrlink-rs（MIT）：纯 Rust 实现，网络和滑动窗口算法移植自 magpie，不需要 onnxruntime，
//! 加载前校验模型文件的 SHA-256。装了 magpie 并开过它的本地脱敏，模型就已经在
//! ~/.cache/magpie/astrlink-guard/<版本>/ 里，这里直接读那份文件，不重新下载、也不碰 magpie 本身。
//!
//! 模型跑在单独的 helper 进程里（`zaigan guard-helper`，同一个二进制），和 magpie 跑它另一个模型的做法一样：
//! 用到时才启动，通过管道一行进一行出，闲置 5 分钟就让它退出。模型进程约 80 MB，agent 自己闲着时还是几 MB。
//!
//! 它不认学校和单独的地名，那部分仍然由 mask.rs 的规则负责；两者叠加使用。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 模型发布者推荐的默认阈值（magpie 也用这个）
pub const DEFAULT_MIN_SCORE: f32 = 0.8;

/// helper 闲置多久就让它退出
fn idle_after() -> Duration {
    let secs = std::env::var("ZAIGAN_GUARD_IDLE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
    Duration::from_secs(secs)
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"))
}

/// magpie 缓存里最新的一份 AstrLink Guard
fn find_model_dir() -> Option<PathBuf> {
    let root = cache_dir().join("magpie/astrlink-guard");
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("model_int8.onnx").is_file() && p.join("tokenizer.json").is_file())
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    dirs.sort();
    dirs.pop().map(|(_, p)| p)
}

/* ================ helper 进程：真正加载模型、做推理 ================ */

mod model {
    use astrlink::{Cancellation, Category, Model as Net, Options, Session};
    use std::path::Path;

    fn stand_in(c: Category) -> &'static str {
        match c {
            Category::PrivatePerson => "某人",
            Category::PrivateAddress => "某地址",
            Category::Phone => "某电话",
            Category::Email => "某邮箱",
            Category::PrivateDate => "某天",
            _ => "***",
        }
    }

    pub struct Model {
        session: Session,
        min: f32,
        _net: Net,
    }

    impl Model {
        pub fn open(dir: &Path, min: f32) -> Result<Model, String> {
            // 标题都很短：一个线程、一次一条就够，限制输入长度防意外
            let opts = Options { workers: 1, max_in_flight: 1, max_bytes: 4096, max_tokens: 1024 };
            let net = Net::load(dir, opts).map_err(|e| format!("读模型失败（版本不对或文件损坏）: {e}"))?;
            let session = net.session(64).map_err(|e| format!("读模型失败: {e}"))?;
            Ok(Model { session, min, _net: net })
        }

        pub fn mask(&mut self, text: &str) -> String {
            let Ok(scan) = self.session.scan(text, self.min, &Cancellation::default()) else {
                return text.to_string();
            };
            let mut s = text.to_string();
            let mut spans: Vec<_> = scan.spans.into_iter().filter(|sp| text.is_char_boundary(sp.bytes.start) && text.is_char_boundary(sp.bytes.end)).collect();
            spans.sort_by_key(|sp| std::cmp::Reverse(sp.bytes.start));
            for sp in spans {
                s.replace_range(sp.bytes.clone(), stand_in(sp.category));
            }
            s
        }
    }
}

/// `zaigan guard-helper --model <目录> --min <分数>`：
/// 第一行回 `ok` 或 `err <原因>`，之后每读一行标题就回一行脱敏后的标题，stdin 关了就退出。
pub fn helper_main(args: &[String]) -> ! {
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let Some(dir) = arg("--model") else {
        println!("err guard-helper 需要 --model");
        std::process::exit(2);
    };
    let min = arg("--min").and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MIN_SCORE);
    let mut model = match model::Model::open(Path::new(&dir), min) {
        Ok(m) => m,
        Err(e) => {
            println!("err {}", e.replace('\n', " "));
            std::process::exit(1);
        }
    };
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "ok");
    let _ = out.flush();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(out, "{}", model.mask(&line).replace('\n', " "));
        let _ = out.flush();
    }
    std::process::exit(0)
}

/* ================ agent 这边：按需启动 helper，闲置就让它退出 ================ */

struct Helper {
    proc: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Helper {
    fn spawn(dir: &Path, min: f32) -> Result<Helper, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut proc = Command::new(exe)
            .arg("guard-helper")
            .arg("--model")
            .arg(dir)
            .arg("--min")
            .arg(min.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 guard-helper 失败: {e}"))?;
        let stdin = proc.stdin.take().ok_or("no stdin")?;
        let mut stdout = BufReader::new(proc.stdout.take().ok_or("no stdout")?);
        let mut first = String::new();
        let _ = stdout.read_line(&mut first);
        match first.trim_end() {
            "ok" => Ok(Helper { proc, stdin, stdout }),
            other => {
                let _ = proc.kill();
                let _ = proc.wait();
                Err(other.strip_prefix("err ").unwrap_or("guard-helper 没有回应").to_string())
            }
        }
    }

    fn ask(&mut self, text: &str) -> Option<String> {
        writeln!(self.stdin, "{}", text.replace('\n', " ")).ok()?;
        self.stdin.flush().ok()?;
        let mut line = String::new();
        (self.stdout.read_line(&mut line).ok()? > 0).then(|| line.trim_end_matches('\n').to_string())
    }

    fn end(mut self) {
        drop(self.stdin); // stdin 关了 helper 自己退出
        let _ = self.proc.wait();
    }
}

pub struct Guard {
    dir: PathBuf,
    min: f32,
    /// 同一个标题只问一次：主循环每次醒来都会重新分类，标题没变就直接用上次的结果
    memo: Mutex<HashMap<String, String>>,
    helper: Mutex<Option<Helper>>,
    wake: Condvar,
    used: Mutex<Instant>,
}

static GUARD: OnceLock<Option<Guard>> = OnceLock::new();

/// 启动时调用一次：找模型，起一次 helper 确认能用。返回一句说明状态的话。
pub fn init(mode: &str, model_dir: Option<&Path>, min: f32) -> String {
    let msg = std::cell::RefCell::new(String::new());
    let mut fresh = false;
    GUARD.get_or_init(|| {
        fresh = true;
        let set = |s: String| *msg.borrow_mut() = s;
        if mode == "off" {
            set("本地模型脱敏：已关闭（guard = \"off\"）".into());
            return None;
        }
        let Some(dir) = model_dir.map(Path::to_path_buf).or_else(find_model_dir) else {
            set("本地模型脱敏：没启用，只用规则（没找到模型：装 magpie 并开启它的本地脱敏模型，或在 config 里写 guard_model）".into());
            return None;
        };
        match Helper::spawn(&dir, min) {
            Ok(h) => {
                set(format!("本地模型脱敏：已启用 AstrLink Guard（{}，在独立进程里跑，闲置后自动退出）", dir.display()));
                Some(Guard {
                    dir,
                    min,
                    memo: Mutex::new(HashMap::new()),
                    helper: Mutex::new(Some(h)),
                    wake: Condvar::new(),
                    used: Mutex::new(Instant::now()),
                })
            }
            Err(e) => {
                set(format!("本地模型脱敏：没启用，只用规则（{e}）"));
                None
            }
        }
    });
    if let (true, Some(g)) = (fresh, get()) {
        std::thread::spawn(move || g.reaper());
    }
    msg.into_inner()
}

pub fn get() -> Option<&'static Guard> {
    GUARD.get().and_then(|g| g.as_ref())
}

impl Guard {
    /// 闲置超过 idle_after 就让 helper 退出；没有 helper 时一直睡到下次用到。不轮询。
    fn reaper(&self) {
        let mut helper = self.helper.lock().unwrap();
        loop {
            if helper.is_none() {
                helper = self.wake.wait(helper).unwrap();
                continue;
            }
            let left = idle_after().saturating_sub(self.used.lock().unwrap().elapsed());
            if left.is_zero() {
                if let Some(h) = helper.take() {
                    h.end();
                }
                if crate::debug() {
                    eprintln!("[debug] 本地模型闲置，helper 已退出");
                }
                continue;
            }
            drop(helper);
            std::thread::sleep(left);
            helper = self.helper.lock().unwrap();
        }
    }

    /// 交给模型脱敏。helper 起不来或中途出错时原样返回（之后仍有规则那一层）。
    pub fn mask(&self, text: &str) -> String {
        if let Some(hit) = self.memo.lock().unwrap().get(text) {
            return hit.clone();
        }
        *self.used.lock().unwrap() = Instant::now();
        let mut slot = self.helper.lock().unwrap();
        if slot.is_none() {
            match Helper::spawn(&self.dir, self.min) {
                Ok(h) => {
                    *slot = Some(h);
                    self.wake.notify_one();
                    if crate::debug() {
                        eprintln!("[debug] 本地模型 helper 已启动");
                    }
                }
                Err(e) => {
                    eprintln!("本地模型这次没用上，只用规则: {e}");
                    return text.to_string();
                }
            }
        }
        let Some(out) = slot.as_mut().and_then(|h| h.ask(text)) else {
            eprintln!("本地模型 helper 出错退出了，这次只用规则");
            if let Some(h) = slot.take() {
                h.end();
            }
            return text.to_string();
        };
        drop(slot);
        let mut memo = self.memo.lock().unwrap();
        if memo.len() >= 256 {
            memo.clear();
        }
        memo.insert(text.to_string(), out.clone());
        out
    }
}
