# zaigan · 在干吗

让朋友随时看到你在电脑上干什么：本地一个很小的 Rust 程序盯着 [niri](https://github.com/YaLTeR/niri) 的当前窗口，按规则脱敏后推到你自己的 Cloudflare Worker，朋友打开网页或者直接 `curl` 就能看。

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/maxlen727/zaigan/tree/main/worker)

```console
$ curl zaigan.example.workers.dev

  小明在干吗  ● 在线

  在 B站 看视频

  视频    【4K】一口气看完 Rust 所有权
  持续    12 分钟
  在听    晴天 — 周杰伦

  近 12 小时
  ············████████████████······██████████████████
  08:30                                          现在
```

浏览器打开同一个地址是网页版：大字的当前状态、窗口标题、持续时间、正在听的歌，「刚刚在干吗」列出最近 5 分钟做过的事（看了哪几个视频、切过哪些窗口），再加一条过去 24 小时的彩色时间线，浅色/深色跟随系统。

## 特点

- **说人话**：按应用分成干活、学习、开会、创作、看视频、听歌、游戏、聊天、上网，显示成「在用 VSCode 干活」「在 B站 看视频」「在玩 Stardew Valley」。窗口全关了是「在发呆」，5 分钟没碰键鼠也没动手柄是「暂时不在电脑边」。
- **隐私优先**：标题里的学校和地名自动脱敏（「北京邮电大学图书馆」→「某大学图书馆」，「北京市」→「某市」，之后单独出现的「北京」也会换成「某地」），也可以加自己的关键词；聊天软件、终端、文件管理器、AI 对话只显示应用名；浏览器里的社交网站（X、微博、小红书、Reddit……）、网页版 AI 对话（Grok、ChatGPT、Gemini、DeepSeek……）、网页邮箱和网页聊天也只显示站名，不显示帖子和对话标题；密码管理器整个藏起来；浏览器隐私窗口只显示「浏览器」；24 小时时间线只存类别和应用名，不存标题；「刚刚在干吗」要用到的带标题记录最多留 10 分钟就自动删除，隐身时立刻清空；音乐只发歌名和歌手，不发 URL。随时可以一键隐身。
- **认得出你装的东西**：读 `.desktop` 文件拿中文应用名，Steam 游戏显示游戏名，Wine/Proton 跑的 `.exe` 算游戏。装了新应用不用重启。
- **朋友不用装任何东西**：网页或 `curl` 都行，也有 JSON 接口。
- **你的数据在你自己的 Cloudflare 账号里**，免费额度绰绰有余。

## 资源占用

agent 完全事件驱动：所有线程都阻塞在「等事件」上，没事发生时整个进程在睡觉。不轮询窗口、不截图、不定时扫描。

| 项目 | 实测 |
|---|---|
| 二进制 | 约 5 MB，单文件，没有运行时依赖（本地模型推理也编进去了，纯 Rust） |
| 内存 | agent 约 7 MB RSS，加上监听音乐的 `busctl monitor` 子进程约 5 MB；开了本地模型时，切窗口那几分钟里另有一个约 85 MB 的模型进程，闲置 5 分钟自动退出 |
| 唤醒次数 | 闲着时 1 分钟醒 3 次左右（心跳 + 偶尔的窗口事件）；用手柄狂按（500 次/秒）时约每秒 1 次 |
| CPU | 闲着时 1 分钟内累计 CPU 时间不到 1 毫秒；连续运行 15 小时总共 6 秒 |
| 网络 | 窗口变化稳定 3 秒后推一次，另外每 60 秒一次心跳；每次几百字节，连接复用 |
| 云端 | 一个 Worker + 一个 SQLite Durable Object，Cloudflare 免费计划就够（见下） |

### Cloudflare 免费额度够不够

够，而且富余很多。免费计划每天：Workers 请求 10 万次、Durable Object 请求 10 万次、SQLite 读 500 万行 / 写 10 万行，北京时间早上 8 点重置。

| 来源 | 每天大约 |
|---|---|
| agent（电脑开 24 小时：每分钟一次心跳 + 窗口变化） | 约 2000 次请求，读约 2000 行、写约 4000 行 |
| 有人开着网页（每 15 秒刷新一次） | 每小时 240 次请求；刷新直接用内存里的数据，基本不读库 |
| 网页切到后台 | 0（不可见时停止刷新，切回来立刻更新） |

