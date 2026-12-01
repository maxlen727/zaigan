# AGENTS.md

给在这个仓库里干活的编程 Agent（和人）看的约定。面向用户的说明在 README.md。

## 项目结构

```
agent/                  本地常驻程序（Rust，单个二进制）
  src/main.rs           全部逻辑：配置、分类、niri 事件流、Wayland 空闲、MPRIS、推送、CLI
  src/default_rules.toml 内置分类规则（include_str! 编进二进制）
  src/mask.rs           关键词脱敏：学校 / 地名 / 自定义关键词，带单元测试
  src/guard.rs          可选的本地模型脱敏（AstrLink Guard），模型跑在 `zaigan guard-helper` 子进程里
worker/                 Cloudflare Worker（纯 JS，无构建步骤）
  src/index.js          路由、鉴权、Durable Object（SQLite）、活动句式表 KINDS、curl 文本视图
  src/page.js           网页（单个 HTML 模板字符串，内联 CSS/JS）
  wrangler.toml         Worker 配置；vars 只放通用默认值
  .dev.vars.example     Deploy 按钮读它来提示填写 secret
scripts/fakepad.py      用 uinput 造虚拟手柄，测手柄检测
install.sh              一键安装 / 更新 / 卸载（agent + 可选部署 Worker）
zaigan.service          systemd 用户服务，挂在 graphical-session.target
```

数据流：agent 发 `{kind, app, detail, music}` 到 `POST /api/push`（Bearer `PUSH_TOKEN`）→ Durable Object 存当前状态和时间线片段 → `GET /`、`/txt`、`/json` 渲染。**怎么把活动说成一句话（「在用 X 干活」）全部在 Worker 的 `KINDS` 里决定**，agent 只负责分类和脱敏。

## 常用命令

```bash
# agent
cargo build --release --manifest-path agent/Cargo.toml      # 必须零 warning
agent/target/release/zaigan preview                          # 当前窗口会发出去什么
agent/target/release/zaigan test <app_id> [标题]             # 测单条规则

# worker（在 worker/ 下）
npm install
./node_modules/.bin/wrangler dev --port 8787 --ip 127.0.0.1  # 本地起服务
./node_modules/.bin/wrangler deploy --var "SITE_NAME:<名字>"  # 部署

# 脚本
bash -n install.sh
```

## 本地验证

改了 Worker：

1. `worker/.dev.vars` 里写 `PUSH_TOKEN=xxx`（这个文件被 git 忽略）。
2. 起 `wrangler dev`，用 curl 推几种典型状态，看文本和网页：
   ```bash
   T=xxx; P() { curl -s -X POST -H "authorization: Bearer $T" -d "$1" 127.0.0.1:8787/api/push; }
   P '{"kind":"media","app":"B站","detail":"某个视频标题"}'
   P '{"kind":"blank","app":"","detail":""}'
   curl -s '127.0.0.1:8787/?color=0'
   ```
3. 网页至少看桌面宽度和 375px 手机宽度两种。

改了脱敏（`mask.rs`）：先在测试里加正例和反例，再改代码，`cargo test --manifest-path agent/Cargo.toml` 必须全过；误伤和漏网都要有用例兜住。

改了 agent：`cargo build` 后用 `preview` / `test` 验证；`ZAIGAN_DEBUG=1 zaigan run` 会打印每次推送的内容和手柄事件（平时不打印，避免把应用名写进日志）。改了手柄检测：一边跑 `ZAIGAN_DEBUG=1 zaigan run`，一边 `python3 -I scripts/fakepad.py`，确认摇杆漂移不触发、推摇杆和按键触发；涉及常驻逻辑的，装到 `~/.local/bin/zaigan` 后 `systemctl --user restart zaigan`，看 `journalctl --user -u zaigan`。

改了规则：对一批真实 app_id 跑 `zaigan test`。可以从 `/usr/share/applications/*.desktop` 的文件名和 `StartupWMClass` 拿样本，注意别让宽泛的正则误伤（曾经 `obs` 匹配到 Obsidian、`eog` 匹配到 GeoGebra）。

## 约定

**隐私默认保守。** 新规则拿不准时用 `show = "app"`。聊天、AI 对话、终端、文件管理器、远程工具、会议软件不显示标题；时间线（`seg` 表）只存 `kind` 和 `app`；带标题的只有「刚刚在干吗」用的 `recent` 表，最多留 10 分钟（`RECENT_KEEP_MS`），收到隐身立刻清空；服务器端隐身期间收到的推送在 `push()` 里直接替换成 `hidden`，不落库。不上传 URL；`zaigan hide` 时只发 `kind = "hidden"`。不要加任何会把标题、路径、URL 写进长期存储的功能。

**浏览器标题要当成隐私来源。** 浏览器的 app_id 只有一个，网站只能靠标题认，而社交网站、网页版 AI、网页邮箱、网页聊天的标题全是别人的帖子、对话名、邮件主题、邮箱地址。这类规则放在 `default_rules.toml` 最前面的「网页上的私密内容」一节，用 `show = "app"`，站名尽量用标题末尾 / 开头的固定后缀来认，避免误伤普通网页（曾经 `Line`、`Signal`、`Element` 误伤 MDN 和维基百科，`gmail` 被邮箱地址里的 `@gmail.com` 抢先匹配）。改完一定要用真实标题跑 `zaigan test zen "<标题> — Zen Browser"`，正反例都测。

