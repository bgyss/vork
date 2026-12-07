//! Resource events emitted by the embedded Moda draw and asset paths.
//!
//! A host can arm the collector for a render. Repeated events are deduplicated.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// A resource observation from the render path.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeEvent {
    /// A pattern / shader-image source resolved to a placeholder at draw
    /// time (`state`: `"failed"` | `"timed-out"` | `"never-prefetched"`).
    /// `failed`/`timed-out` normally duplicate a prefetch failure; a
    /// `never-prefetched` bake means the scene scan missed a source — a
    /// collection bug, and always a missing resource.
    PlaceholderBaked {
        src: String,
        state: String,
    },
    /// A source that DECODED SUCCESSFULLY but paints nothing — every
    /// pixel fully transparent (`coverage_permille == 0`). Not a decode failure:
    /// the pixels shipped, they are simply invisible, which until now was
    /// indistinguishable from a healthy asset on every channel we have.
    ///
    /// `src` is SANITIZED ([`sanitized_asset_ref`]) — the asset loaded, so this
    /// is telemetry about a working fetch and must not carry the signed-URL
    /// credentials that `crate::fetch::AssetFailure::url` deliberately keeps for reproduction.
    ///
    BlankRasterDecoded {
        src: String,
        coverage_permille: u16,
        cause: String,
    },
    /// renderWithMsdf fallback-class routing (browser-parity: the browser
    /// Canvas2D-renders these too — NOT a missing resource, but reported so
    /// fallback typography is visible).
    FontFallbackClass {
        node_id: String,
        reason: String,
        /// A low-cardinality class for the decline (`coverage`,
        /// `font-unavailable:not-vendored`, …) — `reason` is free text that
        /// interpolates family names and error messages, so it can neither be
        /// grouped nor alerted on. Empty on lanes that don't classify.
        cause: String,
        families: Vec<String>,
    },
    /// A text node asks for a family the renderer can't draw (not in its font catalog, or no face of it can be
    /// read): its runs draw in `drawn` instead. Not a missing resource in the vendor-sanity sense (the text draws),
    /// but the author's font is not what they see.
    FontSubstituted {
        node_id: String,
        requested: String,
        drawn: String,
    },
    /// A font resource the catalog promises could not be used (vendor-sanity
    /// failure: msdf-ready family without vendored bytes) — a MISSING
    /// RESOURCE; the node was skipped or degraded.
    FontMissing { node_id: String, detail: String },
    /// The render drew a node at lower quality than the scene asks for, by an
    /// engine rule the author can't see: a frame holding an active backdrop
    /// effect renders without MSAA (`backdrop_aliases_frame`, quirk Q-02), a
    /// backdrop blur reach past the target-px clamp draws at the clamp
    /// (`blur_radius_clamped`). The pixels shipped — NOT a missing resource;
    /// reports surface it as an export warning. `message` names the layer.
    RenderQuality {
        code: String,
        node_id: String,
        message: String,
    },
}

impl RuntimeEvent {
    /// True when the event represents a missing resource (vs. browser-parity
    /// degraded routing).
    pub fn is_missing_resource(&self) -> bool {
        match self {
            RuntimeEvent::PlaceholderBaked { .. } => true,
            // A blank decode IS a missing resource in the sense this predicate
            // names (the node has no visible content). It deliberately does NOT
            // reach either report's `failure_count` — see the comment there.
            RuntimeEvent::BlankRasterDecoded { .. } => true,
            RuntimeEvent::FontFallbackClass { .. } => false,
            RuntimeEvent::FontSubstituted { .. } => false,
            RuntimeEvent::FontMissing { .. } => true,
            RuntimeEvent::RenderQuality { .. } => false,
        }
    }

