//! Local engines, installed only when the person clicks: Dexter-1 in a
//! managed folder under the app's data folder, and the small pointer model
//! through Ollama. Every download says its size first, can be cancelled
//! (and then leaves nothing behind), and is verified before use. Nothing
//! here touches Qt: `ui.rs` runs the jobs on threads and shows [`Engines::view`].
//!
//! Dexter-1 is pinned twice. The server is Steelman-Labs/dexter at commit
//! [`DEXTER_COMMIT`] (its `src/interfaces` and `src/server`, built by `uv`
//! from GitHub's archive of that commit). The weights are Hugging Face
//! SteelmanLabs/Dexter-1-0.8B at revision [`WEIGHTS_REVISION`]; every file's
//! size and sha256 is in [`WEIGHTS`]. Those values come from the Hub's tree
//! API at that revision (`/api/models/SteelmanLabs/Dexter-1-0.8B/tree/<rev>?recursive=true`:
//! the LFS `oid` is the file's sha256; the small files' sha256 was computed
//! from a download whose git blob ids matched the tree's), and the 4.4 GB
//! `pretrained_model/model.safetensors` was hashed again from a full download
//! (`sha256sum`, it matched the LFS oid).
//!
//! PyTorch comes from download.pytorch.org for the hardware: CUDA on NVIDIA,
//! ROCm on AMD under Linux, CPU otherwise (dexter's own uv.lock pins its
//! CUDA index for Windows only, so installs use `uv pip install --no-sources`).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::pointer_auto;
use crate::settings::{self, Settings};
use crate::tied::spawn_tied_to_parent;

pub const DEXTER_REPO: &str = "https://github.com/Steelman-Labs/dexter";
pub const DEXTER_COMMIT: &str = "d0599e341ebfc1e4327d3c1020105bc5c9c7f20e";
pub const WEIGHTS_REPO: &str = "SteelmanLabs/Dexter-1-0.8B";
pub const WEIGHTS_REVISION: &str = "145b45ae6225c1623f0da38c93705b7cb0a6a4c6";
/// dexter-server's own pins for its Windows CUDA build; the same versions
/// from the index that fits the hardware elsewhere.
const TORCH: &str = "torch==2.10.0";
const TORCHVISION: &str = "torchvision==0.25.0";
/// dexter-server needs Python 3.13.
const PYTHON: &str = "3.13";
/// Where the server listens (Auto's loopback candidate).
pub const DEXTER_PORT: u16 = settings::LOOPBACK_DEXTER_PORT;
/// Loading the model may take a while on a CPU.
const START_TIMEOUT: Duration = Duration::from_secs(300);
/// The check right after installing waits longer than Auto's: a slow PC is
/// exactly what it should be able to say.
pub const FIRST_TIMING: Duration = Duration::from_secs(90);

/// Variables set for everything an install starts and for the server:
/// telemetry off, and nothing written outside the managed folder.
const QUIET: [(&str, &str); 6] = [
    ("HF_HUB_DISABLE_TELEMETRY", "1"),
    ("OPENVINO_TELEMETRY_DISABLE", "1"),
    ("DO_NOT_TRACK", "1"),
    ("HF_HUB_DISABLE_PROGRESS_BARS", "1"),
    // Plain HTTPS downloads of whole files: progress shows as they grow.
    ("HF_HUB_DISABLE_XET", "1"),
    ("UV_NO_PROGRESS", "1"),
];

/// One pinned file of the weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pinned {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

impl Pinned {
    fn new(path: &str, size: u64, sha256: &str) -> Self {
        Pinned {
            path: path.into(),
            size,
            sha256: sha256.into(),
        }
    }
}

/// Every file of the weights at [`WEIGHTS_REVISION`] (but `.gitattributes`).
pub fn weights() -> Vec<Pinned> {
    vec![
        Pinned::new(
            "LICENSE",
            11358,
            "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
        ),
        Pinned::new(
            "README.md",
            3593,
            "d65529970d0a7507dd0a8b8768c2c5263d79ebe4ea1f759baedf93189113d765",
        ),
        Pinned::new(
            "config.json",
            26,
            "8adea425017f5883b9a8ea1471edf623332891faf003e018a4356bdaed88d53f",
        ),
        Pinned::new(
            "model_settings.json",
            308,
            "a8abcd35b70e40b2e25e99161fe21b9371439e6bf3884f3da1583630d0384d09",
        ),
        Pinned::new(
            "pretrained_model/config.json",
            883,
            "95caed4e8ce6f4f0ffd008975ebe009c558ef317a85d4a817bb670e5d35fa63e",
        ),
        Pinned::new(
            "pretrained_model/model.safetensors",
            4_433_456_944,
            "55ba0e092d13f1369c4c2966d5d9c35be05011b38d0451a3bd19b5839fa13639",
        ),
        Pinned::new(
            "pretrained_model/policy_preprocessor_step_5_normalizer_processor.safetensors",
            368,
            "3f72decee9d0bb0ae2d22153de5542b74efdc28b8c1eadd04c51876bf231101c",
        ),
        Pinned::new(
            "processor/chat_template.jinja",
            7755,
            "273d8e0e683b885071fb17e08d71e5f2a5ddfb5309756181681de4f5a1822d80",
        ),
        Pinned::new(
            "processor/config.json",
            2584,
            "84670ee6ab7185bc4b4fe7a65a9d4fc86ea7196ec994b26fc6102b19887cca93",
        ),
        Pinned::new(
            "processor/merges.txt",
            3_353_259,
            "a9d356d7bdf1ef4949e3e748e95b8e10ad9d4e2e838eddc38a0a7b6b94d1db8d",
        ),
        Pinned::new(
            "processor/preprocessor_config.json",
            390,
            "27225450ac9c6529872ee1924fcb0962ff5634834f817040f444118116f4e516",
        ),
        Pinned::new(
            "processor/tokenizer.json",
            12_807_982,
            "5f9e4d4901a92b997e463c1f46055088b6cca5ca61a6522d1b9f64c4bb81cb42",
        ),
        Pinned::new(
            "processor/tokenizer_config.json",
            16709,
            "49e2b6e395f959f077f1e992b338919c0d4a9732fc6e613995e06557f843500c",
        ),
        Pinned::new(
            "processor/video_preprocessor_config.json",
            385,
            "7768af27c1fafa9cc9011c1dc20067e03f8915e03b63504550e11d5066986d13",
        ),
        Pinned::new(
            "processor/vocab.json",
            6_722_759,
            "ce99b4cb2983d118806ce0a8b777a35b093e2000a503ebde25853284c9dfa003",
        ),
    ]
}

// ------------------------------------------------------------------ hardware

/// Which PyTorch build fits this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Torch {
    Cuda,
    Rocm,
    Cpu,
}

impl Torch {
    pub fn index_url(self) -> &'static str {
        match self {
            Torch::Cuda => "https://download.pytorch.org/whl/cu128",
            Torch::Rocm => "https://download.pytorch.org/whl/rocm7.1",
            Torch::Cpu => "https://download.pytorch.org/whl/cpu",
        }
    }

    /// dexter-server's `--device` (ROCm builds use torch's cuda device names).
    pub fn device(self) -> &'static str {
        match self {
            Torch::Cuda | Torch::Rocm => "cuda:0",
            Torch::Cpu => "cpu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Torch::Cuda => "NVIDIA graphics (CUDA)",
            Torch::Rocm => "AMD graphics (ROCm)",
            Torch::Cpu => "the processor (CPU)",
        }
    }

    /// About how much PyTorch and the server's other packages download
    /// (download.pytorch.org's wheel sizes for 2.10.0, plus the rest).
    pub fn runtime_bytes(self) -> u64 {
        match self {
            Torch::Cuda => 3_600_000_000,
            Torch::Rocm => 5_800_000_000,
            Torch::Cpu => 600_000_000,
        }
    }
}

