// SPDX-License-Identifier: GPL-3.0-only
'use strict';

const tauri = window.__TAURI__;
const invokeCmd = (cmd, args = {}) => tauri.core.invoke(cmd, args);
const listenEvt = (event, handler) => tauri.event.listen(event, (e) => handler(e.payload));

const $ = (id) => document.getElementById(id);
const app = $('app');
const DEFAULT_ASPECT = 1206 / 2622;
const PAGE_TITLES = { mirror: '实时预览', settings: '设置', about: '关于' };

const state = {
  page: 'mirror',
  fullscreen: false,
  devices: [],
  selected: null,
  kernel: { phase: 'init', message: '正在启动', streaming: false, busy: true, canStart: false, canStop: false, canSelect: false, recovering: false, compatibilityMode: false, mediaActive: false, mediaLabel: null },
  stats: null,
  update: null,
  aspect: DEFAULT_ASPECT,
  volume: 65,
  mute: false,
};

function svgUse(id) { return `<svg><use href="#${id}"/></svg>`; }
function escapeHtml(text) { return String(text ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c])); }

function toast(text, level = 'info', options = {}) {
  const host = $('toasts');
  const node = document.createElement('div');
  const icon = level === 'success' ? 'i-check' : (level === 'error' || level === 'warning') ? 'i-alert' : 'i-info';
  node.className = `toast ${level}`;
  node.innerHTML = `${svgUse(icon)}<span>${escapeHtml(text)}</span>`;
  if (options.onClick) { node.style.cursor = 'pointer'; node.addEventListener('click', options.onClick); }
  host.appendChild(node);
  while (host.children.length > 3) host.firstChild.remove();
  setTimeout(() => { node.classList.add('leave'); setTimeout(() => node.remove(), 220); }, options.duration || (level === 'error' ? 6000 : 3600));
}

async function call(method, params = {}) {
  try { return await invokeCmd('kernel_invoke', { method, params }); }
  catch (error) { toast(String(error), 'error'); throw error; }
}

function mediaActive() { return Boolean(state.kernel.mediaActive || (window.ICastMedia && ICastMedia.isActive())); }
function presenting() { return Boolean(state.kernel.streaming || mediaActive()); }

function renderDevices() {
  const { devices, selected, kernel: k } = state;
  $('deviceCount').textContent = devices.length;
  const host = $('devices');
  const mediaBanner = mediaActive() && !k.streaming
    ? `<div class="media-session">${svgUse('i-film')}<div class="meta"><b>${escapeHtml(k.mediaLabel || '视频流')}</b><span>正在播放</span></div><span class="conn-chip media">${svgUse('i-film')}<span>视频流</span></span></div>`
    : '';
  if (!devices.length) {
    host.innerHTML = `${mediaBanner}<div class="empty">
      <div class="empty-icons">
        <span class="wired" title="USB 有线">${svgUse('i-usb')}</span>
        <span class="wireless" title="AirPlay 无线">${svgUse('i-airplay')}</span>
      </div>
      <div>等待有线或无线设备</div>
    </div>`;
    return;
  }
  const canPick = Boolean(k.canSelect || (k.mediaActive && !k.busy && !k.recovering));
  host.innerHTML = mediaBanner + devices.map((d) => {
    const isSelected = d.udid === selected;
    const live = isSelected && k.streaming && !k.mediaActive;
    const kind = d.wireless ? 'wireless' : 'wired';
    const icon = d.wireless ? 'i-airplay' : 'i-usb';
    const label = live ? '投屏中' : (d.wireless ? '无线' : '有线');
    const tip = d.wireless ? 'AirPlay 无线连接' : 'USB 有线连接';
    const detail = [d.modelName, d.ios && 'iOS ' + d.ios].filter(Boolean).join(' ');
    return `<button class="device${isSelected ? ' selected' : ''}${live ? ' streaming' : ''}" data-udid="${escapeHtml(d.udid)}" aria-pressed="${isSelected}" ${canPick ? '' : 'disabled'}>
      <div class="avatar">${svgUse('i-phone')}</div>
      <div class="meta"><b>${escapeHtml(d.name || d.modelName)}</b><span>${escapeHtml(detail)}</span></div>
      <span class="conn-chip ${kind}" title="${tip}">${svgUse(icon)}<span>${label}</span></span>
    </button>`;
  }).join('');
}

