# Performance

## Current release: v0.0.1

No rendering or performance benchmark results are claimed. The Foundation release has no typesetting engine, live preview, performance instrumentation or benchmark suite. Do not infer hardware performance from dependency choices or design targets.

## Planned verification

Performance work begins with the planned real-time-preview milestones, after rendering exists. Establish reproducible workloads and measure release builds, with multiple trials and cold/warm runs. Planned document sizes are approximately 3, 30 and 300 pages. Measure application and engine startup, incremental typesetting, display-list processing, end-to-end visible-preview latency where measurable, frame timing, memory/cache growth and full compilation.

Report median and p95 alongside hardware, operating system, document characteristics, build configuration and limitations. Do not present engine-only timing as end-to-end latency or cherry-pick results. Identify bottlenecks when targets are missed.

The architecture directive's future stretch hypotheses include warm incremental paragraph typesetting around 1–5 ms where rtex supports it, p95 keystroke-to-visible-preview latency below 25 ms for ordinary supported edits, smooth 60 FPS scrolling, and near-constant incremental latency across document sizes. These are planned goals to validate, not measured results, guarantees or v0.0.1 acceptance claims. Hardware-dependent startup, 120 Hz rendering and memory objectives likewise require measurement. Keep correctness fixtures and benchmark definitions stable during optimization.
