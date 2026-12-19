use super::*;
use crate::engine::tests::{layout_event, page, run};
use serde_json::json;

fn layout(
    server: u64,
    version: u64,
    pages_total: usize,
    changed: Vec<Value>,
    state: Value,
) -> Value {
    let mut event = layout_event(pages_total, changed, state);
    event["versions"] = json!({
        "source_revision": server, "context_revision": version,
        "engine_generation": 0, "layout_version": version
    });
    event
}

fn converged(server: u64, version: u64, changed: Vec<Value>) -> Value {
    layout(server, version, 1, changed, json!({"state": "Converged"}))
}

fn paragraph(server: u64, version: u64) -> Value {
    json!({
        "event": "ParagraphUpdate", "par_id": 4, "edit_id": 1,
        "versions": {"source_revision": server, "context_revision": version, "engine_generation": 0, "layout_version": version},
        "status": "ok", "reasons": [], "diagnostics": [], "context_stale": false, "pagination_stale": false,
        "fragments": [paragraph_fragment(1, 1, &[560], false)],
        "dl": {"kind": "paragraph", "unit": "sp", "lines": [{}]},
        "timing": {"total_us": 27, "tex_us": 6, "traverse_us": 17, "pack_us": 4}
    })
}

fn paragraph_fragment(page: usize, first_line: i32, baselines: &[i32], approximate: bool) -> Value {
    json!({
        "page": page, "first_line": first_line, "last_line": first_line + baselines.len() as i32 - 1,
        "x": 410, "xs": vec![410; baselines.len()], "baselines": baselines, "approximate": approximate
    })
}

async fn event(dialogue: &mut Dialogue<'_>, value: Value) {
    dialogue
        .event(WireEvent {
            event: serde_json::from_value(value).unwrap(),
            pdf: None,
        })
        .await
        .unwrap();
}

async fn send_line(writer: &mut (impl AsyncWrite + Unpin), value: Value) {
    let mut line = serde_json::to_vec(&value).unwrap();
    line.push(b'\n');
    writer.write_all(&line).await.unwrap();
}

async fn command(reader: &mut (impl AsyncBufRead + Unpin)) -> Value {
    let mut line = Vec::new();
    assert!(
        read_frame(reader, &mut line, MAX_FRAME_BYTES)
            .await
            .unwrap()
    );
    serde_json::from_slice(&line).unwrap()
}

#[test]
fn maps_events_before_reply_and_coalesces_while_waiting() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (host, child) = tokio::io::duplex(8192);
        let (host_in, host_out) = tokio::io::split(host);
        let (child_in, mut child_out) = tokio::io::split(child);
        let mut commands = BufReader::new(child_in);
        let (updates, mut incoming) = watch::channel(Source {
            revision: 10,
            text: "original".into(),
        });
        let (events, mut outgoing) = mpsc::channel(8);
        let mut wire = Wire::new(BufReader::new(host_in), host_out, root.path(), root.path());
        let mut dialogue = Dialogue::new(10, &events);
        let mut fault_revision = 10;
        let driver = async {
            send_line(&mut child_out, converged(1, 1, vec![page(1, true)])).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout { revision: 10, .. }
            ));
            updates
                .send(Source {
                    revision: 40,
                    text: "\u{feff}first update".into(),
                })
                .unwrap();
            let first = command(&mut commands).await;
            assert_eq!(
                first,
                json!({"cmd": "set_document", "path": "main.tex", "text": format!("{PAGE_ORIGIN_GUARD}first update")})
            );
            updates
                .send(Source {
                    revision: 70,
                    text: "superseded".into(),
                })
                .unwrap();
            updates
                .send(Source {
                    revision: 80,
                    text: "latest".into(),
                })
                .unwrap();
            send_line(&mut child_out, paragraph(4, 1)).await;
            send_line(&mut child_out, converged(4, 2, vec![page(1, true)])).await;
            send_line(&mut child_out, json!({"reply": "set_document", "result": {"source_revision": 4, "routed": "background"}})).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Paragraph {
                    revision: 40,
                    unit: 4,
                    ..
                }
            ));
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout { revision: 40, .. }
            ));
            let latest = command(&mut commands).await;
            assert_eq!(latest["text"], format!("{PAGE_ORIGIN_GUARD}latest"));
            send_line(&mut child_out, json!({"reply": "set_document", "result": {"source_revision": 5, "routed": "background"}})).await;
            send_line(&mut child_out, converged(5, 3, vec![])).await;
            assert!(
                matches!(outgoing.recv().await.unwrap(), LiveEvent::Layout { revision: 80, pages, .. } if pages.is_empty())
            );
            updates
                .send(Source {
                    revision: 100,
                    text: "latest".into(),
                })
                .unwrap();
            assert_eq!(command(&mut commands).await["cmd"], "set_document");
            send_line(&mut child_out, json!({"reply": "set_document", "result": {"source_revision": 5, "routed": "background"}})).await;
            assert!(
                timeout(Duration::from_millis(45), commands.fill_buf())
                    .await
                    .is_err()
            );
            assert_eq!(
                command(&mut commands).await,
                json!({"cmd": "request_layout"})
            );
            send_line(&mut child_out, converged(5, 4, vec![])).await;
            send_line(&mut child_out, json!({"reply": "request_layout"})).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout { revision: 100, .. }
            ));
            drop(updates);
        };
        let mut locate = None;
        let (result, ()) = timeout(Duration::from_secs(8), async {
            tokio::join!(
                dialogue.run(&mut wire, &mut incoming, &mut locate, &mut fault_revision),
                driver
            )
        })
        .await
        .unwrap();
        assert_eq!(result, Ok(()));
        assert_eq!(fault_revision, 100);
    });
}

