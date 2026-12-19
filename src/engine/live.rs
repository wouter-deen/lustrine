use super::*;
use std::{future::pending, io::Read, ops::Range, sync::Arc};
use tokio::{
    io::AsyncWrite,
    sync::{mpsc, watch},
    time::{Instant, sleep_until, timeout_at},
};

mod layout;
use layout::PageDeltas;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const LAYOUT_QUIET_PERIOD: Duration = Duration::from_millis(100);
const MAX_PDF_BYTES: usize = 32 * 1024 * 1024;
const MAX_RECENT_REVISIONS: usize = 1024;
const REQUEST_LAYOUT: &[u8] = b"{\"cmd\":\"request_layout\"}\n";

#[derive(Debug)]
pub(crate) struct Source {
    pub(crate) revision: u64,
    pub(crate) text: String,
}

/// A host request to map between preview capture units and source offsets.
#[derive(Debug)]
pub(crate) enum LocateQuery {
    /// Map a preview row's capture unit back to its source span.
    Reverse { id: u64, unit: i64 },
    /// Map a source byte offset forward to the capture unit containing it.
    Forward { id: u64, offset: usize },
}

impl LocateQuery {
    pub(crate) fn id(&self) -> u64 {
        match self {
            Self::Reverse { id, .. } | Self::Forward { id, .. } => *id,
        }
    }
}

/// The result of a locate query, in the host's unguarded entry text.
#[derive(Debug)]
pub(crate) enum Located {
    /// Reverse query: the source range a capture unit maps to.
    Source(Range<usize>),
    /// Forward query: the capture unit containing the queried source offset.
    Unit(i64),
    /// No installed unit, unambiguous span, or entry-file mapping for the query.
    Unmapped,
}

#[derive(Debug)]
pub(crate) enum LiveEvent {
    Edit {
        revision: u64,
        touched: Vec<i64>,
        structural: bool,
    },
    /// A page delta, in wire order. Cache even superseded client revisions, then decide what to
    /// display. Drop cached pages beyond `page_count`; an empty delta still advances the layout.
    Layout {
        revision: u64,
        page_count: usize,
        pages: Vec<LivePage>,
        pdf: Option<Arc<[u8]>>,
        wall_ms: u64,
        converged: bool,
    },
    Paragraph {
        revision: u64,
        unit: i64,
        dl: Value,
        fragments: Vec<LiveFragment>,
        /// Placement needs a renderer-side anchor check until pagination catches up.
        provisional: bool,
        total_us: u64,
        #[cfg(test)]
        decoded_at: std::time::Instant,
    },
    Status {
        revision: u64,
        message: String,
    },
    /// Answer to a `LocateQuery`, out of band from frames.
    Located {
        id: u64,
        result: Located,
    },
}

#[derive(Debug)]
pub(crate) struct LivePage {
    pub(crate) number: usize,
    pub(crate) exact: bool,
    pub(crate) dl: Value,
}

#[derive(Debug)]
pub(crate) struct LiveFragment {
    pub(crate) page: usize,
    pub(crate) first_line: i32,
    pub(crate) xs: Vec<i32>,
    pub(crate) baselines: Vec<i32>,
}

