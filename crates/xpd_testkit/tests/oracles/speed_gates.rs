//! The limits on the work of the compiled engine.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rayon::ThreadPoolBuilder;
use rayon::iter::{IntoParallelRefIterator, ParallelIterator};
use xpd_facts::{FactsHost, is_modelled};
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
    if !TIMED {
        return first;
    }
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
        if TIMED {
            let mut total = ScanStats::default();
            for (_, source) in &files {
                let view = SyntaxView::parse(source);
                total += linter
                    .scan(&view, source, &gated_packs(source), &mut scratch)
                    .1;
            }
            total
        } else {
            files
                .par_iter()
                .map_init(Scratch::default, |scratch, (_, source)| {
                    let view = SyntaxView::parse(source);
                    linter.scan(&view, source, &gated_packs(source), scratch).1
                })
                .reduce(ScanStats::default, |mut a, b| {
                    a += b;
                    a
                })
        }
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

#[derive(Debug, Default)]
struct FactWork {
    unmatched_nodes: u64,
    values: u64,
    type_queries: u64,
}

fn scan_with_facts(host: &FactsHost, files: &[(PathBuf, String)]) -> FactWork {
    let linter = bundled_linter();
    let program = linter.program();
    files
        .par_iter()
        .map_init(Scratch::default, |scratch, (path, source)| {
            let view = SyntaxView::parse(source);
            let (matches, stats) = linter.scan(&view, source, &gated_packs(source), scratch);
            let modelled: Vec<_> = (matches.iter())
                .filter(|found| {
                    let pack = program.documents[found.document.index()].pack;
                    is_modelled(&program.packs[usize::from(pack.0)])
                })
                .collect();
            let unmatched = stats.nodes_visited - matches.len() as u64;
            if modelled.is_empty() {
                return FactWork {
                    unmatched_nodes: unmatched,
                    ..FactWork::default()
                };
            }
            let facts = host.file(Some(path), source);
            let bytes = |range: &Range<u32>| range.start as usize..range.end as usize;
            let mut asked = 0;
            for found in modelled {
                facts.is_foreign(&bytes(&(found.start..found.end)));
                for captured in found
                    .captures
                    .iter()
                    .filter(|captured| !captured.is_multiple())
                {
                    if let Some(range) = &captured.range {
                        facts.fact(&bytes(range));
                        asked += 1;
                    }
                }
            }
            FactWork {
                unmatched_nodes: unmatched,
                values: asked,
                type_queries: facts.type_queries() as u64,
            }
        })
        .reduce(FactWork::default, |a, b| FactWork {
            unmatched_nodes: a.unmatched_nodes + b.unmatched_nodes,
            values: a.values + b.values,
            type_queries: a.type_queries + b.type_queries,
        })
}

#[test]
fn facts_answer_within_the_limits() {
    let threads = ThreadPoolBuilder::new().num_threads(8).build().unwrap();
    let host = FactsHost::new(&corpus::repository());
    let samples = corpus::samples();
    let only = |name: &str| -> Vec<_> {
        let files: Vec<_> = (samples.iter().filter(|(path, _)| path.ends_with(name)))
            .cloned()
            .collect();
        assert!(!files.is_empty(), "{name} is missing");
        files
    };
    let chaining = only("samples/pandas/chaining.py");
    let good = TIMED.then(|| only("samples/good.py"));
    let mut limits = vec![
        ("samples", samples, 150),
        ("samples/pandas/chaining.py", chaining, 15),
    ];
    if let Some(good) = good {
        limits.insert(1, ("samples/good.py", good, 15));
    }
    for (name, files, limit) in limits {
        let (work, time) = fastest(|| threads.install(|| scan_with_facts(&host, &files)));
        println!("{name}: {work:?} in {time:?}");
        assert!(work.type_queries * 20 <= work.unmatched_nodes, "{work:?}");
        if TIMED {
            assert!(time <= Duration::from_millis(limit), "{name}: {time:?}");
        }
    }
}