function tone(k) {
  if (k.phase === 'streaming' || k.ready) return 'ok';
  if (k.phase === 'error') return 'bad';
  if (k.recovering) return 'info';
  if (['starting', 'preparing', 'stopping', 'init'].includes(k.phase)) return 'busy';
  return '';
}

function receiverTone(k) {
  if (k.ready) return 'ok';
  if (k.receiverError) return 'bad';
  if (k.receiver || k.phase === 'init') return 'busy';
  return '';
}

function stateIcon(k) {
  if (k.mediaActive) return '#i-film';
  if (k.streaming) return k.activeWireless ? '#i-airplay' : '#i-usb';
  if (k.phase === 'error') return '#i-alert';
  if (k.recovering || ['starting', 'preparing', 'stopping', 'init'].includes(k.phase)) return '#i-loader';
  if (k.ready) return '#i-radio';
  return '#i-cast';
}

function renderState() {
  const k = state.kernel;
  const media = mediaActive();
  const liveView = Boolean(k.streaming || media);
  $('stateText').textContent = k.recovering ? '设备恢复中' : (media ? (k.mediaLabel || '正在播放视频流') : k.message);
  $('stateGlyph').setAttribute('href', media ? '#i-film' : stateIcon(k));
  $('stateChip').dataset.tone = media ? 'ok' : tone(k);
  $('stateChip').title = $('stateText').textContent;

  const compat = Boolean(k.compatibilityMode);
  $('receiver').dataset.tone = receiverTone(k);
  $('receiver').title = k.receiverError || (k.ready ? `${compat ? 'AirPlay 仅镜像' : 'AirPlay 广播中'}：${k.receiverName || 'iCast'}` : '正在开启无线广播');
  document.querySelector('.receiver-head').textContent = compat ? 'AirPlay 仅镜像' : 'AirPlay 广播';
  $('receiverLabel').textContent = $('receiverLabel').title = k.receiverName || 'iCast';
  $('receiverAction').disabled = Boolean(k.streaming || k.busy);
  $('profile').disabled = $('receiverName').disabled = Boolean(k.streaming || k.busy);
  $('compatibilityMode').checked = compat;
  $('compatibilityMode').disabled = Boolean(k.streaming || k.busy);

  const showUsbRow = !k.streaming && (k.recovering || k.needsSupport);
  $('usbRow').hidden = !showUsbRow;
  if (showUsbRow) {
    $('usbLabel').textContent = k.recovering ? 'USB 设备' : 'Apple USB 支持';
    $('driverState').textContent = $('driverState').title = k.recovering ? '恢复中' : (k.driver || '未安装');
    $('usbSupportBtn').hidden = !k.needsSupport || k.recovering;
    $('usbSupportBtn').disabled = Boolean(k.busy || k.recovering);
  }

  $('toggle').hidden = !liveView;
  $('toggle').disabled = media ? false : !k.canStop;
  $('listFoot').hidden = !liveView && !showUsbRow;

  $('screenshot').disabled = media
    ? !(window.ICastMedia && ICastMedia.canScreenshot()) || Boolean(k.busy)
    : (!k.streaming || !state.stats?.width || k.busy);
  $('refresh').disabled = Boolean(k.busy || k.recovering || (k.streaming && !k.activeWireless));
  $('decoder').disabled = Boolean(k.streaming && !k.activeWireless) || Boolean(k.busy);
  $('frame').classList.toggle('live', liveView);
  $('mediaLayer').hidden = !media && !(window.ICastMedia && ICastMedia.isActive());
  if (!liveView) {
    state.aspect = DEFAULT_ASPECT;
    $('phGlyph').setAttribute('href', '#i-cast');
    $('phTitle').textContent = k.receiverName || 'iCast';
  } else if (media && window.ICastMedia) {
    const aspect = ICastMedia.getAspect();
    if (aspect) state.aspect = aspect;
  }
  if (media && window.ICastMedia) ICastMedia.setVolume(state.volume / 100, state.mute);
  renderDevices();
  layout();
}