#[test]
fn no_context_waits_for_a_layout_then_submits_only_latest_text() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (host, child) = tokio::io::duplex(8192);
        let (host_in, host_out) = tokio::io::split(host);
        let (child_in, mut child_out) = tokio::io::split(child);
        let mut commands = BufReader::new(child_in);
        let (updates, mut incoming) = watch::channel(Source {
            revision: 10,
            text: "heading".into(),
        });
        let (events, mut outgoing) = mpsc::channel(8);
        let mut wire = Wire::new(BufReader::new(host_in), host_out, root.path(), root.path());
        let mut dialogue = Dialogue::new(10, &events);
        let mut fault_revision = 10;
        let driver = async {
            send_line(&mut child_out, converged(1, 1, vec![page(1, true)])).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout { revision: 10, .. }
            ));
            updates.send_replace(Source {
                revision: 11,
                text: "N".into(),
            });
            assert_eq!(
                command(&mut commands).await["text"],
                format!("{PAGE_ORIGIN_GUARD}N")
            );
            send_line(
                &mut child_out,
                json!({"reply": "set_document", "result": {
                    "source_revision": 2, "routed": "background", "reasons": ["NoContext"]
                }}),
            )
            .await;
            updates.send_replace(Source {
                revision: 12,
                text: "No".into(),
            });
            updates.send_replace(Source {
                revision: 13,
                text: "Now".into(),
            });
            send_line(
                &mut child_out,
                layout(
                    2,
                    2,
                    1,
                    vec![],
                    json!({"state": "Stale", "pending_since": 2}),
                ),
            )
            .await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout {
                    revision: 10,
                    converged: false,
                    ..
                }
            ));
            assert!(
                timeout(Duration::from_millis(45), commands.fill_buf())
                    .await
                    .is_err(),
                "a stale layout must not release the pending no-context edit"
            );
            send_line(&mut child_out, converged(2, 3, vec![])).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Layout { revision: 11, .. }
            ));
            assert_eq!(
                command(&mut commands).await["text"],
                format!("{PAGE_ORIGIN_GUARD}Now")
            );
            send_line(&mut child_out, json!({"reply": "set_document", "result": {"source_revision": 3, "routed": "fast"}})).await;
            send_line(&mut child_out, paragraph(3, 3)).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Paragraph { revision: 13, .. }
            ));
            drop(updates);
        };
        let mut locate = None;
        let (result, ()) = timeout(Duration::from_secs(8), async {
            tokio::join!(
                dialogue.run(&mut wire, &mut incoming, &mut locate, &mut fault_revision),
                driver
            )
        })
        .await
        .unwrap();
        assert_eq!(result, Ok(()));
    });
}