/// What the probe found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hardware {
    pub nvidia: bool,
    pub amd: bool,
    pub linux: bool,
}

impl Hardware {
    /// An NVIDIA GPU answers `nvidia-smi -L`; an AMD one under Linux has
    /// `/dev/kfd` and a DRM card from vendor 0x1002.
    pub fn detect() -> Hardware {
        let nvidia = find_program("nvidia-smi").is_some_and(|smi| {
            let mut cmd = Command::new(smi);
            cmd.arg("-L").stdin(Stdio::null()).stderr(Stdio::null());
            no_window(&mut cmd);
            cmd.output()
                .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("GPU"))
        });
        let linux = cfg!(target_os = "linux");
        let amd = linux
            && Path::new("/dev/kfd").exists()
            && std::fs::read_dir("/sys/class/drm").is_ok_and(|cards| {
                cards.flatten().any(|card| {
                    std::fs::read_to_string(card.path().join("device").join("vendor"))
                        .is_ok_and(|v| v.trim().eq_ignore_ascii_case("0x1002"))
                })
            });
        Hardware { nvidia, amd, linux }
    }
}

pub fn pick_torch(h: &Hardware) -> Torch {
    if h.nvidia {
        Torch::Cuda
    } else if h.amd && h.linux {
        Torch::Rocm
    } else {
        Torch::Cpu
    }
}

// ------------------------------------------------------------------ installing

/// Stops a download from another thread.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

pub const CANCELLED: &str = "Cancelled. Nothing was kept.";
pub const CHECKSUM_FAILED: &str = "The model download did not match its checksum. Nothing was kept; try again.";

/// Where an install is, for the progress bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub step: String,
    /// 0 to 1, or None while it cannot be told.
    pub fraction: Option<f64>,
}

/// One command of an install.
#[derive(Debug, Clone)]
pub struct Step {
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Grows as this step downloads, up to `bytes` (for the progress bar).
    pub watch: Option<PathBuf>,
    pub bytes: u64,
}

/// The managed folder of the Dexter-1 install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(root: PathBuf) -> Self {
        Layout { root }
    }

    fn venv(&self) -> PathBuf {
        self.root.join("venv")
    }

    fn bin(&self, name: &str) -> PathBuf {
        if cfg!(windows) {
            self.venv().join("Scripts").join(format!("{name}.exe"))
        } else {
            self.venv().join("bin").join(name)
        }
    }

    pub fn python(&self) -> PathBuf {
        self.bin("python")
    }

    pub fn server(&self) -> PathBuf {
        self.bin("dexter-server")
    }

    /// `HF_HOME` for the download and the server.
    pub fn hf_home(&self) -> PathBuf {
        self.root.join("hf")
    }

    fn repo_cache(&self) -> PathBuf {
        self.hf_home()
            .join("hub")
            .join(format!("models--{}", WEIGHTS_REPO.replace('/', "--")))
    }

    /// Where the pinned files land.
    pub fn weights_dir(&self) -> PathBuf {
        self.repo_cache().join("snapshots").join(WEIGHTS_REVISION)
    }

    /// The server asks the Hub for the repository's main branch; offline,
    /// that is this file, which names the pinned revision.
    fn refs_main(&self) -> PathBuf {
        self.repo_cache().join("refs").join("main")
    }

    fn marker(&self) -> PathBuf {
        self.root.join("installed.json")
    }

    fn log(&self) -> PathBuf {
        self.root.join("server.log")
    }

    /// The environment for anything started from this folder: telemetry off,
    /// uv's cache and Python here, the Hub offline once installed.
    fn env(&self) -> Vec<(String, OsString)> {
        let mut env: Vec<(String, OsString)> = QUIET.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
        env.push(("UV_CACHE_DIR".into(), self.root.join("uv-cache").into()));
        env.push(("UV_PYTHON_INSTALL_DIR".into(), self.root.join("python").into()));
        env.push(("UV_PYTHON_PREFERENCE".into(), "only-managed".into()));
        env.push(("UV_NO_CONFIG".into(), "1".into()));
        env.push(("HF_HOME".into(), self.hf_home().into()));
        env
    }
}

/// What a finished install wrote (and what the timing after it found).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub commit: String,
    pub revision: String,
    pub torch: Torch,
    /// One step's time on this PC, once measured.
    #[serde(default)]
    pub step_ms: Option<f64>,
}

/// Everything an install does, in order.
#[derive(Debug, Clone)]
pub struct Plan {
    pub layout: Layout,
    pub torch: Torch,
    pub steps: Vec<Step>,
    pub weights: Vec<Pinned>,
}

impl Plan {
    /// The real install with `uv` for `torch`.
    pub fn dexter(layout: Layout, uv: PathBuf, torch: Torch) -> Plan {
        let python: OsString = layout.python().into();
        let archive = format!("{DEXTER_REPO}/archive/{DEXTER_COMMIT}.tar.gz");
        let weights = weights();
        let model_bytes: u64 = weights.iter().map(|w| w.size).sum();
        let os = |s: &str| OsString::from(s);
        let mut fetch: Vec<OsString> = vec![
            os("-I"),
            os("-c"),
            os(FETCH_WEIGHTS),
            os(WEIGHTS_REPO),
            os(WEIGHTS_REVISION),
            layout.hf_home().join("hub").into(),
        ];
        fetch.extend(weights.iter().map(|w| os(&w.path)));
        let steps = vec![
            Step {
                label: "Getting Python".into(),
                program: uv.clone(),
                args: vec![os("venv"), os("--python"), os(PYTHON), layout.venv().into()],
                watch: None,
                bytes: 0,
            },
            Step {
                label: format!("Downloading PyTorch for {}", torch.label()),
                program: uv.clone(),
                args: vec![
                    os("pip"),
                    os("install"),
                    os("--python"),
                    python.clone(),
                    os("--index-url"),
                    os(torch.index_url()),
                    os(TORCH),
                    os(TORCHVISION),
                ],
                watch: Some(layout.root.join("uv-cache")),
                bytes: torch.runtime_bytes(),
            },
            Step {
                label: "Downloading the Dexter-1 server".into(),
                program: uv,
                args: vec![
                    os("pip"),
                    os("install"),
                    os("--python"),
                    python.clone(),
                    os("--no-sources"),
                    os(&format!("dexter-interfaces @ {archive}#subdirectory=src/interfaces")),
                    os(&format!("dexter-server @ {archive}#subdirectory=src/server")),
                ],
                watch: None,
                bytes: 0,
            },
            Step {
                label: "Downloading the model".into(),
                program: layout.python(),
                args: fetch,
                watch: Some(layout.hf_home()),
                bytes: model_bytes,
            },
        ];
        Plan {
            layout,
            torch,
            steps,
            weights,
        }
    }

    /// Everything it downloads, about.
    pub fn bytes(&self) -> u64 {
        self.weights.iter().map(|w| w.size).sum::<u64>() + self.torch.runtime_bytes()
    }
}