    fn dedup_key(&self) -> String {
        match self {
            RuntimeEvent::PlaceholderBaked {
                src,
                state,
            } => format!("placeholder\u{1}{src}\u{1}{state}"),
            // Keyed on `src` ALONE, unlike the other events: the same source
            // decoded twice at different min-raster sizes is one blank asset,
            // not two, and `coverage_permille` is exactly the kind of field that
            // would fragment the key while saying nothing new.
            RuntimeEvent::BlankRasterDecoded { src, .. } => format!("blank\u{1}{src}"),
            RuntimeEvent::FontFallbackClass {
                node_id,
                reason,
                cause,
                families,
            } => format!(
                "font-fallback\u{1}{node_id}\u{1}{reason}\u{1}{cause}\u{1}{}",
                families.join(",")
            ),
            RuntimeEvent::FontSubstituted { node_id, requested, drawn } => {
                format!("font-substituted\u{1}{node_id}\u{1}{requested}\u{1}{drawn}")
            }
            RuntimeEvent::FontMissing { node_id, detail } => {
                format!("font-missing\u{1}{node_id}\u{1}{detail}")
            }
            RuntimeEvent::RenderQuality { code, node_id, message } => {
                format!("render-quality\u{1}{code}\u{1}{node_id}\u{1}{message}")
            }
        }
    }
}

/// Credential-free, bounded form of an asset source for telemetry fields.
/// Strips the query/fragment (signed-URL credentials) AND any authority
/// userinfo (`user:token@host`), collapses `data:` URIs to
/// `data:<mime> (<N> bytes)`, and caps the remainder.
///
/// Lives HERE rather than in `fetch` because the `native-io`-free graph needs it
/// too: [`RuntimeEvent::BlankRasterDecoded`] is recorded from the wasm editor's
/// `decode_pattern_bytes`, and an unsanitized src there would put presigned-GCS
/// credentials into a telemetry channel.
pub fn sanitized_asset_ref(src: &str) -> String {
    const MAX: usize = 200;
    if let Some(rest) = src.strip_prefix("data:") {
        let mime: String = rest
            .chars()
            .take_while(|c| *c != ';' && *c != ',')
            .take(64)
            .collect();
        return format!("data:{mime} ({} bytes)", src.len());
    }
    let base = src.split(['?', '#']).next().unwrap_or(src);
    let query_stripped = base.len() != src.len();
    // Drop userinfo. URL semantics delimit userinfo at the LAST '@' inside the
    // AUTHORITY (everything before the first path '/'), so a raw-'@'-bearing
    // credential (user:p@ss@host) is cut whole; scheme-relative sources
    // ('//user:tok@host/…') get the same treatment as '<scheme>://'.
    let authority_start = base
        .find("://")
        .map(|i| i + 3)
        .or_else(|| base.starts_with("//").then_some(2));
    let base = match authority_start {
        Some(start) => {
            let authority_end = base[start..]
                .find('/')
                .map(|i| start + i)
                .unwrap_or(base.len());
            match base[start..authority_end].rfind('@') {
                Some(at) => format!("{}…@{}", &base[..start], &base[start + at + 1..]),
                None => base.to_string(),
            }
        }
        None => base.to_string(),
    };
    let mut out: String = base.chars().take(MAX).collect();
    if base.chars().count() > MAX {
        out.push('…');
    } else if query_stripped {
        out.push_str("?…"); // marks that a query/fragment was stripped
    }
    out
}

struct Collector {
    events: Vec<RuntimeEvent>,
    seen: HashSet<String>,
    /// The first `FontMissing` recorded since [`reset`] — `(node_id, detail)`.
    /// Kept OUTSIDE `events` so it survives [`drain`]: the animated export lanes
    /// poll it between frames ([`first_font_missing`]) to stop rendering the
    /// moment a text node has drawn without its font, and a per-page drainer
    /// (`moda-cli batch`) must not be able to hide the miss from that poll.
    first_font_missing: Option<(String, String)>,
}

fn collector() -> &'static Mutex<Collector> {
    static SLOT: OnceLock<Mutex<Collector>> = OnceLock::new();
    SLOT.get_or_init(|| {
        Mutex::new(Collector {
            events: Vec::new(),
            seen: HashSet::new(),
            first_font_missing: None,
        })
    })
}