/// Must be polled on a Tokio runtime with I/O and time enabled, off the UI thread.
/// Source must be trusted, as with `typeset`. Dropping the watch sender stops the session.
/// `locate` is optional: without it, capture units cannot be mapped back to source.
pub(crate) async fn run_live(
    mut updates: watch::Receiver<Source>,
    events: mpsc::Sender<LiveEvent>,
    mut locate: Option<mpsc::Receiver<LocateQuery>>,
    bundle: Option<&Bundle>,
) -> Result<(), String> {
    let mut stop_updates = updates.clone();
    let graphics_preamble = bundle.map_or("", Bundle::graphics_preamble);
    let (initial_revision, initial_text, initial_len) = {
        let source = updates.borrow_and_update();
        (
            source.revision,
            guarded_source(&source.text, graphics_preamble),
            source.text.len(),
        )
    };
    let mut failure_revision = initial_revision;
    // The group must be killed before its temporary project is removed, including on cancellation.
    let mut project = None;
    let mut server = None;
    let result = tokio::select! {
        biased;
        () = watch_closed(&mut stop_updates) => Ok(()),
        () = events.closed() => Ok(()),
        result = async {
            emit(&events, status(initial_revision, "Starting rtex…".into())).await?;
            let initial_text = initial_text?;
            let sent_prefix = initial_text.len() - initial_len;
            let project = project.insert(TempProject::prepare_guarded(initial_text, bundle)?);
            let support = if let Some(bundle) = bundle {
                bundle.prepare_preview_graphics(&project.project).await?;
                Some(compat::support_dir(project).await?)
            } else {
                None
            };
            let (child, group) = project.start_with_support(support.as_deref()).await?;
            let (child, _) = server.insert((child, group));
            let mut wire = Wire::new(
                BufReader::new(child.stdout.take().expect("rtex stdout is piped")),
                child.stdin.take().expect("rtex stdin is piped"),
                &project.root,
                &project.project,
            );
            wire.use_layout_pdf = bundle.is_some();
            let mut dialogue = Dialogue::new(initial_revision, &events);
            dialogue.main = &project.main;
            dialogue.graphics_preamble = graphics_preamble;
            dialogue.sent_prefix = sent_prefix;
            let result = dialogue
                .run(&mut wire, &mut updates, &mut locate, &mut failure_revision)
                .await;
            child.stdin = Some(wire.writer);
            result
        } => result,
    };
    let stopped = match server.take() {
        Some((mut child, group)) => stop(&mut child, group).await,
        None => Ok(()),
    };
    let result = match (result, stopped) {
        (Err(error), Err(shutdown)) => Err(format!("{error}\n{shutdown}")),
        (Err(error), _) | (_, Err(error)) => Err(error),
        _ => Ok(()),
    };
    if let Err(error) = &result {
        tokio::select! {
            biased;
            () = watch_closed(&mut stop_updates) => {},
            _ = emit(&events, status(failure_revision, format!("rtex failed: {error}"))) => {},
        }
    }
    result
}

async fn watch_closed(updates: &mut watch::Receiver<Source>) {
    while updates.changed().await.is_ok() {}
}

async fn emit(events: &mpsc::Sender<LiveEvent>, event: LiveEvent) -> Result<(), String> {
    timeout(SESSION_TIMEOUT, events.send(event))
        .await
        .map_err(|_| "Timed out delivering a live rtex event.".to_string())?
        .map_err(|_| "Live rtex event receiver closed.".into())
}

fn status(revision: u64, message: String) -> LiveEvent {
    LiveEvent::Status { revision, message }
}

struct Dialogue<'a> {
    events: &'a mpsc::Sender<LiveEvent>,
    main: &'a str,
    graphics_preamble: &'a str,
    /// Bytes the guard prefix adds to the entry text rtex last received, so span
    /// ranges can be translated back to the host's unguarded source.
    sent_prefix: usize,
    revisions: BTreeMap<u64, u64>,
    server_revision: u64,
    last_client_update: u64,
    last_layout_revision: u64,
    submitted_edit: bool,
    waiting_for_context: bool,
    layout_deadline: Option<Instant>,
    deltas: PageDeltas,
    patch_base: Option<(u64, u64)>,
    background_diagnostics: Vec<String>,
}

impl<'a> Dialogue<'a> {
    fn new(revision: u64, events: &'a mpsc::Sender<LiveEvent>) -> Self {
        Self {
            events,
            main: "main.tex",
            graphics_preamble: "",
            sent_prefix: 0,
            revisions: BTreeMap::from([(1, revision)]),
            server_revision: 1,
            last_client_update: revision,
            last_layout_revision: revision,
            submitted_edit: false,
            waiting_for_context: false,
            layout_deadline: Some(Instant::now() + SESSION_TIMEOUT),
            deltas: PageDeltas::default(),
            patch_base: None,
            background_diagnostics: Vec::new(),
        }
    }

