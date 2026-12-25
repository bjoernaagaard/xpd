//! The limits on the work of the compiled engine.

use std::time::{Duration, Instant};

use xpd_lint::{ScanStats, Scratch};
use xpd_python::SyntaxView;
use xpd_rules::bundled_linter;
use xpd_testkit::corpus;
use xpd_testkit::matches::gated_packs;

/// Times are only limits in release builds.
const TIMED: bool = !cfg!(debug_assertions);

fn fastest<T>(mut run: impl FnMut() -> T) -> (T, Duration) {
    let mut timed = || {
        let start = Instant::now();
        let result = run();
        (result, start.elapsed())
    };
    let first = timed();
    (0..4).fold(first, |best, _| {
        let next = timed();
        if next.1 < best.1 { next } else { best }
    })
}

#[test]
fn samples_scan_within_the_limits() {
    let files = corpus::samples();
    let lines: usize = files.iter().map(|(_, source)| source.lines().count()).sum();
    let lines = u32::try_from(lines).expect("the samples have less than 2^32 lines");
    let linter = bundled_linter();
    let mut scratch = Scratch::default();
    let (stats, time) = fastest(|| {
        let mut total = ScanStats::default();
        for (_, source) in &files {
            let view = SyntaxView::parse(source);
            total += linter
                .scan(&view, source, &gated_packs(source), &mut scratch)
                .1;
        }
        total
    });
    println!("{lines} lines in {time:?}, {stats:?}");
    assert!(
        stats.candidates_tried < 2 * stats.nodes_visited,
        "{stats:?}"
    );
    if TIMED {
        assert!(time <= Duration::from_millis(450), "{time:?}");
        assert!(
            f64::from(lines) / time.as_secs_f64() >= 45_000.0,
            "{lines} lines in {time:?}"
        );
    }
}

#[test]
fn the_bundled_program_decodes_within_the_limit() {
    let (program, time) = fastest(xpd_rules::decode);
    println!("{} documents in {time:?}", program.documents.len());
    if TIMED {
        assert!(time <= Duration::from_millis(5), "{time:?}");
    }
}