真正的上限是请求数：扣掉 agent 后，大约够 **400 小时的网页打开时间 / 天**，也就是十几个朋友一整天都开着页面。超了之后当天剩下的时间页面会报错，第二天自动恢复，不会扣钱。

存储层专门为额度做过优化：表按时间建了索引，对象在内存里时查询直接读内存副本，过期数据每 10 分钟才清理一次。优化前每次推送和刷新都要扫一遍整张表（约 750 行），几个人开一天页面就可能把「读行数」额度用完。

各个数据源怎么做到不轮询：

| 数据 | 方式 |
|---|---|
| 当前窗口 | 直接连 niri 的 IPC socket 订阅事件流 |
| 键鼠空闲 | Wayland `ext-idle-notify-v1`，到点由合成器通知 |
| 手柄 | 阻塞读手柄设备；读到动作后歇 1 秒再读，玩的时候也最多每秒醒一次；新插的手柄靠 inotify 发现 |
| 音乐 | 订阅 MPRIS 的 D-Bus 信号（`busctl monitor`），切歌、暂停时才去查 |
| 配置、隐身开关 | inotify 监听文件变化 |
| 推送 | 主循环算好下一个要做事的时间点（心跳、防抖到期），一直睡到那时 |

## 快速开始

需要：niri（由 systemd 启动，比如 `niri-session`）、Rust 工具链；用脚本部署 Worker 的话还要 Node.js。

### 方式一：一条命令全搞定

```bash
curl -fsSL https://raw.githubusercontent.com/maxlen727/zaigan/main/install.sh | bash -s -- --deploy --site-name "小明在干吗"
```

脚本会：用 wrangler 部署 Worker（第一次会打开浏览器让你登录 Cloudflare）→ 生成推送密钥 → 编译并安装 agent → 写好 `~/.config/zaigan/config.toml` → 注册并启动 systemd 用户服务 → 打印一份「现在会发出去什么」的预览。重复运行就是更新。

### 方式二：先点按钮部署 Worker，再装 agent

1. 点上面的 **Deploy to Cloudflare**，按提示填 `PUSH_TOKEN`（随便一个长随机串，比如 `openssl rand -hex 24` 的输出）和网站名。
2. 部署完拿到 `https://zaigan.<你的子域>.workers.dev`，然后：

```bash
curl -fsSL https://raw.githubusercontent.com/maxlen727/zaigan/main/install.sh | bash -s -- --server https://zaigan.xxx.workers.dev --token 你的PUSH_TOKEN
```

### 方式三：让 AI Agent 帮你装

把下面这段直接发给 Claude Code、Codex 之类的编程 Agent：

```text
帮我安装 https://github.com/maxlen727/zaigan 。
1. 先确认环境：`niri msg version` 能用、`systemctl --user is-active graphical-session.target` 是 active、有 cargo 和 npm。缺什么告诉我怎么装，不要自己用 sudo。
2. 克隆仓库到 ~/Projects/zaigan，读 README.md 和 AGENTS.md。
3. 问我网站想叫什么，然后运行 `./install.sh --deploy --site-name "<我给的名字>"`。登录 Cloudflare 需要我在浏览器里点授权，停下来等我。
4. 装好后运行 `zaigan preview`，再用 `niri msg --json windows` 看我开着的应用，逐个用 `zaigan test <app_id> <标题>` 检查分类；
   凡是标题可能带隐私（聊天对象、文件路径、服务器地址、文档名）却会被原样显示的，在 ~/.config/zaigan/config.toml 里加 show = "app" 的规则。
5. 最后把网页地址和 curl 命令告诉我。
```

### 卸载

```bash
~/.local/share/zaigan/src/install.sh --uninstall
```

（在仓库里就是 `./install.sh --uninstall`。配置文件会保留；Worker 不要了去 Cloudflare 控制台删。）

## 日常使用

