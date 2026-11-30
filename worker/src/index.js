import { DurableObject } from "cloudflare:workers";
import { PAGE } from "./page.js";

const OFFLINE_MS = 3 * 60 * 1000; // 3 分钟没心跳 = 离线
const KEEP_MS = 48 * 3600 * 1000; // 时间线保留 48 小时
const RECENT_MS = 5 * 60 * 1000; // 「刚刚在干吗」展示最近 5 分钟
const RECENT_KEEP_MS = 10 * 60 * 1000; // 带标题的最近记录最多留 10 分钟就删
const MAX_STR = 200;

/*
 * 每种活动怎么说：
 *   pre + app + post  →  “在用 Claude 干活” “在 B站 看视频” “在玩 Stardew Valley”
 *   text              →  没有应用名时的整句
 *   label             →  副标题（窗口标题）前面的说明，告诉别人那一行是什么
 *   tl                →  时间线 / 图例里的短名
 */
const KINDS = {
  work:    { pre: "在用", post: "干活", label: "当前窗口", short: "窗口", tl: "干活" },
  study:   { pre: "在用", post: "学习", label: "正在看的页面 / 文档", short: "页面", tl: "学习" },
  meeting: { pre: "在用", post: "开会", label: "会议", short: "会议", tl: "开会" },
  create:  { pre: "在用", post: "创作", label: "正在做的作品", short: "作品", tl: "创作" },
  media:   { pre: "在", post: "看视频", label: "正在看的视频", short: "视频", tl: "看视频" },
  music:   { pre: "在用", post: "听歌", text: "在听歌", label: "正在听", short: "歌曲", tl: "听歌" },
  game:    { pre: "在玩", post: "", label: "游戏窗口", short: "窗口", tl: "游戏" },
  chat:    { pre: "在", post: "上聊天", label: "聊天", short: "聊天", tl: "聊天" },
  social:  { pre: "在刷", post: "", text: "在刷社交网站", label: "正在看的", short: "页面", tl: "刷社交" },
  browse:  { pre: "在用", post: "上网", label: "正在浏览的网页", short: "网页", tl: "上网" },
  other:   { pre: "在用", post: "", label: "当前窗口", short: "窗口", tl: "其他" },
  blank:   { text: "在发呆", sub: "桌面上什么都没开，也可能人不在电脑边", tl: "发呆" },
  idle:    { text: "暂时不在电脑边", sub: "有一阵子没碰键盘鼠标了", tl: "不在" },
  hidden:  { text: "隐身中", sub: "暂时不公开在干什么", tl: "隐身" },
};

const clip = (s) => (typeof s === "string" ? s.slice(0, MAX_STR) : "");

function phrase(kind, app) {
  const k = KINDS[kind] || KINDS.other;
  if (!app || !k.pre) return { text: k.text || k.pre + (k.post || ""), sub: k.sub || "" };
  return { pre: k.pre, app, post: k.post, sub: "" };
}

const PRUNE_EVERY_MS = 10 * 60 * 1000; // 过期数据最多每 10 分钟清一次

/*
 * 存储层说明（为了省 SQLite 的「读行数」免费额度：每天 500 万行）
 * - seg / recent 都按 end 建索引，清理和查询只碰需要的行
 * - 对象在内存里时，kv、时间线、最近记录都直接用内存副本；只有冷启动时读一次库
 *   （agent 每分钟一次心跳，对象基本一直在内存里）
 * - 写操作同时更新库和内存副本
 */
