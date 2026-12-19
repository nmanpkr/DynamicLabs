//! Render farm over the local network, without shared storage.
//!
//! - Discovery: every app with networking switched on broadcasts a small JSON "announce" on UDP
//!   port 47620 every 2 s (host, cores, GPU, activity, and the job it hosts, if any), and lists
//!   the announces it hears.
//! - Hosting: the machine that owns a render job serves it on a TCP port. A helper that knows
//!   the 6-digit join code receives the job's recipe, asks for frames one at a time, renders
//!   them locally and uploads the PNG. Each frame handed out is leased with the same claim file
//!   the shared-folder farm uses, so the host's own render loop skips it and waits; a lease is
//!   released when the frame arrives or the helper disconnects.
//!
//! Protocol (TCP, newline-delimited JSON; uploads followed by raw bytes):
//!   helper → {"code":"123456"}           host → {"checkpoint":"<checkpoint json>"} | {"error":…}
//!   helper → {"next":true}               host → {"frame":k} | {"wait":true} | {"done":true}
//!   helper → {"put":k,"len":n} + n bytes host → {"ok":true} | {"error":…}
use crate::render_jobs::{self, Checkpoint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DISCOVERY_PORT: u16 = 47620;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Hosting {
    pub port: u16,
    pub label: String,
    pub done: usize,
    pub total: usize,
    /// Helpers working on this job right now.
    #[serde(default)]
    pub workers: Vec<WorkerInfo>,
}
/// One helper as seen by its host.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WorkerInfo {
    pub name: String,
    pub addr: String,
    pub frames: usize,
    pub current: Option<usize>,
    pub per_minute: f64,
    /// Seconds since the helper last talked to the host.
    pub idle_s: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Announce {
    pub app: String,
    pub id: String,
    pub host: String,
    pub version: String,
    pub cores: usize,
    pub gpu: Option<String>,
    pub activity: String,
    pub hosting: Option<Hosting>,
    /// "ip:port" of the host this app is helping, if any.
    #[serde(default)]
    pub helping: Option<String>,
    /// Every host helped (several only when this computer allows multiple tasks).
    #[serde(default)]
    pub helping_all: Vec<String>,
}
impl Announce {
    pub fn local() -> Self {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        Self {
            app: "dynamics-lab".into(),
            id: format!("{:x}-{}", stamp, std::process::id()),
            host: std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "unknown".into()),
            version: env!("CARGO_PKG_VERSION").into(),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            gpu: crate::gpu::adapter(),
            activity: "idle".into(),
            hosting: None,
            helping: None,
            helping_all: Vec::new(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Peer {
    pub info: Announce,
    pub addr: std::net::IpAddr,
    pub seen: Instant,
}

/// LAN discovery: announces this app and collects others' announces until dropped.
pub struct Discovery {
    pub me: Arc<Mutex<Announce>>,
    peers: Arc<Mutex<HashMap<String, Peer>>>,
    stop: Arc<AtomicBool>,
    pub error: Option<String>,
}
impl Discovery {
    pub fn start() -> Self {
        let me = Arc::new(Mutex::new(Announce::local()));
        let peers = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        // Listening needs the shared port; a second copy on the same machine still announces.
        let (socket, error) = match UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) {
            Ok(s) => (Some(s), None),
            Err(e) => (UdpSocket::bind(("0.0.0.0", 0)).ok(), Some(format!("Not listening for other apps (port {DISCOVERY_PORT} busy: {e}); still announcing this one"))),
        };
        if let Some(socket) = socket {
            let _ = socket.set_broadcast(true);
            let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
            let (me2, peers2, stop2) = (me.clone(), peers.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut last = Instant::now() - Duration::from_secs(10);
                let mut buf = [0u8; 4096];
                while !stop2.load(Ordering::Relaxed) {
                    if last.elapsed() >= Duration::from_secs(2) {
                        last = Instant::now();
                        if let Ok(msg) = serde_json::to_vec(&*me2.lock().unwrap()) {
                            let _ = socket.send_to(&msg, ("255.255.255.255", DISCOVERY_PORT));
                        }
                    }
                    if let Ok((n, from)) = socket.recv_from(&mut buf) {
                        if let Ok(a) = serde_json::from_slice::<Announce>(&buf[..n]) {
                            let mine = me2.lock().unwrap().id.clone();
                            if a.app == "dynamics-lab" && a.id != mine {
                                peers2.lock().unwrap().insert(a.id.clone(), Peer { info: a, addr: from.ip(), seen: Instant::now() });
                            }
                        }
                    }
                }
            });
        }
        Self { me, peers, stop, error }
    }
    /// Apps heard in the last 8 seconds, by host name.
    pub fn peers(&self) -> Vec<Peer> {
        let mut v: Vec<Peer> = self.peers.lock().unwrap().values().filter(|p| p.seen.elapsed() < Duration::from_secs(8)).cloned().collect();
        v.sort_by(|a, b| a.info.host.cmp(&b.info.host));
        v
    }
}
impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

// Reading and writing share one socket by reference. Do not use `try_clone` here: on Windows the
// clone is inherited by child processes (FFmpeg), which keeps the connection open until they exit.
fn send(stream: &mut &TcpStream, v: serde_json::Value) -> Result<(), String> {
    let mut line = v.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())
}
fn recv(reader: &mut BufReader<&TcpStream>) -> Result<serde_json::Value, String> {
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Err("Connection closed".into());
    }
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

#[derive(Default)]
pub struct HostStats {
    pub workers: usize,
    pub received: usize,
    /// Per helper (by address): name, frames delivered, frame in progress, timing.
    pub clients: HashMap<String, Client>,
}
pub struct Client {
    pub name: String,
    pub frames: usize,
    pub current: Option<usize>,
    pub since: Instant,
    pub last: Instant,
}
impl HostStats {
    pub fn workers_info(&self) -> Vec<WorkerInfo> {
        let mut v: Vec<WorkerInfo> = self.clients.iter().map(|(addr, c)| WorkerInfo {
            name: c.name.clone(),
            addr: addr.clone(),
            frames: c.frames,
            current: c.current,
            per_minute: c.frames as f64 / (c.since.elapsed().as_secs_f64() / 60.).max(1e-3),
            idle_s: c.last.elapsed().as_secs_f64(),
        }).collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }
}
/// Serves one render job to network helpers until dropped.
pub struct Host {
    pub port: u16,
    pub code: String,
    pub checkpoint: PathBuf,
    pub stats: Arc<Mutex<HostStats>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
pub fn host(checkpoint: PathBuf) -> Result<Host, String> {
    host_on(checkpoint, 0, None)
}
/// Host `checkpoint` on `port` (0 = any) with `code` (None = random 6 digits).
pub fn host_on(checkpoint: PathBuf, port: u16, code: Option<String>) -> Result<Host, String> {
    Checkpoint::read(&checkpoint)?;
    let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("Cannot open a farm port: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let code = code.unwrap_or_else(|| {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64 ^ d.as_secs());
        format!("{:06}", (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20) % 1_000_000)
    });
    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Mutex::new(HostStats::default()));
    let (cp, c2, s2, st2) = (checkpoint.clone(), code.clone(), stop.clone(), stats.clone());
    std::thread::spawn(move || {
        while !s2.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, from)) => {
                    let (cp, code, stop, stats) = (cp.clone(), c2.clone(), s2.clone(), st2.clone());
                    std::thread::spawn(move || {
                        let key = from.to_string();
                        stats.lock().unwrap().workers += 1;
                        let _ = serve(stream, &cp, &code, &stop, &stats, &key);
                        let mut s = stats.lock().unwrap();
                        s.workers -= 1;
                        s.clients.remove(&key);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    Ok(Host { port, code, checkpoint, stats, stop })
}
fn serve(stream: TcpStream, checkpoint: &Path, code: &str, stop: &AtomicBool, stats: &Mutex<HostStats>, key: &str) -> Result<(), String> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(600)));
    let mut out = &stream;
    let mut reader = BufReader::new(&stream);
    let hello = recv(&mut reader)?;
    if hello["code"].as_str() != Some(code) {
        let _ = send(&mut out, serde_json::json!({"error":"wrong join code"}));
        return Err("wrong join code".into());
    }
    let text = std::fs::read_to_string(checkpoint).map_err(|e| e.to_string())?;
    send(&mut out, serde_json::json!({"checkpoint": text}))?;
    let name = hello["name"].as_str().unwrap_or(key).to_string();
    stats.lock().unwrap().clients.insert(key.to_string(), Client { name, frames: 0, current: None, since: Instant::now(), last: Instant::now() });
    let touch = |f: &dyn Fn(&mut Client)| {
        if let Some(c) = stats.lock().unwrap().clients.get_mut(key) {
            c.last = Instant::now();
            f(c);
        }
    };
    let dir = checkpoint.parent().ok_or("checkpoint has no folder")?.to_path_buf();
    let mut leases: HashMap<usize, render_jobs::Claim> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let msg = recv(&mut reader)?;
        if msg["next"].as_bool() == Some(true) {
            let cp = Checkpoint::read(checkpoint)?;
            let size = cp.recipe.size();
            let mut answer = serde_json::json!({"done": true});
            let mut missing = false;
            for k in 0..cp.recipe.count() {
                if render_jobs::frame_path(&dir, k).exists() || leases.contains_key(&k) {
                    continue;
                }
                missing = true;
                if let Some(claim) = render_jobs::Claim::take(&dir, k) {
                    leases.insert(k, claim);
                    answer = serde_json::json!({"frame": k, "size": size});
                    break;
                }
            }
            if answer.get("frame").is_none() && missing {
                answer = serde_json::json!({"wait": true});
            }
            let current = answer["frame"].as_u64().map(|k| k as usize);
            touch(&|c| c.current = current);
            send(&mut out, answer)?;
        } else if let Some(k) = msg["put"].as_u64().map(|k| k as usize) {
            let len = msg["len"].as_u64().unwrap_or(0) as usize;
            if len > 512 << 20 {
                return Err("frame too large".into());
            }
            let mut bytes = vec![0u8; len];
            reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
            let cp = Checkpoint::read(checkpoint)?;
            let result = (|| -> Result<(), String> {
                if !leases.contains_key(&k) {
                    return Err(format!("frame {k} was not leased to this helper"));
                }
                let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?.to_rgba8();
                let size = cp.recipe.size();
                if [img.width() as usize, img.height() as usize] != size {
                    return Err(format!("frame {k} has the wrong size"));
                }
                let image = eframe::egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                render_jobs::save_image(&image, &render_jobs::frame_path(&dir, k))
            })();
            match result {
                Ok(()) => {
                    leases.remove(&k);
                    stats.lock().unwrap().received += 1;
                    touch(&|c| { c.frames += 1; c.current = None; });
                    send(&mut out, serde_json::json!({"ok": true}))?;
                }
                Err(e) => send(&mut out, serde_json::json!({"error": e}))?,
            }
        } else {
            return Err("unknown request".into());
        }
    }
    Ok(())
}

