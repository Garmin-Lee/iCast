'use strict';
// Opt-in local AirPlay + JSON-RPC end-to-end smoke test against icast-core.exe.
const assert = require('node:assert/strict');
const { spawn, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const net = require('node:net');
const os = require('node:os');
const path = require('node:path');
const readline = require('node:readline');

function query(port, request) {
  return new Promise((resolve, reject) => {
    const client = net.connect(port, '127.0.0.1');
    let data = '';
    client.setTimeout(4000, () => client.destroy(new Error('AirPlay request timed out')));
    client.on('error', reject);
    client.on('connect', () => client.write(request));
    client.on('data', (chunk) => {
      data += chunk.toString('latin1');
      const header = data.indexOf('\r\n\r\n');
      if (header >= 0 && data.length - header - 4 >= Number(/Content-Length:\s*(\d+)/i.exec(data)?.[1] || 0)) {
        client.destroy();
        resolve(data);
      }
    });
    client.on('close', () => resolve(data));
  });
}

function rtspSequence(port, requests) {
  return new Promise((resolve, reject) => {
    const client = net.connect(port, '127.0.0.1');
    const responses = [];
    let buffer = Buffer.alloc(0);
    client.setTimeout(4000, () => client.destroy(new Error(`AirPlay RTSP sequence timed out after ${responses.length}/${requests.length} responses`)));
    client.on('error', reject);
    client.on('connect', () => client.write(requests[0]));
    client.on('data', (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      while (responses.length < requests.length) {
        const header = buffer.indexOf('\r\n\r\n');
        if (header < 0) return;
        const text = buffer.subarray(0, header + 4).toString('latin1');
        const length = Number(/Content-Length:\s*(\d+)/i.exec(text)?.[1] || 0);
        const end = header + 4 + length;
        if (buffer.length < end) return;
        responses.push(buffer.subarray(0, end));
        buffer = buffer.subarray(end);
        if (responses.length < requests.length) client.write(requests[responses.length]);
      }
      client.destroy();
      resolve(responses);
    });
    client.on('close', () => {
      if (responses.length !== requests.length) {
        reject(new Error(`AirPlay RTSP connection closed after ${responses.length}/${requests.length} responses`));
      }
    });
  });
}

function copyDir(from, to) {
  fs.mkdirSync(to, { recursive: true });
  for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
    const s = path.join(from, entry.name);
    const d = path.join(to, entry.name);
    if (entry.isDirectory()) copyDir(s, d);
    else if (entry.isFile()) fs.copyFileSync(s, d);
  }
}