#[test]
fn stale_capture_uses_snapshot_revision_and_anchors_current_paragraphs() {
    run(async {
        let (events, mut output) = mpsc::channel(8);
        let mut dialogue = Dialogue::new(19, &events);
        event(&mut dialogue, converged(1, 1, vec![page(1, true)])).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Layout { revision: 19, .. }
        ));
        dialogue.server_revision = 6;
        dialogue.revisions.extend([(5, 25), (6, 40)]);
        let mut changed = page(1, true);
        changed["dl"]["glyphs"] = json!(7);
        event(
            &mut dialogue,
            layout(
                6,
                2,
                1,
                vec![changed],
                json!({"state": "Stale", "pending_since": 6}),
            ),
        )
        .await;
        assert!(matches!(output.try_recv().unwrap(),
            LiveEvent::Layout { revision: 25, converged: false, pages, .. } if pages[0].dl["glyphs"] == 7));
        event(&mut dialogue, paragraph(6, 1)).await;
        assert!(
            output.try_recv().is_err(),
            "previous anchors must not be used"
        );
        event(&mut dialogue, paragraph(6, 2)).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Paragraph { revision: 40, .. }
        ));
        event(
            &mut dialogue,
            layout(
                6,
                3,
                1,
                vec![],
                json!({"state": "Stale", "pending_since": 2}),
            ),
        )
        .await;
        assert!(
            output.try_recv().is_err(),
            "a backing layout must not go backwards"
        );
    });
}

#[test]
fn provisional_citation_diagnostics_do_not_replace_final_layout_warnings() {
    run(async {
        let (events, mut output) = mpsc::channel(10);
        let mut dialogue = Dialogue::new(1, &events);
        let report = |message| {
            json!({"event": "Diagnostics", "source": "background", "items": [
                {"severity": "warning", "message": message}
            ]})
        };
        event(&mut dialogue, report("Citation 'key' undefined")).await;
        event(
            &mut dialogue,
            layout(
                1,
                1,
                1,
                vec![page(1, true)],
                json!({"state": "Converging", "pass": 1, "reasons": ["another pass is running"]}),
            ),
        )
        .await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Layout {
                converged: false,
                ..
            }
        ));
        assert!(output.try_recv().is_err());
        event(&mut dialogue, report("A persistent document warning")).await;
        event(
            &mut dialogue,
            layout(1, 2, 1, vec![], json!({"state": "Converged"})),
        )
        .await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Layout {
                converged: true,
                ..
            }
        ));
        assert!(
            matches!(output.try_recv().unwrap(), LiveEvent::Status { message, .. } if message == "A persistent document warning")
        );
    });
}

#[test]
fn error_and_unmapped_passes_repair_the_next_delta_without_replacing_preview() {
    run(async {
        let (events, mut output) = mpsc::channel(10);
        let mut dialogue = Dialogue::new(19, &events);
        event(
            &mut dialogue,
            layout(
                1,
                1,
                2,
                vec![page(1, true), page(2, true)],
                json!({"state": "Converged"}),
            ),
        )
        .await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Layout {
                revision: 19,
                page_count: 2,
                ..
            }
        ));
        dialogue.server_revision = 2;
        dialogue.revisions.insert(2, 35);
        let mut first = page(1, true);
        first["dl"]["glyphs"] = json!(7);
        let stale = layout(
            2,
            2,
            1,
            vec![first],
            json!({"state": "Stale", "pending_since": 0}),
        );
        event(&mut dialogue, stale).await;
        assert!(output.try_recv().is_err());
        event(
            &mut dialogue,
            json!({"event": "Diagnostics", "source": "background", "items": [
                {"severity": "error", "file": "./main.tex", "line": 4, "message": "bad command"}
            ]}),
        )
        .await;
        let mut errored = layout(
            2,
            3,
            2,
            vec![page(2, false)],
            json!({"state": "Converging", "pass": 1, "reasons": ["1 compile errors"]}),
        );
        errored["compile"] = json!({"state": "CompiledWithErrors", "count": 1});
        event(&mut dialogue, errored).await;
        assert!(
            matches!(output.try_recv().unwrap(), LiveEvent::Status { revision: 35, message } if message.contains("./main.tex:4: bad command"))
        );
        event(&mut dialogue, paragraph(2, 3)).await;
        assert!(output.try_recv().is_err());
        let mut failed = layout(
            2,
            0,
            0,
            vec![],
            json!({"state": "PassLimitReached", "passes": 0, "reasons": []}),
        );
        failed["compile"] = json!({"state": "Failed"});
        event(&mut dialogue, failed).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Status { revision: 35, .. }
        ));
        dialogue
            .event(WireEvent {
                event: serde_json::from_value(layout(
                    2,
                    4,
                    2,
                    vec![],
                    json!({"state": "Converged"}),
                ))
                .unwrap(),
                pdf: Some(Err("Invalid PDF fallback.".into())),
            })
            .await
            .unwrap();
        let LiveEvent::Layout {
            revision: 35,
            pages,
            pdf: None,
            ..
        } = output.try_recv().unwrap()
        else {
            panic!("a PDF read failure must not hide valid layout deltas")
        };
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].number, 1);
        assert_eq!(pages[0].dl["glyphs"], 7);
        assert_eq!((pages[1].number, pages[1].exact), (2, false));
        assert!(
            matches!(output.try_recv().unwrap(), LiveEvent::Status { revision: 35, message } if message.contains("Invalid PDF fallback"))
        );
        assert!(output.try_recv().is_err());
        dialogue
            .event(WireEvent {
                event: serde_json::from_value(layout(
                    2,
                    5,
                    2,
                    vec![],
                    json!({"state": "Converged"}),
                ))
                .unwrap(),
                pdf: Some(Ok(Arc::from(&b"%PDF-1.5\n"[..]))),
            })
            .await
            .unwrap();
        assert!(dialogue.layout_deadline.is_none());
        let LiveEvent::Layout {
            revision: 35,
            pages,
            ..
        } = output.try_recv().unwrap()
        else {
            panic!("expected a repaired layout")
        };
        assert!(pages.is_empty());
    });
}