function renderMediaStats(s) {
  $('screenshot').disabled = !s?.width || state.kernel.busy;
  $('statRes').textContent = s?.width ? `${s.width} × ${s.height}` : '等待视频';
  $('statFps').textContent = s?.width && s.fps != null ? `${Number(s.fps).toFixed(1)} FPS` : '—';
  $('statDecode').textContent = s?.engine || '视频流';
  $('audioState').textContent = s?.width ? '视频流' : '未播放';
}

function renderStats() {
  if (mediaActive()) {
    if (window.ICastMedia && ICastMedia.canScreenshot()) return;
    renderMediaStats({ width: 0, height: 0, fps: null, engine: '视频流' });
    return;
  }
  const s = state.stats;
  $('screenshot').disabled = !s?.width || !state.kernel.streaming || state.kernel.busy;
  if (!s) {
    $('statRes').textContent = '—'; $('statFps').textContent = '—'; $('statDecode').textContent = '—';
    $('audioState').textContent = '未播放';
    return;
  }
  $('statRes').textContent = s.width ? `${s.width} × ${s.height}${s.native ? ' 原生' : ''}` : '等待视频';
  $('statFps').textContent = s.width ? `${Number(s.fps).toFixed(1)} FPS` : '—';
  $('statDecode').textContent = state.kernel.activeWireless ? 'AirPlay' : s.decoder === '—' ? '等待解码' : `${s.decoder} ${Number(s.decodeMs).toFixed(1)}ms`;
  $('audioState').textContent = s.audio || '—';
  if (s.output) setOutputName(s.output);
  if (s.width && s.height) {
    const aspect = s.width / s.height;
    if (Math.abs(aspect - state.aspect) > 0.001) { state.aspect = aspect; layout(); }
  }
}

function renderUpdate() {
  const u = state.update;
  if (!u) return;
  const ready = u.stage === 'ready';
  const deferred = u.stage === 'deferred';
  const busy = u.stage === 'checking' || u.stage === 'downloading';

  $('updatePill').hidden = !ready;
  if (ready) {
    $('updatePillText').textContent = `v${u.latestVersion} 已就绪`;
  }

  let statusText = u.message || '';
  if (u.stage === 'downloading' && u.totalBytes > 0) {
    const pct = Math.min(100, Math.round((u.downloadedBytes / u.totalBytes) * 100));
    statusText = `正在下载 v${u.latestVersion} (${pct}%)`;
  } else if (u.stage === 'unconfigured') {
    statusText = '未配置仓库';
  } else if (u.stage === 'idle') {
    statusText = `当前 v${u.currentVersion}`;
  } else if (u.stage === 'upToDate') {
    statusText = `已是最新 (v${u.currentVersion})`;
  }
  $('updateStateText').textContent = statusText || `当前 v${u.currentVersion}`;
  $('updateCheckBtn').hidden = ready || deferred;
  $('updateCheckBtn').disabled = busy || !u.repo;
  $('updateCancelBtn').hidden = !(ready || deferred);
  $('updateRestartBtn').hidden = !(ready || deferred);
  $('updateDeferBtn').hidden = !ready;
}

function renderVolume() {
  const range = $('volume');
  range.value = state.volume;
  range.style.setProperty('--fill', `${state.volume}%`);
  range.classList.toggle('muted-range', state.mute);
  $('volumeValue').textContent = state.mute ? '静音' : `${Math.round(state.volume)}%`;
  $('muteGlyph').setAttribute('href', state.mute || state.volume === 0 ? '#i-mute' : '#i-volume');
  $('mute').title = state.mute ? '取消静音' : '静音';
}

let layoutQueued = false;
function layout() {
  if (layoutQueued) return;
  layoutQueued = true;
  requestAnimationFrame(() => { layoutQueued = false; applyLayout(); });
}