async function main() {
  const src = path.resolve(process.argv[2] || path.join(__dirname, '..', 'build', 'kernel-out'));
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'iCast-smoke-'));
  let child = null;
  try {
    for (const f of fs.readdirSync(src)) {
      if (/\.dll$/i.test(f) || f === 'icast-core.exe' || f === 'icast-recovery.exe') {
        fs.copyFileSync(path.join(src, f), path.join(tmp, f));
      }
    }
    copyDir(path.join(src, 'Wireless'), path.join(tmp, 'Wireless'));
    fs.writeFileSync(path.join(tmp, 'settings.json'), JSON.stringify({
      volume: 65, mute: true, decoder: 1, mode: 'airplay',
      receiverName: 'iCast', profile: 'maximum', autoUpdate: false, updateRepo: '',
    }));

    child = spawn(path.join(tmp, 'icast-core.exe'), ['serve'], {
      cwd: tmp,
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });
    let stderr = '';
    child.stderr.on('data', (d) => { stderr += d.toString(); });

    const pending = new Map();
    const events = [];
    let nextId = 1;
    readline.createInterface({ input: child.stdout }).on('line', (line) => {
      const m = JSON.parse(line);
      if (m.event) { events.push(m); return; }
      const p = pending.get(m.id);
      if (!p) return;
      pending.delete(m.id);
      if (m.ok) p.resolve(m.result); else p.reject(new Error(m.error));
    });

    const invoke = (method, params = {}) => new Promise((resolve, reject) => {
      const id = nextId++;
      const timer = setTimeout(() => { pending.delete(id); reject(new Error(`RPC timeout: ${method}`)); }, 15000);
      pending.set(id, {
        resolve: (v) => { clearTimeout(timer); resolve(v); },
        reject: (e) => { clearTimeout(timer); reject(e); },
      });
      child.stdin.write(JSON.stringify({ id, method, params }) + '\n');
    });

    const until = async (pred, ms = 12000) => {
      const end = Date.now() + ms;
      while (Date.now() < end) {
        const st = [...events].reverse().find((e) => e.event === 'state')?.data;
        if (st && pred(st)) return st;
        if (child.exitCode !== null) throw new Error(`icast-core exited early (${child.exitCode}): ${stderr}`);
        await new Promise((r) => setTimeout(r, 40));
      }
      throw new Error('Timeout waiting for state: ' + JSON.stringify(events.slice(-4)));
    };

    const hello = await invoke('hello');
    assert.equal(hello.version, '1.0.0');
    assert.equal(hello.api, 18);
    assert.equal(hello.settings.receiverName, 'iCast');

    // Startup automatically launches AirPlay broadcast without manual receiver.start.
    await until((s) => s.ready && s.canSelect && !s.compatibilityMode);
    const initialPlist = await query(5001, 'GET /info RTSP/1.0\r\nCSeq: 1\r\nUser-Agent: AirPlay/550.10\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');
    assert.match(initialPlist, /^RTSP\/1\.0 200/);
    assert.ok(initialPlist.includes('bplist00') && initialPlist.includes('iCast'), 'Auto-broadcast identity mismatch');

    // Standard mode (--mode combined): server-info advertises 0x5A7FFEF7 (1518337783) and accepts /play.
    const combinedInfo = await query(7001, 'GET /server-info HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
    assert.match(combinedInfo, /^HTTP\/1\.[01] 200/);
    assert.ok(combinedInfo.includes('<integer>1518337783</integer>'), 'Combined mode feature mask mismatch: ' + combinedInfo);

    const playBody = 'Content-Location: http://192.168.1.99:54321/IMG_0001.mov\nStart-Position: 0.0\n';
    // Binary plist request body: {"Content-Location": "http://192.168.1.99:54321/IMG_0001.mov"}.
    const playPlist = Buffer.from(
      'YnBsaXN0MDDRAQJfEBBDb250ZW50LUxvY2F0aW9uXxAmaHR0cDovLzE5Mi4xNjguMS45OTo1NDMyMS9JTUdfMDAwMS5tb3YICx4AAAAAAAABAQAAAAAAAAADAAAAAAAAAAAAAAAAAAAARw==',
      'base64',
    );
    const fairplaySetup = Buffer.alloc(16);
    fairplaySetup.write('FPLY', 0, 'ascii');
    fairplaySetup[4] = 3;
    const fairplayHandshake = Buffer.alloc(164);
    fairplayHandshake.write('FPLY', 0, 'ascii');
    fairplayHandshake[4] = 3;
    const rtspRequest = (cseq, route, body, contentType) => Buffer.concat([
      Buffer.from(`POST ${route} RTSP/1.0\r\nCSeq: ${cseq}\r\nUser-Agent: AirPlay/550.10\r\nConnection: keep-alive\r\nContent-Type: ${contentType}\r\nContent-Length: ${body.length}\r\n\r\n`, 'ascii'),
      body,
    ]);
    const [fairplayOne, fairplayTwo, playResp] = await rtspSequence(7001, [
      rtspRequest(2, '/fp-setup', fairplaySetup, 'application/octet-stream'),
      rtspRequest(3, '/fp-setup', fairplayHandshake, 'application/octet-stream'),
      rtspRequest(4, '/play', playPlist, 'application/x-apple-binary-plist'),
    ]);
    assert.match(fairplayOne.subarray(0, 12).toString('latin1'), /^RTSP\/1\.0 200/);
    assert.equal(fairplayOne.length - fairplayOne.indexOf('\r\n\r\n') - 4, 142);
    assert.match(fairplayTwo.subarray(0, 12).toString('latin1'), /^RTSP\/1\.0 200/);
    assert.equal(fairplayTwo.length - fairplayTwo.indexOf('\r\n\r\n') - 4, 32);
    assert.match(playResp.subarray(0, 12).toString('latin1'), /^RTSP\/1\.0 200/);

    const waitMedia = async (pred, ms = 6000) => {
      const end = Date.now() + ms;
      while (Date.now() < end) {
        const evt = [...events].reverse().find((e) => e.event === 'media' && pred(e.data))?.data;
        if (evt) return evt;
        await new Promise((r) => setTimeout(r, 40));
      }
      throw new Error('Timeout waiting for media event: ' + JSON.stringify(events.filter((e) => e.event === 'media')));
    };

    const mediaPlay = await waitMedia((m) => m.action === 'play');
    assert.ok(mediaPlay.proxyUrl && mediaPlay.proxyUrl.startsWith('http://127.0.0.1:'), 'Expected loopback proxyUrl: ' + JSON.stringify(mediaPlay));
    assert.equal(mediaPlay.sourceLabel, '相册视频');
    await invoke('media.stop');
    await waitMedia((m) => m.action === 'stop');
    console.log('Combined mode AirPlay /play (Photos LAN video) + media.stop: PASS');

    // Compatibility mode (--mode mirror): server-info advertises 0x5A7FFEE6 (1518337766) and blocks /play with 403.
    const name = 'iCast-Smoke-' + process.pid;
    await invoke('settings.update', { receiverName: name, profile: '1080p', compatibilityMode: true });
    await until((s) => s.ready && s.receiverName === name && s.compatibilityMode);

    const info = await query(7001, 'GET /server-info HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
    assert.match(info, /^HTTP\/1\.[01] 200/);
    assert.ok(info.includes('<integer>1518337766</integer>'), 'Compatibility mode feature mask mismatch: ' + info);
    const blockedPlay = await query(
      7001,
      `POST /play RTSP/1.0\r\nCSeq: 3\r\nUser-Agent: AirPlay/550.10\r\nContent-Type: text/parameters\r\nContent-Length: ${Buffer.byteLength(playBody)}\r\nConnection: close\r\n\r\n${playBody}`,
    );
    assert.match(blockedPlay, /^RTSP\/1\.0 403/);
    const plist = await query(5001, 'GET /info RTSP/1.0\r\nCSeq: 1\r\nUser-Agent: AirPlay/550.10\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');
    assert.match(plist, /^RTSP\/1\.0 200/);
    assert.ok(plist.includes('bplist00') && plist.includes(name), 'AirPlay identity mismatch after settings restart');
    const opts = await query(5001, 'OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n');
    assert.match(opts, /^RTSP\/1\.0 200/);
    console.log('Compatibility mode 403 block, live settings restart and RAOP OPTIONS: PASS');

    await invoke('receiver.stop');
    await until((s) => !s.receiver && !s.ready);
    for (const port of [5001, 7001]) {
      await assert.rejects(query(port, ''), { code: 'ECONNREFUSED' });
    }
    console.log('Receiver shutdown and port release: PASS');

    const t0 = Date.now();
    await invoke('shutdown');
    await new Promise((r) => child.once('exit', r));
    console.log(`Graceful icast-core shutdown (${Date.now() - t0} ms): PASS`);
  } catch (err) {
    const log = path.join(tmp, 'logs', 'protocol.log');
    if (fs.existsSync(log)) {
      console.error('--- protocol.log ---\n' + fs.readFileSync(log, 'utf8'));
    }
    throw err;
  } finally {
    if (child && child.exitCode === null) {
      spawnSync('taskkill', ['/pid', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
      await new Promise((r) => child.once('exit', r));
    }
    try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch {}
  }
}

main().catch((err) => { console.error(err); process.exitCode = 1; });
