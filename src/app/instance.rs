use std::future::Future;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;

use crate::config::default_config_path;

const OK_ACK: &[u8] = b"OK\n";
const MAX_CONNECT_RETRIES: usize = 8;
const RETRY_DELAY: Duration = Duration::from_millis(15);
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(2);
const SERVER_IO_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceScope {
    abstract_name: String,
    toggle_token: String,
}

impl InstanceScope {
    pub fn from_runtime(config_path: Option<&Path>, mock_mode: bool) -> Self {
        let uid = current_uid();
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "default".to_string());
        let resolved_cfg = config_path
            .map(PathBuf::from)
            .or_else(default_config_path)
            .map(normalize_scope_path)
            .unwrap_or_default();
        let scope_payload = format!(
            "v1\0{uid}\0{display}\0{}\0{}",
            resolved_cfg.to_string_lossy(),
            u8::from(mock_mode)
        );
        let token = compute_session_toggle_token(uid, &display);
        Self::from_uid_and_parts(uid, scope_payload.as_bytes(), token)
    }

    pub fn for_test(tag: &str) -> Self {
        let uid = current_uid();
        let pid = std::process::id();
        let payload = format!("test\0{uid}\0{pid}\0{tag}");
        let token_hash = fnv1a_128(format!("tok\0{uid}\0{pid}\0{tag}").as_bytes());
        Self::from_uid_and_parts(uid, payload.as_bytes(), format!("{token_hash:032x}"))
    }

    pub fn abstract_name(&self) -> &str {
        &self.abstract_name
    }

    fn from_uid_and_parts(uid: u32, payload: &[u8], toggle_token: String) -> Self {
        let hash = fnv1a_128(payload);
        Self {
            abstract_name: format!("aiud-{uid}-{hash:032x}"),
            toggle_token,
        }
    }
}

fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata("/proc/self") {
            return meta.uid();
        }
    }
    std::env::var("UID")
        .ok()
        .or_else(|| std::env::var("EUID").ok())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0)
}

fn compute_session_toggle_token(uid: u32, display: &str) -> String {
    let mut material = format!("aiud-tok\0{uid}\0{display}");
    if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        && !sig.is_empty()
    {
        material.push('\0');
        material.push_str(&sig);
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        let dir_path = PathBuf::from(runtime_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = std::fs::metadata(&dir_path) {
                material.push_str(&format!("\0{}:{}", meta.dev(), meta.ino()));
            }
            let sock_path = dir_path.join(display);
            if let Ok(meta) = std::fs::metadata(&sock_path) {
                material.push_str(&format!("\0{}:{}", meta.dev(), meta.ino()));
            }
        }
    }
    format!("{:032x}", fnv1a_128(material.as_bytes()))
}

fn normalize_scope_path(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(&path)
        .or_else(|_| std::path::absolute(&path))
        .unwrap_or(path)
}

fn fnv1a_128(data: &[u8]) -> u128 {
    let mut hash: u128 = 0x6c62272e07bb014262b821756295c58d;
    let prime: u128 = 0x0000000001000000000000000000013b;
    for &b in data {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(prime);
    }
    hash
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Clone, Default)]
pub struct ToggleSignal {
    inner: Arc<ToggleSignalInner>,
}