    async fn run(
        &mut self,
        wire: &mut Wire<'_, impl AsyncBufRead + Unpin, impl AsyncWrite + Unpin>,
        updates: &mut watch::Receiver<Source>,
        locate: &mut Option<mpsc::Receiver<LocateQuery>>,
        failure_revision: &mut u64,
    ) -> Result<(), String> {
        let mut request_layout_at = None;
        loop {
            tokio::select! {
                biased;
                () = layout_timeout(self.layout_deadline) => {
                    return Err(format!("No completed layout within {} seconds.", SESSION_TIMEOUT.as_secs()));
                }
                changed = updates.changed(), if !self.waiting_for_context => {
                    if changed.is_err() { return Ok(()); }
                    let (revision, text, unguarded_len) = {
                        let source = updates.borrow_and_update();
                        (
                            source.revision,
                            guarded_source(&source.text, self.graphics_preamble),
                            source.text.len(),
                        )
                    };
                    if revision <= self.last_client_update { continue; }
                    self.last_client_update = revision;
                    let text = match text {
                        Ok(text) => text,
                        Err(error) => {
                            emit(self.events, status(revision, error)).await?;
                            continue;
                        }
                    };
                    self.sent_prefix = text.len() - unguarded_len;
                    *failure_revision = revision;
                    self.submitted_edit = true;
                    let command = serde_json::json!({"cmd": "set_document", "path": self.main, "text": text});
                    let mut line = serde_json::to_vec(&command).map_err(|e| e.to_string())?;
                    line.push(b'\n');
                    let (reply, deferred) = wire.exchange(&line, "set_document").await?;
                    let Reply::SetDocument { result } = reply else { unreachable!("checked by exchange") };
                    if result.source_revision < self.server_revision {
                        return Err("rtex moved its source revision backwards.".into());
                    }
                    let unchanged = result.source_revision == self.server_revision;
                    // rtex debounces each background edit. For a new unit with no context,
                    // leave the first revision in place until the pass creates a live anchor.
                    // The watch channel retains the newest text to send as soon as it finishes.
                    self.waiting_for_context = !unchanged
                        && result.routed == "background"
                        && result.reasons == ["NoContext"];
                    self.server_revision = result.source_revision;
                    self.revisions.insert(result.source_revision, revision);
                    if self.revisions.len() > MAX_RECENT_REVISIONS {
                        // A very late layout with no mapping still feeds the wire delta base.
                        self.revisions.pop_first();
                    }
                    self.layout_deadline = Some(Instant::now() + SESSION_TIMEOUT);
                    // rtex already schedules passes for reflow. Coalesce our fallback for
                    // patch-only/no-op edits instead of queuing a full pass per keystroke.
                    request_layout_at = (unchanged || result.routed == "fast")
                        .then(|| Instant::now() + LAYOUT_QUIET_PERIOD);
                    if let Some(outcome) = result.outcome {

                        let structural = outcome.preamble_changed || !outcome.removed.is_empty()
                            || !outcome.added.is_empty() || outcome.touched.len() > 1;
                        emit(self.events, LiveEvent::Edit { revision, touched: outcome.touched, structural }).await?;
                    }
                    self.replay(deferred).await?;
                }
                () = layout_timeout(request_layout_at), if self.layout_deadline.is_some() => {
                    request_layout_at = None;
                    let (_, deferred) = wire.exchange(REQUEST_LAYOUT, "request_layout").await?;
                    self.replay(deferred).await?;
                }
                query = async {
                    match locate.as_mut() {
                        Some(locate) => locate.recv().await,
                        None => pending().await,
                    }
                } => {
                    let Some(query) = query else { return Ok(()); };
                    // A failed lookup must not stop the session over a double-click;
                    // a broken wire surfaces on the next frame read or exchange.
                    let id = query.id();
                    let (result, deferred) = self
                        .locate(wire, &query)
                        .await
                        .unwrap_or((Located::Unmapped, Vec::new()));
                    self.replay(deferred).await?;
                    emit(self.events, LiveEvent::Located { id, result }).await?;
                }
                frame = wire.frame() => {
                    let (input, _) = frame?;
                    match input {
                        Input::Event(event) => self.event(event).await?,
                        Input::Reply(_) => return Err("Unexpected rtex reply without a command.".into()),
                    }
                }
            }
        }
    }