export class Presence extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.stats = { rowsRead: 0, rowsWritten: 0 }; // 自这个对象载入内存以来的累计，调试用
    this.q("CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT)");
    this.q("CREATE TABLE IF NOT EXISTS seg (start INTEGER, end INTEGER, kind TEXT, app TEXT)");
    // 最近做过的事，按「应用 + 标题」切分；含标题，所以只留 10 分钟
    this.q("CREATE TABLE IF NOT EXISTS recent (start INTEGER, end INTEGER, kind TEXT, app TEXT, detail TEXT)");
    this.q("CREATE INDEX IF NOT EXISTS seg_end ON seg(end)");
    this.q("CREATE INDEX IF NOT EXISTS recent_end ON recent(end)");
    this.kvMemo = new Map();
    this.segs = null; // 内存里的时间线（48 小时内），按 start 排序
    this.recentRows = null; // 内存里的最近记录（10 分钟内）
    this.lastPrune = 0;
  }

  // 执行 SQL 并累计读写行数
  q(sql, ...args) {
    const cur = this.sql.exec(sql, ...args);
    const rows = cur.toArray();
    this.stats.rowsRead += cur.rowsRead;
    this.stats.rowsWritten += cur.rowsWritten;
    return rows;
  }

  get(k) {
    if (!this.kvMemo.has(k)) {
      const r = this.q("SELECT v FROM kv WHERE k = ?", k)[0];
      this.kvMemo.set(k, r ? JSON.parse(r.v) : null);
    }
    return this.kvMemo.get(k);
  }
  put(k, v) {
    this.q("INSERT OR REPLACE INTO kv VALUES (?, ?)", k, JSON.stringify(v));
    this.kvMemo.set(k, v);
  }

  segList(now) {
    this.segs ??= this.q("SELECT start, end, kind, app FROM seg WHERE end > ? ORDER BY start", now - KEEP_MS);
    return this.segs;
  }
  recentList(now) {
    this.recentRows ??= this.q("SELECT start, end, kind, app, detail FROM recent WHERE end > ? ORDER BY start", now - RECENT_KEEP_MS);
    return this.recentRows;
  }

  prune(now) {
    if (now - this.lastPrune < PRUNE_EVERY_MS) return;
    this.lastPrune = now;
    this.q("DELETE FROM seg WHERE end < ?", now - KEEP_MS);
    this.q("DELETE FROM recent WHERE end < ?", now - RECENT_KEEP_MS);
    if (this.segs) this.segs = this.segs.filter((r) => r.end >= now - KEEP_MS);
    if (this.recentRows) this.recentRows = this.recentRows.filter((r) => r.end >= now - RECENT_KEEP_MS);
  }

  manualNow(now) {
    const m = this.get("manual");
    return m && m.until && m.until < now ? null : m;
  }

  push(b) {
    const now = Date.now();
    const kind = KINDS[b.kind] ? b.kind : "other";
    let next = {
      kind,
      app: clip(b.app),
      detail: clip(b.detail),
      music:
        b.music && b.music.title
          ? { title: clip(b.music.title), artist: clip(b.music.artist) }
          : null,
    };
    // 服务器端隐身期间收到的内容直接丢掉，免得隐身结束后在时间线 / 最近记录里露出来
    if (this.manualNow(now)?.state === "hidden") next = { kind: "hidden", app: "", detail: "", music: null };
    const cur = this.get("cur");
    const gap = cur ? now - cur.seen > OFFLINE_MS : true;
    const same = cur && !gap && cur.kind === next.kind && cur.app === next.app;
    if (cur && !same) {
      const end = gap ? cur.seen : now;
      if (end - cur.since >= 15_000) {
        const row = { start: cur.since, end, kind: cur.kind, app: cur.app };
        this.segList(now); // 确保内存副本已载入，再追加
        this.q("INSERT INTO seg VALUES (?, ?, ?, ?)", row.start, row.end, row.kind, row.app);
        this.segs.push(row);
      }
    }
    // 同一个 app 内切换标题时，detailSince 记录这一条标题开始的时间
    const detailSame = same && cur.detail === next.detail;
    if (next.kind === "hidden") {
      // 一隐身就把带标题的最近记录全清掉
      if (this.recentRows === null || this.recentRows.length) this.q("DELETE FROM recent");
      this.recentRows = [];
    } else if (cur && !detailSame && cur.kind !== "hidden") {
      const end = gap ? cur.seen : now;
      if (end - cur.detailSince >= 5_000) {
        const row = { start: cur.detailSince, end, kind: cur.kind, app: cur.app, detail: cur.detail };
        this.recentList(now);
        this.q("INSERT INTO recent VALUES (?, ?, ?, ?, ?)", row.start, row.end, row.kind, row.app, row.detail);
        this.recentRows.push(row);
      }
    }
    const detailSince = detailSame ? cur.detailSince : now;
    this.put("cur", { ...next, since: same ? cur.since : now, detailSince, seen: now });
    this.prune(now);
    return { ok: true };
  }

  setManual(m) {
    if (!m || m.clear) {
      this.put("manual", null);
      return { ok: true, manual: null };
    }
    const state = m.state === "hidden" ? "hidden" : "note";
    const until = Number.isFinite(m.until) && m.until > Date.now() ? m.until : null;
    const manual = { state, text: clip(m.text), until, set: Date.now() };
    this.put("manual", manual);
    return { ok: true, manual };
  }

  status() {
    const now = Date.now();
    const cur = this.get("cur");
    const manual = this.manualNow(now);

    const online = !!cur && now - cur.seen <= OFFLINE_MS;
    const hidden = manual?.state === "hidden" || (online && cur?.kind === "hidden");

    const segs = this.segList(now).filter((r) => r.end > now - 24 * 3600 * 1000);
    if (cur) segs.push({ start: cur.since, end: online ? now : cur.seen, kind: cur.kind, app: cur.app });

    let current = null;
    if (online) {
      const kind = hidden ? "hidden" : cur.kind;
      const k = KINDS[kind] || KINDS.other;
      current = {
        kind,
        ...phrase(kind, hidden ? "" : cur.app),
        app: hidden ? "" : cur.app,
        detail: hidden ? "" : cur.detail,
        detailLabel: hidden || !cur.detail ? "" : k.label || "",
        detailShort: hidden || !cur.detail ? "" : k.short || "",
        since: cur.since,
        detailSince: hidden ? cur.since : cur.detailSince,
        music: hidden ? null : cur.music,
      };
    }
    // 刚刚在干吗：最近 5 分钟里、当前这件事之前做过的，新的在前
    const recent = hidden
      ? []
      : this.recentList(now)
          .filter((r) => r.end > now - RECENT_MS)
          .slice(-12)
          .reverse()
          .map((r) => {
            const k = KINDS[r.kind] || KINDS.other;
            return { start: r.start, end: r.end, kind: r.kind, ...phrase(r.kind, r.app), detail: r.detail, detailShort: r.detail ? k.short || "" : "" };
          });

    return {
      now,
      online,
      lastSeen: cur?.seen ?? null,
      recent,
      ...(this.env.DEBUG_STATS ? { _stats: this.stats } : {}),
      note: manual?.text ? { text: manual.text, until: manual.until } : null,
      current,
      kinds: Object.fromEntries(Object.entries(KINDS).map(([k, v]) => [k, v.tl])),
      // 隐身时时间线也只给出“隐身”，不暴露 app
      timeline: segs.map((s) =>
        hidden || s.kind === "hidden"
          ? { start: s.start, end: s.end, kind: "hidden", app: "" }
          : s,
      ),
    };
  }
}