/// The weights at the pinned revision, with huggingface_hub from the new
/// environment (it handles the Hub's redirects and certificates).
const FETCH_WEIGHTS: &str = "import sys\n\
from huggingface_hub import snapshot_download\n\
snapshot_download(repo_id=sys.argv[1], revision=sys.argv[2], cache_dir=sys.argv[3], allow_patterns=sys.argv[4:])\n";

/// Runs the plan. On any failure or a cancel the managed folder is removed,
/// so nothing is left behind; on success it holds a verified install.
/// Blocks: run it on a thread.
pub fn install(plan: &Plan, progress: &dyn Fn(Progress), cancel: &Cancel) -> Result<Installed, String> {
    let result = run_plan(plan, progress, cancel);
    if result.is_err() {
        remove_dir(&plan.layout.root);
    }
    result
}

/// The last step of an install, after the download: no Cancel is offered.
pub const TIMING_STEP: &str = "Timing one step on this PC";

/// Whether an install runs, behind the one lock that a half install's wipe
/// holds from its check to the end of its delete: an install cannot begin
/// in between ([`Engines::dexter_begin`]).
pub type Installing = Arc<Mutex<bool>>;

/// A half install (the app quit or crashed mid-way: no marker) is removed;
/// true when there was one. Not while an install runs (`installing`).
pub fn wipe_half_install(layout: &Layout, installing: &Mutex<bool>) -> bool {
    let running = installing.lock().unwrap_or_else(PoisonError::into_inner);
    if *running || !layout.root.exists() || layout.marker().exists() {
        return false;
    }
    remove_dir(&layout.root);
    drop(running);
    true
}

/// Shown when Install is pressed while an unfinished install is being deleted.
pub const WIPING: &str = "An unfinished install is being removed. Try again in a moment.";

fn run_plan(plan: &Plan, progress: &dyn Fn(Progress), cancel: &Cancel) -> Result<Installed, String> {
    let layout = &plan.layout;
    // A half install from before (the app quit mid-way) starts again.
    if layout.root.exists() && !layout.marker().exists() {
        remove_dir(&layout.root);
    }
    std::fs::create_dir_all(&layout.root).map_err(|e| format!("Could not make {}: {e}", layout.root.display()))?;
    for step in &plan.steps {
        run_step(step, layout, progress, cancel)?;
    }
    progress(Progress {
        step: "Checking the model".into(),
        fraction: None,
    });
    for file in &plan.weights {
        if cancel.cancelled() {
            return Err(CANCELLED.into());
        }
        verify(&layout.weights_dir().join(&file.path), file, cancel)?;
    }
    let refs = layout.refs_main();
    if let Some(dir) = refs.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&refs, WEIGHTS_REVISION).map_err(|e| e.to_string())?;
    let installed = Installed {
        commit: DEXTER_COMMIT.into(),
        revision: WEIGHTS_REVISION.into(),
        torch: plan.torch,
        step_ms: None,
    };
    write_marker(layout, &installed)?;
    Ok(installed)
}

fn run_step(step: &Step, layout: &Layout, progress: &dyn Fn(Progress), cancel: &Cancel) -> Result<(), String> {
    let mut cmd = Command::new(&step.program);
    cmd.args(&step.args)
        .envs(layout.env())
        .env_remove("DEXTER_SERVER_KEY")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = spawn_tied_to_parent(&mut cmd)
        .map_err(|e| format!("{}: could not start {}: {e}", step.label, step.program.display()))?;
    let errors = tail_reader(child.stderr.take());
    let mut last = None;
    loop {
        if cancel.cancelled() {
            end(&mut child);
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let tail = errors.join().unwrap_or_default();
                return Err(match tail.lines().rev().find(|l| !l.trim().is_empty()) {
                    Some(line) => format!("{} failed: {}", step.label, line.trim()),
                    None => format!("{} failed.", step.label),
                });
            }
            Ok(None) => {}
            Err(e) => {
                end(&mut child);
                return Err(format!("{} failed: {e}", step.label));
            }
        }
        let fraction = step
            .watch
            .as_deref()
            .filter(|_| step.bytes > 0)
            .map(|dir| (dir_size(dir) as f64 / step.bytes as f64).min(1.0));
        let now = Progress {
            step: step.label.clone(),
            fraction: fraction.map(|f| (f * 100.0).floor() / 100.0),
        };
        if last.as_ref() != Some(&now) {
            progress(now.clone());
            last = Some(now);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The last of a child's stderr, read on a thread so the pipe never fills.
fn tail_reader(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut tail = String::new();
        if let Some(pipe) = pipe {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                tail.push_str(&line);
                tail.push('\n');
                if tail.len() > 4000 {
                    tail.drain(..tail.len() - 2000);
                }
            }
        }
        tail
    })
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The file's size and sha256 against its pin.
fn verify(path: &Path, pin: &Pinned, cancel: &Cancel) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(|_| CHECKSUM_FAILED.to_owned())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        if cancel.cancelled() {
            return Err(CANCELLED.into());
        }
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if size != pin.size || hex != pin.sha256 {
        return Err(CHECKSUM_FAILED.into());
    }
    Ok(())
}

fn write_marker(layout: &Layout, installed: &Installed) -> Result<(), String> {
    let text = serde_json::to_string_pretty(installed).map_err(|e| e.to_string())?;
    std::fs::write(layout.marker(), text).map_err(|e| format!("Could not save the install: {e}"))
}

/// The install in `layout`, if one finished.
pub fn installed(layout: &Layout) -> Option<Installed> {
    let text = std::fs::read_to_string(layout.marker()).ok()?;
    serde_json::from_str(&text).ok()
}

/// Records one step's time on this PC.
pub fn record_step_ms(layout: &Layout, ms: f64) -> Result<(), String> {
    let mut done = installed(layout).ok_or("Dexter-1 is not installed.")?;
    done.step_ms = Some(ms);
    write_marker(layout, &done)
}

/// Removes a folder, trying again for a moment (Windows keeps a file busy
/// for a little after its process ended).
fn remove_dir(dir: &Path) {
    for _ in 0..20 {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(100)),
            _ => return,
        }
    }
}

/// Bytes under `dir`, links not followed.
fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.path().symlink_metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

// ------------------------------------------------------------------ running Dexter

/// The installed Dexter-1 server, started on [`DEXTER_PORT`] only when
/// asked (Auto chose it, or the timing after the install) and stopped on quit.
pub struct Dexter {
    layout: Layout,
    port: u16,
    /// The server command, when not the installed one (tests).
    command: Option<Vec<OsString>>,
    child: Option<Child>,
    /// Set at quit: nothing starts after it.
    closing: bool,
}

impl Dexter {
    pub fn new(layout: Layout) -> Self {
        Dexter {
            layout,
            port: DEXTER_PORT,
            command: None,
            child: None,
            closing: false,
        }
    }