**脱敏的做法参考 magpie 的 `internal/redact`。** 分类型、每类可开关（误伤多的默认关）；白名单；认出来的地名记住（`~/.local/state/zaigan/known_names`，只有常驻运行时写），之后单独出现也换掉；学校名不记（「北京大学」的「北京」是地名）。不用一条大正则，从后缀往前找名字、遇到虚词停、常用词单独排除。本地 NER 模型只走 `guard.rs`，推理用 astrlink-rs（纯 Rust，钉在 `Cargo.toml` 里的一个提交上，升级前用一批真实标题对比结果），而且必须留在 helper 子进程里：模型加载后约 80 MB，放在 agent 进程里就常驻了（换 astrlink-rs 之前用 onnxruntime 时实测，卸载模型后仍有 40 MB 降不下来）。编译用 `RUSTFLAGS="-C target-cpu=native"`（`install.sh` 默认这么做），推理快约 7 倍。helper 用到才起、闲置 5 分钟退出（`ZAIGAN_GUARD_IDLE_SECS` 可调，测试用）；同一标题有缓存，主循环每次醒来重新分类时不能重复推理。模型只用在非 media / music 的标题上。验证模型相关改动：`printf 'org.kde.okular\t李娜的简历.pdf — Okular\n' | zaigan test -`，以及看 agent 和 helper 各自的 RSS。

**文案。** 界面全中文。活动句式是「在用 {应用} {动作}」「在 {网站} 看视频」「在玩 {游戏}」，没有应用名时用整句（「在发呆」「暂时不在电脑边」）。不要给用户贴「有空 / 在忙」这种判断标签，只描述在干什么。副标题前必须有说明它是什么的标签（「正在浏览的网页」「正在看的视频」）。

**新增一种 kind** 要同时改：
- `worker/src/index.js`：`KINDS`（pre / post / text / label / short / tl）和 `KIND_COLOR`，必要时加进文本视图的图例列表
- `worker/src/page.js`：CSS 变量 `--k-<kind>`（浅色，深色模式需要的话也加）
- `agent/src/default_rules.toml`：头部注释里的 kind 列表，以及对应规则
- README 的配置说明

**手柄检测只能读手柄。** 用户可能在 `input` 组里、能读所有输入设备，所以必须只打开 udev 标了 `ID_INPUT_JOYSTICK=1` 的设备，只产出「有没有动作」，不能记录或上传按了什么，更不能碰键盘鼠标。

**Worker 省额度。** 免费计划每天 SQLite 只能读 500 万行，按扫描行数计费，所以：所有 SQL 走 `Presence.q()`（顺便统计读写行数）；按时间过滤的列要有索引；`status()` 这种高频路径只能读内存副本（`kvMemo`、`segs`、`recentRows`），写的时候同步更新副本；清理过期数据走 `prune()`，限频 10 分钟。改了存储层要实测：`worker/.dev.vars` 加 `DEBUG_STATS=1`，`/json` 会多一个 `_stats`（对象载入内存以来累计的读写行数），确认刷新页面不读库、每次推送只读个位数行。网页不可见时不要轮询。

**agent 不轮询。** 每个数据源一个线程，阻塞在「等事件」上（socket、Wayland、设备 fd、inotify、D-Bus 信号），通过 channel 通知主循环；主循环用 `recv_timeout` 睡到下一个确定的截止时间（心跳、防抖、手柄活动过期、音乐信号合并），不要加固定间隔的 tick 或 `sleep` 循环。高频事件源要自己限流（参考手柄：发出一次活动后歇 1 秒）。改完用 `/proc/<pid>/task/*/status` 的 `ctxt_switches` 量一下唤醒次数，闲置时应在每分钟个位数。

**agent 保持轻。** 不引入异步运行时、不截图、不常驻额外的大子进程；新依赖要有充分理由。`RawConfig` 不要加 `deny_unknown_fields`：`install.sh` 会往同一个配置文件写 `site_name`，旧配置里也可能有已经废弃的字段。

**仓库保持通用。** 不要把任何个人的站名、域名、Worker 地址、token 写进仓库。网站名的默认值是「在干吗」；个人部署用 `install.sh --deploy`，它从本机 `~/.config/zaigan/config.toml` 的 `site_name` 读取并用 `--var SITE_NAME:...` 注入。

**secret。** `PUSH_TOKEN`、`VIEW_KEY` 只通过 `wrangler secret put` 设置；`.dev.vars` 和本机配置都不进 git。提交前 `git status` 看一眼。

## 网络注意

`*.workers.dev` 在中国大陆被 DNS 污染。在国内机器上测试线上 Worker 时，用 DoH 查真实 IP 再 `--resolve`：

```bash
IP=$(curl -s -H 'accept: application/dns-json' 'https://1.1.1.1/dns-query?name=<host>&type=A' | grep -oE '"data":"[0-9.]+"' | head -1 | cut -d'"' -f4)
curl --resolve <host>:443:$IP https://<host>/txt
```

用 curl 检查网页 HTML 时记得带浏览器 UA（`-A Mozilla/5.0`），否则拿到的是文本视图。`wrangler deploy` 在国内偶尔 `fetch failed`，重试即可。