function applyLayout() {
  const stage = $('stage');
  const frame = $('frame');
  const box = stage.getBoundingClientRect();
  const liveView = presenting();
  const pad = state.fullscreen ? 0 : liveView ? 8 : Math.round(box.height * 0.105);
  const maxW = Math.max(0, box.width - pad * 2);
  const maxH = Math.max(0, box.height - pad * 2);
  let height = liveView ? maxH : Math.min(maxH, 458);
  let width = height * state.aspect;
  if (width > maxW) { width = maxW; height = width / state.aspect; }
  width = Math.floor(width); height = Math.floor(height);
  frame.style.width = `${width}px`;
  frame.style.height = `${height}px`;
  frame.style.left = `${Math.floor((box.width - width) / 2)}px`;
  frame.style.top = `${Math.floor((box.height - height) / 2)}px`;

  const rect = frame.getBoundingClientRect();
  const dpr = window.devicePixelRatio || 1;
  const border = frame.clientLeft;
  const radius = state.fullscreen ? 0 : Math.max(0, parseFloat(getComputedStyle(frame).borderTopLeftRadius) - border);
  invokeCmd('set_surface_bounds', {
    bounds: {
      x: Math.round((rect.left + border) * dpr),
      y: Math.round((rect.top + border) * dpr),
      width: Math.round((rect.width - border * 2) * dpr),
      height: Math.round((rect.height - border * 2) * dpr),
      radius: Math.round(radius * dpr),
      visible: state.page === 'mirror' && state.kernel.streaming && !mediaActive(),
    },
  }).catch(() => {});
}

new ResizeObserver(layout).observe($('stage'));
window.addEventListener('resize', layout);

function navigate(page) {
  if (state.fullscreen && page !== 'mirror') return;
  state.page = page;
  app.dataset.page = page;
  $('pageTitle').textContent = PAGE_TITLES[page];
  document.querySelectorAll('.rail-item').forEach((b) => b.classList.toggle('active', b.dataset.nav === page));
  if (page === 'about') loadAbout();
  if (page === 'settings') refreshOutputName();
  layout();
}

async function loadAbout() {
  const info = await invokeCmd('app_info');
  $('appVersion').textContent = `v${info.version}`;
  $('runtimeVersion').textContent = info.runtime;
}

async function stopSession() {
  const media = mediaActive() || (window.ICastMedia && ICastMedia.isActive());
  if (!media && !state.kernel.canStop) return;
  $('toggle').disabled = true;
  try {
    if (media) await call('media.stop');
    if (state.kernel.canStop) await call('session.stop');
  } catch { /* shown */ }
  finally { renderState(); }
}

async function screenshot() {
  try {
    if (mediaActive() || (window.ICastMedia && ICastMedia.isActive())) {
      const dataUrl = window.ICastMedia && ICastMedia.capturePng();
      if (!dataUrl) return;
      const file = await invokeCmd('save_media_screenshot', { dataUrl });
      if (file) toast('截图已保存', 'success', { onClick: () => invokeCmd('shell_reveal', { file }) });
      return;
    }
    const file = await invokeCmd('session_screenshot');
    if (file) toast('截图已保存', 'success', { onClick: () => invokeCmd('shell_reveal', { file }) });
  } catch (error) { toast(String(error), 'error'); }
}

let volumeTimer = null;
function pushVolume() {
  renderVolume();
  if (window.ICastMedia && (mediaActive() || ICastMedia.isActive())) ICastMedia.setVolume(state.volume / 100, state.mute);
  clearTimeout(volumeTimer);
  volumeTimer = setTimeout(() => call('audio.volume', { volume: state.volume, mute: state.mute }).catch(() => {}), 16);
}

function setFullscreen(value) {
  state.fullscreen = value;
  app.classList.toggle('fullscreen', value);
  layout();
}

async function hello() {
  for (let attempt = 0; attempt < 40; attempt++) {
    try {
      const info = await invokeCmd('kernel_invoke', { method: 'hello', params: {} });
      applyHello(info);
      return;
    } catch { await new Promise((r) => setTimeout(r, 250)); }
  }
  toast('无法连接投屏服务，请重新启动软件。', 'error');
}