    /// Maps between preview capture units and source spans in the entry file.
    /// The unit binding comes from the installed layout; the span range from the
    /// current segmentation, whose IDs stay stable across edits that leave the
    /// span's content unchanged. Ranges are translated out of the guard prefix.
    async fn locate(
        &self,
        wire: &mut Wire<'_, impl AsyncBufRead + Unpin, impl AsyncWrite + Unpin>,
        query: &LocateQuery,
    ) -> Result<(Located, Vec<WireEvent>), String> {
        if self.waiting_for_context {
            // rtex holds an older entry text than the host; ranges would not
            // line up with the editor.
            return Ok((Located::Unmapped, Vec::new()));
        }
        match query {
            LocateQuery::Reverse { unit: uid, .. } => self.locate_reverse(wire, *uid).await,
            LocateQuery::Forward { offset, .. } => self.locate_forward(wire, *offset).await,
        }
    }

    /// Reverse lookup: capture unit → source span. Sends `spans` only when the
    /// unit is installed, unambiguous, and begins in the entry file.
    async fn locate_reverse(
        &self,
        wire: &mut Wire<'_, impl AsyncBufRead + Unpin, impl AsyncWrite + Unpin>,
        uid: i64,
    ) -> Result<(Located, Vec<WireEvent>), String> {
        let (reply, mut deferred) =
            send_command(wire, serde_json::json!({"cmd": "units"}), "units").await?;
        let Reply::Units { units } = reply else {
            unreachable!("checked by exchange")
        };
        let Some(unit) = units.iter().find(|unit| unit.uid == uid) else {
            return Ok((Located::Unmapped, deferred));
        };
        let Some(span_id) = unit.span else {
            return Ok((Located::Unmapped, deferred));
        };
        let file = unit.file.as_deref().unwrap_or("./main.tex");
        if normalize_path(file) != normalize_path(self.main) {
            // Units from \input-ed files have no block mapping on the host.
            return Ok((Located::Unmapped, deferred));
        }
        let (reply, more) = send_command(
            wire,
            serde_json::json!({"cmd": "spans", "path": self.main}),
            "spans",
        )
        .await?;
        deferred.extend(more);
        let Reply::Spans { spans } = reply else {
            unreachable!("checked by exchange")
        };
        let Some(span) = spans.iter().find(|span| span.id == span_id) else {
            return Ok((Located::Unmapped, deferred));
        };
        let located = span
            .range
            .start
            .checked_sub(self.sent_prefix)
            .zip(span.range.end.checked_sub(self.sent_prefix))
            .filter(|(start, end)| start <= end)
            .map_or(Located::Unmapped, |(start, end)| {
                Located::Source(start..end)
            });
        Ok((located, deferred))
    }

    /// Forward lookup: source offset → capture unit. Both `units` and `spans`
    /// are needed to find the span containing the offset and a unit bound to it.
    async fn locate_forward(
        &self,
        wire: &mut Wire<'_, impl AsyncBufRead + Unpin, impl AsyncWrite + Unpin>,
        offset: usize,
    ) -> Result<(Located, Vec<WireEvent>), String> {
        let (reply, mut deferred) =
            send_command(wire, serde_json::json!({"cmd": "units"}), "units").await?;
        let Reply::Units { units } = reply else {
            unreachable!("checked by exchange")
        };
        let (reply, more) = send_command(
            wire,
            serde_json::json!({"cmd": "spans", "path": self.main}),
            "spans",
        )
        .await?;
        deferred.extend(more);
        let Reply::Spans { spans } = reply else {
            unreachable!("checked by exchange")
        };
        // Translate the host's unguarded offset into the guarded source the
        // engine holds, then find the span containing it.
        let Some(guarded) = offset.checked_add(self.sent_prefix) else {
            return Ok((Located::Unmapped, deferred));
        };
        let Some(span) = spans
            .iter()
            .find(|span| span.range.start <= guarded && guarded < span.range.end)
        else {
            return Ok((Located::Unmapped, deferred));
        };
        // Find a unit in the entry file bound to this span.
        let unit = units.iter().find(|unit| {
            unit.span == Some(span.id)
                && normalize_path(unit.file.as_deref().unwrap_or("./main.tex"))
                    == normalize_path(self.main)
        });
        Ok((
            unit.map_or(Located::Unmapped, |unit| Located::Unit(unit.uid)),
            deferred,
        ))
    }