    /// Another server command and port (tests).
    pub fn with_command(mut self, command: Vec<OsString>, port: u16) -> Self {
        self.command = Some(command);
        self.port = port;
        self
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn installed(&self) -> Option<Installed> {
        installed(&self.layout)
    }

    pub fn running(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn url(&self) -> String {
        settings::loopback_dexter_url(self.port)
    }

    /// The app is quitting: the server stops and none starts again.
    pub fn close(&mut self) {
        self.closing = true;
        self.stop();
    }

    /// Starts the server unless it runs; `ready` then says when it listens.
    pub fn launch(&mut self) -> Result<(), String> {
        if self.closing {
            return Err("Falling Fast is quitting.".into());
        }
        if self.running() {
            return Ok(());
        }
        let installed = self.installed().ok_or("Dexter-1 is not installed.")?;
        let port = self.port.to_string();
        let (program, args) = match &self.command {
            Some(command) => {
                let (program, args) = command.split_first().ok_or("no server command")?;
                (PathBuf::from(program), args.to_vec())
            }
            None => (
                self.layout.server(),
                [
                    "serve",
                    "--host",
                    "127.0.0.1",
                    "--port",
                    &port,
                    "--device",
                    installed.torch.device(),
                ]
                .map(OsString::from)
                .to_vec(),
            ),
        };
        let log = std::fs::File::create(self.layout.log()).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&program);
        cmd.args(&args)
            .envs(self.layout.env())
            .env("HF_HUB_OFFLINE", "1")
            // Loopback only, so no key: an empty one would stop it.
            .env_remove("DEXTER_SERVER_KEY")
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        no_window(&mut cmd);
        self.child = Some(spawn_tied_to_parent(&mut cmd).map_err(|e| format!("Dexter-1 could not start: {e}"))?);
        Ok(())
    }

    /// `Ok(Some(url))` once the launched server listens, `Ok(None)` while it
    /// loads, `Err` when it stopped (with its last log line).
    pub fn ready(&mut self) -> Result<Option<String>, String> {
        let Some(child) = self.child.as_mut() else {
            return Err("Dexter-1 is not running.".into());
        };
        if !matches!(child.try_wait(), Ok(None)) {
            self.child = None;
            let tail = std::fs::read_to_string(self.layout.log()).unwrap_or_default();
            let line = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(format!("Dexter-1 stopped while starting. {}", line.trim())
                .trim()
                .to_owned());
        }
        let listening =
            std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_millis(300))
                .is_ok();
        Ok(listening.then(|| self.url()))
    }