fn paragraph_patch(value: Value) -> Option<LiveEvent> {
    let Event::ParagraphUpdate(update) = serde_json::from_value(value).unwrap() else {
        unreachable!()
    };
    update.into_patch(40, 2)
}

#[test]
fn validates_paragraph_status_context_and_bounds() {
    let original = paragraph(2, 1);
    let LiveEvent::Paragraph {
        revision: 40,
        unit: 4,
        fragments,
        provisional: false,
        total_us: 27,
        dl,
        ..
    } = paragraph_patch(original.clone()).unwrap()
    else {
        panic!("expected a paragraph")
    };
    assert_eq!(dl["kind"], "paragraph");
    assert_eq!(fragments.len(), 1);
    assert_eq!((fragments[0].page, fragments[0].first_line), (1, 1));
    assert_eq!(fragments[0].xs, [410]);
    assert_eq!(fragments[0].baselines, [560]);
    for (pointer, value) in [
        ("/status", json!("ok_degraded")),
        ("/status", json!("removed")),
        ("/context_stale", json!(true)),
        ("/fragments/0/page", json!(0)),
        ("/fragments/0/page", json!(3)),
        ("/fragments/0/first_line", json!(0)),
        ("/fragments/0/last_line", json!(2)),
        ("/fragments/0/xs", json!([])),
        ("/fragments/0/baselines", json!([])),
        ("/fragments/0/xs/0", json!(i64::MAX)),
        ("/fragments/0/baselines/0", json!(i64::MIN)),
    ] {
        for provisional in [false, true] {
            let mut altered = original.clone();
            altered["pagination_stale"] = json!(provisional);
            *altered.pointer_mut(pointer).unwrap() = value.clone();
            assert!(
                paragraph_patch(altered).is_none(),
                "accepted {pointer} with provisional={provisional}"
            );
        }
    }
}

#[test]
fn forwards_growing_and_shrinking_provisional_paragraphs_at_the_current_versions() {
    run(async {
        let (events, mut output) = mpsc::channel(4);
        let mut dialogue = Dialogue::new(10, &events);
        event(&mut dialogue, converged(1, 1, vec![page(1, true)])).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Layout { .. }
        ));
        dialogue.server_revision = 2;
        dialogue.revisions.insert(2, 40);
        let mut grown = paragraph(2, 1);
        grown["pagination_stale"] = json!(true);
        grown["dl"]["lines"] = json!([{}, {}]);
        grown["fragments"] = json!([paragraph_fragment(1, 1, &[560, 600], true)]);
        for (field, wrong) in [
            ("source_revision", 1),
            ("context_revision", 2),
            ("layout_version", 2),
        ] {
            let mut stale = grown.clone();
            stale["versions"][field] = json!(wrong);
            event(&mut dialogue, stale).await;
            assert!(output.try_recv().is_err(), "accepted mismatched {field}");
        }
        event(&mut dialogue, grown.clone()).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Paragraph { revision: 40, unit: 4, provisional: true, fragments, .. }
                if fragments.len() == 1 && fragments[0].baselines == [560, 600]
        ));

        // An approximate fragment must never escape the provisional path, even if the flag pair is inconsistent.
        grown["pagination_stale"] = json!(false);
        assert!(matches!(
            paragraph_patch(grown),
            Some(LiveEvent::Paragraph {
                provisional: true,
                ..
            })
        ));

        dialogue.server_revision = 3;
        dialogue.revisions.insert(3, 50);
        let mut shrunk = paragraph(3, 1);
        shrunk["pagination_stale"] = json!(true);
        event(&mut dialogue, shrunk).await;
        assert!(matches!(
            output.try_recv().unwrap(),
            LiveEvent::Paragraph { revision: 50, unit: 4, provisional: true, fragments, .. }
                if fragments.len() == 1 && fragments[0].baselines == [560]
        ));
    });
}

