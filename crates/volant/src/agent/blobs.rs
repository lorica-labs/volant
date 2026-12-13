// SPDX-License-Identifier: GPL-3.0-or-later
//! The blobs sent to an agent: their frames, the process-wide cache of frames, and what a link remembers.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use volant_protocol::BlobEncoding;

/// A blob as it goes on the wire in the frame after its `put_blob`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobFrame {
    /// The decoded length, which the `put_blob` announces.
    pub len: u64,
    pub encoding: BlobEncoding,
    /// Shared with the caller's own copy when the blob goes up as it is.
    pub bytes: Arc<Vec<u8>>,
}

impl BlobFrame {
    /// `raw` as it is.
    pub fn raw(raw: impl Into<Arc<Vec<u8>>>) -> BlobFrame {
        let raw = raw.into();
        BlobFrame {
            len: raw.len() as u64,
            encoding: BlobEncoding::Raw,
            bytes: raw,
        }
    }

    /// `deflated` when it is shorter than `raw`, whose deflated form it is, and `raw` otherwise:
    /// the agent refuses a frame longer than the blob, so a deflate that grew is never sent.
    pub fn smaller(raw: impl Into<Arc<Vec<u8>>>, deflated: Vec<u8>) -> BlobFrame {
        let raw = raw.into();
        if deflated.len() < raw.len() {
            BlobFrame {
                len: raw.len() as u64,
                encoding: BlobEncoding::Deflate,
                bytes: Arc::new(deflated),
            }
        } else {
            BlobFrame::raw(raw)
        }
    }

    /// `raw`, deflated first when it is past 4 KiB and that makes it shorter. Under that, the
    /// deflate costs more than the bytes it saves. Past 64 KiB, the first 64 KiB are deflated
    /// alone first, and bytes whose sample does not shrink by a tenth (an archive, an image, a
    /// binary) go raw without paying a deflate of the whole file.
    pub fn packed(raw: impl Into<Arc<Vec<u8>>>) -> BlobFrame {
        const SAMPLE: usize = 64 * 1024;
        let raw = raw.into();
        if raw.len() <= 4096 {
            return BlobFrame::raw(raw);
        }
        if raw.len() > SAMPLE
            && volant_protocol::encoding::deflate_fast(&raw[..SAMPLE]).len() > SAMPLE / 10 * 9
        {
            return BlobFrame::raw(raw);
        }
        #[cfg(all(test, unix))]
        DEFLATED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(blake3::hash(&raw));
        let deflated = volant_protocol::encoding::deflate_fast(&raw);
        BlobFrame::smaller(raw, deflated)
    }
}

/// The bytes [`BlobFrame::packed`] deflated whole, by hash, so a test can tell a deflate that ran
/// from one that was skipped or shared while other tests deflate their own.
#[cfg(all(test, unix))]
static DEFLATED: Mutex<Vec<blake3::Hash>> = Mutex::new(Vec::new());

/// How many times [`BlobFrame::packed`] deflated `raw` whole.
#[cfg(all(test, unix))]
pub(super) fn deflates_of(raw: &[u8]) -> usize {
    let hash = blake3::hash(raw);
    let held = DEFLATED.lock().unwrap_or_else(PoisonError::into_inner);
    held.iter().filter(|h| **h == hash).count()
}

/// One blob's frame, made by the first caller that needs it while the others wait for it.
type Slot = Arc<OnceLock<Result<Arc<BlobFrame>, String>>>;

/// The frame each blob this process sends goes up in, by the blake3 of its content: the union's,
/// kept by the union cache when it stores or loads the entry, and each staged file's, made on its
/// first send. So a blob sent to every host of a run is decoded and deflated once, not once per
/// host.
///
/// Keyed by the content hash alone, so an entry here can never be stale: other bytes are another
/// key. It holds [`KEPT_BYTES`] of frames at most, the least recently sent dropped first: a file
/// that differs per host adds one per host, and its sender has the bytes to frame it again.
static FRAMES: Mutex<Frames> = Mutex::new(Frames {
    slots: BTreeMap::new(),
    clock: 0,
});

/// The most bytes of frames [`FRAMES`] keeps: two of the largest a blob sent whole can be.
const KEPT_BYTES: usize = 32 * 1024 * 1024;

struct Frames {
    /// Each slot, with the turn it was last asked for.
    slots: BTreeMap<String, (Slot, u64)>,
    clock: u64,
}

fn frames() -> std::sync::MutexGuard<'static, Frames> {
    FRAMES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn len_of(slot: &Slot) -> usize {
    match slot.get() {
        Some(Ok(frame)) => frame.bytes.len(),
        _ => 0,
    }
}

impl Frames {
    /// The slot of `hash`, the most recently asked for from now on.
    fn slot(&mut self, hash: &str) -> Slot {
        self.clock += 1;
        let entry = self.slots.entry(hash.to_string()).or_default();
        entry.1 = self.clock;
        Arc::clone(&entry.0)
    }

