# Performance

## Current implementation: v0.0.2

The interface displays rtex wall time for a typesetting request. This is engine timing, not end-to-end latency from action to visible preview. No performance benchmarks or benchmark results are claimed. There is no incremental typesetting, zoom, render caching, or PDF runtime in this release.

## Future measurement

When performance benchmarking is introduced, use reproducible workloads and release builds, with multiple trials and cold/warm runs. Report median and p95 alongside hardware, operating system, document characteristics, build configuration, and limitations. Separate engine-only timing from end-to-end visible-preview latency; do not infer performance from the current UI timing or present unmeasured design targets as results. Identify bottlenecks when targets are missed.