function applyHello(info) {
  $('coreVersion').textContent = `v${info.version}`;
  const s = info.settings || {};
  state.volume = Number(s.volume ?? 65);
  state.mute = Boolean(s.mute);
  renderVolume();
  $('decoder').value = String(s.decoder ?? 1);
  $('receiverName').value = s.receiverName || 'iCast';
  $('profile').value = s.profile || 'maximum';
  $('autoUpdate').checked = s.autoUpdate !== false;
  $('updateRepo').value = s.updateRepo || '';
  $('compatibilityMode').checked = Boolean(s.compatibilityMode);
  state.kernel.compatibilityMode = Boolean(s.compatibilityMode);
  document.querySelector('.receiver-head').textContent = s.compatibilityMode ? 'AirPlay 仅镜像' : 'AirPlay 广播';
  setOutputName(info.defaultOutput);
  if (info.update) {
    state.update = info.update;
    renderUpdate();
  }
}

function setOutputName(name) {
  $('audioOutput').textContent = name || '没有可用的播放设备';
  $('audioOutput').title = name || '';
}

async function refreshOutputName() {
  try { setOutputName(await invokeCmd('kernel_invoke', { method: 'audio.output', params: {} })); } catch { /* restarting */ }
}

if (window.ICastMedia) {
  ICastMedia.bind({
    toast,
    onLayout({ aspect }) {
      if (aspect && Math.abs(aspect - state.aspect) > 0.001) { state.aspect = aspect; layout(); }
    },
    onStats: renderMediaStats,
    onRemoteVolume({ volume, mute }) {
      if (typeof volume === 'number') state.volume = Math.max(0, Math.min(100, volume));
      if (typeof mute === 'boolean') state.mute = mute;
      renderVolume();
    },
    onActive(active) {
      if (active) {
        $('mediaLayer').hidden = false;
        $('frame').classList.add('live');
        layout();
        return;
      }
      if (!state.kernel.mediaActive) { renderState(); renderStats(); }
    },
    getVolume() { return { volume: state.volume / 100, mute: state.mute }; },
  });
}

listenEvt('kernel:event', ({ event, data }) => {
  switch (event) {
    case 'state': state.kernel = data; if (data.selected !== undefined) state.selected = data.selected; renderState(); if (!data.mediaActive) renderStats(); break;
    case 'devices': state.devices = data.list || []; state.selected = data.selected; renderState(); break;
    case 'stats': state.stats = data; renderStats(); break;
    case 'update': state.update = data; renderUpdate(); break;
    case 'toast': toast(data.text, data.level); break;
    case 'media': if (window.ICastMedia) ICastMedia.handle(data); break;
    default: break;
  }
});

listenEvt('kernel:ready', () => hello());
listenEvt('kernel:status', (status) => {
  if (!status.running) {
    state.devices = []; state.selected = null;
    state.kernel = { phase: 'error', message: '服务已断开', streaming: false, canSelect: false, canStart: false, canStop: false, busy: true, compatibilityMode: Boolean(state.kernel.compatibilityMode), mediaActive: false, mediaLabel: null };
    if (window.ICastMedia) ICastMedia.stopLocal();
    state.stats = null; renderStats(); renderState();
  }
});

listenEvt('window:state', (s) => {
  $('maxGlyph').setAttribute('href', s.maximized ? '#i-restore' : '#i-max');
  $('maxButton').title = s.maximized ? '还原' : '最大化';
  if (s.fullscreen !== state.fullscreen) setFullscreen(Boolean(s.fullscreen));
});