    /// Drops the frames asked for longest ago until the rest fits in [`KEPT_BYTES`].
    fn trim(&mut self) {
        let mut held: usize = self.slots.values().map(|(slot, _)| len_of(slot)).sum();
        if held <= KEPT_BYTES {
            return;
        }
        let mut oldest: Vec<(u64, String, usize)> = self
            .slots
            .iter()
            .map(|(hash, (slot, used))| (*used, hash.clone(), len_of(slot)))
            .filter(|(.., len)| *len > 0)
            .collect();
        oldest.sort_unstable();
        for (_, hash, len) in oldest {
            if held <= KEPT_BYTES {
                break;
            }
            self.slots.remove(&hash);
            held -= len;
        }
    }
}

/// Keeps `frame` as the one the blob named `hash` goes up in.
pub fn keep_frame(hash: &str, frame: BlobFrame) {
    let mut frames = frames();
    frames.clock += 1;
    let used = frames.clock;
    let slot = Arc::new(OnceLock::from(Ok(Arc::new(frame))));
    frames.slots.insert(hash.to_string(), (slot, used));
    frames.trim();
}

/// Forgets every frame this process kept, as a new run starts with none.
#[cfg(test)]
pub fn forget_frames() {
    frames().slots.clear();
}

/// What the table holds, as each hash and the length of its frame.
#[cfg(all(test, unix))]
pub(super) fn frames_kept() -> Vec<(String, usize)> {
    let frames = frames();
    let slots = frames.slots.iter();
    slots
        .map(|(hash, (slot, _))| (hash.clone(), len_of(slot)))
        .collect()
}

/// The frame the blob named `hash`, whose bytes are `b64`, goes up in: the one kept for it, or
/// made now from `b64` by [`BlobFrame::packed`].
pub async fn frame(hash: &str, b64: &str) -> Result<Arc<BlobFrame>, String> {
    let (named, b64) = (hash.to_string(), b64.to_string());
    kept_or_made(hash, move || {
        volant_protocol::encoding::b64_decode(&b64)
            .map(BlobFrame::packed)
            .map_err(|err| format!("decoding the blob {named}: {err}"))
    })
    .await
}

/// The frame a staged file of these `bytes` goes up in. A link over a pipe takes them as they
/// are: a deflate there saves nothing and costs more than the transfer. Another takes
/// [`BlobFrame::packed`]'s, kept for the other hosts sent the same file.
pub async fn file_frame(
    hash: &str,
    bytes: &Arc<Vec<u8>>,
    over_pipe: bool,
) -> Result<Arc<BlobFrame>, String> {
    if over_pipe {
        return Ok(Arc::new(BlobFrame::raw(Arc::clone(bytes))));
    }
    let bytes = Arc::clone(bytes);
    kept_or_made(hash, move || Ok(BlobFrame::packed(bytes))).await
}

/// The frame kept for `hash`, or the one `make` makes now, once however many hosts ask at the
/// same moment, and on a blocking thread rather than on an async worker.
async fn kept_or_made(
    hash: &str,
    make: impl FnOnce() -> Result<BlobFrame, String> + Send + 'static,
) -> Result<Arc<BlobFrame>, String> {
    let slot = frames().slot(hash);
    if let Some(made) = slot.get() {
        return made.clone();
    }
    let made =
        tokio::task::spawn_blocking(move || slot.get_or_init(|| make().map(Arc::new)).clone())
            .await
            .map_err(|err| format!("framing the blob {hash}: {err}"))?;
    frames().trim();
    made
}

/// What one link knows about the module payloads the agent behind it holds: `Ok` for a payload
/// the agent confirmed, `Err` for one it refused, with the sentence the refusal failed under.
///
/// It belongs to the link and to nothing longer-lived, which is the whole answer to a
/// connection lost and reopened: the new link is a new `AgentLink` carrying an empty memory, so
/// its first batch asks again rather than assuming what the link before it was told. A memory
/// kept per host, or per run, would send a batch that needs a payload to an agent that never
/// received one.
#[derive(Debug, Default)]
pub struct BlobMemory {
    held: HashMap<String, Result<(), String>>,
    over_pipe: bool,
}

impl BlobMemory {
    /// What this link was told about `hash`, if it has been told anything.
    pub fn seen(&self, hash: &str) -> Option<Result<(), String>> {
        self.held.get(hash).cloned()
    }

    pub fn remember(&mut self, hash: &str, state: Result<(), String>) {
        self.held.insert(hash.to_string(), state);
    }

    /// Notes that the link's bytes cross a pipe and no network.
    pub fn set_over_pipe(&mut self) {
        self.over_pipe = true;
    }

    pub fn over_pipe(&self) -> bool {
        self.over_pipe
    }

    /// Whether the agent behind this link confirmed holding this payload. A refusal is not a
    /// hold, which is why this reads the value rather than the key.
    pub fn holds(&self, hash: &str) -> bool {
        matches!(self.held.get(hash), Some(Ok(())))
    }
}
