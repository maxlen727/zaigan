//! 可选：用本地的 AstrLink Guard 模型找标题里的人名、地址、电话、邮箱、生日。
//!
//! 模型是 QuantumNous/astrlink-guard（Apache-2.0），37 MB 的 int8 ONNX 词元分类器，中英文都认。
//! 装了 magpie 并开过它的本地脱敏，模型就已经在 ~/.cache/magpie/astrlink-guard/<版本>/ 里，这里直接读那份文件，
//! 不重新下载、也不碰 magpie 本身。onnxruntime 用系统装的动态库，没有就整个功能跳过，回退到规则。
//!
//! 模型跑在单独的 helper 进程里（`zaigan guard-helper`，同一个二进制），和 magpie 跑它另一个模型的做法一样：
//! 用到时才启动，通过管道一行进一行出，闲置 5 分钟就让它退出。这样 agent 自己从不加载 onnxruntime，
//! 闲着时内存还是原来那几 MB；onnxruntime 出了问题也只会挂掉 helper。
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

fn find_lib() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        return Some(PathBuf::from(p));
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    [
        PathBuf::from("/usr/lib/libonnxruntime.so"),
        PathBuf::from("/usr/lib64/libonnxruntime.so"),
        PathBuf::from("/usr/local/lib/libonnxruntime.so"),
        PathBuf::from("/usr/lib/x86_64-linux-gnu/libonnxruntime.so"),
        home.join(".local/lib/libonnxruntime.so"),
    ]
    .into_iter()
    .find(|p| p.exists())
}

/* ================ helper 进程：真正加载模型、做推理 ================ */

mod model {
    use ort::session::Session;
    use ort::value::Tensor;
    use std::path::Path;
    use tokenizers::Tokenizer;

    /// 模型输出的 BIO 标签，按输出下标（和 magpie internal/pii/guard 一致）
    const LABELS: &[&str] = &[
        "O", "B-email", "I-email", "B-phone", "I-phone", "B-account", "I-account", "B-payment_card", "I-payment_card",
        "B-ip_address", "I-ip_address", "B-url", "I-url", "B-common_secret", "I-common_secret", "B-private_address",
        "I-private_address", "B-private_date", "I-private_date", "B-private_person", "I-private_person",
    ];