/* ---------------- 纯文本视图（给 curl 用） ---------------- */

const C = { r: "\x1b[0m", b: "\x1b[1m", d: "\x1b[2m", on: "\x1b[32m", off: "\x1b[90m" };
const KIND_COLOR = {
  work: 33, study: 34, meeting: 31, create: 93, media: 35, music: 95, game: 32,
  chat: 36, social: 96, browse: 94, other: 37, blank: 90, idle: 90, hidden: 90,
};

function ago(ms) {
  const m = Math.floor(ms / 60000);
  if (m < 1) return "刚刚";
  if (m < 60) return `${m} 分钟`;
  const h = Math.floor(m / 60);
  return `${h} 小时 ${m % 60} 分钟`;
}

// 时长：不到一分钟按秒算
const lasted = (ms) => (ms < 60000 ? `${Math.max(1, Math.round(ms / 1000))} 秒` : ago(ms));

function hhmm(t, tz) {
  return new Date(t).toLocaleTimeString("zh-CN", { timeZone: tz, hour: "2-digit", minute: "2-digit", hour12: false });
}

// 中文字符在终端里占两格，对齐标签用
const width = (s) => [...s].reduce((n, ch) => n + (ch.charCodeAt(0) > 0x2e80 ? 2 : 1), 0);
const pad = (s, w) => s + " ".repeat(Math.max(1, w - width(s)));

