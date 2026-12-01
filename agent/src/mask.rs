//! 关键词脱敏：窗口标题和歌名里的学校、地名、自定义关键词。
//!
//! 做法参考 magpie（github.com/yetone/magpie）的 internal/redact：
//! - 分类型，每类可以单独开关（config 的 [mask_kinds]），容易误伤的类默认关；
//! - 白名单（mask_allow）里的值永远原样放行；
//! - 认出来的名字记住，之后在别的标题里单独出现也一起换掉（「北京市」之后的「北京美食」）；
//! - 不靠一条大正则，而是从后缀往前找名字，遇到虚词就停，常用词另外排除，并配正反例测试。
//! 没有照搬它的本地 NER 模型：几百 MB，和 agent「轻」的原则冲突。

use regex_lite::Regex;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// 类型：id、默认是否开启、名字单独出现时换成什么（学校名不记，见 learn）
const KINDS: &[(&str, bool, &str)] = &[
    ("school", true, "某校"),
    ("province", true, "某地"),
    ("city", true, "某地"),
    ("county", true, "某地"),
    ("district", false, "某地"),
    ("town", false, "某地"),
];

/// 后缀、前面名字最多几个字、类型。同一位置先试长的。
const SUFFIXES: &[(&str, usize, &str)] = &[
    ("职业技术学院", 10, "school"),
    ("自治区", 5, "province"),
    ("自治州", 6, "city"),
    ("自治县", 6, "county"),
    ("大学", 10, "school"),
    ("学院", 10, "school"),
    ("中学", 10, "school"),
    ("小学", 10, "school"),
    ("高中", 10, "school"),
    ("附中", 10, "school"),
    ("省", 3, "province"),
    ("市", 4, "city"),
    ("县", 4, "county"),
    ("区", 4, "district"),
    ("镇", 4, "town"),
];

/// 往前找名字时遇到这些字就停：虚词、代词、常见动词。
const NAME_STOP: &str = "的了在是我你他她它们和与及或去到从向对把被给让就也都还要会能想说看来回过着为于以而但所如吗呢吧啊哦嗯每各该本全这那个此其之考读念哪";

/// 「前一个字 + 后缀」本身是常用词时不当成地名。
const NOT_PLACE: &[&str] = &[
    "超市", "城市", "都市", "股市", "夜市", "上市", "门市", "菜市", "黑市", "闹市", "街市", "开市", "收市", "休市", "集市", "楼市", "车市",
    "节省", "反省", "俭省", "自省", "内省", "外省", "行省", "郡县", "州县",
    "小区", "社区", "地区", "景区", "园区", "郊区", "山区", "市区", "城区", "灾区", "误区", "专区", "分区", "禁区", "雷区", "校区",
    "街区", "片区", "辖区", "选区", "时区", "盲区", "湾区", "特区", "论区", "言区", "作区", "享区", "示区", "载区", "验区",
    "城镇", "乡镇", "重镇", "古镇", "坐镇", "冰镇",
];

/// 记住的名字最多存多少个
const MAX_KNOWN: usize = 500;

fn is_han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

fn stand_in(kind: &str) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map_or("某地", |k| k.2)
}

/* ---------------- 记住的名字 ---------------- */

struct Known {
    names: Vec<(String, &'static str)>, // 名字, 单独出现时换成什么；长的在前
    seen: HashSet<String>,
}

static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
static PERSIST: AtomicBool = AtomicBool::new(false);

fn known_file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"))
        .join("zaigan/known_names")
}

fn known() -> &'static Mutex<Known> {
    KNOWN.get_or_init(|| {
        let mut k = Known { names: Vec::new(), seen: HashSet::new() };
        if let Ok(text) = std::fs::read_to_string(known_file()) {
            for line in text.lines() {
                if let Some((kind, name)) = line.split_once('\t') {
                    if k.seen.insert(name.to_string()) {
                        k.names.push((name.to_string(), stand_in(kind)));
                    }
                }
            }
            k.names.sort_by_key(|(n, _)| std::cmp::Reverse(n.chars().count()));
        }
        Mutex::new(k)
    })
}