/// Help a host: render leased frames until the job is done or `cancel` is set. Returns the
/// number of frames rendered here.
pub fn join(addr: SocketAddr, code: &str, cancel: &AtomicBool, rendered: &AtomicUsize, status: &Mutex<String>) -> Result<usize, String> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("Cannot reach {addr}: {e}"))?;
    let mut out = &stream;
    let mut reader = BufReader::new(&stream);
    send(&mut out, serde_json::json!({"code": code, "name": Announce::local().host}))?;
    let hello = recv(&mut reader)?;
    if let Some(e) = hello["error"].as_str() {
        return Err(e.to_string());
    }
    let text = hello["checkpoint"].as_str().ok_or("host sent no job")?;
    // Keep the job locally (validated like any checkpoint), with a private log.
    let local = std::env::temp_dir().join(format!("dynamics-lab-netfarm-{}", std::process::id()));
    std::fs::create_dir_all(&local).map_err(|e| e.to_string())?;
    let cp_path = local.join("checkpoint.json");
    std::fs::write(&cp_path, text).map_err(|e| e.to_string())?;
    let cp = Checkpoint::read(&cp_path)?;
    let mut log = crate::detail::DiagnosticsLog::create(&local.join("helper"))?;
    let mut cache = Vec::new();
    let mut n = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Stopped".into());
        }
        send(&mut out, serde_json::json!({"next": true}))?;
        let msg = recv(&mut reader)?;
        if msg["done"].as_bool() == Some(true) {
            *status.lock().unwrap() = format!("Job finished; rendered {n} frames here");
            return Ok(n);
        }
        if msg["wait"].as_bool() == Some(true) {
            *status.lock().unwrap() = "Waiting: the remaining frames are being rendered elsewhere".into();
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let k = msg["frame"].as_u64().ok_or("bad reply from host")? as usize;
        *status.lock().unwrap() = format!("Rendering frame {k}");
        let image = cp.recipe.render_frame(k, &mut cache, cancel, &mut log)?;
        let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
        let mut png = Vec::new();
        image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut png), &rgba, image.size[0] as u32, image.size[1] as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
        send(&mut out, serde_json::json!({"put": k, "len": png.len()}))?;
        out.write_all(&png).map_err(|e| e.to_string())?;
        let ack = recv(&mut reader)?;
        if let Some(e) = ack["error"].as_str() {
            return Err(format!("Host rejected frame {k}: {e}"));
        }
        n += 1;
        rendered.store(n, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helper_renders_frames_over_tcp_without_shared_storage() {
        let dir = crate::root().join(format!("test-smoke/netfarm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = render_jobs::tests_support::small_job(&dir, 8);
        let host = host(path.clone()).unwrap();
        let addr: SocketAddr = format!("127.0.0.1:{}", host.port).parse().unwrap();
        // Wrong code is refused.
        let (stop, n, st) = (AtomicBool::new(false), AtomicUsize::new(0), Mutex::new(String::new()));
        assert!(join(addr, "000000x", &stop, &n, &st).is_err());
        // The helper renders every frame (nothing else is working on the job).
        // Meanwhile a long-lived child process starts, as FFmpeg does during an export: it must not
        // inherit the connection and hold it open after the helper leaves.
        let (got, child) = std::thread::scope(|s| {
            let child = s.spawn(|| {
                while n.load(Ordering::Relaxed) == 0 {
                    std::thread::yield_now();
                }
                let (program, args) = if cfg!(windows) { ("ping", ["-n", "60", "127.0.0.1"]) } else { ("ping", ["-c", "60", "127.0.0.1"]) };
                std::process::Command::new(program).args(args).stdout(std::process::Stdio::null()).spawn().ok()
            });
            (join(addr, &host.code, &stop, &n, &st).unwrap(), child.join().unwrap())
        });
        assert_eq!(got, 8);
        let scratch = path.parent().unwrap();
        for k in 0..8 {
            assert!(render_jobs::frame_path(scratch, k).exists(), "frame {k}");
        }
        assert!(std::fs::read_dir(scratch).unwrap().all(|e| !e.unwrap().path().to_string_lossy().ends_with(".claim")));
        assert_eq!(host.stats.lock().unwrap().received, 8);
        // The helper disconnected, so it is no longer listed as a worker.
        let t0 = std::time::Instant::now();
        while !host.stats.lock().unwrap().workers_info().is_empty() && t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let unlisted = host.stats.lock().unwrap().workers_info().is_empty();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(unlisted, "helper still listed {:?} after it left", t0.elapsed());
    }
    /// Real broadcast on this machine: a second instance is heard by the first.
    #[test]
    #[ignore]
    fn discovery_hears_a_second_instance() {
        let a = Discovery::start();
        let b = Discovery::start();
        b.me.lock().unwrap().activity = "test peer".into();
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(6) {
            if a.peers().iter().any(|p| p.info.activity == "test peer") {
                eprintln!("heard: {:?} (a: {:?}, b: {:?})", a.peers().iter().map(|p| (&p.info.host, p.addr)).collect::<Vec<_>>(), a.error, b.error);
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("second instance not heard (a: {:?}, b: {:?})", a.error, b.error);
    }
    #[test]
    fn announce_round_trips() {
        let a = Announce::local();
        let b: Announce = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(a, b);
    }
}
