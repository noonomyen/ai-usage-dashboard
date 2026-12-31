use std::fs::{self, File, OpenOptions, TryLockError};
use std::future::Future;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;

use crate::config::default_config_path;

const TOGGLE_CMD: &[u8] = b"TOGGLE\n";
const OK_ACK: &[u8] = b"OK\n";
const MAX_CONNECT_RETRIES: usize = 16;
const RETRY_DELAY: Duration = Duration::from_millis(15);
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(2);
const SERVER_IO_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_CONCURRENT_IPC_CONNS: usize = 4;
const MAX_SOCKET_PATH_BYTES: usize = 104;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceScope {
    lock_path: PathBuf,
    socket_path: PathBuf,
}

impl InstanceScope {
    pub fn from_runtime(config_path: Option<&Path>, mock_mode: bool) -> Result<Self, String> {
        let uid = current_uid()?;
        let runtime_dir = resolve_verified_runtime_dir(uid)?;
        let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "default".to_string());
        Self::from_parts_in_dir(&runtime_dir, uid, &display, config_path, mock_mode)
    }

    pub fn from_parts_in_dir(
        runtime_dir: &Path,
        uid: u32,
        display: &str,
        config_path: Option<&Path>,
        mock_mode: bool,
    ) -> Result<Self, String> {
        verify_runtime_dir(runtime_dir, uid)?;
        let resolved_cfg = config_path
            .map(PathBuf::from)
            .or_else(default_config_path)
            .map(normalize_scope_path)
            .unwrap_or_default();
        let scope_payload = format!(
            "v2\0{uid}\0{display}\0{}\0{}",
            resolved_cfg.to_string_lossy(),
            u8::from(mock_mode)
        );
        Self::build_paths(runtime_dir, scope_payload.as_bytes())
    }

    pub fn for_test_in(dir: &Path, tag: &str) -> Result<Self, String> {
        let uid = current_uid()?;
        verify_runtime_dir(dir, uid)?;
        let pid = std::process::id();
        let payload = format!("test\0{uid}\0{pid}\0{tag}");
        Self::build_paths(dir, payload.as_bytes())
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    fn build_paths(runtime_dir: &Path, payload: &[u8]) -> Result<Self, String> {
        let hash = fnv1a_64(payload);
        let stem = format!("aiud-{hash:016x}");
        let lock_path = runtime_dir.join(format!("{stem}.lock"));
        let socket_path = runtime_dir.join(format!("{stem}.sock"));
        if socket_path.as_os_str().as_bytes().len() >= MAX_SOCKET_PATH_BYTES {
            return Err(format!(
                "Instance socket path exceeds {MAX_SOCKET_PATH_BYTES} bytes: {}",
                socket_path.display()
            ));
        }
        Ok(Self {
            lock_path,
            socket_path,
        })
    }
}

fn current_uid() -> Result<u32, String> {
    let meta = fs::metadata("/proc/self")
        .map_err(|e| format!("Failed to determine current uid from /proc/self: {e}"))?;
    Ok(meta.uid())
}

fn resolve_verified_runtime_dir(uid: u32) -> Result<PathBuf, String> {
    let raw = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_string())?;
    let dir = PathBuf::from(raw);
    if !dir.is_absolute() {
        return Err("XDG_RUNTIME_DIR must be an absolute path".to_string());
    }
    verify_runtime_dir(&dir, uid)?;
    Ok(dir)
}

fn verify_runtime_dir(dir: &Path, uid: u32) -> Result<(), String> {
    let meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("Failed to inspect runtime dir '{}': {e}", dir.display()))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!(
            "Runtime dir '{}' must be a non-symlink directory",
            dir.display()
        ));
    }
    if meta.uid() != uid {
        return Err(format!(
            "Runtime dir '{}' is not owned by current user",
            dir.display()
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "Runtime dir '{}' must not be accessible by group or others (expected 0700)",
            dir.display()
        ));
    }
    Ok(())
}

fn normalize_scope_path(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path)
        .or_else(|_| std::path::absolute(&path))
        .unwrap_or(path)
}

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let prime: u64 = 0x100000001b3;
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(prime);
    }
    hash
}