#[derive(Default)]
struct ToggleSignalInner {
    triggered: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl ToggleSignal {
    pub fn trigger(&self) {
        self.inner.triggered.store(true, Ordering::Release);
        if let Ok(mut guard) = self.inner.waker.lock()
            && let Some(waker) = guard.take()
        {
            waker.wake();
        }
    }

    pub fn is_triggered(&self) -> bool {
        self.inner.triggered.load(Ordering::Acquire)
    }

    pub fn notified(&self) -> ToggleFuture {
        ToggleFuture {
            signal: self.clone(),
        }
    }
}

pub struct ToggleFuture {
    signal: ToggleSignal,
}

impl Future for ToggleFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.signal.is_triggered() {
            return Poll::Ready(());
        }
        if let Ok(mut guard) = self.signal.inner.waker.lock() {
            *guard = Some(cx.waker().clone());
        }
        if self.signal.is_triggered() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

pub struct InstanceMutex {
    listener: UnixListener,
    expected_token: String,
}

impl InstanceMutex {
    pub fn spawn_toggle_listener(self) -> (ToggleSignal, Option<thread::JoinHandle<()>>) {
        let signal = ToggleSignal::default();
        let signal_for_thread = signal.clone();
        let listener = self.listener;
        let expected = self.expected_token;
        let handle = match thread::Builder::new()
            .name("aiud-ipc".to_string())
            .spawn(move || {
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(SERVER_IO_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(SERVER_IO_TIMEOUT));
                            let mut line = String::new();
                            let read_res = BufReader::new(&stream).take(96).read_line(&mut line);
                            if read_res.is_ok()
                                && let Some(("TOGGLE", supplied)) = line.trim().split_once(' ')
                                && constant_time_eq(supplied.as_bytes(), expected.as_bytes())
                            {
                                drop(listener);
                                let _ = stream.write_all(OK_ACK);
                                let _ = stream.flush();
                                drop(stream);
                                signal_for_thread.trigger();
                                break;
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }) {
            Ok(h) => Some(h),
            Err(err) => {
                tracing::error!(error = %err, "Failed to spawn single-instance IPC listener");
                None
            }
        };
        (signal, handle)
    }
}

pub enum InstanceAcquire {
    Primary(InstanceMutex),
    ToggledExisting,
}

pub fn acquire_or_toggle(scope: &InstanceScope) -> Result<InstanceAcquire, String> {
    let addr = SocketAddr::from_abstract_name(scope.abstract_name.as_bytes())
        .map_err(|e| format!("Invalid instance socket name: {e}"))?;

    for attempt in 0..MAX_CONNECT_RETRIES {
        match UnixListener::bind_addr(&addr) {
            Ok(listener) => {
                return Ok(InstanceAcquire::Primary(InstanceMutex {
                    listener,
                    expected_token: scope.toggle_token.clone(),
                }));
            }
            Err(err) if err.kind() == ErrorKind::AddrInUse => {
                match send_toggle_command(&addr, &scope.toggle_token) {
                    Ok(true) => return Ok(InstanceAcquire::ToggledExisting),
                    Ok(false) => {}
                    Err(ToggleSendError::Fatal(e)) => return Err(e),
                    Err(ToggleSendError::Transient(e)) => {
                        if attempt + 1 >= MAX_CONNECT_RETRIES {
                            return Err(e);
                        }
                    }
                }
                thread::sleep(RETRY_DELAY);
            }
            Err(err) => return Err(format!("Failed to bind single-instance socket: {err}")),
        }
    }

    Err("Timed out coordinating with existing aiud instance".to_string())
}

enum ToggleSendError {
    Transient(String),
    Fatal(String),
}

fn send_toggle_command(addr: &SocketAddr, token: &str) -> Result<bool, ToggleSendError> {
    let mut stream = match UnixStream::connect_addr(addr) {
        Ok(s) => s,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound | ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(false);
        }
        Err(err) => {
            return Err(ToggleSendError::Fatal(format!(
                "Failed to connect to existing aiud instance: {err}"
            )));
        }
    };

    let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));

    let cmd = format!("TOGGLE {token}\n");
    if let Err(err) = stream
        .write_all(cmd.as_bytes())
        .and_then(|()| stream.flush())
    {
        if matches!(
            err.kind(),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof
        ) {
            return Ok(false);
        }
        if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
            return Err(ToggleSendError::Fatal(format!(
                "Timed out sending toggle command to aiud: {err}"
            )));
        }
        return Err(ToggleSendError::Transient(format!(
            "Failed to send toggle command to aiud: {err}"
        )));
    }

    let mut ack = [0u8; 32];
    let mut total = 0usize;
    loop {
        if total >= ack.len() {
            break;
        }
        let Some(slice) = ack.get_mut(total..) else {
            break;
        };
        match stream.read(slice) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if ack.get(..total).is_some_and(|b| b.contains(&b'\n')) {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe
                ) =>
            {
                return Ok(total > 0 && ack.get(..total).unwrap_or(&[]).starts_with(b"OK"));
            }
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err(ToggleSendError::Fatal(format!(
                    "Timed out reading toggle ack from aiud: {err}"
                )));
            }
            Err(err) => {
                return Err(ToggleSendError::Transient(format!(
                    "Failed reading toggle ack from aiud: {err}"
                )));
            }
        }
    }

    if total == 0 {
        return Ok(false);
    }
    let received = ack.get(..total).unwrap_or(&[]);
    Ok(received.trim_ascii() == b"OK")
}