    async fn replay(&mut self, deferred: Vec<WireEvent>) -> Result<(), String> {
        for event in deferred {
            self.event(event).await?;
        }
        Ok(())
    }

    async fn event(&mut self, wire_event: WireEvent) -> Result<(), String> {
        let output = match wire_event.event {
            Event::Diagnostics { source, items } if source == "background" => {
                // rtex sends the pass's unversioned diagnostics immediately before its layout.
                self.background_diagnostics = summaries(&items);
                None
            }
            Event::EngineState {
                engine_generation: 0,
                state,
                reason,
            } if !self.submitted_edit && state == "Failed" => {
                let reason = reason.as_deref().map(excerpt).unwrap_or_default();
                Some(status(
                    self.revisions[&1],
                    format!("rtex live engine failed to start: {reason}"),
                ))
            }
            Event::ParagraphUpdate(update) => {
                let versions = &update.versions;
                if versions.source_revision != self.server_revision {
                    return Ok(());
                }
                let revision = self.revisions[&self.server_revision];

                if update.status == "error" {
                    Some(status(
                        revision,
                        with_summaries(
                            "TeX live edit failed.".into(),
                            &summaries(&update.diagnostics),
                        ),
                    ))
                } else if self.patch_base
                    == Some((versions.context_revision, versions.layout_version))
                {
                    update.into_patch(revision, self.deltas.wire_page_count())
                } else {
                    None
                }
            }
            Event::LayoutUpdate {
                versions,
                compile,
                convergence,
                pages_changed,
                pages_total,
                wall_ms,
                ..
            } => {
                let stale = matches!(convergence, Convergence::Stale { .. });
                // v0.0.9 installs the capture even when it's stale and uses that layout for
                // later fast patches. In this case source_revision can name a newer edit;
                // pending_since is the compiled snapshot's revision plus one.
                let snapshot = match convergence {
                    Convergence::Stale { pending_since } => pending_since
                        .checked_sub(1)
                        .filter(|rev| *rev <= versions.source_revision),
                    _ => Some(versions.source_revision),
                };
                let revision = snapshot.and_then(|rev| self.revisions.get(&rev).copied());
                let diagnostics = std::mem::take(&mut self.background_diagnostics);
                if !stale && versions.source_revision == self.server_revision {
                    self.waiting_for_context = false;
                    // A real pass made progress. Large projects can need several passes and a
                    // bibliography run; bound the wait for the next pass, not their combined time.
                    self.layout_deadline =
                        another_pass(&convergence).then(|| Instant::now() + SESSION_TIMEOUT);
                }
                let (pdf, pdf_problem) = match wire_event.pdf {
                    Some(Ok(pdf)) => (Some(pdf), None),
                    Some(Err(problem)) => (None, Some(problem)),
                    None => (None, None),
                };
                let rejected = layout_problem(&compile, &convergence, pages_total);
                let mut diagnostics = diagnostics;
                if let Some(problem) = pdf_problem {
                    diagnostics.push(problem);
                }
                let publish = revision.is_some_and(|rev| rev >= self.last_layout_revision)
                    && rejected.is_none();
                // Rejected passes can still install pages upstream. Failed has no installed
                // layout, so its zero page count must not reset the delta base.
                self.patch_base = None;
                let pages = if matches!(compile, CompileStatus::Failed) {
                    if !pages_changed.is_empty() {
                        return Err("rtex supplied page deltas for a failed pass.".into());
                    }
                    Vec::new()
                } else {
                    self.deltas.apply(pages_total, pages_changed, publish)?
                };
                if let Some(revision) = revision.filter(|_| publish) {
                    self.last_layout_revision = revision;
                    self.patch_base = Some((versions.context_revision, versions.layout_version));
                    emit(
                        self.events,
                        LiveEvent::Layout {
                            revision,
                            page_count: pages_total,
                            pages,
                            pdf,
                            wall_ms,
                            converged: matches!(convergence, Convergence::Converged),
                        },
                    )
                    .await?;
                    // A provisional frame is useful, but a successful intermediate
                    // pass can still have unset references and an empty bibliography.
                    (!stale && !another_pass(&convergence) && !diagnostics.is_empty())
                        .then(|| status(revision, diagnostics.join("\n")))
                } else if let Some(revision) = revision.filter(|_| !stale) {
                    rejected.map(|problem| status(revision, with_summaries(problem, &diagnostics)))
                } else {
                    None
                }
            }
            // EngineState after startup and fast:* diagnostics don't carry source revisions.
            // Guessing from arrival order would incorrectly put old errors on newer edits.
            _ => None,
        };
        if let Some(output) = output {
            emit(self.events, output).await?;
        }
        Ok(())
    }
}

