use super::*;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    env,
    time::{Duration, Instant},
};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(60);
const BURST: Duration = Duration::from_secs(12);

#[tokio::test]
#[ignore = "real rtex + provisioned TeX Live pipeline benchmark"]
async fn real_rtex_typing_pipeline() {
    let sample = include_str!("../../fixtures/realtime.tex");
    let use_basic = !env::var_os("LUSTRINE_BENCH_FULL_FONTS").is_some_and(|v| v == "1");
    let source_text = if use_basic {
        Cow::Borrowed(sample)
    } else {
        Cow::Owned(sample.replacen("[Renderer=Basic]", "", 1))
    };
    let (source, input) = watch::channel(Source {
        revision: 1,
        text: source_text.to_string(),
    });
    let (output, mut frames) = mpsc::channel(64);
    let worker = tokio::spawn(run(input, output));
    let started = Instant::now();
    let initial = next_frame(&mut frames, |f| {
        matches!(
            f.timing,
            Timing::Layout {
                converged: true,
                ..
            }
        )
    })
    .await;
    let initial_ms = started.elapsed().as_secs_f64() * 1000.0;
    let Timing::Layout {
        wall_ms: initial_rtex_layout_ms,
        ..
    } = initial.timing
    else {
        unreachable!()
    };
    assert!(
        initial
            .pages
            .iter()
            .all(|p| matches!(p.drawing, Drawing::Native(_))),
        "initial layout was not fully native"
    );

    let interval_ms = env::var("LUSTRINE_BENCH_INTERVAL_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|interval| (1..=1000).contains(interval))
        .unwrap_or(75);
    let interval = Duration::from_millis(interval_ms);
    let variants = ["precise", "careful", "thoughtful", "accurate"];
    let mut revision = 1u64;
    let mut sent = 0usize;
    let mut submitted = BTreeMap::new();
    let mut engine_us = Vec::<u64>::new();
    let mut compose_us = Vec::<u64>::new();
    let mut pipeline_us = Vec::<u64>::new();
    let mut layouts = 0usize;
    let mut latest_converged = None;
    let deadline = Instant::now() + BURST;
    let mut next_send = Instant::now();
    let mut last_send = next_send;
    while Instant::now() < deadline {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(next_send.min(deadline).into()) => {
                if Instant::now() >= deadline { break; }
                let word = variants[sent % variants.len()];
                let text = source_text.replacen("careful", word, 1);
                revision += 1;
                last_send = Instant::now();
                submitted.insert(revision, last_send);
                source.send_replace(Source { revision, text });
                sent += 1;
                next_send = last_send + interval;
            }
            update = frames.recv() => match update.expect("preview worker output closed") {
                Update::Frame(frame) => match frame.timing {
                    Timing::Paragraph { total_us, compose_us: elapsed, .. } => {
                        if let Some(sent_at) = submitted.remove(&frame.revision) {
                            pipeline_us.push(sent_at.elapsed().as_micros() as u64);
                            engine_us.push(total_us);
                            compose_us.push(elapsed);
                        }
                    }
                    Timing::Layout { converged, .. } => {
                        layouts += 1;
                        if converged && frame.revision == revision {
                            latest_converged = Some((frame, Instant::now()));
                        }
                    }
                },
                Update::Status { message, .. } => eprintln!("benchmark status: {message}"),
                Update::Located { .. } => {}
                Update::CachedFrame(_) => {}
                Update::Stopped(result) => panic!("preview stopped: {result:?}"),
            },
        }
    }

    let final_revision = revision;
    // At slower cadences the last edit can settle before the burst ends.
    let (final_frame, settled_at) = match latest_converged {
        Some((frame, at)) if frame.revision == final_revision => (frame, at),
        _ => {
            let frame = next_frame(&mut frames, |f| {
                f.revision == final_revision
                    && matches!(
                        f.timing,
                        Timing::Layout {
                            converged: true,
                            ..
                        }
                    )
            })
            .await;
            (frame, Instant::now())
        }
    };
    let Timing::Layout {
        wall_ms: final_rtex_layout_ms,
        ..
    } = final_frame.timing
    else {
        unreachable!()
    };

    assert!(
        final_frame
            .pages
            .iter()
            .all(|p| matches!(p.drawing, Drawing::Native(_))),
        "final frame was not native"
    );
    let missing = submitted.len();
    let settle_ms = settled_at.duration_since(last_send).as_secs_f64() * 1000.0;
    pipeline_us.sort_unstable();
    engine_us.sort_unstable();
    compose_us.sort_unstable();
    let percentile = |samples: &[u64], p: usize| {
        samples
            .get((samples.len().saturating_sub(1) * p).div_ceil(100))
            .copied()
    };
    eprintln!(
        "rtex pipeline: interval_ms={interval_ms} basic_fonts={use_basic} burst_s={} sent={sent} fast_frames={} missing_during_burst={missing} full_layout_frames={layouts} initial_layout_ms={initial_ms:.1} initial_rtex_layout_ms={initial_rtex_layout_ms} pipeline_us_median={:?} p95={:?} rtex_us_median={:?} p95={:?} post_decode_us_median={:?} p95={:?} settle_ms={settle_ms:.1} final_rtex_layout_ms={final_rtex_layout_ms} final_revision={} final_native_pages={} host={}-{}",
        BURST.as_secs(),
        pipeline_us.len(),
        percentile(&pipeline_us, 50),
        percentile(&pipeline_us, 95),
        percentile(&engine_us, 50),
        percentile(&engine_us, 95),
        percentile(&compose_us, 50),
        percentile(&compose_us, 95),
        final_revision,
        final_frame
            .pages
            .iter()
            .filter(|p| matches!(p.drawing, Drawing::Native(_)))
            .count(),
        env::consts::OS,
        env::consts::ARCH
    );

    drop(source);
    timeout(WAIT, worker)
        .await
        .expect("preview worker shutdown timed out")
        .expect("preview worker panicked")
        .expect("preview worker failed");
}