    /// Starts the server (unless it runs) and waits until it listens.
    /// Blocks while the model loads: off the GUI thread.
    pub fn start(&mut self) -> Result<String, String> {
        self.launch()?;
        let end_at = Instant::now() + START_TIMEOUT;
        loop {
            if let Some(url) = self.ready()? {
                return Ok(url);
            }
            if Instant::now() > end_at {
                self.stop();
                return Err("Dexter-1 did not start in five minutes.".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            end(&mut child);
        }
    }

    /// Stops it and deletes the whole managed folder.
    pub fn remove(&mut self) -> Result<(), String> {
        self.stop();
        remove_dir(&self.layout.root);
        if self.layout.root.exists() {
            return Err(format!(
                "Some files could not be removed from {}.",
                self.layout.root.display()
            ));
        }
        Ok(())
    }
}

/// `Dexter::start` for a server shared with the GUI thread: the lock is
/// held only for moments, so stopping it (quit) never waits for the load.
pub fn start_shared(dexter: &std::sync::Mutex<Dexter>) -> Result<String, String> {
    let lock = || dexter.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    lock().launch()?;
    let end_at = Instant::now() + START_TIMEOUT;
    loop {
        if let Some(url) = lock().ready()? {
            return Ok(url);
        }
        if Instant::now() > end_at {
            lock().stop();
            return Err("Dexter-1 did not start in five minutes.".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

impl Drop for Dexter {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the timing right after an install says.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Fast(f64),
    TooSlow(f64),
    NoAnswer(String),
}

pub fn verdict(timing: Result<f64, String>) -> Verdict {
    match timing {
        Ok(ms) if ms < pointer_auto::LIMIT_MS => Verdict::Fast(ms),
        Ok(ms) => Verdict::TooSlow(ms),
        Err(why) => Verdict::NoAnswer(why),
    }
}

impl Verdict {
    pub fn text(&self, freed: u64) -> String {
        match self {
            Verdict::Fast(ms) => format!(
                "Dexter-1 runs on this PC: one step takes {}. Auto uses it.",
                pointer_auto::duration_text(*ms)
            ),
            Verdict::TooSlow(ms) => format!(
                "This PC is too slow for Dexter-1: one step takes {}, and it needs under {}. Normal clicking is used. Remove it to free {}?",
                pointer_auto::duration_text(*ms),
                pointer_auto::duration_text(pointer_auto::LIMIT_MS),
                size_text(freed)
            ),
            Verdict::NoAnswer(why) => format!(
                "Dexter-1 is installed but did not answer ({why}). Remove it to free {}?",
                size_text(freed)
            ),
        }
    }

    /// Too slow or silent: offer removal.
    pub fn offers_removal(&self) -> bool {
        !matches!(self, Verdict::Fast(_))
    }
}

// ------------------------------------------------------------------ the small pointer model

pub const SMALL_POINTER_MODEL: &str = "qwen3-vl:2b-instruct";
pub const SMALL_POINTER_SPEC: &str = "vlm:ollama:qwen3-vl:2b-instruct";
pub const OLLAMA_DOWNLOAD: &str = "https://ollama.com/download";
/// The model's layers in Ollama's registry (manifest of
/// `library/qwen3-vl:2b-instruct`): their digests and sizes. Ollama checks
/// each layer's sha256 itself as it pulls.
pub const SMALL_POINTER_LAYERS: [(&str, u64); 5] = [
    (
        "bd2179e37645d5435e0214e5399e5997408a7e9685ba527cbb60726e6a32fd99",
        1_108_016_576,
    ),
    (
        "4dc7bc5863d7fc3ad784acf677f72f009ab5fd3758855f1996b678b621817190",
        822_540_352,
    ),
    (
        "7339fa418c9ad3e8e12e74ad0fd26a9cc4be8703f9c110728a992b193be85cb2",
        11_355,
    ),
    ("f6417cb1e26962991f8e875a93f3cb0f92bc9b4955e004881251ccbf934a19d2", 42),
    ("2288b043131565ce643c8200cbfdec28f7621b84ffd7cc48336c812740e0b66a", 206),
];

pub fn small_pointer_bytes() -> u64 {
    SMALL_POINTER_LAYERS.iter().map(|(_, size)| size).sum()
}

pub fn ollama_missing_text() -> String {
    format!("Ollama is not installed. Get it from {OLLAMA_DOWNLOAD}, then come back here.")
}

/// The `ollama` command: on PATH, or where its Windows installer puts it.
pub fn find_ollama() -> Option<PathBuf> {
    find_program("ollama").or_else(|| {
        cfg!(windows)
            .then(|| std::env::var_os("LOCALAPPDATA"))
            .flatten()
            .map(|d| PathBuf::from(d).join("Programs").join("Ollama").join("ollama.exe"))
            .filter(|p| p.is_file())
    })
}

/// Ollama's model folder, for removing a cancelled pull's partial files.
pub fn ollama_models_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OLLAMA_MODELS") {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(|home| PathBuf::from(home).join(".ollama").join("models"))
}

/// `ollama pull model`. Without Ollama (`ollama` None) it says where to get
/// it. A cancel ends the pull and deletes its partial downloads in `models`.
/// Blocks: run it on a thread.
pub fn ollama_pull(
    ollama: Option<&Path>,
    model: &str,
    models: Option<&Path>,
    progress: &dyn Fn(Progress),
    cancel: &Cancel,
) -> Result<(), String> {
    let ollama = ollama.ok_or_else(ollama_missing_text)?;
    let mut cmd = Command::new(ollama);
    cmd.args(["pull", model])
        .env("DO_NOT_TRACK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = spawn_tied_to_parent(&mut cmd).map_err(|e| format!("Ollama could not start: {e}"))?;
    let seen = Arc::new(std::sync::Mutex::new(PullProgress::default()));
    let readers: Vec<_> = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|pipe| {
        let seen = seen.clone();
        std::thread::spawn(move || read_pull(pipe, &seen))
    })
    .collect();
    let label = format!("Downloading {model}");
    let mut last = None;
    let status = loop {
        if cancel.cancelled() {
            end(&mut child);
            if let Some(models) = models {
                remove_partials(models);
            }
            return Err(CANCELLED.into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                end(&mut child);
                return Err(format!("Ollama failed: {e}"));
            }
        }
        let fraction = seen.lock().ok().and_then(|s| s.fraction());
        let now = Progress {
            step: label.clone(),
            fraction,
        };
        if last.as_ref() != Some(&now) {
            progress(now.clone());
            last = Some(now);
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    for reader in readers {
        let _ = reader.join();
    }
    if status.success() {
        return Ok(());
    }
    let error = seen.lock().ok().map(|s| s.last_line.clone()).unwrap_or_default();
    Err(if error.is_empty() {
        "Ollama could not download the model.".into()
    } else {
        format!("Ollama could not download the model: {error}")
    })
}

/// What `ollama pull` printed so far: per layer, how far it got.
#[derive(Debug, Default)]
struct PullProgress {
    percent: std::collections::HashMap<&'static str, f64>,
    last_line: String,
}

impl PullProgress {
    /// "pulling bd2179e37645:  45% ▕██   ▏ 500 MB/1.1 GB" (with terminal codes).
    fn line(&mut self, raw: &str) {
        let line = strip_ansi(raw);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        self.last_line = line.chars().take(120).collect();
        let Some(rest) = line.strip_prefix("pulling ") else {
            return;
        };
        let Some((digest, rest)) = rest.split_once(':') else {
            return;
        };
        let Some(layer) = SMALL_POINTER_LAYERS
            .iter()
            .map(|(d, _)| *d)
            .find(|d| digest.len() >= 12 && d.starts_with(digest.trim()))
        else {
            return;
        };
        let pct = rest
            .split_whitespace()
            .find_map(|w| w.strip_suffix('%'))
            .and_then(|p| p.parse::<f64>().ok());
        if let Some(pct) = pct {
            self.percent.insert(layer, pct.clamp(0.0, 100.0));
        }
    }

    fn fraction(&self) -> Option<f64> {
        if self.percent.is_empty() {
            return None;
        }
        let done: f64 = SMALL_POINTER_LAYERS
            .iter()
            .map(|(d, size)| self.percent.get(d).copied().unwrap_or(0.0) / 100.0 * *size as f64)
            .sum();
        Some(((done / small_pointer_bytes() as f64) * 100.0).floor() / 100.0)
    }
}

fn read_pull(mut pipe: Box<dyn Read + Send>, seen: &std::sync::Mutex<PullProgress>) {
    let mut buf = [0u8; 4096];
    let mut pending = String::new();
    while let Ok(n) = pipe.read(&mut buf) {
        if n == 0 {
            break;
        }
        pending.push_str(&String::from_utf8_lossy(&buf[..n]));
        // Progress bars redraw with \r; finished lines end with \n.
        while let Some(at) = pending.find(['\r', '\n']) {
            let line: String = pending.drain(..=at).collect();
            if let Ok(mut seen) = seen.lock() {
                seen.line(&line);
            }
        }
        // A bar being drawn has no end yet: read it as it stands.
        if let Ok(mut seen) = seen.lock() {
            seen.line(&pending);
        }
    }
    if let Ok(mut seen) = seen.lock() {
        seen.line(&pending);
    }
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // ESC [ ... letter
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A cancelled pull's partial files of this model's layers.
fn remove_partials(models: &Path) {
    let Ok(entries) = std::fs::read_dir(models.join("blobs")) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains("-partial")
            && SMALL_POINTER_LAYERS
                .iter()
                .any(|(digest, _)| name.starts_with(&format!("sha256-{digest}")))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ------------------------------------------------------------------ what Settings shows

#[derive(Debug, Clone, PartialEq)]
enum Job {
    Idle,
    Running(Progress),
}

/// The "Local engines" section's state, between the jobs.
#[derive(Debug)]
pub struct Engines {
    torch: Torch,
    uv: Option<PathBuf>,
    ollama: Option<PathBuf>,
    installed: Option<Installed>,
    dexter_job: Job,
    dexter_cancel: Cancel,
    /// An install runs (or its first timing): a probe must not wipe it.
    installing: Installing,
    dexter_message: String,
    verdict: Option<Verdict>,
    small_job: Job,
    small_cancel: Cancel,
    small_message: String,
}

impl Engines {
    /// `uv` and `ollama` as found on this PC (None: not there).
    pub fn new(torch: Torch, uv: Option<PathBuf>, ollama: Option<PathBuf>, installed: Option<Installed>) -> Self {
        let verdict = installed.as_ref().and_then(|i| i.step_ms).map(|ms| verdict(Ok(ms)));
        Engines {
            torch,
            uv,
            ollama,
            installed,
            dexter_job: Job::Idle,
            dexter_cancel: Cancel::default(),
            installing: Arc::default(),
            dexter_message: String::new(),
            verdict,
            small_job: Job::Idle,
            small_cancel: Cancel::default(),
            small_message: String::new(),
        }
    }

    /// The probes again (when the window opens: Ollama may be new).
    pub fn found(&mut self, torch: Torch, uv: Option<PathBuf>, ollama: Option<PathBuf>) {
        self.torch = torch;
        self.uv = uv;
        self.ollama = ollama;
    }

    pub fn ollama(&self) -> Option<&Path> {
        self.ollama.as_deref()
    }

    pub fn torch(&self) -> Torch {
        self.torch
    }

    /// Set while an install runs, for `wipe_half_install` on another thread.
    pub fn installing(&self) -> Installing {
        self.installing.clone()
    }

    fn set_installing(&self, on: bool) {
        *self.installing.lock().unwrap_or_else(PoisonError::into_inner) = on;
    }

    /// The plan for an install, or why there is none. Starts the job.
    pub fn dexter_begin(&mut self, layout: Layout) -> Result<(Plan, Cancel), String> {
        if self.dexter_job != Job::Idle {
            return Err("Dexter-1 is being installed.".into());
        }
        let Some(uv) = self.uv.clone() else {
            self.dexter_message =
                "Installing needs uv, which this Falling Fast did not bring. Install uv (docs.astral.sh/uv), then try again."
                    .into();
            return Err(self.dexter_message.clone());
        };
        // A wipe holds the lock from its check to the end of its delete:
        // the install waits for it to finish (never the GUI thread).
        match self.installing.try_lock() {
            Ok(mut running) => *running = true,
            Err(TryLockError::Poisoned(p)) => *p.into_inner() = true,
            Err(TryLockError::WouldBlock) => {
                self.dexter_message = WIPING.into();
                return Err(self.dexter_message.clone());
            }
        }
        self.dexter_cancel = Cancel::default();
        self.dexter_message.clear();
        self.verdict = None;
        self.dexter_job = Job::Running(Progress {
            step: "Starting".into(),
            fraction: None,
        });
        Ok((Plan::dexter(layout, uv, self.torch), self.dexter_cancel.clone()))
    }

    pub fn dexter_progress(&mut self, p: Progress) {
        if self.dexter_job != Job::Idle {
            self.dexter_job = Job::Running(p);
        }
    }

    pub fn dexter_cancel(&self) {
        self.dexter_cancel.cancel();
    }

    /// The install ended; a finished one is timed next (`dexter_timed`).
    pub fn dexter_installed(&mut self, result: Result<Installed, String>) {
        match result {
            Ok(done) => {
                self.installed = Some(done);
                self.dexter_job = Job::Running(Progress {
                    step: TIMING_STEP.into(),
                    fraction: None,
                });
            }
            Err(why) => {
                self.dexter_job = Job::Idle;
                self.set_installing(false);
                self.dexter_message = why;
            }
        }
    }

    /// The step timed right after the install.
    pub fn dexter_timed(&mut self, timing: Result<f64, String>) -> Verdict {
        self.dexter_job = Job::Idle;
        self.set_installing(false);
        if let (Ok(ms), Some(done)) = (&timing, self.installed.as_mut()) {
            done.step_ms = Some(*ms);
        }
        let v = verdict(timing);
        self.verdict = Some(v.clone());
        v
    }

    pub fn dexter_removed(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.installed = None;
                self.verdict = None;
                self.dexter_message = "Dexter-1 is removed.".into();
            }
            Err(why) => self.dexter_message = why,
        }
    }

    pub fn dexter_busy(&self) -> bool {
        self.dexter_job != Job::Idle
    }

    /// Starts a pull; Err (shown) when Ollama is missing.
    pub fn small_begin(&mut self) -> Result<Cancel, String> {
        if self.small_job != Job::Idle {
            return Err("The model is being downloaded.".into());
        }
        if self.ollama.is_none() {
            self.small_message = ollama_missing_text();
            return Err(self.small_message.clone());
        }
        self.small_cancel = Cancel::default();
        self.small_message.clear();
        self.small_job = Job::Running(Progress {
            step: format!("Downloading {SMALL_POINTER_MODEL}"),
            fraction: None,
        });
        Ok(self.small_cancel.clone())
    }

    pub fn small_progress(&mut self, p: Progress) {
        if self.small_job != Job::Idle {
            self.small_job = Job::Running(p);
        }
    }

    pub fn small_cancel(&self) {
        self.small_cancel.cancel();
    }

    pub fn small_done(&mut self, result: Result<(), String>) {
        self.small_job = Job::Idle;
        self.small_message = match result {
            Ok(()) => String::new(),
            Err(why) => why,
        };
    }

    /// The section as the Settings window shows it.
    pub fn view(&self, s: &Settings) -> Value {
        let job = |j: &Job| match j {
            Job::Idle => json!({"running": false, "step": "", "fraction": -1.0}),
            // Timing one step cannot be cancelled: it ends within its limit.
            Job::Running(p) => json!({
                "running": true,
                "step": p.step,
                "fraction": p.fraction.unwrap_or(-1.0),
                "cancellable": p.step != TIMING_STEP,
            }),
        };
        let model_bytes: u64 = weights().iter().map(|w| w.size).sum();
        let total = model_bytes + self.torch.runtime_bytes();
        let installed = self.installed.is_some();
        let status = match (&self.verdict, installed) {
            (Some(v), true) => v.text(total),
            (None, true) => "Dexter-1 is installed. Auto times it with the other servers.".into(),
            _ => String::new(),
        };
        json!({
            "dexter": {
                "installed": installed,
                "size": format!(
                    "Downloads about {}: the model {} and PyTorch for {} about {}.",
                    size_text(total),
                    size_text(model_bytes),
                    self.torch.label(),
                    size_text(self.torch.runtime_bytes())
                ),
                "job": job(&self.dexter_job),
                "status": status,
                "too_slow": self.verdict.as_ref().is_some_and(Verdict::offers_removal) && installed,
                "message": self.dexter_message,
                "can_install": self.uv.is_some(),
            },
            "small": {
                "model": SMALL_POINTER_MODEL,
                "size": format!("Downloads about {} through Ollama.", size_text(small_pointer_bytes())),
                "ollama": self.ollama.is_some(),
                "link": OLLAMA_DOWNLOAD,
                "missing": if self.ollama.is_some() { String::new() } else { ollama_missing_text() },
                "job": job(&self.small_job),
                "in_use": s.local_pointer == SMALL_POINTER_SPEC,
                "message": self.small_message,
            },
        })
    }
}

/// "4.5 GB", "600 MB".
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", bytes.div_ceil(1_000_000))
    }
}

// ------------------------------------------------------------------ helpers

/// A program on PATH (or, for `uv`, the one next to the app first).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join(&file)))
        .filter(|p| name == "uv" && p.is_file());
    beside.or_else(|| {
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .map(|dir| dir.join(&file))
            .find(|p| p.is_file())
    })
}

fn no_window(_cmd: &mut Command) {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(_cmd, 0x0800_0000);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("freefall-engines-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A plan whose one "download" writes `content` where the weights go.
    fn fake_plan(root: &Path, content: &str, pinned: &str) -> Plan {
        let layout = Layout::new(root.to_path_buf());
        let file = layout.weights_dir().join("pretrained_model").join("model.safetensors");
        let script = format!(
            "import os, sys\nos.makedirs(os.path.dirname(sys.argv[1]), exist_ok=True)\nopen(sys.argv[1], 'w').write({content:?})\n"
        );
        Plan {
            torch: Torch::Cpu,
            steps: vec![Step {
                label: "Downloading the model".into(),
                program: "python3".into(),
                args: vec!["-c".into(), script.into(), file.into()],
                watch: Some(layout.hf_home()),
                bytes: pinned.len() as u64,
            }],
            weights: vec![Pinned::new(
                "pretrained_model/model.safetensors",
                pinned.len() as u64,
                &sha(pinned.as_bytes()),
            )],
            layout,
        }
    }

    #[test]
    fn dexter_install_verifies_the_weights_hash() {
        let root = temp("hash");
        let wrong = install(
            &fake_plan(&root, "tampered", "the real model"),
            &|_| {},
            &Cancel::default(),
        );
        assert_eq!(wrong, Err(CHECKSUM_FAILED.into()));
        assert!(!root.exists(), "a file that does not match is not kept");

        let seen = std::sync::Mutex::new(Vec::new());
        let done = install(
            &fake_plan(&root, "the real model", "the real model"),
            &|p| seen.lock().unwrap().push(p.step),
            &Cancel::default(),
        )
        .expect("a matching file installs");
        assert_eq!(done.revision, WEIGHTS_REVISION);
        assert_eq!(done.commit, DEXTER_COMMIT);
        let layout = Layout::new(root.clone());
        assert_eq!(installed(&layout), Some(done));
        // The server finds the pinned revision offline.
        assert_eq!(std::fs::read_to_string(layout.refs_main()).unwrap(), WEIGHTS_REVISION);
        assert!(seen.lock().unwrap().iter().any(|s| s == "Checking the model"));
        record_step_ms(&layout, 9800.0).unwrap();
        assert_eq!(installed(&layout).unwrap().step_ms, Some(9800.0));
        let mut dexter = Dexter::new(layout);
        dexter.remove().unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn the_pins_are_the_published_ones() {
        let w = weights();
        let model = w
            .iter()
            .find(|p| p.path == "pretrained_model/model.safetensors")
            .unwrap();
        assert_eq!(model.size, 4_433_456_944);
        assert_eq!(
            model.sha256,
            "55ba0e092d13f1369c4c2966d5d9c35be05011b38d0451a3bd19b5839fa13639"
        );
        assert!(w.iter().all(|p| p.sha256.len() == 64));
        assert_eq!(DEXTER_COMMIT.len(), 40);
        let plan = Plan::dexter(Layout::new(temp("plan")), "uv".into(), Torch::Cpu);
        let args: Vec<String> = plan
            .steps
            .iter()
            .flat_map(|s| s.args.iter().map(|a| a.to_string_lossy().into_owned()))
            .collect();
        assert!(
            args.iter()
                .any(|a| a.contains(DEXTER_COMMIT) && a.ends_with("#subdirectory=src/server"))
        );
        assert!(args.contains(&"--no-sources".to_owned()));
        assert!(args.contains(&"https://download.pytorch.org/whl/cpu".to_owned()));
        assert!(args.contains(&WEIGHTS_REVISION.to_owned()));
        let env = Layout::new(temp("plan")).env();
        for (k, v) in [("HF_HUB_DISABLE_TELEMETRY", "1"), ("OPENVINO_TELEMETRY_DISABLE", "1")] {
            assert!(env.iter().any(|(n, x)| n == k && x == v), "{k}");
        }
    }

    #[test]
    fn the_hardware_picks_the_torch_build() {
        let h = |nvidia, amd, linux| Hardware { nvidia, amd, linux };
        assert_eq!(pick_torch(&h(true, false, true)), Torch::Cuda);
        assert_eq!(pick_torch(&h(true, false, false)), Torch::Cuda);
        assert_eq!(pick_torch(&h(false, true, true)), Torch::Rocm);
        assert_eq!(
            pick_torch(&h(false, true, false)),
            Torch::Cpu,
            "ROCm builds are Linux only"
        );
        assert_eq!(pick_torch(&h(false, false, true)), Torch::Cpu);
        assert_eq!(Torch::Rocm.device(), "cuda:0");
        assert_eq!(Torch::Cpu.device(), "cpu");
        assert!(Torch::Cuda.index_url().ends_with("/cu128"));
    }

    #[test]
    fn dexter_install_reports_too_slow_and_offers_removal() {
        let s = Settings::default();
        let mut e = Engines::new(Torch::Cpu, Some("uv".into()), None, None);
        let v = e.view(&s);
        assert!(!v["dexter"]["installed"].as_bool().unwrap());
        // The size is shown before anything downloads.
        assert_eq!(
            v["dexter"]["size"],
            "Downloads about 5.1 GB: the model 4.5 GB and PyTorch for the processor (CPU) about 600 MB."
        );
        let (plan, _cancel) = e.dexter_begin(Layout::new(temp("slow"))).unwrap();
        assert_eq!(plan.steps.len(), 4);
        assert!(
            e.dexter_begin(Layout::new(temp("slow"))).is_err(),
            "one install at a time"
        );
        e.dexter_installed(Ok(Installed {
            commit: DEXTER_COMMIT.into(),
            revision: WEIGHTS_REVISION.into(),
            torch: Torch::Cpu,
            step_ms: None,
        }));
        assert_eq!(e.view(&s)["dexter"]["job"]["step"], "Timing one step on this PC");
        assert_eq!(
            e.view(&s)["dexter"]["job"]["cancellable"],
            false,
            "no Cancel that does nothing"
        );
        assert_eq!(e.dexter_timed(Ok(9800.0)), Verdict::TooSlow(9800.0));
        let v = e.view(&s);
        assert!(v["dexter"]["too_slow"].as_bool().unwrap(), "removal offered");
        assert_eq!(
            v["dexter"]["status"],
            "This PC is too slow for Dexter-1: one step takes 9.8 s, and it needs under 700 ms. Normal clicking is used. Remove it to free 5.1 GB?"
        );
        assert!(!v["dexter"]["job"]["running"].as_bool().unwrap());
        // A fast PC is told it is used, and nothing is offered.
        e.dexter_timed(Ok(180.0));
        assert!(!e.view(&s)["dexter"]["too_slow"].as_bool().unwrap());
        assert!(verdict(Err("no answer in 90 s".into())).offers_removal());
        e.dexter_removed(Ok(()));
        assert!(!e.view(&s)["dexter"]["installed"].as_bool().unwrap());
        // A PC without uv is told so instead of failing silently.
        let mut no_uv = Engines::new(Torch::Cpu, None, None, None);
        assert!(no_uv.dexter_begin(Layout::new(temp("nouv"))).is_err());
        assert!(
            no_uv.view(&s)["dexter"]["message"]
                .as_str()
                .unwrap()
                .contains("needs uv")
        );
    }

    #[test]
    fn cancelled_download_leaves_nothing_behind() {
        let root = temp("cancel");
        let layout = Layout::new(root.clone());
        let part = layout.hf_home().join("blob.incomplete");
        let script = "import sys, time\nimport os\nos.makedirs(os.path.dirname(sys.argv[1]), exist_ok=True)\nopen(sys.argv[1], 'wb').write(b'x' * 1000)\ntime.sleep(30)\n";
        let plan = Plan {
            torch: Torch::Cpu,
            steps: vec![Step {
                label: "Downloading the model".into(),
                program: "python3".into(),
                args: vec!["-c".into(), script.into(), part.clone().into()],
                watch: Some(layout.hf_home()),
                bytes: 2000,
            }],
            weights: Vec::new(),
            layout,
        };
        let cancel = Cancel::default();
        let started = Instant::now();
        let result = std::thread::scope(|scope| {
            let run = scope.spawn(|| install(&plan, &|_| {}, &cancel));
            while !part.exists() && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(20));
            }
            cancel.cancel();
            run.join().unwrap()
        });
        assert_eq!(result, Err(CANCELLED.into()));
        assert!(started.elapsed() < Duration::from_secs(10), "the download ends at once");
        assert!(!root.exists(), "nothing left behind");

        // Ollama: the pull ends and its partial files go (others stay).
        let models = temp("ollama-models");
        std::fs::create_dir_all(models.join("blobs")).unwrap();
        let keep = models.join("blobs").join("sha256-0000-partial");
        std::fs::write(&keep, "another model").unwrap();
        let digest = SMALL_POINTER_LAYERS[0].0;
        let fake = models.join("ollama.py");
        std::fs::write(
            &fake,
            format!(
                "import sys, time\nopen({:?}, 'w').write('x')\nopen({:?}, 'w').write('x')\nprint('pulling {}:  45%', file=sys.stderr, flush=True)\ntime.sleep(30)\n",
                models.join("blobs").join(format!("sha256-{digest}-partial")),
                models.join("blobs").join(format!("sha256-{digest}-partial-0")),
                &digest[..12]
            ),
        )
        .unwrap();
        let ollama = write_launcher(&models, &fake);
        let cancel = Cancel::default();
        let seen = std::sync::Mutex::new(None);
        let result = std::thread::scope(|scope| {
            let run = scope.spawn(|| {
                ollama_pull(
                    Some(&ollama),
                    SMALL_POINTER_MODEL,
                    Some(&models),
                    &|p| *seen.lock().unwrap() = p.fraction,
                    &cancel,
                )
            });
            let start = Instant::now();
            while seen.lock().unwrap().is_none() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(20));
            }
            cancel.cancel();
            run.join().unwrap()
        });
        assert_eq!(result, Err(CANCELLED.into()));
        let fraction = seen.lock().unwrap().expect("progress was read");
        assert!(fraction > 0.2 && fraction < 0.3, "{fraction}");
        let left: Vec<_> = std::fs::read_dir(models.join("blobs"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, [keep.file_name().unwrap()], "only another model's file stays");
        let _ = std::fs::remove_dir_all(models);
    }

    /// An `ollama` command that runs `script` with python3.
    fn write_launcher(dir: &Path, script: &Path) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let launcher = dir.join("ollama");
            std::fs::write(&launcher, format!("#!/bin/sh\nexec python3 {:?} \"$@\"\n", script)).unwrap();
            std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
            launcher
        }
        #[cfg(windows)]
        {
            let launcher = dir.join("ollama.cmd");
            std::fs::write(&launcher, format!("@python3 \"{}\" %*\r\n", script.display())).unwrap();
            launcher
        }
    }

    #[test]
    fn ollama_missing_links_to_its_download() {
        let s = Settings::default();
        let mut e = Engines::new(Torch::Cpu, None, None, None);
        let v = e.view(&s);
        assert!(!v["small"]["ollama"].as_bool().unwrap());
        assert_eq!(v["small"]["link"], OLLAMA_DOWNLOAD);
        assert!(v["small"]["missing"].as_str().unwrap().contains(OLLAMA_DOWNLOAD));
        assert_eq!(v["small"]["size"], "Downloads about 1.9 GB through Ollama.");
        assert!(e.small_begin().is_err(), "nothing to pull with");
        let pulled = ollama_pull(None, SMALL_POINTER_MODEL, None, &|_| {}, &Cancel::default());
        assert!(pulled.unwrap_err().contains(OLLAMA_DOWNLOAD));

        // With Ollama it pulls, and the model in use is shown as such.
        let mut e = Engines::new(Torch::Cpu, None, Some("ollama".into()), None);
        assert!(e.small_begin().is_ok());
        e.small_done(Ok(()));
        let using = Settings {
            local_pointer: SMALL_POINTER_SPEC.into(),
            ..Settings::default()
        };
        assert!(e.view(&using)["small"]["in_use"].as_bool().unwrap());
        assert!(e.view(&using)["small"]["missing"].as_str().unwrap().is_empty());
    }

    #[test]
    fn a_pull_that_finishes_reports_its_progress() {
        let dir = temp("pull");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("ollama.py");
        let (big, projector) = (&SMALL_POINTER_LAYERS[0].0[..12], &SMALL_POINTER_LAYERS[1].0[..12]);
        std::fs::write(
            &script,
            format!(
                "import sys, time\nfor p in (10, 100):\n    sys.stderr.write('\\x1b[?25l\\rpulling {big}: %3d%% \u{2595}\u{2588}  \u{258f} 1.1 GB' % p)\n    sys.stderr.flush(); time.sleep(0.6)\nsys.stderr.write('\\npulling {projector}: 100%\\nverifying sha256 digest\\nsuccess\\n')\n"
            ),
        )
        .unwrap();
        let ollama = write_launcher(&dir, &script);
        let seen = std::sync::Mutex::new(Vec::new());
        ollama_pull(
            Some(&ollama),
            SMALL_POINTER_MODEL,
            None,
            &|p| seen.lock().unwrap().push(p.fraction),
            &Cancel::default(),
        )
        .unwrap();
        let seen = seen.lock().unwrap();
        assert!(seen.iter().flatten().any(|f| *f > 0.5), "{seen:?}");

        // A failure says Ollama's last words.
        std::fs::write(
            &script,
            "import sys\nprint('Error: pull model manifest: file does not exist', file=sys.stderr)\nsys.exit(1)\n",
        )
        .unwrap();
        let failed = ollama_pull(Some(&ollama), "nope", None, &|_| {}, &Cancel::default()).unwrap_err();
        assert!(failed.contains("file does not exist"), "{failed}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_server_starts_on_loopback_and_stops() {
        let root = temp("server");
        let layout = Layout::new(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        write_marker(
            &layout,
            &Installed {
                commit: DEXTER_COMMIT.into(),
                revision: WEIGHTS_REVISION.into(),
                torch: Torch::Cpu,
                step_ms: None,
            },
        )
        .unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        // A stand-in that listens only with the variables the real one must get.
        let script = format!(
            "import os, socket, time\nassert os.environ.get('HF_HUB_OFFLINE') == '1'\nassert os.environ.get('HF_HUB_DISABLE_TELEMETRY') == '1'\nassert os.environ.get('OPENVINO_TELEMETRY_DISABLE') == '1'\nassert 'DEXTER_SERVER_KEY' not in os.environ\ns = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(('127.0.0.1', {port})); s.listen(); time.sleep(60)\n"
        );
        let mut dexter = Dexter::new(layout).with_command(vec!["python3".into(), "-c".into(), script.into()], port);
        let url = dexter.start().unwrap();
        assert_eq!(url, format!("ws://127.0.0.1:{port}/ws"));
        assert!(dexter.running());
        dexter.stop();
        assert!(!dexter.running());
        let shared = std::sync::Mutex::new(dexter);
        assert_eq!(start_shared(&shared), Ok(url));
        let mut dexter = shared.into_inner().unwrap();
        assert!(dexter.running());
        // Not installed: it says so.
        dexter.remove().unwrap();
        assert_eq!(dexter.start(), Err("Dexter-1 is not installed.".into()));
    }

    #[test]
    fn a_half_install_is_wiped_when_found_but_not_while_one_runs() {
        let root = temp("half");
        let layout = Layout::new(root.clone());
        std::fs::create_dir_all(layout.hf_home()).unwrap();
        let installing = Mutex::new(true);
        assert!(!wipe_half_install(&layout, &installing), "an install runs");
        assert!(root.exists());
        *installing.lock().unwrap() = false;
        assert!(wipe_half_install(&layout, &installing));
        assert!(!root.exists());
        // A finished install stays.
        std::fs::create_dir_all(&root).unwrap();
        write_marker(
            &layout,
            &Installed {
                commit: DEXTER_COMMIT.into(),
                revision: WEIGHTS_REVISION.into(),
                torch: Torch::Cpu,
                step_ms: None,
            },
        )
        .unwrap();
        assert!(!wipe_half_install(&layout, &installing));
        assert!(installed(&layout).is_some());
        // After quit nothing starts.
        let mut dexter = Dexter::new(layout);
        dexter.close();
        assert_eq!(dexter.launch(), Err("Falling Fast is quitting.".into()));
        dexter.remove().unwrap();
        // The flag follows an install from its start to its timing.
        let mut e = Engines::new(Torch::Cpu, Some("uv".into()), None, None);
        let flag = e.installing();
        e.dexter_begin(Layout::new(temp("flag"))).unwrap();
        assert!(*flag.lock().unwrap());
        e.dexter_installed(Err("failed".into()));
        assert!(!*flag.lock().unwrap());
    }

    #[test]
    fn an_install_cannot_begin_while_a_half_install_is_being_wiped() {
        let mut e = Engines::new(Torch::Cpu, Some("uv".into()), None, None);
        let flag = e.installing();
        // A wipe is between its check and the end of its delete.
        let wiping = flag.lock().unwrap();
        assert_eq!(
            e.dexter_begin(Layout::new(temp("wiping"))).err().as_deref(),
            Some(WIPING)
        );
        assert_eq!(e.dexter_job, Job::Idle, "nothing started");
        drop(wiping);
        e.dexter_begin(Layout::new(temp("wiping")))
            .expect("once the wipe is done");
        assert!(*flag.lock().unwrap());
        // And a wipe then finds the install running and leaves its folder.
        let root = temp("wiping-root");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!wipe_half_install(&Layout::new(root.clone()), &flag));
        assert!(root.exists());
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(size_text(4_456_385_303), "4.5 GB");
        assert_eq!(size_text(600_000_000), "600 MB");
        assert_eq!(size_text(small_pointer_bytes()), "1.9 GB");
    }
}
