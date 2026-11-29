pub const MOBILE_WEB_HTML: &str = r##"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
<title>局域网互传台 · SideWeave</title>
<style>
:root {
  --bg: #0b0d12;
  --surface: #141821;
  --subtle: #1c2230;
  --border: #2a3244;
  --text: #f1f5f9;
  --muted: #94a3b8;
  --primary: #3b82f6;
  --primary-fg: #ffffff;
  --success: #22c55e;
  --danger: #ef4444;
}
* { box-sizing: border-box; }
html, body { margin: 0; height: 100%; background: var(--bg); color: var(--text); font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Microsoft YaHei", sans-serif; font-size: 14px; }
body { display: flex; flex-direction: column; overflow: hidden; }
header { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 10px 14px; background: var(--surface); border-bottom: 1px solid var(--border); flex-shrink: 0; }
.brand { display: flex; align-items: center; gap: 8px; min-width: 0; }
.dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); flex-shrink: 0; }
.dot.on { background: var(--success); box-shadow: 0 0 0 3px rgba(34,197,94,.22); }
.title { font-weight: 700; font-size: 14.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.head-right { display: flex; align-items: center; gap: 6px; flex-shrink: 0; }
.tabs { display: flex; gap: 4px; background: var(--bg); padding: 3px; border-radius: 9px; border: 1px solid var(--border); }
.tab { border: 0; background: transparent; color: var(--muted); padding: 5px 10px; border-radius: 6px; font-size: 12px; font-weight: 600; cursor: pointer; }
.tab.active { background: var(--primary); color: var(--primary-fg); }
.nick-bar { display: flex; align-items: center; gap: 8px; padding: 7px 14px; background: var(--surface); border-bottom: 1px solid var(--border); font-size: 12px; color: var(--muted); flex-shrink: 0; overflow-x: auto; }
.room-pill { border: 1px solid var(--border); background: var(--subtle); color: var(--text); border-radius: 999px; padding: 3px 10px; font-size: 12px; cursor: pointer; white-space: nowrap; }
.room-pill.active { border-color: var(--primary); background: rgba(59,130,246,.2); color: #93c5fd; }
.nick-input { margin-left: auto; width: 110px; padding: 4px 8px; border-radius: 6px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font-size: 12px; }
.user-chip { margin-left: auto; display: none; align-items: center; gap: 6px; padding: 3px 9px; border-radius: 999px; background: rgba(59,130,246,.16); color: #93c5fd; font-size: 12px; white-space: nowrap; }
.logout-btn { border: 0; background: transparent; color: #f87171; font-size: 11.5px; cursor: pointer; padding: 0 2px; font-weight: 600; }
.member-bar { display: flex; align-items: center; gap: 6px; padding: 5px 14px; background: rgba(20,24,33,.72); border-bottom: 1px solid var(--border); font-size: 11.5px; color: var(--muted); flex-shrink: 0; overflow-x: auto; white-space: nowrap; }
.m-pill { display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px; background: var(--subtle); border: 1px solid var(--border); color: var(--text); font-size: 11px; }
.m-pill.off { opacity: .52; color: var(--muted); }
.m-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--muted); flex-shrink: 0; }
.m-dot.on { background: var(--success); }
.conn-badge { font-size: 11px; color: var(--muted); white-space: nowrap; }
.conn-badge.on { color: var(--success); }
.conn-badge.off { color: #f87171; }
main { flex: 1; min-height: 0; display: flex; flex-direction: column; overflow: hidden; }
.view { flex: 1; min-height: 0; display: none; flex-direction: column; }
.view.active { display: flex; }
.feed { flex: 1; overflow-y: auto; padding: 12px 14px; display: flex; flex-direction: column; gap: 10px; }
.msg { max-width: 86%; display: flex; flex-direction: column; gap: 4px; align-self: flex-start; }
.msg.mine { align-self: flex-end; }
.msg-meta { font-size: 11px; color: var(--muted); display: flex; gap: 6px; align-items: center; }
.msg.mine .msg-meta { justify-content: flex-end; }
.bubble { padding: 9px 12px; border-radius: 12px; background: var(--surface); border: 1px solid var(--border); word-break: break-word; white-space: pre-wrap; line-height: 1.5; }
.msg.mine .bubble { background: #1d4ed8; border-color: #2563eb; color: #fff; }
.bubble a { color: #93c5fd; text-decoration: underline; }
.msg-img { max-width: 240px; max-height: 240px; border-radius: 8px; display: block; cursor: pointer; margin-top: 4px; background: #000; }
.file-card { display: flex; align-items: center; gap: 10px; padding: 8px 10px; border-radius: 9px; background: rgba(0,0,0,.22); margin-top: 4px; text-decoration: none; color: inherit; }
.file-name { font-weight: 600; font-size: 13px; word-break: break-all; }
.file-size { font-size: 11.5px; opacity: .78; }
.msg-actions { display: flex; gap: 8px; }
.mini-btn { border: 0; background: transparent; color: var(--muted); font-size: 11.5px; cursor: pointer; padding: 0; }
.mini-btn:hover { color: var(--text); }
.composer { padding: 10px 12px; background: var(--surface); border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 8px; flex-shrink: 0; }
.composer-row { display: flex; gap: 8px; align-items: flex-end; }
textarea { flex: 1; resize: none; min-height: 38px; max-height: 110px; padding: 9px 11px; border-radius: 10px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font: inherit; }
.btn { border: 1px solid var(--border); background: var(--subtle); color: var(--text); padding: 8px 13px; border-radius: 9px; font-weight: 600; font-size: 13px; cursor: pointer; white-space: nowrap; }
.btn.primary { background: var(--primary); border-color: var(--primary); color: #fff; }
.btn:disabled { opacity: .55; cursor: not-allowed; }
.progress-wrap { height: 6px; background: var(--bg); border-radius: 999px; overflow: hidden; display: none; }
.progress-bar { height: 100%; width: 0%; background: var(--success); transition: width .12s; }
.folders-wrap { flex: 1; overflow-y: auto; padding: 12px 14px; display: flex; flex-direction: column; gap: 12px; }
.card { background: var(--surface); border: 1px solid var(--border); border-radius: 12px; padding: 12px; display: flex; flex-direction: column; gap: 10px; }
.row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
select { flex: 1; min-width: 150px; padding: 8px 10px; border-radius: 8px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font: inherit; }
.crumbs { display: flex; gap: 6px; flex-wrap: wrap; font-size: 12.5px; color: var(--muted); }
.crumb { color: #60a5fa; cursor: pointer; background: none; border: 0; padding: 0; font: inherit; }
.file-list { display: flex; flex-direction: column; }
.file-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 6px; border-bottom: 1px solid var(--border); }
.file-row:last-child { border-bottom: 0; }
.file-left { min-width: 0; flex: 1; display: flex; flex-direction: column; gap: 2px; }
.file-link { color: var(--text); text-decoration: none; font-weight: 500; word-break: break-all; cursor: pointer; background: none; border: 0; padding: 0; text-align: left; font: inherit; }
.file-link.dir { color: #93c5fd; }
.file-sub { font-size: 11.5px; color: var(--muted); }
.empty { text-align: center; color: var(--muted); padding: 36px 12px; font-size: 13px; }
.overlay { position: fixed; inset: 0; background: rgba(0,0,0,.78); display: none; align-items: center; justify-content: center; padding: 20px; z-index: 50; }
.overlay.open { display: flex; }
.auth-card { width: min(350px, 100%); background: var(--surface); border: 1px solid var(--border); border-radius: 14px; padding: 22px; display: flex; flex-direction: column; gap: 12px; }
.auth-card h2 { margin: 0; font-size: 17px; }
.auth-card p { margin: 0; font-size: 12.5px; color: var(--muted); }
.auth-card input { width: 100%; padding: 10px 12px; border-radius: 8px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font-size: 14.5px; }
.toast { position: fixed; bottom: 72px; left: 50%; transform: translateX(-50%); padding: 7px 14px; border-radius: 8px; background: #1e293b; border: 1px solid var(--border); color: var(--text); font-size: 12.5px; z-index: 60; display: none; }
.toast.show { display: block; }
</style>
</head>
<body>
<header>
  <div class="brand">
    <span id="wsDot" class="dot"></span>
    <span id="hostTitle" class="title">局域网互传台</span>
    <span id="connStatus" class="conn-badge">连接中…</span>
  </div>
  <div class="head-right">
    <div class="tabs">
      <button id="tabChat" class="tab active" type="button">互传聊天</button>
      <button id="tabFolders" class="tab" type="button">共享文件夹</button>
    </div>
  </div>
</header>

<div id="chatBar" class="nick-bar">
  <div id="roomList" class="row" style="gap:6px;flex-wrap:nowrap"></div>
  <input id="nickInput" class="nick-input" placeholder="我的设备名" maxlength="24" />
  <div id="userChip" class="user-chip">
    <span id="userLabel"></span>
    <button id="logoutBtn" type="button" class="logout-btn">退出</button>
  </div>
</div>

<div id="memberBar" class="member-bar"></div>

<main>
  <section id="viewChat" class="view active">
    <div id="feed" class="feed"></div>
    <div class="composer">
      <div id="chatProgWrap" class="progress-wrap"><div id="chatProgBar" class="progress-bar"></div></div>
      <div class="composer-row">
        <button id="pickFileBtn" class="btn" type="button" title="发送图片或文件">📎</button>
        <input id="chatFileInput" type="file" multiple style="display:none" />
        <textarea id="msgInput" rows="1" placeholder="输入文字或粘贴链接，点击发送…"></textarea>
        <button id="sendBtn" class="btn primary" type="button">发送</button>
      </div>
    </div>
  </section>

  <section id="viewFolders" class="view">
    <div class="folders-wrap">
      <div class="card">
        <div class="row">
          <select id="mountSelect"></select>
          <button id="mountUploadBtn" class="btn primary" type="button" style="display:none">上传文件</button>
          <input id="mountFileInput" type="file" multiple style="display:none" />
          <button id="mountZipBtn" class="btn" type="button" style="display:none">打包 ZIP</button>
        </div>
        <div id="mountProgWrap" class="progress-wrap"><div id="mountProgBar" class="progress-bar"></div></div>
        <div id="crumbs" class="crumbs"></div>
        <div id="dirList" class="file-list"></div>
      </div>
    </div>
  </section>
</main>

<div id="pinOverlay" class="overlay">
  <form id="pinForm" class="auth-card">
    <h2>请输入局域网访问码</h2>
    <div id="pinErr" style="color:#f87171;font-size:12.5px;display:none"></div>
    <input id="pinInput" type="password" placeholder="输入电脑端设置的访问码" autocomplete="off" required />
    <button class="btn primary" type="submit">进入互传台</button>
  </form>
</div>

<div id="loginOverlay" class="overlay">
  <form id="loginForm" class="auth-card">
    <h2>账号登录</h2>
    <p>当前局域网互传台已开启账号验证，请使用电脑端分配的账号登录。</p>
    <div id="loginErr" style="color:#f87171;font-size:12.5px;display:none"></div>
    <input id="loginUser" type="text" placeholder="用户名" autocomplete="username" required />
    <input id="loginPass" type="password" placeholder="密码" autocomplete="current-password" required />
    <button class="btn primary" type="submit">登录</button>
  </form>
</div>

<div id="lightbox" class="overlay" onclick="this.classList.remove('open')">
  <img id="lightboxImg" style="max-width:95vw;max-height:90vh;border-radius:10px" />
</div>

<div id="toast" class="toast"></div>

<script>
const params = new URLSearchParams(location.search);
let authMode = 'quick';
let currentUser = null;
let pin = params.get('pin') || localStorage.getItem('lan_hub_pin') || '';
let token = localStorage.getItem('lan_hub_token') || '';
if (params.get('pin')) {
  localStorage.setItem('lan_hub_pin', pin);
  try { history.replaceState(null, '', location.pathname + location.hash); } catch {}
}

let activeRoomId = 'default';
let rooms = [];
let mounts = [];
let currentMount = null;
let currentDirPath = '';
let ws = null;
let wsTimer = null;

const nickEl = document.getElementById('nickInput');
nickEl.value = localStorage.getItem('lan_hub_nick') || guessNick();
nickEl.addEventListener('change', () => {
  localStorage.setItem('lan_hub_nick', nickEl.value.trim());
  sendPresence();
});

function sendPresence() {
  if (ws && ws.readyState === WebSocket.OPEN) {
    try {
      ws.send(JSON.stringify({
        type: 'presence',
        display_name: nickEl.value.trim(),
        room_id: activeRoomId || 'default'
      }));
    } catch {}
  }
}

function renderMembers(members) {
  const bar = document.getElementById('memberBar');
  if (!bar) return;
  bar.textContent = '';
  const list = members || [];
  const onlineCnt = list.filter(m => m.online).length;
  const label = document.createElement('span');
  label.textContent = '频道成员 (' + onlineCnt + '/' + list.length + ' 在线)：';
  bar.appendChild(label);
  for (const m of list) {
    const pill = document.createElement('span');
    pill.className = 'm-pill' + (m.online ? '' : ' off');
    const dot = document.createElement('span');
    dot.className = 'm-dot' + (m.online ? ' on' : '');
    pill.appendChild(dot);
    const txt = document.createElement('span');
    txt.textContent = m.display_name + (m.is_host ? ' (主机)' : m.online ? '' : ' · 离线');
    pill.appendChild(txt);
    bar.appendChild(pill);
  }
}

async function loadRoomMembers() {
  if (!activeRoomId) {
    renderMembers([]);
    return;
  }
  try {
    const r = await apiFetch('/api/rooms/' + encodeURIComponent(activeRoomId) + '/members');
    if (r.ok) {
      const data = await r.json();
      renderMembers(data.members || []);
    }
  } catch {}
}

function guessNick() {
  const ua = navigator.userAgent || '';
  if (ua.includes('iPhone')) return 'iPhone';
  if (ua.includes('iPad')) return 'iPad';
  if (ua.includes('Android')) return 'Android 手机';
  if (ua.includes('Macintosh')) return 'Mac 电脑';
  return '局域网设备';
}

function showToast(msg) {
  const el = document.getElementById('toast');
  el.textContent = msg;
  el.classList.add('show');
  clearTimeout(el._t);
  el._t = setTimeout(() => el.classList.remove('show'), 2400);
}

function authHeaders(extra) {
  const h = Object.assign({}, extra || {});
  if (authMode === 'account' && token) h['X-Lan-Token'] = token;
  else if (pin) h['X-Lan-Pin'] = pin;
  return h;
}

function withAuth(url) {
  const sep = url.includes('?') ? '&' : '?';
  if (authMode === 'account' && token) return url + sep + 'token=' + encodeURIComponent(token);
  if (pin) return url + sep + 'pin=' + encodeURIComponent(pin);
  return url;
}

function openAuthGate() {
  if (authMode === 'account') {
    document.getElementById('pinOverlay').classList.remove('open');
    document.getElementById('loginOverlay').classList.add('open');
  } else {
    document.getElementById('loginOverlay').classList.remove('open');
    document.getElementById('pinOverlay').classList.add('open');
  }
}

async function apiFetch(url, opts) {
  const res = await fetch(url, Object.assign({}, opts, { headers: authHeaders(opts && opts.headers) }));
  if (res.status === 401) {
    openAuthGate();
    throw new Error('需要认证');
  }
  return res;
}

function updateIdentityUi() {
  const chip = document.getElementById('userChip');
  if (authMode === 'account' && currentUser) {
    nickEl.style.display = 'none';
    chip.style.display = 'inline-flex';
    document.getElementById('userLabel').textContent = currentUser.display_name || currentUser.username;
  } else {
    nickEl.style.display = 'block';
    chip.style.display = 'none';
  }
}

function setTab(name) {
  const isChat = name === 'chat';
  document.getElementById('tabChat').classList.toggle('active', isChat);
  document.getElementById('tabFolders').classList.toggle('active', !isChat);
  document.getElementById('viewChat').classList.toggle('active', isChat);
  document.getElementById('viewFolders').classList.toggle('active', !isChat);
  document.getElementById('chatBar').style.display = isChat ? 'flex' : 'none';
  document.getElementById('memberBar').style.display = isChat ? 'flex' : 'none';
  if (!isChat) loadMounts();
}

document.getElementById('tabChat').onclick = () => setTab('chat');
document.getElementById('tabFolders').onclick = () => setTab('folders');

document.getElementById('pinForm').onsubmit = async (e) => {
  e.preventDefault();
  const val = document.getElementById('pinInput').value.trim();
  const errEl = document.getElementById('pinErr');
  errEl.style.display = 'none';
  const r = await fetch('/api/auth', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ pin: val })
  });
  if (!r.ok) {
    errEl.textContent = '访问码不正确，请重试';
    errEl.style.display = 'block';
    return;
  }
  pin = val;
  localStorage.setItem('lan_hub_pin', pin);
  document.getElementById('pinOverlay').classList.remove('open');
  boot();
};

document.getElementById('loginForm').onsubmit = async (e) => {
  e.preventDefault();
  const username = document.getElementById('loginUser').value.trim();
  const password = document.getElementById('loginPass').value;
  const errEl = document.getElementById('loginErr');
  errEl.style.display = 'none';
  const r = await fetch('/api/auth', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ username, password })
  });
  const data = await r.json().catch(() => ({}));
  if (!r.ok) {
    errEl.textContent = data.message || '用户名或密码不正确';
    errEl.style.display = 'block';
    return;
  }
  token = data.token || '';
  currentUser = data.user || null;
  localStorage.setItem('lan_hub_token', token);
  document.getElementById('loginPass').value = '';
  document.getElementById('loginOverlay').classList.remove('open');
  boot();
};

document.getElementById('logoutBtn').onclick = async () => {
  try { await fetch(withAuth('/api/logout'), { method: 'POST', headers: authHeaders() }); } catch {}
  token = '';
  currentUser = null;
  localStorage.removeItem('lan_hub_token');
  if (ws) { try { ws.close(); } catch {} }
  updateIdentityUi();
  openAuthGate();
};

function renderRooms() {
  const box = document.getElementById('roomList');
  box.textContent = '';
  for (const r of rooms) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'room-pill' + (r.id === activeRoomId ? ' active' : '');
    b.textContent = r.name;
    b.onclick = () => {
      activeRoomId = r.id;
      renderRooms();
      sendPresence();
      loadMessages();
      loadRoomMembers();
    };
    box.appendChild(b);
  }
}

function appendLinkedText(container, text) {
  const re = /(https?:\/\/[^\s]+)/g;
  let last = 0;
  let m;
  while ((m = re.exec(text)) !== null) {
    if (m.index > last) container.appendChild(document.createTextNode(text.slice(last, m.index)));
    const a = document.createElement('a');
    a.href = m[0];
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.textContent = m[0];
    container.appendChild(a);
    last = m.index + m[0].length;
  }
  if (last < text.length) container.appendChild(document.createTextNode(text.slice(last)));
}

function createMessageNode(m) {
  const myName = authMode === 'account' && currentUser ? currentUser.display_name : nickEl.value.trim();
  const isMine = !m.from_host && myName && m.sender_name === myName;
  const wrap = document.createElement('div');
  wrap.className = 'msg' + (isMine ? ' mine' : '');
  wrap.dataset.id = m.id;

  const meta = document.createElement('div');
  meta.className = 'msg-meta';
  const nameSpan = document.createElement('span');
  nameSpan.textContent = m.sender_name + ' · ' + m.time_label;
  meta.appendChild(nameSpan);
  wrap.appendChild(meta);

  const bubble = document.createElement('div');
  bubble.className = 'bubble';

  if (m.text) {
    const textDiv = document.createElement('div');
    appendLinkedText(textDiv, m.text);
    bubble.appendChild(textDiv);
  }

  if (m.attachment) {
    const att = m.attachment;
    const rawUrl = withAuth(att.url);
    const dlUrl = withAuth(att.url + '?download=1');
    if (att.is_image) {
      const img = document.createElement('img');
      img.className = 'msg-img';
      img.src = rawUrl;
      img.alt = att.filename;
      img.onclick = () => {
        document.getElementById('lightboxImg').src = rawUrl;
        document.getElementById('lightbox').classList.add('open');
      };
      bubble.appendChild(img);
    }
    const card = document.createElement('a');
    card.className = 'file-card';
    card.href = dlUrl;
    card.download = att.filename;
    const icon = document.createElement('span');
    icon.textContent = att.is_image ? '🖼️' : '📄';
    const info = document.createElement('div');
    const fn = document.createElement('div');
    fn.className = 'file-name';
    fn.textContent = att.filename;
    const fs = document.createElement('div');
    fs.className = 'file-size';
    fs.textContent = att.size_label + ' · 点击下载';
    info.appendChild(fn);
    info.appendChild(fs);
    card.appendChild(icon);
    card.appendChild(info);
    bubble.appendChild(card);
  }

  wrap.appendChild(bubble);

  if (m.text) {
    const actions = document.createElement('div');
    actions.className = 'msg-actions';
    const copyBtn = document.createElement('button');
    copyBtn.type = 'button';
    copyBtn.className = 'mini-btn';
    copyBtn.textContent = '复制文字';
    copyBtn.onclick = async () => {
      try {
        await navigator.clipboard.writeText(m.text);
        showToast('已复制');
      } catch {
        const ta = document.createElement('textarea');
        ta.value = m.text;
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        ta.remove();
        showToast('已复制');
      }
    };
    actions.appendChild(copyBtn);
    wrap.appendChild(actions);
  }
  return wrap;
}

async function loadMessages() {
  if (!activeRoomId) {
    const feed = document.getElementById('feed');
    feed.textContent = '';
    const em = document.createElement('div');
    em.className = 'empty';
    em.textContent = '当前账号暂无可见频道，请联系主机管理员分配频道权限。';
    feed.appendChild(em);
    return;
  }
  const r = await apiFetch('/api/rooms/' + encodeURIComponent(activeRoomId) + '/messages');
  if (!r.ok) return;
  const data = await r.json();
  const feed = document.getElementById('feed');
  feed.textContent = '';
  const list = data.messages || [];
  if (!list.length) {
    const empty = document.createElement('div');
    empty.className = 'empty';
    empty.textContent = '暂无记录。在下方输入文字或点击 📎 发送图片和文件，电脑端会实时收到。';
    feed.appendChild(empty);
    return;
  }
  for (const m of list) feed.appendChild(createMessageNode(m));
  feed.scrollTop = feed.scrollHeight;
}

async function sendText() {
  if (!activeRoomId) return;
  const input = document.getElementById('msgInput');
  const text = input.value.trim();
  if (!text) return;
  const btn = document.getElementById('sendBtn');
  btn.disabled = true;
  try {
    const r = await apiFetch('/api/rooms/' + encodeURIComponent(activeRoomId) + '/messages', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text, sender_name: nickEl.value.trim() })
    });
    if (r.ok) {
      input.value = '';
    } else {
      showToast('发送失败');
    }
  } finally {
    btn.disabled = false;
  }
}

