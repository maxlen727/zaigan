# zaigan · 在干吗

心心绪：让朋友看到我现在在电脑上干什么。

```
niri event-stream ─┐
ext-idle-notify ───┼─> zaigan (Rust, 本地) ──隐私过滤──> Cloudflare Worker + Durable Object ──> 网页 / curl
MPRIS (busctl) ────┘
```

- `agent/`：本地常驻程序。监听 niri 聚焦窗口、Wayland 空闲（5 分钟没动键鼠 = 暂时离开，播放视频时的 idle inhibitor 会被尊重）、正在播放的音乐；按规则分类、脱敏后推送。窗口变化防抖 3 秒，另外每 60 秒一次心跳，3 分钟没心跳页面就显示离线。
- `worker/`：Cloudflare Worker。浏览器打开是网页，`curl` 打开是彩色文本。数据存在 SQLite Durable Object 里，时间线保留 48 小时。

## 朋友怎么看

```
curl https://zaigan.<你的子域>.workers.dev
```

或者浏览器直接打开同一个地址。如果设置了 `VIEW_KEY`，链接后面加 `?k=...`。JSON 在 `/json`。

## 自己怎么用

```
zaigan note 晚上可以开黑 --for 2h      # 给朋友留一句话（显示在页面顶部）
zaigan note --hidden --for 1h           # 服务器端隐身：照常上传，但不展示
zaigan clear                            # 清掉留言 / 服务器端隐身
zaigan hide                             # 本地隐身，完全不上传窗口信息
zaigan show                             # 恢复
zaigan preview                          # 看看当前窗口会被发成什么（不发送）
zaigan test <app_id> [标题]             # 测试某个窗口会被分成什么类
zaigan status                           # 看朋友那边看到的样子
```

## 隐私规则

`~/.config/zaigan/config.toml`：

```toml
server = "https://zaigan.xxx.workers.dev"
token  = "..."            # 和 Worker 的 PUSH_TOKEN 一致
idle_seconds = 300
music = true

# 标题里出现这些就只显示应用名
redact = ["(?i)银行|password|密码"]

# 改显示的应用名（默认读 .desktop 里的中文名）
[names]
"org.gnome.nautilus" = "文件管理"

# 自己的规则排在内置规则前面，第一个匹配的生效
[[rule]]
app_id = "^QQ$"
kind = "chat"
show = "none"      # title / app / none
```

内置规则见 `agent/src/default_rules.toml`：聊天软件和终端只显示应用名，密码管理器全藏，浏览器隐私窗口只显示“浏览器”，B站 / YouTube 识别成“在看”。

## 装了新应用 / 新游戏

- 不用重启：切到一个没见过的窗口时，会自动重新扫一遍 `.desktop` 拿到中文名（最多 30 秒一次）。
- Steam 游戏（`steam_app_*`）和 Wine/Proton 跑的 `.exe` 自动算“在玩”。
- 其他没有规则匹配的应用算“在用 xxx”，**会显示窗口标题**。不放心就先 `zaigan preview` 看一眼，再在 `config.toml` 里加一条规则。
- `config.toml` 保存后 5 秒内自动生效（`idle_seconds` 除外，那个要重启服务）。

## 部署

```
cd worker
npx wrangler login
npx wrangler deploy
npx wrangler secret put PUSH_TOKEN       # 可选：npx wrangler secret put VIEW_KEY

cd ../agent && cargo build --release
install -Dm755 target/release/zaigan ~/.local/bin/zaigan
install -Dm644 ../zaigan.service ~/.config/systemd/user/zaigan.service
systemctl --user enable --now zaigan
```

## 许可

MIT，见 [LICENSE](LICENSE)。