#[derive(Clone, Default)]
pub struct ToggleSignal {
    inner: Arc<ToggleSignalInner>,
}

#[derive(Default)]
struct ToggleSignalInner {
    triggered: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl ToggleSignal {
    pub fn trigger(&self) {
        self.inner.triggered.store(true, Ordering::Release);
        if let Ok(mut guard) = self.inner.wakers.lock() {
            for waker in guard.drain(..) {
                waker.wake();
            }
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
        if let Ok(mut guard) = self.signal.inner.wakers.lock() {
            let new_waker = cx.waker();
            if !guard.iter().any(|w| w.will_wake(new_waker)) {
                guard.push(new_waker.clone());
            }
        }
        if self.signal.is_triggered() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

struct SocketLockGuard {
    _lock: File,
    socket_path: PathBuf,
}

impl Drop for SocketLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
    }
}

pub struct InstanceMutex {
    listener: UnixListener,
    lock_guard: SocketLockGuard,
}

pub struct ToggleListenerHandle {
    thread: Option<thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
    lock_guard: Option<SocketLockGuard>,
}

impl ToggleListenerHandle {
    pub fn join(mut self) -> thread::Result<()> {
        let res = match self.thread.take() {
            Some(h) => h.join(),
            None => Ok(()),
        };
        drop(self.lock_guard.take());
        res
    }

    pub fn shutdown_and_join(mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(guard) = &self.lock_guard
            && let Ok(stream) = UnixStream::connect(&guard.socket_path)
        {
            drop(stream);
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        drop(self.lock_guard.take());
    }
}

struct ActiveConnGuard(Arc<AtomicUsize>);

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn handle_ipc_stream(
    mut stream: UnixStream,
    signal_for_thread: &ToggleSignal,
    authorized: &AtomicBool,
) {
    if stream.set_read_timeout(Some(SERVER_IO_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(SERVER_IO_TIMEOUT)).is_err()
    {
        return;
    }
    let mut line = String::new();
    let read_res = BufReader::new(&stream).take(32).read_line(&mut line);
    if read_res.is_ok() && line.trim() == "TOGGLE" && !authorized.swap(true, Ordering::AcqRel) {
        let _ = stream.write_all(OK_ACK);
        let _ = stream.flush();
        drop(stream);
        signal_for_thread.trigger();
    }
}

impl InstanceMutex {
    pub fn spawn_toggle_listener(self) -> Result<(ToggleSignal, ToggleListenerHandle), String> {
        let signal = ToggleSignal::default();
        let signal_for_thread = signal.clone();
        let listener = self.listener;
        let lock_guard = self.lock_guard;
        let wake_path = lock_guard.socket_path.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_for_thread = Arc::clone(&shutdown);
        let active_conns = Arc::new(AtomicUsize::new(0));
        let authorized = Arc::new(AtomicBool::new(false));

        let handle = thread::Builder::new()
            .name("aiud-ipc".to_string())
            .spawn(move || {
                loop {
                    if shutdown_for_thread.load(Ordering::Acquire)
                        || authorized.load(Ordering::Acquire)
                    {
                        break;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if shutdown_for_thread.load(Ordering::Acquire)
                                || authorized.load(Ordering::Acquire)
                            {
                                break;
                            }
                            let prev = active_conns.fetch_add(1, Ordering::AcqRel);
                            if prev >= MAX_CONCURRENT_IPC_CONNS {
                                active_conns.fetch_sub(1, Ordering::AcqRel);
                                drop(stream);
                                continue;
                            }
                            let guard = ActiveConnGuard(Arc::clone(&active_conns));
                            let signal_worker = signal_for_thread.clone();
                            let auth_worker = Arc::clone(&authorized);
                            let wake_worker = wake_path.clone();
                            let spawn_res = thread::Builder::new()
                                .name("aiud-ipc-conn".to_string())
                                .spawn(move || {
                                    let _guard = guard;
                                    handle_ipc_stream(stream, &signal_worker, &auth_worker);
                                    if auth_worker.load(Ordering::Acquire)
                                        && let Ok(s) = UnixStream::connect(&wake_worker)
                                    {
                                        drop(s);
                                    }
                                });
                            if spawn_res.is_err() {
                                break;
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                drop(listener);
            })
            .map_err(|err| format!("Failed to spawn single-instance IPC listener: {err}"))?;
        Ok((
            signal,
            ToggleListenerHandle {
                thread: Some(handle),
                shutdown,
                lock_guard: Some(lock_guard),
            },
        ))
    }
}

pub enum InstanceAcquire {
    Primary(InstanceMutex),
    ToggledExisting,
}

fn open_lock_file(path: &Path) -> Result<File, String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err(format!(
            "Instance lock path '{}' must be a regular non-symlink file",
            path.display()
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(|e| {
            format!(
                "Failed to open instance lock file '{}': {e}",
                path.display()
            )
        })?;
    let meta = file.metadata().map_err(|e| {
        format!(
            "Failed to stat instance lock file '{}': {e}",
            path.display()
        )
    })?;
    if !meta.is_file() {
        return Err(format!(
            "Instance lock file '{}' is not a regular file",
            path.display()
        ));
    }
    Ok(file)
}

fn remove_stale_socket(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.file_type().is_socket() {
                return Err(format!(
                    "Refusing to remove non-socket path '{}'",
                    path.display()
                ));
            }
            fs::remove_file(path).map_err(|e| {
                format!(
                    "Failed to remove stale instance socket '{}': {e}",
                    path.display()
                )
            })
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Failed to inspect instance socket '{}': {err}",
            path.display()
        )),
    }
}

fn bind_primary(lock_file: File, socket_path: &Path) -> Result<InstanceMutex, String> {
    remove_stale_socket(socket_path)?;
    let listener = UnixListener::bind(socket_path).map_err(|e| {
        format!(
            "Failed to bind single-instance socket '{}': {e}",
            socket_path.display()
        )
    })?;
    let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));
    Ok(InstanceMutex {
        listener,
        lock_guard: SocketLockGuard {
            _lock: lock_file,
            socket_path: socket_path.to_path_buf(),
        },
    })
}

pub fn acquire_or_toggle(scope: &InstanceScope) -> Result<InstanceAcquire, String> {
    let lock_file = open_lock_file(&scope.lock_path)?;

    for attempt in 0..MAX_CONNECT_RETRIES {
        match lock_file.try_lock() {
            Ok(()) => {
                return bind_primary(lock_file, &scope.socket_path).map(InstanceAcquire::Primary);
            }
            Err(TryLockError::WouldBlock) => match send_toggle_command(&scope.socket_path) {
                Ok(true) => return Ok(InstanceAcquire::ToggledExisting),
                Ok(false) => {
                    if attempt + 1 >= MAX_CONNECT_RETRIES {
                        break;
                    }
                }
                Err(ToggleSendError::Fatal(e)) => return Err(e),
                Err(ToggleSendError::Transient(e)) => {
                    if attempt + 1 >= MAX_CONNECT_RETRIES {
                        return Err(e);
                    }
                }
            },
            Err(TryLockError::Error(e)) => {
                return Err(format!(
                    "Failed to lock single-instance file '{}': {e}",
                    scope.lock_path.display()
                ));
            }
        }
        thread::sleep(RETRY_DELAY);
    }

    Err("Timed out coordinating with existing aiud instance".to_string())
}

enum ToggleSendError {
    Transient(String),
    Fatal(String),
}

fn send_toggle_command(socket_path: &Path) -> Result<bool, ToggleSendError> {
    let mut stream = match UnixStream::connect(socket_path) {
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

    if stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT)).is_err()
    {
        return Err(ToggleSendError::Fatal(
            "Failed to configure timeout on instance IPC socket".to_string(),
        ));
    }

    if let Err(err) = stream.write_all(TOGGLE_CMD).and_then(|()| stream.flush()) {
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
                return Ok(total > 0 && ack.get(..total).unwrap_or(&[]).trim_ascii() == b"OK");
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