document.getElementById('sendBtn').onclick = sendText;
document.getElementById('msgInput').addEventListener('keydown', (e) => {
  if (e.key === 'Enter' && !e.shiftKey) {
    e.preventDefault();
    sendText();
  }
});
document.addEventListener('paste', (e) => {
  if (!activeRoomId || !document.getElementById('viewChat').classList.contains('active')) return;
  const cd = e.clipboardData;
  if (!cd) return;
  const files = [];
  if (cd.items) {
    for (const item of Array.from(cd.items)) {
      if (item.kind === 'file') {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
  }
  if (!files.length && cd.files && cd.files.length) {
    for (const f of Array.from(cd.files)) files.push(f);
  }
  if (files.length) {
    e.preventDefault();
    uploadWithProgress('/api/rooms/' + encodeURIComponent(activeRoomId) + '/upload', files, 'chatProgWrap', 'chatProgBar');
  }
});

function uploadWithProgress(url, files, progWrapId, progBarId, onDone) {
  if (!files || !files.length) return;
  const fd = new FormData();
  fd.append('sender_name', nickEl.value.trim());
  for (const f of files) fd.append('file', f, f.name);
  const xhr = new XMLHttpRequest();
  const wrap = document.getElementById(progWrapId);
  const bar = document.getElementById(progBarId);
  wrap.style.display = 'block';
  bar.style.width = '0%';
  xhr.open('POST', withAuth(url));
  const hdrs = authHeaders();
  for (const k of Object.keys(hdrs)) xhr.setRequestHeader(k, hdrs[k]);
  xhr.upload.onprogress = (ev) => {
    if (ev.lengthComputable) bar.style.width = Math.round((ev.loaded / ev.total) * 100) + '%';
  };
  xhr.onload = () => {
    wrap.style.display = 'none';
    if (xhr.status >= 200 && xhr.status < 300) {
      showToast('上传成功');
      onDone && onDone();
    } else if (xhr.status === 401) {
      openAuthGate();
    } else {
      let msg = '上传失败 (' + xhr.status + ')';
      try { msg = JSON.parse(xhr.responseText).message || msg; } catch {}
      showToast(msg);
    }
  };
  xhr.onerror = () => {
    wrap.style.display = 'none';
    showToast('网络中断，上传失败');
  };
  xhr.send(fd);
}

document.getElementById('pickFileBtn').onclick = () => document.getElementById('chatFileInput').click();
document.getElementById('chatFileInput').onchange = (e) => {
  if (!activeRoomId) return;
  uploadWithProgress('/api/rooms/' + encodeURIComponent(activeRoomId) + '/upload', e.target.files, 'chatProgWrap', 'chatProgBar');
  e.target.value = '';
};

async function loadMounts() {
  const r = await apiFetch('/api/mounts');
  if (!r.ok) return;
  const data = await r.json();
  mounts = data.mounts || [];
  const sel = document.getElementById('mountSelect');
  sel.textContent = '';
  if (!mounts.length) {
    const o = document.createElement('option');
    o.value = '';
    o.textContent = '暂无可访问的共享文件夹';
    sel.appendChild(o);
    document.getElementById('mountUploadBtn').style.display = 'none';
    document.getElementById('mountZipBtn').style.display = 'none';
    document.getElementById('crumbs').textContent = '';
    const dl = document.getElementById('dirList');
    dl.textContent = '';
    const em = document.createElement('div');
    em.className = 'empty';
    em.textContent = '电脑端添加并对当前账号开放共享目录后，这里即可浏览下载或上传。';
    dl.appendChild(em);
    return;
  }
  const hashMount = location.hash.startsWith('#folder/') ? location.hash.slice('#folder/'.length) : '';
  for (const m of mounts) {
    const o = document.createElement('option');
    o.value = m.id;
    o.textContent = m.name;
    sel.appendChild(o);
  }
  if (hashMount && mounts.some(m => m.id === hashMount)) sel.value = hashMount;
  else if (currentMount && mounts.some(m => m.id === currentMount.id)) sel.value = currentMount.id;
  await loadDir('');
}

document.getElementById('mountSelect').onchange = () => loadDir('');

async function loadDir(path) {
  const id = document.getElementById('mountSelect').value;
  if (!id) return;
  currentDirPath = path;
  currentMount = mounts.find(m => m.id === id) || null;
  const r = await apiFetch('/api/mounts/' + encodeURIComponent(id) + '/files?path=' + encodeURIComponent(path));
  if (!r.ok) { showToast('无权读取目录'); return; }
  const data = await r.json();
  document.getElementById('mountUploadBtn').style.display = data.allow_upload ? 'inline-block' : 'none';
  document.getElementById('mountZipBtn').style.display = data.allow_read ? 'inline-block' : 'none';

  const crumbs = document.getElementById('crumbs');
  crumbs.textContent = '';
  (data.breadcrumbs || []).forEach((c, idx) => {
    if (idx > 0) crumbs.appendChild(document.createTextNode('/'));
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'crumb';
    b.textContent = c.name;
    b.onclick = () => loadDir(c.path);
    crumbs.appendChild(b);
  });

  const list = document.getElementById('dirList');
  list.textContent = '';
  if (!data.allow_read) {
    const em = document.createElement('div');
    em.className = 'empty';
    em.textContent = '此目录为「仅允许上传」收件模式，点击上方「上传文件」即可传到电脑。';
    list.appendChild(em);
    return;
  }
  const entries = data.entries || [];
  if (!entries.length) {
    const em = document.createElement('div');
    em.className = 'empty';
    em.textContent = '空目录';
    list.appendChild(em);
    return;
  }
  for (const e of entries) {
    const row = document.createElement('div');
    row.className = 'file-row';
    const left = document.createElement('div');
    left.className = 'file-left';
    if (e.is_dir) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'file-link dir';
      btn.textContent = '📁 ' + e.name;
      btn.onclick = () => loadDir(e.path);
      left.appendChild(btn);
    } else {
      const a = document.createElement('a');
      a.className = 'file-link';
      a.href = withAuth('/api/mounts/' + encodeURIComponent(id) + '/content?path=' + encodeURIComponent(e.path));
      a.download = e.name;
      a.textContent = (e.is_image ? '🖼️ ' : '📄 ') + e.name;
      left.appendChild(a);
    }
    const sub = document.createElement('div');
    sub.className = 'file-sub';
    sub.textContent = e.size_label + ' · ' + e.modified;
    left.appendChild(sub);
    row.appendChild(left);

    if (!e.is_dir && e.is_image) {
      const prevBtn = document.createElement('button');
      prevBtn.type = 'button';
      prevBtn.className = 'btn';
      prevBtn.style.padding = '4px 9px';
      prevBtn.style.fontSize = '12px';
      prevBtn.textContent = '预览';
      prevBtn.onclick = () => {
        document.getElementById('lightboxImg').src = withAuth('/api/mounts/' + encodeURIComponent(id) + '/content?preview=1&path=' + encodeURIComponent(e.path));
        document.getElementById('lightbox').classList.add('open');
      };
      row.appendChild(prevBtn);
    }
    list.appendChild(row);
  }
}

document.getElementById('mountUploadBtn').onclick = () => document.getElementById('mountFileInput').click();
document.getElementById('mountFileInput').onchange = (e) => {
  const id = document.getElementById('mountSelect').value;
  if (!id) return;
  uploadWithProgress('/api/mounts/' + encodeURIComponent(id) + '/upload?path=' + encodeURIComponent(currentDirPath), e.target.files, 'mountProgWrap', 'mountProgBar', () => loadDir(currentDirPath));
  e.target.value = '';
};
document.getElementById('mountZipBtn').onclick = () => {
  const id = document.getElementById('mountSelect').value;
  if (!id) return;
  location.href = withAuth('/api/mounts/' + encodeURIComponent(id) + '/zip?path=' + encodeURIComponent(currentDirPath));
};

function connectWs() {
  if (ws) { try { ws.close(); } catch {} }
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const qs = '&name=' + encodeURIComponent(nickEl.value.trim()) + '&room=' + encodeURIComponent(activeRoomId || 'default');
  const baseWs = withAuth(proto + '//' + location.host + '/ws');
  const wsUrl = baseWs + (baseWs.includes('?') ? qs : '?' + qs.slice(1));
  ws = new WebSocket(wsUrl);
  const dot = document.getElementById('wsDot');
  const connStatus = document.getElementById('connStatus');
  ws.onopen = () => {
    dot.classList.add('on');
    connStatus.textContent = '在线';
    connStatus.className = 'conn-badge on';
    sendPresence();
    loadRoomMembers();
  };
  ws.onclose = () => {
    dot.classList.remove('on');
    connStatus.textContent = '已断开';
    connStatus.className = 'conn-badge off';
    clearTimeout(wsTimer);
    wsTimer = setTimeout(() => {
      if (!document.getElementById('loginOverlay').classList.contains('open') && !document.getElementById('pinOverlay').classList.contains('open')) {
        connectWs();
      }
    }, 2200);
  };
  ws.onmessage = (ev) => {
    let msg;
    try { msg = JSON.parse(ev.data); } catch { return; }
    if (msg.type === 'session_revoked') {
      token = '';
      currentUser = null;
      localStorage.removeItem('lan_hub_token');
      showToast('您的会话已被管理员下线，请重新登录');
      updateIdentityUi();
      openAuthGate();
      return;
    }
    if (msg.type === 'config_updated') {
      boot();
      return;
    }
    if (msg.type === 'peers') {
      loadRoomMembers();
      return;
    }
    if (msg.type === 'message' && msg.payload && msg.payload.room_id === activeRoomId) {
      const feed = document.getElementById('feed');
      const empty = feed.querySelector('.empty');
      if (empty) empty.remove();
      if (!feed.querySelector('[data-id="' + msg.payload.id + '"]')) {
        feed.appendChild(createMessageNode(msg.payload));
        feed.scrollTop = feed.scrollHeight;
      }
    } else if (msg.type === 'message_deleted' || msg.type === 'room_cleared') {
      loadMessages();
    } else if (msg.type === 'rooms_updated') {
      loadInfo().then(loadMessages);
    } else if (msg.type === 'mounts_updated' && document.getElementById('viewFolders').classList.contains('active')) {
      loadMounts();
    }
  };
}

async function loadInfo() {
  const r = await apiFetch('/api/info?room=' + encodeURIComponent(activeRoomId || 'default'));
  if (!r.ok) return;
  const info = await r.json();
  authMode = info.auth_mode || authMode;
  currentUser = info.user || currentUser;
  updateIdentityUi();
  document.getElementById('hostTitle').textContent = (info.host_name || '局域网互传台') + ' · 互传';
  rooms = info.rooms || [];
  if (!rooms.some(x => x.id === activeRoomId)) activeRoomId = rooms.length ? rooms[0].id : '';
  renderRooms();
  renderMembers(info.room_members || []);
}

async function boot() {
  const auth = await fetch(withAuth('/api/auth'), { headers: authHeaders() }).then(r => r.json());
  authMode = auth.auth_mode || 'quick';
  currentUser = auth.user || null;
  updateIdentityUi();
  if (!auth.authorized) {
    openAuthGate();
    return;
  }
  document.getElementById('pinOverlay').classList.remove('open');
  document.getElementById('loginOverlay').classList.remove('open');
  await loadInfo();
  await loadMessages();
  connectWs();
  if (location.hash.startsWith('#folder/')) setTab('folders');
}

boot();
</script>
</body>
</html>"##;