async fn layout_timeout(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => pending().await,
    }
}

/// Sends one JSON command and waits for its reply, deferring intervening events.
async fn send_command(
    wire: &mut Wire<'_, impl AsyncBufRead + Unpin, impl AsyncWrite + Unpin>,
    value: serde_json::Value,
    name: &str,
) -> Result<(Reply, Vec<WireEvent>), String> {
    let mut line = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    line.push(b'\n');
    wire.exchange(&line, name).await
}

/// Project-relative path comparison: rtex reports capture files as TeX saw
/// them, which can carry a leading `./` or platform separators.
fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut stripped = path.as_str();
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    stripped.to_string()
}

fn summaries(items: &[Diagnostic]) -> Vec<String> {
    items
        .iter()
        .filter(|item| item.severity == "error")
        .chain(items.iter().filter(|item| item.severity != "error"))
        .take(4)
        .map(Diagnostic::summary)
        .collect()
}

fn with_summaries(mut message: String, diagnostics: &[String]) -> String {
    for diagnostic in diagnostics {
        message.push('\n');
        message.push_str(diagnostic);
    }
    message
}

fn another_pass(convergence: &Convergence) -> bool {
    matches!(convergence, Convergence::Converging { reasons, .. } if reasons == &["another pass is running"])
}

fn layout_problem(
    compile: &CompileStatus,
    convergence: &Convergence,
    pages: usize,
) -> Option<String> {
    match compile {
        CompileStatus::Failed if pages == 0 => {
            Some("TeX typesetting failed and produced no pages.".into())
        }
        CompileStatus::Failed => Some("TeX typesetting failed.".into()),
        CompileStatus::CompiledWithErrors { count } => {
            Some(format!("TeX typesetting reported {count} error(s)."))
        }
        CompileStatus::Ok if pages == 0 => Some("TeX typesetting produced no pages.".into()),
        CompileStatus::Ok => match convergence {
            Convergence::PassLimitReached { passes, reasons } => {
                let reason = reasons
                    .first()
                    .map_or_else(String::new, |r| format!(": {}", excerpt(r)));
                Some(format!(
                    "TeX did not converge after {passes} passes{reason}."
                ))
            }
            _ => None,
        },
    }
}

#[derive(Deserialize)]
pub(super) struct ParagraphUpdate {
    versions: Versions,
    par_id: i64,
    status: String,
    diagnostics: Vec<Diagnostic>,
    pagination_stale: bool,
    context_stale: bool,
    fragments: Vec<Fragment>,
    dl: Value,
    timing: Timing,
}

#[derive(Deserialize)]
struct Fragment {
    page: usize,
    first_line: i32,
    last_line: i32,
    xs: Vec<i64>,
    baselines: Vec<i64>,
    approximate: bool,
}

#[derive(Deserialize)]
struct Timing {
    total_us: u64,
}

impl ParagraphUpdate {
    fn into_patch(self, revision: u64, page_count: usize) -> Option<LiveEvent> {
        if self.status != "ok"
            || self.context_stale
            || self.fragments.is_empty()
            || self.dl["kind"].as_str() != Some("paragraph")
            || self.dl["unit"].as_str() != Some("sp")
        {
            return None;
        }
        let provisional = self.pagination_stale || self.fragments.iter().any(|f| f.approximate);
        if provisional && self.fragments.len() != 1 {
            return None;
        }
        let lines = self.dl["lines"].as_array()?.len();
        let mut covered = 0;
        let mut fragments = Vec::with_capacity(self.fragments.len());
        for f in self.fragments {
            if f.page == 0
                || f.page > page_count
                || f.first_line < 1
                || f.first_line as usize != covered + 1
                || f.last_line < f.first_line
                || f.last_line as usize > lines
                || f.xs.len() != (f.last_line - f.first_line + 1) as usize
                || f.xs.len() != f.baselines.len()
            {
                return None;
            }
            covered = f.last_line as usize;
            fragments.push(LiveFragment {
                page: f.page,
                first_line: f.first_line,
                xs: narrow_coordinates(f.xs)?,
                baselines: narrow_coordinates(f.baselines)?,
            });
        }
        if covered != lines {
            return None;
        }
        Some(LiveEvent::Paragraph {
            revision,
            unit: self.par_id,
            dl: self.dl,
            fragments,
            provisional,
            total_us: self.timing.total_us,
            #[cfg(test)]
            decoded_at: std::time::Instant::now(),
        })
    }
}