document.querySelectorAll('.rail-item').forEach((b) => b.addEventListener('click', () => navigate(b.dataset.nav)));
document.querySelectorAll('[data-window]').forEach((b) => b.addEventListener('click', () => invokeCmd('window_control', { action: b.dataset.window })));
document.querySelector('.topbar').addEventListener('dblclick', (e) => { if (e.target.closest('.window-controls, .chip, .update-pill')) return; invokeCmd('window_control', { action: 'maximize' }); });
$('devices').addEventListener('click', (e) => {
  const item = e.target.closest('.device');
  if (!item || item.disabled) return;
  if (item.dataset.udid === state.selected && state.kernel.streaming && !state.kernel.mediaActive) return;
  call('devices.select', { udid: item.dataset.udid }).catch(() => {});
});
$('receiverAction').addEventListener('click', () => {
  navigate('settings');
  $('receiverName').focus();
});
$('usbSupportBtn').addEventListener('click', () => {
  call('usb.support').catch(() => {});
});
for (const id of ['receiverName', 'profile']) {
  const input = $(id);
  input.addEventListener('change', async () => {
    try { input.value = (await call('settings.update', { [id]: input.value }))[id]; }
    catch { input.value = state.kernel[id]; }
  });
}
$('receiverName').addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) e.currentTarget.blur(); });
$('autoUpdate').addEventListener('change', (e) => call('settings.update', { autoUpdate: Boolean(e.target.checked) }).catch(() => {}));
$('compatibilityMode').addEventListener('change', async (e) => {
  try {
    const result = await call('settings.update', { compatibilityMode: Boolean(e.target.checked) });
    if (result && typeof result.compatibilityMode === 'boolean') e.target.checked = result.compatibilityMode;
  } catch { e.target.checked = Boolean(state.kernel.compatibilityMode); }
});
$('updateRepo').addEventListener('change', async (e) => {
  try { e.target.value = (await call('settings.update', { updateRepo: e.target.value })).updateRepo; }
  catch { e.target.value = state.update?.repo || ''; }
});
$('updateRepo').addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) e.currentTarget.blur(); });
$('updateCheckBtn').addEventListener('click', () => call('update.check', { autoDownload: true }).catch(() => {}));

const restartNow = () => invokeCmd('update_restart_now').catch((err) => toast(String(err), 'error'));
const deferUpdate = () => call('update.defer').then(() => toast('将在下次重启时自动完成更新', 'info')).catch(() => {});
const cancelUpdate = () => call('update.cancel').then(() => toast('已取消待安装的更新', 'info')).catch(() => {});
$('pillRestart').addEventListener('click', restartNow);
$('updateRestartBtn').addEventListener('click', restartNow);
$('pillDefer').addEventListener('click', deferUpdate);
$('updateDeferBtn').addEventListener('click', deferUpdate);
$('updateCancelBtn').addEventListener('click', cancelUpdate);

$('notices').addEventListener('click', () => invokeCmd('open_notices').catch((err) => toast(String(err), 'error')));
$('refresh').addEventListener('click', () => call('devices.refresh').catch(() => {}));
$('toggle').addEventListener('click', stopSession);
$('screenshot').addEventListener('click', screenshot);
$('fullscreen').addEventListener('click', () => invokeCmd('window_control', { action: 'fullscreen' }));
$('stage').addEventListener('dblclick', () => invokeCmd('window_control', { action: 'fullscreen' }));
$('volume').addEventListener('input', (e) => { state.volume = Number(e.target.value); if (state.mute && state.volume > 0) state.mute = false; pushVolume(); });
$('volume').addEventListener('wheel', (e) => { e.preventDefault(); state.volume = Math.max(0, Math.min(100, state.volume + (e.deltaY < 0 ? 5 : -5))); pushVolume(); }, { passive: false });
$('mute').addEventListener('click', () => { state.mute = !state.mute; pushVolume(); });
$('decoder').addEventListener('change', (e) => call('settings.update', { decoder: Number(e.target.value) }).catch(() => {}));
window.addEventListener('keydown', (e) => {
  if (e.key === 'F11' && state.page === 'mirror') { e.preventDefault(); invokeCmd('window_control', { action: 'fullscreen' }); }
  else if (e.key === 'Escape' && state.fullscreen) { e.preventDefault(); invokeCmd('window_control', { action: 'exit-fullscreen' }); }
});

setInterval(() => { if (state.page === 'settings' && !document.hidden) refreshOutputName(); }, 2000);
for (const button of document.querySelectorAll('button[title]')) button.setAttribute('aria-label', button.title);
renderVolume();
renderState();
invokeCmd('window_state').then((s) => { if (s.fullscreen) setFullscreen(true); }).catch(() => {});
hello();