/// Record a runtime resource event (deduped on payload).
///
/// Inactive until the host calls [`reset`] or [`arm_events`]. A host that drains
/// events periodically can use [`arm_events`] to keep the dedup memory bounded.
pub fn record(event: RuntimeEvent) {
    let collecting = COLLECTING.load(std::sync::atomic::Ordering::Relaxed);
    if !collecting && !EVENTS_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut c = collector().lock().expect("resource report lock");
    if !collecting && c.seen.len() >= EVENTS_ONLY_SEEN_CAP {
        // Events-only lane: forget the dedup memory rather than grow it for the life
        // of the tab. The host dedupes what it drains, so a re-recorded event costs
        // one duplicate row, never a leak.
        c.seen.clear();
    }
    if c.seen.insert(event.dedup_key()) {
        if c.first_font_missing.is_none() {
            if let RuntimeEvent::FontMissing { node_id, detail } = &event {
                c.first_font_missing = Some((node_id.clone(), detail.clone()));
            }
        }
        c.events.push(event);
    }
}

/// The first text node that drew WITHOUT its font since the last [`reset`]
/// (`RuntimeEvent::FontMissing` — the vendor-sanity scream), as
/// `(node_id, detail)`, or `None` while every node has drawn with its bytes.
///
/// A non-draining poll for the animated export lanes: a `FontMissing` is a
/// reason to stop producing frames; retryability is ruled separately from the
/// consumed resource snapshot. A lane that pays per frame reads this after each
/// frame and aborts instead of rendering thousands more frames into a refusal
/// (2026-09-18: 8,410 frames / 212 s of GPU per attempt, nine attempts, for one
/// unvendored family the first frame had already screamed about).
pub fn first_font_missing() -> Option<(String, String)> {
    collector()
        .lock()
        .expect("resource report lock")
        .first_font_missing
        .clone()
}

/// The label the page-global vector lane uses when it falls back to MSDF.
pub const VECTOR_LANE_LABEL: &str = "vector→msdf";

