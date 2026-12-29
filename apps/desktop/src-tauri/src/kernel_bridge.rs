// SPDX-License-Identifier: GPL-3.0-only
//! Subprocess JSON-RPC bridge between the Tauri desktop shell and `icast-core.exe`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

type PendingMap = HashMap<u64, mpsc::Sender<Result<Value, String>>>;

struct ActiveChild {
    stdin: ChildStdin,
    child: Child,
}

pub struct KernelBridge {
    kernel_dir: PathBuf,
    executable: PathBuf,
    next_id: AtomicU64,
    stopping: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    active: Arc<Mutex<Option<ActiveChild>>>,
    pending: Arc<Mutex<PendingMap>>,
}

impl KernelBridge {
    pub fn new(kernel_dir: PathBuf) -> Self {
        let executable = kernel_dir.join("icast-core.exe");
        Self {
            kernel_dir,
            executable,
            next_id: AtomicU64::new(1),
            stopping: Arc::new(AtomicBool::new(false)),
            running: Arc::new(AtomicBool::new(false)),
            active: Arc::new(Mutex::new(None)),
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn kernel_dir(&self) -> &Path {
        &self.kernel_dir
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn start<FE, FX>(&self, on_event: FE, on_exit: FX) -> Result<u32, String>
    where
        FE: Fn(String, Value) + Send + Sync + 'static,
        FX: Fn(Option<i32>, bool) + Send + Sync + 'static,
    {
        if !self.executable.is_file() {
            return Err(format!("缺少核心程序 {}", self.executable.display()));
        }
        self.stopping.store(false, Ordering::Release);

        let mut cmd = Command::new(&self.executable);
        cmd.arg("serve")
            .current_dir(&self.kernel_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("无法启动投屏服务：{e}"))?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法建立投屏服务输入管道".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法建立投屏服务输出管道".to_string())?;

        if let Ok(mut guard) = self.active.lock() {
            *guard = Some(ActiveChild { stdin, child });
        }
        self.running.store(true, Ordering::Release);

        let pending_ref = Arc::clone(&self.pending);
        let active_ref = Arc::clone(&self.active);
        let running_ref = Arc::clone(&self.running);
        let stopping_ref = Arc::clone(&self.stopping);

        thread::Builder::new()
            .name("icast-bridge-reader".to_string())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if let Some(evt_name) = msg.get("event").and_then(Value::as_str) {
                        let data = msg.get("data").cloned().unwrap_or(Value::Null);
                        on_event(evt_name.to_string(), data);
                        continue;
                    }
                    if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                        let tx = pending_ref.lock().ok().and_then(|mut map| map.remove(&id));
                        if let Some(tx) = tx {
                            let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
                            let res = if ok {
                                Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                            } else {
                                Err(msg
                                    .get("error")
                                    .and_then(Value::as_str)
                                    .unwrap_or("投屏服务返回错误")
                                    .to_string())
                            };
                            let _ = tx.send(res);
                        }
                    }
                }

                running_ref.store(false, Ordering::Release);
                let exit_code = active_ref.lock().ok().and_then(|mut guard| {
                    let mut ac = guard.take()?;
                    ac.child.wait().ok().and_then(|s| s.code())
                });
                if let Ok(mut map) = pending_ref.lock() {
                    for (_, tx) in map.drain() {
                        let _ = tx.send(Err("投屏服务已退出".to_string()));
                    }
                }
                let expected = stopping_ref.load(Ordering::Acquire);
                on_exit(exit_code, expected);
            })
            .map_err(|e| format!("无法启动服务桥接线程：{e}"))?;

        Ok(pid)
    }

    pub fn invoke(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if !self.is_running() {
            return Err("投屏服务未运行".to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(id, tx);
        }
        let line = serde_json::to_string(&json!({
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|e| e.to_string())?;

        let write_res = self.write_line(&line);
        if let Err(err) = write_res {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            return Err(err);
        }

        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err(format!("投屏服务响应超时：{method}"))
            }
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        if !self.is_running() {
            return;
        }
        if let Ok(line) = serde_json::to_string(&json!({
            "id": 0,
            "method": method,
            "params": params,
        })) {
            let _ = self.write_line(&line);
        }
    }

    fn write_line(&self, line: &str) -> Result<(), String> {
        let mut guard = self
            .active
            .lock()
            .map_err(|_| "服务通道锁异常".to_string())?;
        let Some(child) = guard.as_mut() else {
            return Err("投屏服务未运行".to_string());
        };
        writeln!(child.stdin, "{line}").map_err(|e| format!("发送消息失败：{e}"))?;
        child.stdin.flush().map_err(|e| format!("刷新通道失败：{e}"))?;
        Ok(())
    }

    pub fn shutdown(&self) {
        if !self.is_running() {
            return;
        }
        self.stopping.store(true, Ordering::Release);
        let _ = self.invoke("shutdown", json!({}), Duration::from_secs(8));
        let deadline = Instant::now() + Duration::from_millis(2000);
        while self.is_running() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        if let Ok(mut guard) = self.active.lock() {
            if let Some(mut ac) = guard.take() {
                let _ = ac.child.kill();
                let _ = ac.child.wait();
            }
        }
        self.running.store(false, Ordering::Release);
    }
}