```bash
zaigan note 晚上可以开黑 --for 2h   # 给看的人留一句话，显示在页面顶部；--for 可写 30m / 2h / 1h30m
zaigan note --hidden --for 1h       # 服务器端隐身：照常上传，但页面上不展示
zaigan clear                        # 清掉留言 / 服务器端隐身
zaigan hide                         # 本地隐身：完全不上传窗口信息
zaigan show                         # 取消本地隐身
zaigan preview                      # 当前窗口会被发成什么（不发送）
zaigan test <app_id> [标题]         # 某个窗口会被分成什么类
zaigan status                       # 看别人看到的样子
```

想要彻底不让数据离开电脑，用 `hide`；只是暂时不想展示，用 `note --hidden`。

## 配置

`~/.config/zaigan/config.toml`，保存后 5 秒内自动生效（`idle_seconds` 除外，改它要重启服务）：

```toml
server = "https://zaigan.xxx.workers.dev"
token  = "..."            # 和 Worker 的 PUSH_TOKEN 一致
idle_seconds = 300        # 多久没碰键鼠、没动手柄算「暂时不在电脑边」
music = true              # 是否上报正在播放的音乐
gamepad = true            # 是否把手柄操作算作「在电脑前」

# 标题里出现这些词，就只显示应用名
redact = ["(?i)银行|密码|password"]

# 关键词脱敏：标题里的这些词换成 ***（原样匹配、不分大小写）
mask = ["北邮", "某个项目代号"]
mask_regex = []           # 需要的话也可以写正则
mask_allow = ["清华大学"]  # 永远原样显示的值

# 内置的学校 / 地名脱敏，按类型开关（下面是默认值）
[mask_kinds]
school = true             # XX大学、XX学院、XX中学、XX小学、XX高中 → 某大学 / 某中学……
province = true           # XX省、XX自治区 → 某省
city = true               # XX市、XX自治州 → 某市
county = true             # XX县 → 某县
district = false          # XX区（「小区」「社区」容易误伤，默认关）
town = false              # XX镇

# 改显示的应用名（默认读 .desktop 里的中文名）
[names]
"org.gnome.nautilus" = "文件管理"

# 自己的规则，排在内置规则前面，第一条匹配的生效
[[rule]]
app_id = "(?i)^qq$"       # 正则，(?i) 忽略大小写；app_id 用 zaigan preview 看
title  = "..."            # 可选，标题也要匹配
kind   = "chat"           # work study meeting create media music game chat social browse other
app    = "QQ"             # 可选，显示的应用名；可以写 $1 引用 title 正则的捕获组
show   = "none"           # title = 显示标题，app = 只显示应用名，none = 连应用名都藏
strip  = " - QQ$"         # 可选，从标题里删掉的部分
```

内置规则在 [`agent/src/default_rules.toml`](agent/src/default_rules.toml)。

### 本地模型脱敏（可选）