#[test]
fn requires_complete_ordered_coverage_and_one_fragment_when_provisional() {
    let mut update = paragraph(2, 1);
    update["dl"]["lines"] = json!([{}, {}, {}]);
    let first = paragraph_fragment(1, 1, &[560], false);
    let rest = paragraph_fragment(2, 2, &[100, 140], false);
    update["fragments"] = json!([first.clone(), rest.clone()]);
    assert!(matches!(
        paragraph_patch(update.clone()),
        Some(LiveEvent::Paragraph { provisional: false, fragments, .. })
            if fragments.len() == 2 && fragments[1].page == 2 && fragments[1].first_line == 2
    ));

    for fragments in [
        json!([]),
        json!([rest.clone()]),
        json!([first.clone()]),
        json!([first.clone(), paragraph_fragment(2, 3, &[140], false)]),
        json!([paragraph_fragment(1, 1, &[560, 600], false), rest.clone()]),
        json!([rest, first.clone()]),
    ] {
        update["fragments"] = fragments;
        assert!(paragraph_patch(update.clone()).is_none());
    }

    update["pagination_stale"] = json!(true);
    for fragments in [
        json!([first.clone()]),
        json!([paragraph_fragment(1, 2, &[600, 640], true)]),
        json!([first, paragraph_fragment(1, 2, &[600, 640], true)]),
    ] {
        update["fragments"] = fragments;
        assert!(paragraph_patch(update.clone()).is_none());
    }
}

#[test]
fn read_keeps_a_partial_frame_when_interrupted_by_an_update() {
    run(async {
        let (write, read) = tokio::io::duplex(128);
        let (_, mut write) = tokio::io::split(write);
        let (read, sink) = tokio::io::split(read);
        let root = tempfile::tempdir().unwrap();
        let mut wire = Wire::new(
            BufReader::with_capacity(2, read),
            sink,
            root.path(),
            root.path(),
        );
        write.write_all(b"{\"reply\":").await.unwrap();
        tokio::select! {
            biased;
            _ = wire.frame() => panic!("a partial frame should not resolve"),
            () = async {} => {},
        }
        assert_eq!(wire.line, b"{\"reply\":");
        write.write_all(b"\"request_layout\"}\n").await.unwrap();
        assert!(matches!(
            wire.frame().await.unwrap().0,
            Input::Reply(Reply::RequestLayout)
        ));
    });
}

#[test]
fn pdf_is_an_owned_bounded_snapshot_inside_the_temp_tree() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let path = project.join("layout.pdf");
    fs::write(&path, b"%PDF-1.5\n").unwrap();
    let pdf = snapshot_pdf(&root, &project, Path::new("layout.pdf")).unwrap();
    fs::File::create(&path)
        .unwrap()
        .set_len(MAX_PDF_BYTES as u64 + 1)
        .unwrap();
    assert!(
        snapshot_pdf(&root, &project, &path)
            .unwrap_err()
            .contains("at most")
    );
    drop(temp);
    assert_eq!(&*pdf, b"%PDF-1.5\n");
}

#[cfg(unix)]
#[test]
fn pdf_rejects_escape_by_absolute_path_traversal_or_symlink() {
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let root = parent.join("work");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let outside = parent.join("other.pdf");
    fs::write(&outside, b"%PDF-1.5\n").unwrap();
    std::os::unix::fs::symlink(&outside, project.join("linked.pdf")).unwrap();
    for path in [
        outside.as_path(),
        Path::new("../../other.pdf"),
        Path::new("linked.pdf"),
    ] {
        assert!(
            snapshot_pdf(&root, &project, path)
                .unwrap_err()
                .contains("outside")
        );
    }
}