fn narrow_coordinates(values: Vec<i64>) -> Option<Vec<i32>> {
    values.into_iter().map(|n| i32::try_from(n).ok()).collect()
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
enum Reply {
    SetDocument { result: EditResult },
    RequestLayout,
    Units { units: Vec<UnitInfo> },
    Spans { spans: Vec<SpanInfo> },
    Error { message: String },
}

/// One installed layout unit (`rtex serve` `units`): the capture ID carried on
/// page rows, bound to its source span when the mapping is unambiguous.
#[derive(Deserialize)]
struct UnitInfo {
    uid: i64,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    span: Option<u64>,
}

/// One source span (`rtex serve` `spans`): a byte range in the file rtex holds.
#[derive(Deserialize)]
struct SpanInfo {
    id: u64,
    range: Range<usize>,
}

#[derive(Deserialize)]
struct EditResult {
    source_revision: u64,
    routed: String,
    #[serde(default)]
    reasons: Vec<String>,
    outcome: Option<EditOutcome>,
}

#[derive(Deserialize)]
struct EditOutcome {
    touched: Vec<i64>,
    added: Vec<i64>,
    removed: Vec<i64>,
    preamble_changed: bool,
}

#[derive(Deserialize)]
struct FrameKind {
    event: Option<IgnoredAny>,
    reply: Option<IgnoredAny>,
}

struct WireEvent {
    event: Event,
    pdf: Option<Result<Arc<[u8]>, String>>,
}

enum Input {
    Event(WireEvent),
    Reply(Reply),
}

struct Wire<'a, R, W> {
    reader: R,
    writer: W,
    line: Vec<u8>,
    frame_deadline: Option<Instant>,
    root: &'a Path,
    project: &'a Path,
    use_layout_pdf: bool,
}

impl<'a, R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Wire<'a, R, W> {
    fn new(reader: R, writer: W, root: &'a Path, project: &'a Path) -> Self {
        Self {
            reader,
            writer,
            line: Vec::new(),
            frame_deadline: None,
            root,
            project,
            use_layout_pdf: false,
        }
    }