规则认得出学校和地名，但认不出人名、详细地址、电话、邮箱、生日。如果你装了 [magpie](https://github.com/yetone/magpie) 并开启了它的本地脱敏模型 **AstrLink Guard**，zaigan 会自动复用那份模型文件（`~/.cache/magpie/astrlink-guard/`），再叠一层：

| 标题 | 只用规则 | 规则 + 模型 |
|---|---|---|
| 北京邮电大学 张伟 成绩单.pdf | 某大学 张伟 成绩单.pdf | 某大学 某人 成绩单.pdf |
| 快递 北京市海淀区西土城路 10 号 | 快递 某市海淀区西土城路 10 号 | 快递 某地址 |
| 联系电话 13812345678 | 原样 | 联系电话 某电话 |
| 2005年3月12日出生证明.pdf | 原样 | 某天出生证明.pdf |

- 推理用 [astrlink-rs](https://github.com/nowledge-co/astrlink-rs)：纯 Rust，算法移植自 magpie，不需要装 onnxruntime。加载前会校验模型文件的 SHA-256，版本不对或文件损坏就拒绝加载。没有模型或校验不过时自动只用规则，日志里会说明原因。
- 模型在单独的进程里跑：用到才启动，闲置 5 分钟退出，agent 自己始终是几 MB。每个新标题推理一次（`install.sh` 按本机 CPU 指令集编译，约 3 毫秒；通用编译约 20 毫秒），同一个标题不重复推理。
- 视频和音乐的标题**不**交给模型：里面的名字多半是明星和 UP 主，换成「某人」反而没信息量。
- 只按模型发布者推荐的 0.8 分以上算（和 magpie 一样），「王国的军队」这类不会被当成人名。
- 不用 magpie 也行：从 Hugging Face 下载 `QuantumNous/astrlink-guard` 在 revision `7216b6a3b897` 的 `int8/` 下的 `model_int8.onnx`、`model_int8.onnx_data`、`tokenizer.json` 放进一个目录（或者用 astrlink-rs 仓库里的 `tools/download.py`），在配置里写 `guard_model = "那个目录"`。必须是这个版本，其他版本会校验失败。

```toml
guard = "auto"            # auto：找得到就用；off：不用
# guard_model = "..."     # 模型目录，默认用 magpie 缓存里的
# guard_min_score = 0.8
```

### 装了新应用 / 新游戏

- 不用重启：切到一个没见过的窗口时，会自动重新扫一遍 `.desktop` 拿到名字（最多 30 秒一次）。
- Steam 游戏（`steam_app_*`）和 Wine/Proton 跑的 `.exe` 自动算「在玩」。
- 其他没有规则匹配的应用、以及浏览器里没被认出来的网站，显示为「在用 xxx」，**并且会带上窗口标题**（超过 60 字会截短）。ChatGPT 网页版有时标题里只有对话名、没有站名，这种认不出来。不放心就先 `zaigan preview` 看一眼，再加一条 `show = "app"` 的规则。

## 给看的人

| 地址 | 内容 |
|---|---|
| `/` | 浏览器打开是网页；`curl` / `wget` / `httpie` 打开是彩色文本 |
| `/txt` | 强制文本；加 `?color=0` 去掉颜色 |
| `/json` | 原始数据（当前状态、留言、最近 5 分钟、24 小时时间线） |

不想公开的话，给 Worker 加一个 `VIEW_KEY` secret（`npx wrangler secret put VIEW_KEY`），之后链接要带 `?k=你的密钥` 才能看。

## 常见问题

**国内打不开 `*.workers.dev`？** 这个域名在国内被 DNS 污染，不挂代理基本打不开，agent 推送也可能偶尔失败（会自动 15 秒后重试，3 分钟内有一次成功就不会显示离线）。想让国内朋友直连，给 Worker 绑一个自己的域名（Cloudflare 控制台 → Worker → 设置 → 域和路由）。

**开机会自动启动吗？** 会。服务挂在 `graphical-session.target` 上，niri 通过 systemd 启动时会自动拉起；退出 niri 时一起停。

**用手柄玩游戏会被当成离开吗？** 不会。合成器看不到手柄输入，所以 agent 自己读手柄：只读 udev 标记为手柄（`ID_INPUT_JOYSTICK`）的设备，只判断「有没有动作」，不记录按了什么，也不碰键盘鼠标。摇杆漂移不算，要推过量程的 1/8 才算。支持热插拔、蓝牙手柄和 Steam 虚拟手柄。

**支持别的窗口管理器吗？** 目前只读 niri 的事件流。空闲检测用的是通用的 `ext-idle-notify-v1` 协议，换成别的合成器主要是改「读窗口」那一部分，欢迎 PR。

## 工作原理

```
niri event-stream ──┐
ext-idle-notify ────┤
手柄（evdev）───────┼──> zaigan（Rust，本地）──分类 + 脱敏──> Cloudflare Worker ──> 网页 / curl / JSON
MPRIS（D-Bus 信号）┘                                        └─ SQLite Durable Object：当前状态 + 48 小时时间线
```

- `agent/`：本地常驻程序。连 niri 的 IPC socket 订阅事件流拿聚焦窗口，Wayland `ext-idle-notify-v1` 判断键鼠空闲（会尊重视频播放器的 idle inhibitor，看视频不算离开），读手柄设备补上合成器看不到的手柄输入，订阅 MPRIS 的 D-Bus 信号拿正在播放的音乐。
- `worker/`：Cloudflare Worker，负责鉴权、存储、渲染网页和文本视图。3 分钟没收到心跳就显示离线。
- `install.sh`：一键安装 / 更新 / 卸载。

开发相关的约定见 [AGENTS.md](AGENTS.md)。

## 许可

MIT，见 [LICENSE](LICENSE)。