/// Whether a report lane is collecting (armed by [`reset`]).
static COLLECTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a host drains fallback events without building a report (armed by
/// [`arm_events`]).
static EVENTS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Dedup-memory bound for the events-only lane (see [`record`]).
const EVENTS_ONLY_SEEN_CAP: usize = 4096;

/// Arm event recording for a host that drains [`drain`] periodically to count
/// fallbacks. It clears dedup memory when no report lane is collecting, so a
/// fallback can surface again when its node is re-planned. Pending events are kept.
pub fn arm_events() {
    EVENTS_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
    if !COLLECTING.load(std::sync::atomic::Ordering::Relaxed) {
        collector().lock().expect("resource report lock").seen.clear();
    }
}

/// Return to the never-armed state, so a test can assert what an UNARMED lane
/// (the wasm editor, mobile, the desktop shell) does. There is deliberately no
/// production disarm: a lane that armed the collector owns it until the process
/// ends, and a stray disarm would silently empty a report.
#[cfg(test)]
fn disarm_for_test() {
    COLLECTING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// Drain all recorded events (dedup memory is kept, so a re-recorded event
/// stays one event per process — use [`reset`] between independent renders).
pub fn drain() -> Vec<RuntimeEvent> {
    let mut c = collector().lock().expect("resource report lock");
    std::mem::take(&mut c.events)
}

/// Arm recording and clear events, dedup memory and the first missing font
/// for an independent render.
pub fn reset() {
    COLLECTING.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut c = collector().lock().expect("resource report lock");
    c.events.clear();
    c.seen.clear();
    c.first_font_missing = None;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The collector is process-global, so any test that touches it must hold
    /// this for its whole body. A single test fn used to be the serialization
    /// strategy here; that silently stopped working the moment a SECOND
    /// globals-touching test was added (measured 14/30 runs failing at
    /// `--test-threads=32`), and unlike the `moda-engine` binary this crate is
    /// in CI's `--workspace` step at full parallelism. A lock scales; "there is
    /// only one test" does not.
    ///
    /// Poisoning is ignored deliberately: one failing test must report ITS own
    /// assertion, not cascade into unrelated lock-poisoning panics.
    pub(crate) fn serial_globals() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The animated lanes' per-frame poll: the first `FontMissing` is
    /// remembered outside `events`, so it survives a `drain` (a per-page
    /// drainer cannot hide it), is inert until a report lane arms the
    /// collector, and is cleared by `reset` like everything else.
    #[test]
    fn first_font_missing_survives_drain_and_clears_on_reset() {
        let _guard = serial_globals();
        reset();
        assert_eq!(first_font_missing(), None);
        record(RuntimeEvent::FontMissing {
            node_id: "richtext-1789721452468-145272323".into(),
            detail: "richtext-1789721452468-145272323: msdf family 'Good Sans' not vendored".into(),
        });
        record(RuntimeEvent::FontMissing {
            node_id: "n2".into(),
            detail: "n2: msdf family 'Outfit' not vendored".into(),
        });
        let first = first_font_missing().expect("memoized at record time");
        assert_eq!(first.0, "richtext-1789721452468-145272323");
        assert!(first.1.contains("'Good Sans' not vendored"));
        assert_eq!(drain().len(), 2);
        assert_eq!(
            first_font_missing().map(|m| m.0),
            Some("richtext-1789721452468-145272323".to_string()),
            "the memo must outlive drain"
        );
        reset();
        assert_eq!(first_font_missing(), None);
        // Disarmed (no reset since): an unarmed lane records nothing, memo included.
        COLLECTING.store(false, std::sync::atomic::Ordering::Relaxed);
        record(RuntimeEvent::FontMissing {
            node_id: "n3".into(),
            detail: "n3: msdf family 'X' not vendored".into(),
        });
        assert_eq!(first_font_missing(), None);
    }

    #[test]
    fn events_only_lane_bounds_dedup_memory() {
        let _guard = serial_globals();
        reset();
        disarm_for_test();
        arm_events();
        let fallback = |n: usize| RuntimeEvent::FontFallbackClass {
            node_id: format!("n{n}"),
            reason: "vector→msdf: x".into(),
            cause: "vector→msdf: font-unavailable:not-vendored".into(),
            families: vec!["Noto Sans".into()],
        };
        record(fallback(0));
        record(fallback(0));
        assert_eq!(drain().len(), 1, "deduped while under the cap");
        for n in 0..(EVENTS_ONLY_SEEN_CAP + 10) {
            record(fallback(n + 1));
        }
        assert!(collector().lock().unwrap().seen.len() <= EVENTS_ONLY_SEEN_CAP);
        assert_eq!(drain().len(), EVENTS_ONLY_SEEN_CAP + 10);
        // Re-arming forgets the dedup memory: a re-planned fallback surfaces again.
        let last = EVENTS_ONLY_SEEN_CAP + 10;
        record(fallback(last));
        assert_eq!(drain().len(), 0);
        arm_events();
        record(fallback(last));
        assert_eq!(drain().len(), 1);
        EVENTS_ONLY.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn sanitized_asset_ref_strips_credentials_and_bounds() {
        // Presigned-GCS / capability-token credentials live in the query
        // string — stripped, with a marker that something was removed.
        assert_eq!(
            sanitized_asset_ref(
                "https://storage.googleapis.com/b/icon.svg?X-Goog-Signature=abc123&X-Goog-Expires=900"
            ),
            "https://storage.googleapis.com/b/icon.svg?…"
        );
        // Fragments are stripped too; a plain URL passes through unchanged.
        assert_eq!(
            sanitized_asset_ref("https://x/a.svg#frag"),
            "https://x/a.svg?…"
        );
        assert_eq!(sanitized_asset_ref("https://x/a.svg"), "https://x/a.svg");
        // Authority userinfo (user:token@host) is credentials too — dropped
        // even though it precedes the path; a path-side '@' is untouched.
        assert_eq!(
            sanitized_asset_ref("https://user:tok3n@host/a.svg?sig=x"),
            "https://…@host/a.svg?…"
        );
        assert_eq!(
            sanitized_asset_ref("https://host/v1/@scope/a.svg"),
            "https://host/v1/@scope/a.svg"
        );
        // Userinfo is delimited by the LAST '@' in the authority: a raw '@'
        // inside the credential must not leak its tail segment.
        assert_eq!(
            sanitized_asset_ref("https://user:token@segment@host/a.svg"),
            "https://…@host/a.svg"
        );
        // Scheme-relative sources get the same userinfo treatment.
        assert_eq!(
            sanitized_asset_ref("//user:tok@host/a.svg"),
            "//…@host/a.svg"
        );
        // data: URIs collapse to a bounded scheme+size stub, regardless of size.
        let big = format!("data:image/svg+xml;utf8,{}", "x".repeat(100_000));
        let s = sanitized_asset_ref(&big);
        assert_eq!(s, format!("data:image/svg+xml ({} bytes)", big.len()));
        assert!(s.len() < 64);
        // Long credential-free paths are length-capped.
        let long = format!("https://x/{}", "p".repeat(500));
        assert!(sanitized_asset_ref(&long).chars().count() <= 201);
    }

    #[test]
    fn record_dedupes_and_drains() {
        let _guard = serial_globals();
        reset();
        let e = RuntimeEvent::PlaceholderBaked {
            src: "https://x/a.png".into(),
            state: "failed".into(),
        };
        record(e.clone());
        record(e.clone()); // dedup
        let drained = drain();
        assert_eq!(drained, vec![e.clone()]);
        assert!(drained[0].is_missing_resource());
        // dedup memory survives drain…
        record(e.clone());
        assert!(drain().is_empty());
        // …and reset clears it.
        reset();
        record(RuntimeEvent::FontFallbackClass {
            node_id: "n1".into(),
            reason: "no-msdf-runs".into(),
            cause: "no-msdf-runs".into(),
            families: vec!["Comic Sans MS".into()],
        });
        let drained = drain();
        assert_eq!(drained.len(), 1);
        assert!(!drained[0].is_missing_resource());
        reset();
    }

    /// The blank verdict rides the existing deduped channel, keyed on
    /// `src` ALONE — a source re-decoded at a second min-raster size is one blank
    /// asset, not two — and reports as a missing resource (the node draws
    /// nothing) even though it deliberately never reaches a `failure_count`.
    #[test]
    fn blank_raster_dedupes_on_src_and_is_a_missing_resource() {
        let _guard = serial_globals();
        reset();
        let blank = |cause: &str, permille: u16| RuntimeEvent::BlankRasterDecoded {
            src: "https://x/logo.svg".into(),
            coverage_permille: permille,
            cause: cause.into(),
        };
        record(blank("svg_text_no_fontdb", 0));
        // Same src, different payload — still ONE row (unlike the other events,
        // whose dedup key spans the whole payload).
        record(blank("fully_transparent", 0));
        record(RuntimeEvent::BlankRasterDecoded {
            src: "https://x/other.svg".into(),
            coverage_permille: 0,
            cause: "fully_transparent".into(),
        });
        let drained = drain();
        assert_eq!(drained.len(), 2);
        assert!(drained[0].is_missing_resource());
        assert!(matches!(
            &drained[0],
            RuntimeEvent::BlankRasterDecoded { src, cause, coverage_permille }
                if src == "https://x/logo.svg"
                    && cause == "svg_text_no_fontdb"
                    && *coverage_permille == 0
        ));
        reset();
    }

    #[test]
    fn record_is_inert_until_a_report_lane_arms_it() {
        let _guard = serial_globals();
        reset();
        disarm_for_test();
        let event = RuntimeEvent::FontMissing {
            node_id: "title".into(),
            detail: "missing font bytes".into(),
        };
        record(event.clone());
        assert!(drain().is_empty(), "an unarmed lane must record nothing");
        reset();
        record(event.clone());
        assert_eq!(drain(), vec![event]);
        reset();
    }
}