/// 常驻运行时打开：记住的名字写到 ~/.local/state/zaigan/known_names（只在本机，权限 600），
/// 重启后还认得。`zaigan test` / `preview` 不写，免得把测试用的字符串记进去。
pub fn persist_known(on: bool) {
    PERSIST.store(on, Ordering::Relaxed);
}

fn learn(name: &str, kind: &str) {
    // 学校名不记：「北京大学」的「北京」是地名，记成学校会把「北京时间」换成「某校时间」
    if kind == "school" || name.chars().count() < 2 {
        return;
    }
    let mut k = known().lock().unwrap();
    if k.names.len() >= MAX_KNOWN || !k.seen.insert(name.to_string()) {
        return;
    }
    k.names.push((name.to_string(), stand_in(kind)));
    k.names.sort_by_key(|(n, _)| std::cmp::Reverse(n.chars().count()));
    if PERSIST.load(Ordering::Relaxed) {
        let path = known_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path) {
            let _ = writeln!(f, "{kind}\t{name}");
        }
    }
}

/* ---------------- 脱敏 ---------------- */

pub struct Masker {
    kinds: HashMap<&'static str, bool>,
    words: Vec<Regex>,
    regex: Vec<Regex>,
    allow: HashSet<String>,
}

impl Masker {
    /// words：自定义关键词，原样匹配、不分大小写；regex：自定义正则；
    /// kinds：按类型开关；allow：永远放行的值（整段相等才算）。
    pub fn new(words: &[String], regex: Vec<Regex>, kinds: &HashMap<String, bool>, allow: &[String]) -> Result<Self, String> {
        let mut on: HashMap<&'static str, bool> = KINDS.iter().map(|k| (k.0, k.1)).collect();
        for (k, v) in kinds {
            match KINDS.iter().find(|x| x.0 == k) {
                Some(x) => {
                    on.insert(x.0, *v);
                }
                None => return Err(format!("mask_kinds 里没有「{k}」这一类，可选：school province city county district town")),
            }
        }
        let words = words
            .iter()
            .filter(|w| !w.trim().is_empty())
            .map(|w| Regex::new(&format!("(?i){}", regex_lite::escape(w.trim()))).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        Ok(Masker { kinds: on, words, regex, allow: allow.iter().map(|s| s.trim().to_string()).collect() })
    }

    pub fn mask(&self, s: &str) -> String {
        let s = self.mask_places(s);
        let s = self.mask_known(&s);
        let mut s = s;
        for re in self.words.iter().chain(&self.regex) {
            s = re
                .replace_all(&s, |c: &regex_lite::Captures| {
                    if self.allow.contains(&c[0]) { c[0].to_string() } else { "***".to_string() }
                })
                .into_owned();
        }
        s
    }

    /// 「XX大学」「XX省」「XX市」……换成「某大学」「某省」「某市」，并记住「XX」。
    /// 名字至少两个字，所以「上大学」「去超市」「城市」不会被误伤。
    fn mask_places(&self, s: &str) -> String {
        let chars: Vec<char> = s.chars().collect();
        let mut covered = vec![false; chars.len()];
        let mut spans: Vec<(usize, usize, &str)> = Vec::new();
        let mut i = 1;
        while i < chars.len() {
            let mut hit = None;
            for &(suffix, max, kind) in SUFFIXES {
                if !self.kinds[kind] {
                    continue;
                }
                let suf: Vec<char> = suffix.chars().collect();
                if !chars[i..].starts_with(&suf) {
                    continue;
                }
                if suf.len() == 1 && NOT_PLACE.contains(&format!("{}{}", chars[i - 1], suffix).as_str()) {
                    continue;
                }
                let mut j = i;
                while j > 0 && i - j < max && !covered[j - 1] && is_han(chars[j - 1]) && !NAME_STOP.contains(chars[j - 1]) {
                    j -= 1;
                }
                if i - j < 2 {
                    continue;
                }
                let name: String = chars[j..i].iter().collect();
                let whole: String = chars[j..i + suf.len()].iter().collect();
                if self.allow.contains(&whole) || self.allow.contains(&name) {
                    continue;
                }
                hit = Some((j, i + suf.len(), suffix, name, kind));
                break;
            }
            match hit {
                Some((start, end, suffix, name, kind)) => {
                    covered[start..end].iter_mut().for_each(|c| *c = true);
                    spans.push((start, end, suffix));
                    learn(&name, kind);
                    i = end;
                }
                None => i += 1,
            }
        }
        let mut out = String::new();
        let mut k = 0;
        for (start, end, suffix) in spans {
            out.extend(&chars[k..start]);
            out.push('某');
            out.push_str(suffix);
            k = end;
        }
        out.extend(&chars[k..]);
        out
    }

    /// 之前认出来的名字单独出现时也换掉：「北京美食」→「某地美食」。
    fn mask_known(&self, s: &str) -> String {
        let k = known().lock().unwrap();
        let mut s = s.to_string();
        for (name, stand_in) in &k.names {
            if s.contains(name.as_str()) && !self.allow.contains(name) {
                s = s.replace(name.as_str(), stand_in);
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masker() -> Masker {
        Masker::new(&[], vec![], &HashMap::new(), &[]).unwrap()
    }

    #[test]
    fn masks_schools_and_places() {
        let m = masker();
        for (input, want) in [
            ("北京邮电大学图书馆座位预约", "某大学图书馆座位预约"),
            ("我在北京大学读书", "我在某大学读书"),
            ("天津市第二中学 2026 届毕业照", "某市某中学 2026 届毕业照"),
            ("河北省保定市天气", "某省某市天气"),
            ("广西壮族自治区人民政府", "某自治区人民政府"),
            ("上海交通大学研究生院", "某大学研究生院"),
            ("中国人民大学", "某大学"),
            ("延边朝鲜族自治州", "某自治州"),
            ("黑龙江省哈尔滨市", "某省某市"),
            ("密云县志", "某县志"),
            ("北京大学附中", "某大学附中"),
            ("北京工业职业技术学院招生", "某职业技术学院招生"),
            ("乌鲁木齐市地图", "某市地图"),
        ] {
            assert_eq!(m.mask(input), want, "输入：{input}");
        }
    }

    #[test]
    fn leaves_ordinary_words() {
        let m = masker();
        for s in [
            "去超市买菜", "这座城市的夜晚", "股市大跌", "上大学之前要知道的事", "考上高中了", "我是高中生", "节省开支的方法",
            "哪所大学好", "大学生活", "市场分析报告", "全省统一考试", "一个人的城市", "我们小区的猫", "社区团购",
        ] {
            assert_eq!(m.mask(s), s, "不该改：{s}");
        }
    }

    #[test]
    fn remembers_names() {
        let m = masker();
        m.mask("廊坊市广阳区天气预报");
        assert_eq!(m.mask("廊坊美食推荐"), "某地美食推荐");
        m.mask("密云县志");
        assert_eq!(m.mask("密云旅游攻略"), "某地旅游攻略");
        // 学校名不记：北京大学之后「北京时间」照常
        m.mask("北京大学开学典礼");
        assert_eq!(m.mask("现在是北京时间几点"), "现在是北京时间几点");
    }

    #[test]
    fn kinds_and_allow() {
        let on = HashMap::from([("district".to_string(), true), ("city".to_string(), false)]);
        let m = Masker::new(&[], vec![], &on, &["清华大学".to_string()]).unwrap();
        assert_eq!(m.mask("海淀区天气"), "某区天气");
        assert_eq!(m.mask("唐山凤凰市夜景"), "唐山凤凰市夜景");
        assert_eq!(m.mask("清华大学校园开放日"), "清华大学校园开放日");
        assert!(Masker::new(&[], vec![], &HashMap::from([("planet".to_string(), true)]), &[]).is_err());
    }

    #[test]
    fn custom_words() {
        let m = Masker::new(&["北邮".to_string(), "Nightjar".to_string()], vec![], &HashMap::new(), &[]).unwrap();
        assert_eq!(m.mask("北邮图书馆"), "***图书馆");
        assert_eq!(m.mask("project NIGHTJAR notes"), "project *** notes");
    }
}
