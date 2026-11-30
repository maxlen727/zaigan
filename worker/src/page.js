const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

export const PAGE = (site) => `<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>${esc(site)}</title>
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Noto+Serif+SC:wght@400;500;900&family=JetBrains+Mono:wght@400;600&display=swap" rel="stylesheet">
<style>
:root{
  --paper:#f3efe6; --ink:#1b1a17; --mute:#8a8477; --rule:#d6cfbf; --card:#ebe5d8; --accent:#b4502f; --on:#2f7d4f;
  --k-work:#d39a3a; --k-study:#3e6fb0; --k-meeting:#c2453a; --k-create:#e0b23c; --k-media:#b44c7c; --k-music:#d77aa6;
  --k-game:#4c9a5e; --k-chat:#3ea3a3; --k-social:#3b8fd0; --k-browse:#7d8fc7; --k-other:#a9a293; --k-blank:#d9d2c2; --k-idle:#d9d2c2; --k-hidden:#bfb3c9;
  color-scheme:light;
}
@media (prefers-color-scheme:dark){:root{
  --paper:#16150f; --ink:#ece6d6; --mute:#8f8878; --rule:#34312a; --card:#201e17; --accent:#e08a62; --on:#5fbf86;
  --k-blank:#3a372e; --k-idle:#3a372e; --k-hidden:#4a3f52;
  color-scheme:dark;
}}
*{box-sizing:border-box}
[hidden]{display:none!important}
html,body{margin:0;background:var(--paper);color:var(--ink)}
body{font:15px/1.6 "JetBrains Mono",ui-monospace,monospace;padding:env(safe-area-inset-top) 20px env(safe-area-inset-bottom)}
main{max-width:860px;margin:0 auto;padding-block:44px 64px}
header{display:flex;justify-content:space-between;align-items:baseline;border-bottom:2px solid var(--ink);padding-bottom:10px;gap:12px;flex-wrap:wrap}
.site{font-family:"Noto Serif SC",serif;font-weight:900;font-size:22px;letter-spacing:.12em}
.live{font-size:13px;color:var(--mute);display:flex;align-items:center;gap:8px}
.live i{width:8px;height:8px;border-radius:50%;background:var(--mute);display:block}
.live.on i{background:var(--on);animation:pulse 2.4s infinite}
@keyframes pulse{0%,100%{opacity:1}50%{opacity:.25}}

.note{margin-top:28px;display:flex;gap:14px;align-items:baseline;font-family:"Noto Serif SC",serif;font-size:17px}
.note b{font:600 11px "JetBrains Mono",monospace;letter-spacing:.18em;color:var(--accent);border:1px solid currentColor;padding:1px 7px;border-radius:2px;flex:none}
.note small{color:var(--mute);font-size:13px}

h1{font-family:"Noto Serif SC",serif;font-weight:500;font-size:clamp(30px,6vw,56px);line-height:1.25;margin:44px 0 0;color:var(--mute);word-break:break-word}
h1 strong{font-weight:900;color:var(--ink);font-size:1.25em;padding:0 .12em}
h1.plain{color:var(--ink);font-weight:900}
.sub{font-family:"Noto Serif SC",serif;color:var(--mute);margin:10px 0 0;font-size:17px}
.sub:empty{display:none}

.detail{margin:32px 0 0;padding:14px 0 14px 18px;border-left:3px solid var(--ink)}
.detail[hidden]{display:none}
.detail .lab{font-size:11px;letter-spacing:.18em;color:var(--mute)}
.detail .val{font-family:"Noto Serif SC",serif;font-size:clamp(18px,2.8vw,24px);line-height:1.45;margin-top:4px;word-break:break-word}

dl{display:grid;grid-template-columns:repeat(auto-fit,minmax(180px,1fr));margin:32px 0 0;border-top:1px solid var(--rule)}
dl div{padding:12px 16px 12px 0;border-bottom:1px solid var(--rule)}
dt{font-size:11px;letter-spacing:.18em;color:var(--mute)}
dd{margin:4px 0 0;font-size:15px;word-break:break-word}
dl:empty{display:none}

section.recent{margin-top:48px}
section.recent h2{font-size:11px;letter-spacing:.18em;color:var(--mute);font-weight:400;margin:0 0 10px}
.recent ol{list-style:none;margin:0;padding:0;border-top:1px solid var(--rule)}
.recent li{display:grid;grid-template-columns:3.4em 1fr auto;gap:4px 14px;align-items:baseline;padding:10px 0;border-bottom:1px solid var(--rule)}
.recent .t{font-size:12px;color:var(--mute)}
.recent .w{font-family:"Noto Serif SC",serif;font-size:16px;color:var(--mute);min-width:0}
.recent .w b{color:var(--ink);font-weight:700}
.recent .d{grid-column:2/4;font-size:12px;color:var(--mute);word-break:break-word;margin-top:-2px}
.recent .d i{font-style:normal;letter-spacing:.1em;margin-right:8px;opacity:.8}
.recent .len{font-size:12px;color:var(--mute);white-space:nowrap}
.recent li.empty{display:block;font-size:13px;color:var(--mute)}

section.tl{margin-top:56px}
section.tl h2{font-size:11px;letter-spacing:.18em;color:var(--mute);font-weight:400;margin:0 0 10px}
.bar{position:relative;height:40px;background:var(--card);border-radius:3px;overflow:hidden}
.bar b{position:absolute;top:0;bottom:0;min-width:1px}
.bar b:hover{filter:brightness(1.15)}
.ticks{position:relative;height:18px;font-size:11px;color:var(--mute)}
.ticks span{position:absolute;transform:translateX(-50%);top:4px}
.legend{display:flex;flex-wrap:wrap;gap:6px 16px;margin-top:14px;font-size:12px;color:var(--mute)}
.legend i{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:6px;vertical-align:-1px}
.tip{position:fixed;pointer-events:none;background:var(--ink);color:var(--paper);font-size:12px;padding:4px 8px;border-radius:3px;white-space:nowrap}
footer{margin-top:64px;color:var(--mute);font-size:12px;border-top:1px solid var(--rule);padding-top:14px;display:flex;justify-content:space-between;gap:12px;flex-wrap:wrap}
code{background:var(--card);padding:2px 6px;border-radius:3px}
</style>
</head>
<body>
<main>
  <header><div class="site">${esc(site)}</div><div class="live" id="live"><i></i><span id="liveText">…</span></div></header>
  <div class="note" id="note" hidden><b>留言</b><span id="noteText"></span><small id="noteUntil"></small></div>
  <h1 id="head">加载中</h1>
  <p class="sub" id="sub"></p>
  <div class="detail" id="detail" hidden><div class="lab" id="detLab"></div><div class="val" id="detVal"></div></div>
  <dl id="meta"></dl>
  <section class="recent" id="recentSec" hidden>
    <h2>刚刚在干吗 · 最近 5 分钟</h2>
    <ol id="recent"></ol>
  </section>
  <section class="tl">
    <h2>过去 24 小时</h2>
    <div class="bar" id="bar"></div>
    <div class="ticks" id="ticks"></div>
    <div class="legend" id="legend"></div>
  </section>
  <footer><span>终端里看：<code id="curl">curl …</code></span><span id="upd"></span></footer>
</main>
<div class="tip" id="tip" hidden></div>
<script>
const $ = (id) => document.getElementById(id);
const q = new URLSearchParams(location.search).get("k");
const api = "/api/status" + (q ? "?k=" + encodeURIComponent(q) : "");
$("curl").textContent = "curl " + location.host + (q ? "/?k=" + q : "");
let S = null, fetchedAt = 0;

function dur(ms){const m=Math.floor(ms/60000);if(m<1)return"不到 1 分钟";if(m<60)return m+" 分钟";const h=Math.floor(m/60);return h+" 小时"+(m%60?" "+(m%60)+" 分钟":"")}
function hm(t){return new Date(t).toLocaleTimeString("zh-CN",{timeZone:S?.tz||undefined,hour:"2-digit",minute:"2-digit",hour12:false})}
function now(){return S ? S.now + (Date.now()-fetchedAt) : Date.now()}
function cell(k,v){const d=document.createElement("div");const t=document.createElement("dt");t.textContent=k;const e=document.createElement("dd");e.textContent=v;d.append(t,e);return d}

function span(ms){return ms < 60000 ? Math.max(1, Math.round(ms/1000)) + " 秒" : dur(ms)}

// 刚刚在干吗：只在数据刷新时重画（列表里的时长是固定的，不需要每秒更新）
let recentAt = 0;
function recent(){
  if (!S || recentAt === S.now) return;
  recentAt = S.now;
  const list = S.recent || [], sec = $("recentSec"), ol = $("recent");
  sec.hidden = !list.length && !(S.online && S.current && S.current.kind !== "hidden");
  ol.textContent = "";
  if (!list.length) {
    const li = document.createElement("li"); li.className = "empty";
    li.textContent = "这 5 分钟里一直在做上面这件事";
    ol.append(li); return;
  }
  for (const r of list) {
    const li = document.createElement("li");
    const t = document.createElement("span"); t.className = "t"; t.textContent = hm(r.start);
    const w = document.createElement("span"); w.className = "w";
    if (r.app) { const b = document.createElement("b"); b.textContent = r.app; w.append(r.pre + " ", b, r.post ? " " + r.post : ""); }
    else w.textContent = r.text;
    const len = document.createElement("span"); len.className = "len"; len.textContent = span(r.end - r.start);
    li.append(t, w, len);
    if (r.detail) {
      const d = document.createElement("span"); d.className = "d";
      const lab = document.createElement("i"); lab.textContent = r.detailShort || "窗口";
      d.append(lab, r.detail); li.append(d);
    }
    ol.append(li);
  }
}

function render(){
  if(!S) return;
  const n = now(), x = S.current;
  const live = $("live"); live.classList.toggle("on", S.online);
  $("liveText").textContent = S.online ? "在线 · " + hm(n) : (S.lastSeen ? "离线 · 最后在线 " + dur(n - S.lastSeen) + "前" : "离线");

  $("note").hidden = !S.note;
  if (S.note) { $("noteText").textContent = S.note.text; $("noteUntil").textContent = S.note.until ? "到 " + hm(S.note.until) : ""; }

  const h = $("head"); h.textContent = ""; h.className = "";
  if (x && x.app) {
    const st = document.createElement("strong"); st.textContent = x.app;
    h.append(x.pre, st, x.post || "");
  } else {
    h.className = "plain"; h.textContent = x ? x.text : "不在线";
  }
  $("sub").textContent = x ? (x.sub || "") : "电脑没开，或者断网了";

  const det = $("detail");
  det.hidden = !(x && x.detail);
  if (x && x.detail) { $("detLab").textContent = x.detailLabel || "当前窗口"; $("detVal").textContent = x.detail; }

  const m = $("meta"); m.textContent = "";
  if (x) {
    m.append(cell(x.detail ? "这个" + (x.detailShort || "窗口") + "已持续" : "已持续", dur(n - x.detailSince)));
    if (x.app && x.detailSince - x.since >= 60000) m.append(cell("在 " + x.app + " 里一共", dur(n - x.since)));
    if (x.music) m.append(cell("正在听", x.music.title + (x.music.artist ? " — " + x.music.artist : "")));
  }
  if (!S.online && S.lastSeen) m.append(cell("最后在线", hm(S.lastSeen)));
  $("upd").textContent = "数据更新于 " + hm(S.now);
  recent();
}

function timeline(){
  const n = S.now, t0 = n - 24*3600e3, bar = $("bar"), ticks = $("ticks"), K = S.kinds || {};
  bar.textContent = ""; ticks.textContent = "";
  const used = new Set();
  for (const g of S.timeline) {
    const s = Math.max(g.start, t0), e = Math.min(g.end, n); if (e <= s) continue;
    const b = document.createElement("b");
    b.style.left = (s - t0) / 864e3 + "%"; b.style.width = (e - s) / 864e3 + "%";
    b.style.background = "var(--k-" + g.kind + ", var(--k-other))"; used.add(g.kind);
    b.dataset.tip = hm(s) + "–" + hm(e) + "  " + (K[g.kind] || g.kind) + (g.app ? " · " + g.app : "");
    bar.append(b);
  }
  const first = new Date(t0); first.setMinutes(0,0,0);
  for (let t = first.getTime() + 3600e3; t < n; t += 3600e3) {
    const hr = Number(new Date(t).toLocaleString("en-US",{timeZone:S.tz,hour:"numeric",hour12:false})) % 24;
    if (hr % 3) continue;
    const sp = document.createElement("span"); sp.style.left = (t - t0)/864e3 + "%"; sp.textContent = String(hr).padStart(2,"0"); ticks.append(sp);
  }
  const lg = $("legend"); lg.textContent = ""; const seen = new Set();
  for (const k of Object.keys(K)) if (used.has(k) && !seen.has(K[k])) { seen.add(K[k]); const s=document.createElement("span"); const i=document.createElement("i"); i.style.background="var(--k-"+k+")"; s.append(i, K[k]); lg.append(s); }
}

const tip = $("tip");
$("bar").addEventListener("pointermove", (e) => { const t = e.target.dataset?.tip; if (!t) { tip.hidden = true; return; } tip.hidden = false; tip.textContent = t; tip.style.left = Math.min(e.clientX + 12, innerWidth - tip.offsetWidth - 8) + "px"; tip.style.top = (e.clientY - 34) + "px"; });
$("bar").addEventListener("pointerleave", () => tip.hidden = true);

async function load(){
  try { const r = await fetch(api, {cache:"no-store"}); if (!r.ok) throw 0; S = await r.json(); fetchedAt = Date.now(); render(); timeline(); }
  catch { $("upd").textContent = "连不上服务器，稍后重试"; }
}
// 只在页面可见时每 15 秒拉一次；切到后台就停，切回来立刻刷新（省 Cloudflare 免费额度）
let timer = null;
function startPolling(){ if (timer) return; load(); timer = setInterval(load, 15000); }
function stopPolling(){ clearInterval(timer); timer = null; }
document.addEventListener("visibilitychange", () => document.hidden ? stopPolling() : startPolling());
if (!document.hidden) startPolling();
setInterval(render, 1000);
</script>
</body>
</html>`;