    async fn frame(&mut self) -> Result<(Input, usize), String> {
        if self.frame_deadline.is_none() {
            if self
                .reader
                .fill_buf()
                .await
                .map_err(|e| format!("Reading rtex stdout: {e}"))?
                .is_empty()
            {
                return Err(format!("rtex closed its live stdout. {CONFIG_HINT}"));
            }
            self.frame_deadline = Some(Instant::now() + SESSION_TIMEOUT);
        }
        timeout_at(
            self.frame_deadline.expect("a frame has started"),
            read_frame_into(&mut self.reader, &mut self.line, MAX_FRAME_BYTES),
        )
        .await
        .map_err(|_| "Timed out reading a live rtex frame.".to_string())??;
        self.frame_deadline = None;
        let invalid = |e: serde_json::Error| {
            format!("Invalid live rtex 0.0.9 frame: {}", excerpt(&e.to_string()))
        };
        let frame = match serde_json::from_slice::<FrameKind>(&self.line).map_err(invalid)? {
            FrameKind {
                event: Some(_),
                reply: None,
            } => {
                let event: Event = serde_json::from_slice(&self.line).map_err(invalid)?;
                let pdf = match &event {
                    Event::LayoutUpdate {
                        compile: CompileStatus::Ok,
                        convergence,
                        pdf_fallback: Some(path),
                        pages_total,
                        ..
                    } if !matches!(
                        convergence,
                        Convergence::Stale { .. } | Convergence::PassLimitReached { .. }
                    ) && *pages_total > 0 =>
                    {
                        // rtex only keeps the file for a few passes. Copy even if the command
                        // reply that maps this event to a client revision has not arrived yet.
                        Some(snapshot_pdf(self.root, self.project, Path::new(path)))
                    }
                    Event::LayoutUpdate {
                        versions,
                        compile: CompileStatus::Ok,
                        convergence: Convergence::Converged,
                        pages_total,
                        ..
                    } if self.use_layout_pdf && *pages_total > 0 => {
                        // rtex 0.0.9 writes a versioned PDF even if it considers every
                        // display list native. Lustrine can still need that same snapshot
                        // for imported graphics or fonts its renderer doesn't handle.
                        let path = self
                            .root
                            .join("build/bg")
                            .join(format!("layout-{}.pdf", versions.layout_version));
                        snapshot_pdf(self.root, self.project, &path).ok().map(Ok)
                    }
                    _ => None,
                };
                Input::Event(WireEvent { event, pdf })
            }
            FrameKind {
                event: None,
                reply: Some(_),
            } => Input::Reply(serde_json::from_slice(&self.line).map_err(invalid)?),
            _ => return Err("Expected one event or reply in live rtex frame.".into()),
        };
        let mut bytes = self.line.len() + 1;
        if let Input::Event(WireEvent {
            pdf: Some(Ok(pdf)), ..
        }) = &frame
        {
            bytes += pdf.len();
        }
        self.line.clear();
        Ok((frame, bytes))
    }

    async fn exchange(
        &mut self,
        line: &[u8],
        command: &str,
    ) -> Result<(Reply, Vec<WireEvent>), String> {
        timeout(COMMAND_TIMEOUT, async {
            self.writer
                .write_all(line)
                .await
                .map_err(|e| format!("Writing rtex {command}: {e}"))?;
            let mut deferred = Vec::new();
            let mut bytes = 0;
            loop {
                let (frame, size) = self.frame().await?;
                match frame {
                    Input::Event(event) => {
                        bytes += size;
                        if bytes > MAX_STDOUT_BYTES + MAX_PDF_BYTES || deferred.len() == MAX_FRAMES
                        {
                            return Err(format!(
                                "Too much rtex output before the {command} reply."
                            ));
                        }
                        deferred.push(event);
                    }
                    Input::Reply(Reply::Error { message }) => {
                        return Err(format!("rtex {command}: {}", excerpt(&message)));
                    }
                    Input::Reply(reply) => {
                        if matches!(
                            (&reply, command),
                            (Reply::SetDocument { .. }, "set_document")
                                | (Reply::RequestLayout, "request_layout")
                                | (Reply::Units { .. }, "units")
                                | (Reply::Spans { .. }, "spans")
                        ) {
                            return Ok((reply, deferred));
                        }
                        return Err(format!(
                            "Mismatched rtex reply while waiting for {command}."
                        ));
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| Err(format!("Timed out waiting for rtex {command}.")))
    }
}

pub(super) fn snapshot_pdf(
    root: &Path,
    project: &Path,
    reported: &Path,
) -> Result<Arc<[u8]>, String> {
    let error = |e: io::Error| format!("Cannot copy rtex PDF fallback: {e}");
    // The launch directory is fixed by the host; TeX text can never select this base path.
    let path = project.join(reported).canonicalize().map_err(error)?;
    if !path.starts_with(root) {
        return Err("rtex PDF fallback is outside the temporary project tree.".into());
    }
    let metadata = path.metadata().map_err(error)?;
    if !metadata.is_file() || metadata.len() > MAX_PDF_BYTES as u64 {
        return Err(format!(
            "rtex PDF fallback must be a regular file of at most {MAX_PDF_BYTES} bytes."
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(error)?
        .take(MAX_PDF_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > MAX_PDF_BYTES {
        return Err(format!(
            "rtex PDF fallback exceeds the {MAX_PDF_BYTES}-byte limit."
        ));
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err("rtex PDF fallback has no PDF header.".into());
    }
    Ok(bytes.into())
}

#[cfg(test)]
mod tests;