#[test]
fn a_closed_watch_does_not_start_rtex_even_with_an_unseen_update() {
    run(async {
        let (updates, incoming) = watch::channel(Source {
            revision: 1,
            text: String::new(),
        });
        updates
            .send(Source {
                revision: 2,
                text: "x".repeat(MAX_SOURCE_BYTES + 1),
            })
            .unwrap();
        drop(updates);
        let (events, mut output) = mpsc::channel(1);
        assert_eq!(run_live(incoming, events, None, None).await, Ok(()));
        assert!(output.recv().await.is_none());
    });
}

const DOCUMENT: &str = r"\documentclass{article}
\pagestyle{empty}
\begin{document}
A short paragraph with a quiet ending.

\newpage
A separate second page.
\end{document}";

#[test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn real_rtex_edits_repairs_and_snapshots_in_one_session() {
    run(async {
        let (updates, incoming) = watch::channel(Source {
            revision: 10,
            text: DOCUMENT.into(),
        });
        let (events, mut outgoing) = mpsc::channel(16);
        let session = tokio::spawn(run_live(incoming, events, None, None));
        let mut pages = BTreeMap::new();
        let initial_pdf = settle(&mut outgoing, &mut pages, 10, false).await;
        assert!(initial_pdf.is_none());
        assert_eq!(pages.len(), 2);
        assert!(pages.values().all(|page| page.exact));
        let edited = DOCUMENT.replace("quiet ending", "quick ending");
        updates
            .send(Source {
                revision: 25,
                text: edited.clone(),
            })
            .unwrap();
        assert!(settle(&mut outgoing, &mut pages, 25, true).await.is_none());
        let wrong_origin = edited.replace("A short", r"\pdfvariable horigin=1.5in\relax A short");
        updates
            .send(Source {
                revision: 45,
                text: wrong_origin,
            })
            .unwrap();
        timeout(SESSION_TIMEOUT, async {
            while let Some(event) = outgoing.recv().await {
                match event {
                    LiveEvent::Status {
                        revision: 45,
                        message,
                    } if message.contains("Nonstandard PDF page origin is not supported") => return,
                    LiveEvent::Layout { revision: 45, .. } => {
                        panic!("published layout despite the origin guard")
                    }
                    _ => {}
                }
            }
            panic!("session closed before origin diagnostic");
        })
        .await
        .unwrap();
        let degraded = edited.replace(
            "A separate second page.",
            r"A separate second page. \pdfextension literal{0 0 10 10 re f}",
        );
        updates
            .send(Source {
                revision: 90,
                text: degraded,
            })
            .unwrap();
        let pdf = settle(&mut outgoing, &mut pages, 90, false).await.unwrap();
        assert_eq!(pages.len(), 2);
        assert!(pages[&1].exact);
        assert!(!pages[&2].exact);
        drop(updates);
        assert_eq!(
            timeout(Duration::from_secs(4), session)
                .await
                .unwrap()
                .unwrap(),
            Ok(())
        );
        assert!(pdf.starts_with(b"%PDF-"));
    });
}

async fn settle(
    outgoing: &mut mpsc::Receiver<LiveEvent>,
    pages: &mut BTreeMap<usize, LivePage>,
    wanted: u64,
    require_paragraph: bool,
) -> Option<Arc<[u8]>> {
    timeout(SESSION_TIMEOUT, async {
        let mut paragraph_seen = false;
        let mut statuses = Vec::new();
        while let Some(event) = outgoing.recv().await {
            match event {
                LiveEvent::Layout {
                    revision,
                    page_count,
                    pages: changed,
                    pdf,
                    converged,
                    ..
                } => {
                    pages.retain(|number, _| *number <= page_count);
                    pages.extend(changed.into_iter().map(|page| (page.number, page)));
                    if revision == wanted && converged {
                        assert!(
                            !require_paragraph || paragraph_seen,
                            "no geometry-preserving paragraph patch for {wanted}; {statuses:?}"
                        );
                        return pdf;
                    }
                }
                LiveEvent::Paragraph {
                    revision,
                    fragments,
                    provisional: false,
                    ..
                } if revision == wanted => {
                    assert!(!fragments.is_empty());
                    paragraph_seen = true;
                }
                LiveEvent::Status { revision, message } => statuses.push((revision, message)),
                _ => {}
            }
        }
        panic!("rtex exited before a settled layout for {wanted}: {statuses:?}");
    })
    .await
    .expect("timed out waiting for real rtex layout")
}