    fn stand_in(kind: &str) -> &'static str {
        match kind {
            "private_person" => "某人",
            "private_address" => "某地址",
            "phone" => "某电话",
            "email" => "某邮箱",
            "private_date" => "某天",
            _ => "***",
        }
    }

    pub struct Model {
        session: Session,
        tok: Tokenizer,
        min: f32,
        _env: ort::environment::Environment,
    }

    impl Model {
        pub fn open(dir: &Path, lib: &Path, min: f32) -> Result<Model, String> {
            let env = ort::init_from(lib)
                .map_err(|e| format!("加载 {} 失败: {e}", lib.display()))?
                .with_name("zaigan")
                .build()
                .map_err(|e| format!("onnxruntime 初始化失败: {e}"))?;
            let tok = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| format!("读分词器失败: {e}"))?;
            let bad = |e: &dyn std::fmt::Display| format!("读模型失败: {e}");
            let mut builder = Session::builder(&env).map_err(|e| bad(&e))?.with_intra_threads(1).map_err(|e| bad(&e))?;
            let session = builder.commit_from_file(dir.join("model_int8.onnx")).map_err(|e| bad(&e))?;
            Ok(Model { session, tok, min, _env: env })
        }

        /// 模型认出的片段：[起, 止) 字节偏移、类别、最低分
        fn spans(&mut self, text: &str) -> Vec<(usize, usize, &'static str, f32)> {
            let Ok(enc) = self.tok.encode(text, true) else { return vec![] };
            let n = enc.get_ids().len();
            if n == 0 {
                return vec![];
            }
            let as_i64 = |v: &[u32]| v.iter().map(|&x| x as i64).collect::<Vec<_>>();
            let (Ok(ids), Ok(mask), Ok(types)) = (
                Tensor::from_array(([1usize, n], as_i64(enc.get_ids()))),
                Tensor::from_array(([1usize, n], as_i64(enc.get_attention_mask()))),
                Tensor::from_array(([1usize, n], as_i64(enc.get_type_ids()))),
            ) else {
                return vec![];
            };
            let Ok(outputs) = self.session.run(ort::inputs!["input_ids" => ids, "attention_mask" => mask, "token_type_ids" => types]) else {
                return vec![];
            };
            let Ok((_, logits)) = outputs[0].try_extract_tensor::<f32>() else { return vec![] };
            let k = LABELS.len();
            let mut out: Vec<(usize, usize, &'static str, f32)> = Vec::new();
            let mut open = false;
            for (t, &(a, b)) in enc.get_offsets().iter().enumerate() {
                if a == b || (t + 1) * k > logits.len() {
                    continue;
                }
                let row = &logits[t * k..(t + 1) * k];
                let max = row.iter().cloned().fold(f32::MIN, f32::max);
                let sum: f32 = row.iter().map(|x| (x - max).exp()).sum();
                let (best, &v) = row.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1)).unwrap();
                let p = (v - max).exp() / sum;
                let tag = LABELS[best];
                if tag == "O" {
                    open = false;
                    continue;
                }
                let kind = &tag[2..];
                match out.last_mut() {
                    Some(last) if open && !tag.starts_with('B') && last.2 == kind => {
                        last.1 = b;
                        last.3 = last.3.min(p);
                    }
                    _ => {
                        out.push((a, b, kind, p));
                        open = true;
                    }
                }
            }
            out.retain(|s| s.3 >= self.min && text.is_char_boundary(s.0) && text.is_char_boundary(s.1));
            out
        }

        pub fn mask(&mut self, text: &str) -> String {
            let mut s = text.to_string();
            for (a, b, kind, _) in self.spans(text).into_iter().rev() {
                s.replace_range(a..b, stand_in(kind));
            }
            s
        }
    }
}

/// `zaigan guard-helper --model <目录> --lib <libonnxruntime.so> --min <分数>`：
/// 第一行回 `ok` 或 `err <原因>`，之后每读一行标题就回一行脱敏后的标题，stdin 关了就退出。
pub fn helper_main(args: &[String]) -> ! {
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let (Some(dir), Some(lib)) = (arg("--model"), arg("--lib")) else {
        println!("err guard-helper 需要 --model 和 --lib");
        std::process::exit(2);
    };
    let min = arg("--min").and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_MIN_SCORE);
    let mut model = match model::Model::open(Path::new(&dir), Path::new(&lib), min) {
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
    fn spawn(dir: &Path, lib: &Path, min: f32) -> Result<Helper, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut proc = Command::new(exe)
            .arg("guard-helper")
            .arg("--model")
            .arg(dir)
            .arg("--lib")
            .arg(lib)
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
    lib: PathBuf,
    min: f32,
    /// 同一个标题只问一次：主循环每次醒来都会重新分类，标题没变就直接用上次的结果
    memo: Mutex<HashMap<String, String>>,
    helper: Mutex<Option<Helper>>,
    wake: Condvar,
    used: Mutex<Instant>,
}

static GUARD: OnceLock<Option<Guard>> = OnceLock::new();

/// 启动时调用一次：找模型和 onnxruntime，起一次 helper 确认能用。返回一句说明状态的话。
pub fn init(mode: &str, model_dir: Option<&Path>, lib: Option<&Path>, min: f32) -> String {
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
        let Some(lib) = lib.map(Path::to_path_buf).or_else(find_lib) else {
            set("本地模型脱敏：没启用，只用规则（没找到 libonnxruntime.so：装系统的 onnxruntime，或在 config 里写 onnxruntime）".into());
            return None;
        };
        match Helper::spawn(&dir, &lib, min) {
            Ok(h) => {
                set(format!("本地模型脱敏：已启用 AstrLink Guard（{}，在独立进程里跑，闲置后自动退出）", dir.display()));
                Some(Guard {
                    dir,
                    lib,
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
            match Helper::spawn(&self.dir, &self.lib, self.min) {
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