function textView(s, env, color) {
  const c = color ? C : Object.fromEntries(Object.keys(C).map((k) => [k, ""]));
  const site = env.SITE_NAME || "在干吗";
  const L = [];
  const row = (k, v) => L.push(`  ${c.d}${pad(k, 8)}${c.r}${v}`);
  L.push("");
  L.push(`  ${c.b}${site}${c.r}  ${s.online ? `${c.on}● 在线` : `${c.off}○ 离线`}${c.r}`);
  L.push("");
  const x = s.current;
  if (x) {
    L.push(x.app ? `  ${x.pre} ${c.b}${x.app}${c.r} ${x.post}`.trimEnd() : `  ${c.b}${x.text}${c.r}`);
    if (x.sub) L.push(`  ${c.d}${x.sub}${c.r}`);
    L.push("");
    if (x.detail) row(x.detailShort || "窗口", x.detail);
    row("持续", ago(s.now - x.detailSince) + (x.detailSince - x.since >= 60000 && x.app ? `${c.d}（在 ${x.app} 里共 ${ago(s.now - x.since)}）${c.r}` : ""));
    if (x.music) row("在听", `${x.music.title}${x.music.artist ? ` — ${x.music.artist}` : ""}`);
  } else {
    L.push(`  ${c.b}不在线${c.r}`);
    L.push("");
    if (s.lastSeen) row("最后在线", `${ago(s.now - s.lastSeen)}前（${hhmm(s.lastSeen, env.TZ)}）`);
  }
  if (s.note) row("留言", s.note.text + (s.note.until ? `${c.d}（到 ${hhmm(s.note.until, env.TZ)}）${c.r}` : ""));

  if (s.recent?.length) {
    L.push("");
    L.push(`  ${c.d}刚刚（最近 5 分钟）${c.r}`);
    for (const r of s.recent) {
      const what = r.app ? `${r.pre} ${r.app}${r.post ? " " + r.post : ""}` : r.text;
      L.push(`  ${c.d}${hhmm(r.start, env.TZ)}${c.r}  ${what}${r.detail ? `${c.d} · ${r.detail}${c.r}` : ""}${c.d}  ${lasted(r.end - r.start)}${c.r}`);
    }
  }

  // 最近 12 小时，每格 15 分钟
  const cells = 48, span = 15 * 60000;
  const t0 = s.now - cells * span;
  let bar = "";
  for (let i = 0; i < cells; i++) {
    const a0 = t0 + i * span, a1 = a0 + span;
    const tally = {};
    for (const g of s.timeline) {
      const ov = Math.min(a1, g.end) - Math.max(a0, g.start);
      if (ov > 0) tally[g.kind] = (tally[g.kind] || 0) + ov;
    }
    const best = Object.entries(tally).sort((p, q) => q[1] - p[1])[0];
    bar += best
      ? color ? `\x1b[${KIND_COLOR[best[0]] || 37}m█${C.r}` : best[0][0]
      : color ? `${C.d}·${C.r}` : ".";
  }
  L.push("");
  L.push(`  ${c.d}近 12 小时${c.r}`);
  L.push(`  ${bar}`);
  L.push(`  ${c.d}${hhmm(t0, env.TZ)}${" ".repeat(cells - 9)}现在${c.r}`);
  if (color) {
    const legend = ["work", "study", "meeting", "create", "media", "game", "chat", "social", "browse", "idle"]
      .map((k) => `\x1b[${KIND_COLOR[k]}m█${C.r}${c.d}${KINDS[k].tl}${c.r}`)
      .join(" ");
    L.push(`  ${legend}`);
  }
  L.push("");
  return L.join("\n") + "\n";
}

/* ---------------- 路由 ---------------- */

const json = (d, status = 200) =>
  new Response(JSON.stringify(d), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store", "access-control-allow-origin": "*" },
  });

function authed(req, env) {
  const h = req.headers.get("authorization") || "";
  return !!env.PUSH_TOKEN && h === `Bearer ${env.PUSH_TOKEN}`;
}

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    const stub = env.PRESENCE.get(env.PRESENCE.idFromName("me"));

    if (req.method === "POST") {
      if (!authed(req, env)) return json({ error: "unauthorized" }, 401);
      let body;
      try { body = await req.json(); } catch { return json({ error: "bad json" }, 400); }
      if (url.pathname === "/api/push") return json(await stub.push(body));
      if (url.pathname === "/api/manual") return json(await stub.setManual(body));
      return json({ error: "not found" }, 404);
    }

    if (env.VIEW_KEY && url.searchParams.get("k") !== env.VIEW_KEY && !authed(req, env)) {
      return new Response("需要访问密钥：在链接后面加 ?k=...\n", { status: 403 });
    }

    const site = env.SITE_NAME || "在干吗";
    if (url.pathname === "/api/status" || url.pathname === "/json") {
      return json({ site, tz: env.TZ, ...(await stub.status()) });
    }

    if (url.pathname === "/" || url.pathname === "/txt") {
      const ua = req.headers.get("user-agent") || "";
      const cli = url.pathname === "/txt" || /^(curl|Wget|HTTPie|xh)\//i.test(ua);
      if (cli) {
        const s = await stub.status();
        const color = url.searchParams.get("color") !== "0";
        return new Response(textView(s, env, color), {
          headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" },
        });
      }
      return new Response(PAGE(site), {
        headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
      });
    }
    return new Response("not found\n", { status: 404 });
  },
};