#[test]
fn locate_queries_map_capture_units_to_deguarded_source_ranges() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let (host, child) = tokio::io::duplex(8192);
        let (host_in, host_out) = tokio::io::split(host);
        let (child_in, mut child_out) = tokio::io::split(child);
        let mut commands = BufReader::new(child_in);
        let (updates, mut incoming) = watch::channel(Source {
            revision: 10,
            text: "body".into(),
        });
        let (events, mut outgoing) = mpsc::channel(8);
        let (locate_tx, locate_rx) = mpsc::channel(4);
        let mut wire = Wire::new(BufReader::new(host_in), host_out, root.path(), root.path());
        let mut dialogue = Dialogue::new(10, &events);
        dialogue.sent_prefix = PAGE_ORIGIN_GUARD.len();
        let mut fault_revision = 10;
        let mut locate = Some(locate_rx);
        let driver = async {
            let units = json!({
                "reply": "units",
                "units": [
                    {"uid": 6, "kind": "par", "file": "./main.tex", "first_line": 1, "last_line": 1, "rows": 1, "span": 41},
                    {"uid": 7, "kind": "par", "file": "./main.tex", "first_line": 2, "last_line": 2, "rows": 1, "span": 42},
                    {"uid": 8, "kind": "par", "file": "./chapters/one.tex", "first_line": 1, "last_line": 1, "rows": 1, "span": 43},
                    {"uid": 9, "kind": "par", "file": "./main.tex", "first_line": 3, "last_line": 3, "rows": 1, "span": null}
                ]
            });
            let spans = json!({
                "reply": "spans",
                "spans": [
                    {"id": 41, "range": {"start": 1000, "end": 1100}, "kind": "Body", "hash": 0, "last_revision": 1},
                    {"id": 42, "range": {"start": 1200, "end": 1250}, "kind": "Body", "hash": 0, "last_revision": 1}
                ]
            });
            let prefix = PAGE_ORIGIN_GUARD.len();

            locate_tx
                .send(LocateQuery::Reverse { id: 1, unit: 7 })
                .await
                .unwrap();
            assert_eq!(command(&mut commands).await, json!({"cmd": "units"}));
            send_line(&mut child_out, units.clone()).await;
            assert_eq!(
                command(&mut commands).await,
                json!({"cmd": "spans", "path": "main.tex"})
            );
            send_line(&mut child_out, spans).await;
            match outgoing.recv().await.unwrap() {
                LiveEvent::Located {
                    id,
                    result: Located::Source(range),
                } => {
                    assert_eq!(id, 1);
                    assert_eq!(range, 1200 - prefix..1250 - prefix);
                }
                event => panic!("unexpected event: {event:?}"),
            }

            // Unknown units and units without an unambiguous span do not map.
            for (id, unit) in [(2_u64, 99), (3, 9)] {
                locate_tx
                    .send(LocateQuery::Reverse { id, unit })
                    .await
                    .unwrap();
                assert_eq!(command(&mut commands).await, json!({"cmd": "units"}));
                send_line(&mut child_out, units.clone()).await;
                assert!(matches!(
                    outgoing.recv().await.unwrap(),
                    LiveEvent::Located {
                        id: got,
                        result: Located::Unmapped
                    } if got == id
                ));
            }

            // Units from \input-ed files never reach the spans query.
            locate_tx
                .send(LocateQuery::Reverse { id: 4, unit: 8 })
                .await
                .unwrap();
            assert_eq!(command(&mut commands).await, json!({"cmd": "units"}));
            send_line(&mut child_out, units).await;
            assert!(matches!(
                outgoing.recv().await.unwrap(),
                LiveEvent::Located {
                    id: 4,
                    result: Located::Unmapped
                }
            ));
            assert!(
                timeout(Duration::from_millis(45), commands.fill_buf())
                    .await
                    .is_err()
            );
            drop(updates);
        };
        let (result, ()) = timeout(Duration::from_secs(8), async {
            tokio::join!(
                dialogue.run(&mut wire, &mut incoming, &mut locate, &mut fault_revision),
                driver
            )
        })
        .await
        .unwrap();
        assert_eq!(result, Ok(()));
    });
}

