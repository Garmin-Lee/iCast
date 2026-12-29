// SPDX-License-Identifier: GPL-3.0-only
'use strict';

(function () {
  const video = document.getElementById('mediaVideo');
  const layer = document.getElementById('mediaLayer');
  const bar = document.getElementById('mediaBar');
  const playBtn = document.getElementById('mediaPlay');
  const playGlyph = document.getElementById('mediaPlayGlyph');
  const progress = document.getElementById('mediaProgress');
  const seek = document.getElementById('mediaSeek');
  const timeLabel = document.getElementById('mediaTime');
  const liveTag = document.getElementById('mediaLive');
  const sourceLabel = document.getElementById('mediaSource');
  const closeBtn = document.getElementById('mediaClose');

  const host = {
    toast() {},
    onLayout() {},
    onStats() {},
    onRemoteVolume() {},
    onActive() {},
    getVolume() { return { volume: 0.65, mute: false }; },
  };

  let bound = false;
  const pending = [];
  let session = 0;
  let active = false;
  let commandId = 0;
  let live = false;
  let engine = '视频流';
  let hlsPlayer = null;
  let mpegtsPlayer = null;
  let pendingSeek = 0;
  let seeking = false;
  let hovering = false;
  let hideTimer = 0;
  let reportTimer = 0;
  let statsTimer = 0;
  let lastFrames = 0;
  let lastFpsAt = 0;
  let lastFps = null;
  let recoveredNet = false;
  let recoveredMedia = false;
  let fallbackUsed = false;
  let currentKind = 'mp4';
  let currentUrl = '';
  let requestedKind = 'auto';
  let tearingDown = false;

  function clamp01(value) {
    const n = Number(value);
    if (!Number.isFinite(n)) return 1;
    return Math.max(0, Math.min(1, n));
  }

  function invokeKernel(method, params) {
    const tauri = window.__TAURI__;
    if (!tauri || !tauri.core) return Promise.resolve();
    return tauri.core.invoke('kernel_invoke', { method, params: params || {} });
  }

  function formatTime(sec) {
    if (!Number.isFinite(sec) || sec < 0) return '00:00';
    const total = Math.floor(sec);
    const m = Math.floor(total / 60);
    const s = total % 60;
    return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }

  function durationValue() {
    const d = video.duration;
    return Number.isFinite(d) && d > 0 ? d : 0;
  }

  function isLiveNow() {
    if (live) return true;
    const d = video.duration;
    return !Number.isFinite(d) || d <= 0;
  }

  function kindFromType(type) {
    const ct = String(type || '').toLowerCase();
    if (!ct) return '';
    if (ct.includes('mpegurl') || ct.includes('m3u8')) return 'hls';
    if (ct.includes('flv')) return 'flv';
    if (ct.includes('mp2t') || ct.includes('mpegts')) return 'ts';
    if (ct.includes('mp4') || ct.includes('quicktime')) return 'mp4';
    return '';
  }

  function kindFromUrl(url) {
    const path = String(url || '').split('?')[0].toLowerCase();
    if (path.endsWith('.m3u8')) return 'hls';
    if (path.endsWith('.flv')) return 'flv';
    if (path.endsWith('.ts')) return 'ts';
    if (path.endsWith('.mp4') || path.endsWith('.mov') || path.endsWith('.m4v')) return 'mp4';
    return '';
  }

  async function detectKind(url) {
    try {
      const res = await fetch(url, { method: 'HEAD' });
      const hinted = String(res.headers.get('X-ICast-Kind') || '').toLowerCase();
      if (hinted === 'hls' || hinted === 'flv' || hinted === 'ts' || hinted === 'mp4') return hinted;
      const fromType = kindFromType(res.headers.get('Content-Type'));
      if (fromType) return fromType;
    } catch { /* 代理可能尚未允许 HEAD，改从地址推断 */ }
    return kindFromUrl(url) || 'mp4';
  }

  function destroyEngines() {
    tearingDown = true;
    if (hlsPlayer) {
      try { hlsPlayer.destroy(); } catch { /* ignore */ }
      hlsPlayer = null;
    }
    if (mpegtsPlayer) {
      try { mpegtsPlayer.pause(); } catch { /* ignore */ }
      try { mpegtsPlayer.unload(); } catch { /* ignore */ }
      try { mpegtsPlayer.detachMediaElement(); } catch { /* ignore */ }
      try { mpegtsPlayer.destroy(); } catch { /* ignore */ }
      mpegtsPlayer = null;
    }
    video.pause();
    video.removeAttribute('src');
    try { video.load(); } catch { /* ignore */ }
    tearingDown = false;
  }

  function showLayer(show) {
    layer.hidden = !show;
    if (!show) layer.classList.remove('paused', 'bar-visible');
  }

  function updatePlayButton() {
    const paused = video.paused || video.ended;
    playGlyph.setAttribute('href', paused ? '#i-play' : '#i-pause');
    playBtn.title = paused ? '播放' : '暂停';
    playBtn.setAttribute('aria-label', playBtn.title);
    layer.classList.toggle('paused', paused && active);
  }

  function updateProgressUi() {
    const liveNow = isLiveNow();
    progress.hidden = liveNow;
    liveTag.hidden = !liveNow;
    if (liveNow) return;
    const duration = durationValue();
    const position = Number.isFinite(video.currentTime) ? video.currentTime : 0;
    if (!seeking && duration > 0) {
      seek.value = String(Math.round((position / duration) * 1000));
      seek.style.setProperty('--fill', `${(position / duration) * 100}%`);
    }
    timeLabel.textContent = `${formatTime(position)} / ${formatTime(duration)}`;
  }

  function showBar() {
    layer.classList.add('bar-visible');
    clearTimeout(hideTimer);
    if (!video.paused && !hovering) {
      hideTimer = setTimeout(() => { if (!hovering && !video.paused) layer.classList.remove('bar-visible'); }, 2500);
    }
  }

  function estimateFps() {
    const quality = typeof video.getVideoPlaybackQuality === 'function' ? video.getVideoPlaybackQuality() : null;
    if (!quality || !Number.isFinite(quality.totalVideoFrames)) return lastFps;
    const now = performance.now();
    if (lastFpsAt && now > lastFpsAt) {
      const deltaFrames = quality.totalVideoFrames - lastFrames;
      const deltaSec = (now - lastFpsAt) / 1000;
      if (deltaSec >= 0.4 && deltaFrames >= 0) lastFps = deltaFrames / deltaSec;
    }
    lastFrames = quality.totalVideoFrames;
    lastFpsAt = now;
    return lastFps;
  }

  function emitLayout() {
    const width = video.videoWidth;
    const height = video.videoHeight;
    if (width > 0 && height > 0) host.onLayout({ aspect: width / height, width, height });
  }

  function emitStats() {
    if (!active) return;
    host.onStats({
      width: video.videoWidth || 0,
      height: video.videoHeight || 0,
      fps: estimateFps(),
      engine,
    });
  }

  function reportState() {
    if (!active) return;
    const duration = durationValue();
    const playing = !video.paused && !video.ended;
    const rate = playing ? (Number.isFinite(video.playbackRate) ? video.playbackRate : 1) : 0;
    invokeKernel('media.state', {
      commandId,
      duration,
      position: Number.isFinite(video.currentTime) ? video.currentTime : 0,
      rate,
    }).catch(() => {});
  }

  function startTimers() {
    stopTimers();
    reportTimer = setInterval(reportState, 500);
    statsTimer = setInterval(() => { updateProgressUi(); emitStats(); }, 500);
  }

  function stopTimers() {
    clearInterval(reportTimer);
    clearInterval(statsTimer);
    reportTimer = 0;
    statsTimer = 0;
  }

  function applyVolume(cmd) {
    if (cmd && typeof cmd.volume === 'number') {
      video.volume = clamp01(cmd.volume);
      host.onRemoteVolume({
        volume: Math.round(clamp01(cmd.volume) * 100),
        mute: cmd.muteSpecified ? Boolean(cmd.muted) : undefined,
      });
    } else {
      const local = host.getVolume();
      video.volume = clamp01(local.volume);
      video.muted = Boolean(local.mute);
    }
    if (cmd && cmd.muteSpecified) video.muted = Boolean(cmd.muted);
  }

  function tryPlay() {
    const playPromise = video.play();
    if (playPromise && typeof playPromise.catch === 'function') {
      playPromise.catch(() => { updatePlayButton(); showBar(); });
    }
  }

  function startNative(url, id) {
    if (id !== session) return;
    engine = currentKind === 'hls' ? 'HLS' : currentKind === 'flv' ? 'FLV' : '视频流';
    video.src = url;
    tryPlay();
  }

  function startMpegts(url, kind, isLive, id) {
    if (id !== session) return;
    if (!window.mpegts || typeof mpegts.isSupported !== 'function' || !mpegts.isSupported()) {
      startNative(url, id);
      return;
    }
    engine = kind === 'flv' ? 'FLV' : '视频流';
    const player = mpegts.createPlayer(
      { type: kind === 'flv' ? 'flv' : 'mpegts', isLive: Boolean(isLive), url },
      { enableWorker: true, liveBufferLatencyChasing: Boolean(isLive) },
    );
    mpegtsPlayer = player;
    player.on(mpegts.Events.ERROR, () => {
      if (id !== session) return;
      host.toast('视频流播放失败', 'error');
      if (!fallbackUsed) {
        fallbackUsed = true;
        destroyEngines();
        startNative(url, id);
      }
    });
    player.attachMediaElement(video);
    player.load();
    const played = player.play();
    if (played && typeof played.catch === 'function') played.catch(() => {});
  }

  function fallbackFromHls(url, isLive, id) {
    if (id !== session || fallbackUsed) return;
    fallbackUsed = true;
    destroyEngines();
    if (window.mpegts && typeof mpegts.isSupported === 'function' && mpegts.isSupported()) {
      startMpegts(url, 'ts', isLive, id);
      return;
    }
    startNative(url, id);
  }

  function startHls(url, isLive, id) {
    if (id !== session) return;
    if (!window.Hls || typeof Hls.isSupported !== 'function' || !Hls.isSupported()) {
      fallbackFromHls(url, isLive, id);
      return;
    }
    engine = 'HLS';
    recoveredNet = false;
    recoveredMedia = false;
    const hls = new Hls({
      enableWorker: true,
      lowLatencyMode: Boolean(isLive),
      maxBufferLength: isLive ? 12 : 30,
      backBufferLength: isLive ? 10 : 30,
    });
    hlsPlayer = hls;
    hls.on(Hls.Events.ERROR, (_event, data) => {
      if (id !== session || !data || !data.fatal) return;
      const details = data.details;
      if (details === Hls.ErrorDetails.MANIFEST_PARSING_ERROR || details === Hls.ErrorDetails.MANIFEST_INCOMPATIBLE_CODECS_ERROR) {
        fallbackFromHls(url, isLive, id);
        return;
      }
      if (data.type === Hls.ErrorTypes.NETWORK_ERROR && !recoveredNet) {
        recoveredNet = true;
        hls.startLoad();
        return;
      }
      if (data.type === Hls.ErrorTypes.MEDIA_ERROR && !recoveredMedia) {
        recoveredMedia = true;
        hls.recoverMediaError();
        return;
      }
      fallbackFromHls(url, isLive, id);
    });
    hls.loadSource(url);
    hls.attachMedia(video);
    tryPlay();
  }

  function startEngine(kind, url, isLive, id) {
    currentKind = kind;
    currentUrl = url;
    fallbackUsed = false;
    if (kind === 'hls') startHls(url, isLive, id);
    else if (kind === 'flv' || kind === 'ts') startMpegts(url, kind, isLive, id);
    else startNative(url, id);
  }

  async function playMedia(cmd) {
    const id = ++session;
    destroyEngines();
    stopTimers();
    active = true;
    commandId = Number(cmd.commandId) || 0;
    live = Boolean(cmd.live);
    pendingSeek = !live && Number(cmd.position) > 0.5 ? Number(cmd.position) : 0;
    lastFrames = 0;
    lastFpsAt = 0;
    lastFps = null;
    sourceLabel.textContent = cmd.sourceLabel || (live ? '直播流' : '视频流');
    showLayer(true);
    updatePlayButton();
    updateProgressUi();
    showBar();
    applyVolume(cmd);
    host.onActive(true);
    host.onStats({ width: 0, height: 0, fps: null, engine: '视频流' });

    requestedKind = String(cmd.kind || 'auto').toLowerCase();
    let kind = requestedKind;
    const url = String(cmd.proxyUrl || '');
    if (!url) {
      host.toast('视频流地址无效', 'error');
      stopMedia(false);
      return;
    }
    if (kind === 'auto') kind = await detectKind(url);
    if (id !== session) return;
    startEngine(kind, url, live, id);
    startTimers();
    reportState();
  }

  function stopMedia(notifyKernel) {
    session += 1;
    stopTimers();
    destroyEngines();
    active = false;
    pendingSeek = 0;
    seeking = false;
    live = false;
    showLayer(false);
    host.onActive(false);
    if (notifyKernel) invokeKernel('media.stop', {}).catch((error) => host.toast(String(error), 'error'));
  }

  function handle(cmd) {
    if (!cmd || !cmd.action) return;
    if (!bound) { pending.push(cmd); return; }
    switch (cmd.action) {
      case 'play':
        playMedia(cmd);
        break;
      case 'stop':
        stopMedia(false);
        break;
      case 'pause':
        if (cmd.commandId != null) commandId = Number(cmd.commandId) || commandId;
        video.pause();
        reportState();
        break;
      case 'resume':
        if (cmd.commandId != null) commandId = Number(cmd.commandId) || commandId;
        tryPlay();
        reportState();
        break;
      case 'seek':
        if (cmd.commandId != null) commandId = Number(cmd.commandId) || commandId;
        if (Number.isFinite(Number(cmd.position))) video.currentTime = Math.max(0, Number(cmd.position));
        updateProgressUi();
        reportState();
        break;
      case 'volume':
        if (cmd.commandId != null) commandId = Number(cmd.commandId) || commandId;
        applyVolume(cmd);
        break;
      default:
        break;
    }
  }

  video.addEventListener('loadedmetadata', () => {
    if (pendingSeek > 0.5 && !live) {
      try { video.currentTime = pendingSeek; } catch { /* ignore */ }
      pendingSeek = 0;
    }
    emitLayout();
    updateProgressUi();
    emitStats();
    reportState();
  });
  video.addEventListener('resize', () => { emitLayout(); emitStats(); });
  video.addEventListener('play', () => { updatePlayButton(); showBar(); reportState(); });
  video.addEventListener('pause', () => { updatePlayButton(); showBar(); reportState(); });
  video.addEventListener('seeked', () => { updateProgressUi(); reportState(); });
  video.addEventListener('ended', () => { updatePlayButton(); showBar(); reportState(); });
  video.addEventListener('timeupdate', updateProgressUi);
  video.addEventListener('error', () => {
    if (tearingDown || !active || fallbackUsed || !currentUrl) return;
    if (hlsPlayer || mpegtsPlayer) return;
    if (currentKind === 'mp4' && requestedKind !== 'auto') {
      host.toast('视频流播放失败', 'error');
      return;
    }
    fallbackUsed = true;
    destroyEngines();
    if (window.Hls && typeof Hls.isSupported === 'function' && Hls.isSupported()) {
      startHls(currentUrl, live, session);
      return;
    }
    if (window.mpegts && typeof mpegts.isSupported === 'function' && mpegts.isSupported()) {
      startMpegts(currentUrl, 'ts', live, session);
      return;
    }
    host.toast('视频流播放失败', 'error');
  });
  video.addEventListener('click', () => {
    if (!active) return;
    if (video.paused) tryPlay();
    else video.pause();
  });

  layer.addEventListener('mouseenter', () => { hovering = true; showBar(); });
  layer.addEventListener('mousemove', () => { hovering = true; showBar(); });
  layer.addEventListener('mouseleave', () => {
    hovering = false;
    if (!video.paused) {
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => { if (!hovering && !video.paused) layer.classList.remove('bar-visible'); }, 2500);
    }
  });

  playBtn.addEventListener('click', (event) => {
    event.stopPropagation();
    if (video.paused) tryPlay();
    else video.pause();
  });
  closeBtn.addEventListener('click', (event) => {
    event.stopPropagation();
    stopMedia(true);
  });
  bar.addEventListener('click', (event) => event.stopPropagation());
  bar.addEventListener('dblclick', (event) => event.stopPropagation());

  seek.addEventListener('pointerdown', () => { seeking = true; });
  window.addEventListener('pointerup', () => { seeking = false; });
  window.addEventListener('pointercancel', () => { seeking = false; });
  seek.addEventListener('input', () => {
    const duration = durationValue();
    if (duration <= 0) return;
    const ratio = Number(seek.value) / 1000;
    seek.style.setProperty('--fill', `${ratio * 100}%`);
    timeLabel.textContent = `${formatTime(ratio * duration)} / ${formatTime(duration)}`;
  });
  seek.addEventListener('change', () => {
    const duration = durationValue();
    seeking = false;
    if (duration <= 0) return;
    video.currentTime = (Number(seek.value) / 1000) * duration;
    reportState();
  });

  video.crossOrigin = 'anonymous';

  window.ICastMedia = {
    bind(next) {
      Object.assign(host, next || {});
      bound = true;
      pending.splice(0).forEach(handle);
    },
    handle,
    setVolume(volume, mute) {
      video.volume = clamp01(volume);
      video.muted = Boolean(mute);
    },
    capturePng() {
      if (!video.videoWidth || !video.videoHeight) return null;
      const canvas = document.createElement('canvas');
      canvas.width = video.videoWidth;
      canvas.height = video.videoHeight;
      const ctx = canvas.getContext('2d');
      ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
      return canvas.toDataURL('image/png');
    },
    canScreenshot() { return active && video.videoWidth > 0; },
    getAspect() {
      return video.videoWidth > 0 && video.videoHeight > 0 ? video.videoWidth / video.videoHeight : 0;
    },
    isActive() { return active; },
    stopLocal() { stopMedia(false); },
  };
}());
