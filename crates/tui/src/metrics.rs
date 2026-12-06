//! What a paint did, counted. The numbers a colour regression is argued with: a frame dump carries
//! them, and `just colour-report` prints them for a scene.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// One session's paint counts; a counter that stays at zero is a path nothing took.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PaintCounts {
    pub grammar_rows: u64,
    pub prose_rows: u64,
    pub parses: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub capped_lines: u64,
    pub folded_rows: u64,
    pub cut_cards: u64,
}

static GRAMMAR_ROWS: AtomicU64 = AtomicU64::new(0);
static PROSE_ROWS: AtomicU64 = AtomicU64::new(0);
static PARSES: AtomicU64 = AtomicU64::new(0);
static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static CAPPED_LINES: AtomicU64 = AtomicU64::new(0);
static FOLDED_ROWS: AtomicU64 = AtomicU64::new(0);
static CUT_CARDS: AtomicU64 = AtomicU64::new(0);

/// A row drawn with the block's grammar, rather than as prose.
pub fn grammar_row() {
    GRAMMAR_ROWS.fetch_add(1, Ordering::Relaxed);
}

/// A row drawn with no grammar, which is the share of a result colour never reached.
pub fn prose_row() {
    PROSE_ROWS.fetch_add(1, Ordering::Relaxed);
}

pub fn parsed() {
    PARSES.fetch_add(1, Ordering::Relaxed);
}

pub fn cache(hit: bool) {
    let counter = if hit { &CACHE_HITS } else { &CACHE_MISSES };
    counter.fetch_add(1, Ordering::Relaxed);
}

pub fn capped_line() {
    CAPPED_LINES.fetch_add(1, Ordering::Relaxed);
}

pub fn folded_rows(rows: usize) {
    FOLDED_ROWS.fetch_add(u64::try_from(rows).unwrap_or(u64::MAX), Ordering::Relaxed);
}

pub fn cut_card() {
    CUT_CARDS.fetch_add(1, Ordering::Relaxed);
}

pub fn snapshot() -> PaintCounts {
    let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
    PaintCounts {
        grammar_rows: read(&GRAMMAR_ROWS),
        prose_rows: read(&PROSE_ROWS),
        parses: read(&PARSES),
        cache_hits: read(&CACHE_HITS),
        cache_misses: read(&CACHE_MISSES),
        capped_lines: read(&CAPPED_LINES),
        folded_rows: read(&FOLDED_ROWS),
        cut_cards: read(&CUT_CARDS),
    }
}

pub fn reset() {
    for counter in [
        &GRAMMAR_ROWS,
        &PROSE_ROWS,
        &PARSES,
        &CACHE_HITS,
        &CACHE_MISSES,
        &CAPPED_LINES,
        &FOLDED_ROWS,
        &CUT_CARDS,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
}

impl PaintCounts {
    /// The report calculates the share of grammar rows when any rows were drawn.
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({
            "grammarRows": self.grammar_rows,
            "proseRows": self.prose_rows,
            "parses": self.parses,
            "cacheHits": self.cache_hits,
            "cacheMisses": self.cache_misses,
            "cappedLines": self.capped_lines,
            "foldedRows": self.folded_rows,
            "cutCards": self.cut_cards,
        })
    }

    /// The counts beside a frame dump, so a scene's colour is measured as it is played.
    pub fn write(self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, serde_json::to_vec_pretty(&self.json())?)
    }
}