#[test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn real_rtex_locate_queries_map_preview_rows_to_source() {
    run(async {
        let (updates, incoming) = watch::channel(Source {
            revision: 10,
            text: DOCUMENT.into(),
        });
        let (events, mut outgoing) = mpsc::channel(16);
        let (locate_tx, locate_rx) = mpsc::channel(4);
        let session = tokio::spawn(run_live(incoming, events, Some(locate_rx), None));
        let mut pages = BTreeMap::new();
        settle(&mut outgoing, &mut pages, 10, false).await;
        assert_eq!(pages.len(), 2);

        let mut units = Vec::new();
        for page in pages.values() {
            for line in page.dl["lines"].as_array().into_iter().flatten() {
                if let Some(unit) = line["unit"].as_i64().filter(|unit| *unit > 0)
                    && !units.contains(&unit)
                {
                    units.push(unit);
                }
            }
        }
        assert!(!units.is_empty());
        let mut mapped = Vec::new();
        timeout(Duration::from_secs(20), async {
            for (index, unit) in units.iter().enumerate() {
                let id = index as u64 + 1;
                locate_tx
                    .send(LocateQuery::Reverse { id, unit: *unit })
                    .await
                    .unwrap();
                loop {
                    match outgoing.recv().await.unwrap() {
                        LiveEvent::Located { id: got, result } if got == id => {
                            if let Located::Source(range) = result {
                                assert!(range.start < range.end && range.end <= DOCUMENT.len());
                                assert!(
                                    DOCUMENT.is_char_boundary(range.start)
                                        && DOCUMENT.is_char_boundary(range.end)
                                );
                                mapped.push(DOCUMENT[range].to_string());
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
        })
        .await
        .expect("locate queries answered");
        // The de-guarded ranges land on the paragraphs that produced the rows.
        assert!(
            mapped.iter().any(|text| text.contains("A short paragraph")),
            "no row mapped to the first paragraph: {mapped:?}"
        );
        assert!(
            mapped
                .iter()
                .any(|text| text.contains("A separate second page")),
            "no row mapped to the second paragraph: {mapped:?}"
        );
        drop(locate_tx);
        drop(updates);
        assert_eq!(
            timeout(Duration::from_secs(4), session)
                .await
                .unwrap()
                .unwrap(),
            Ok(())
        );
    });
}

#[test]
#[ignore = "requires rtex 0.0.9 and provisioned TeX Live"]
fn real_rtex_double_click_words_map_to_their_source_end() {
    run(async {
        const TEXT: &str = "\\documentclass{article}\n\\pagestyle{empty}\n\\begin{document}\nA short paragraph with a quiet ending. Another quiet word here.\n\\end{document}";
        let (updates, incoming) = watch::channel(Source {
            revision: 10,
            text: TEXT.into(),
        });
        let (events, mut outgoing) = mpsc::channel(16);
        let (locate_tx, locate_rx) = mpsc::channel(4);
        let session = tokio::spawn(run_live(incoming, events, Some(locate_rx), None));
        let mut pages = BTreeMap::new();
        settle(&mut outgoing, &mut pages, 10, false).await;
        let page = crate::render::Page::decode(pages[&1].dl.clone()).unwrap();

        // Hit the first "quiet" (the second occurs later in the same paragraph).
        let (_, x, baseline) = page
            .debug_glyphs()
            .into_iter()
            .find(|(code, ..)| *code == 'q' as u32)
            .expect("a q glyph");
        let hit = page
            .hit(gpui::point(gpui::px(x + 1.), gpui::px(baseline - 2.)))
            .expect("the row hit");
        assert_eq!(hit.word.as_deref(), Some("quiet"));

        // The located span plus the word place the caret after "quiet".
        locate_tx
            .send(LocateQuery::Reverse {
                id: 1,
                unit: hit.unit,
            })
            .await
            .unwrap();
        let range = loop {
            match outgoing.recv().await.unwrap() {
                LiveEvent::Located {
                    id: 1,
                    result: Located::Source(range),
                } => break range,
                LiveEvent::Located { id: 1, .. } => panic!("the row did not map"),
                _ => {}
            }
        };
        let caret = crate::document::find_word_caret(TEXT, range.clone(), "quiet", range.start);
        assert!(
            TEXT[..caret].ends_with("quiet"),
            "caret {caret} in {:?} did not follow a quiet",
            &TEXT[range]
        );
        // The repeated word resolves to the first occurrence at low progress.
        assert_eq!(&TEXT[caret - "quiet".len()..caret], "quiet");
        drop(locate_tx);
        drop(updates);
        assert_eq!(
            timeout(Duration::from_secs(4), session)
                .await
                .unwrap()
                .unwrap(),
            Ok(())
        );
    });
}