#[tokio::test]
#[ignore = "real rtex + provisioned TeX Live startup benchmark"]
async fn real_rtex_blank_startup() {
    use crate::document::Document;

    for with_biblatex in [true, false, true, false] {
        let mut document = Document::new();
        if !with_biblatex {
            assert!(document.packages.remove("biblatex").is_some());
        }
        let (source, input) = watch::channel(Source {
            revision: 1,
            text: document.generate().source,
        });
        let (output, mut frames) = mpsc::channel(8);
        let started = Instant::now();
        let worker = tokio::spawn(run(input, output));
        let first = next_frame(&mut frames, |f| {
            f.pages.len() == 1 && matches!(f.pages[0].drawing, Drawing::Native(_))
        })
        .await;
        let first_ms = started.elapsed().as_secs_f64() * 1000.;
        let Timing::Layout {
            wall_ms: first_rtex_ms,
            converged,
        } = first.timing
        else {
            unreachable!("no edits were submitted")
        };
        if !converged {
            next_frame(&mut frames, |f| {
                matches!(
                    f.timing,
                    Timing::Layout {
                        converged: true,
                        ..
                    }
                )
            })
            .await;
        }
        eprintln!(
            "blank startup: biblatex={with_biblatex} first_frame_ms={first_ms:.1} first_rtex_layout_ms={first_rtex_ms} converged_frame_ms={:.1}",
            started.elapsed().as_secs_f64() * 1000.
        );
        drop(source);
        timeout(WAIT, worker)
            .await
            .expect("preview worker shutdown timed out")
            .expect("preview worker panicked")
            .expect("preview worker failed");
    }
}

async fn next_frame(rx: &mut mpsc::Receiver<Update>, predicate: impl Fn(&Frame) -> bool) -> Frame {
    timeout(WAIT, async {
        while let Some(update) = rx.recv().await {
            match update {
                Update::Frame(frame) if predicate(&frame) => return frame,
                Update::Status { revision, message } => {
                    eprintln!("rtex status revision {revision}: {message}")
                }
                Update::Stopped(result) => panic!("preview stopped: {result:?}"),
                _ => {}
            }
        }
        panic!("preview output closed before matching frame")
    })
    .await
    .expect("timed out waiting for preview frame")
}
