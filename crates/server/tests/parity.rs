//! Native engines are exercised through the same typed service used by the WASM client.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use arke_protocol::{
    Command, JobState, Operation, Preferences, Reply, Request, SortColumn, VERSION,
};
use arke_server::Service;
use std::fmt::Write as _;
use std::time::{Duration, Instant};
fn call(service: &Service, command: Command) -> Result<Reply, arke_protocol::Failure> {
    service
        .dispatch(Request {
            version: VERSION,
            id: 1,
            command,
        })
        .result
}
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(Instant::now() < deadline, "native service timed out");
        std::thread::sleep(Duration::from_millis(25));
    }
}
fn finish(service: &Service, operation: Operation) -> arke_protocol::Job {
    let Reply::JobStarted(id) = call(service, Command::Operate(operation)).unwrap() else {
        panic!("job")
    };
    wait_job(service, id)
}
fn wait_job(service: &Service, id: u64) -> arke_protocol::Job {
    let mut finished = None;
    wait(|| {
        let Reply::Jobs(jobs) = call(service, Command::Jobs).unwrap() else {
            panic!("jobs")
        };
        let job = jobs.into_iter().find(|j| j.id == id).unwrap();
        if matches!(job.state, JobState::Queued | JobState::Running) {
            false
        } else {
            finished = Some(job);
            true
        }
    });
    finished.unwrap()
}
fn done(service: &Service, operation: Operation) -> arke_protocol::Job {
    let job = finish(service, operation);
    assert_eq!(job.state, JobState::Done, "{:?}", job.error);
    job
}

#[test]
fn preferences_sort_and_workspace_survive_restart_without_exporting_state() {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("small.txt"), "a").unwrap();
    std::fs::write(root.path().join("large.txt"), "abc").unwrap();
    std::fs::write(root.path().join(".hidden"), "h").unwrap();
    let service = Service::with_state(root.path(), Some(state.path())).unwrap();
    let mut preferences = Preferences {
        dark: true,
        ..Preferences::default()
    };
    preferences.favorites.push("/".into());
    preferences.shelf.push("/small.txt".into());
    preferences.view.sort = SortColumn::Size;
    preferences.view.ascending = false;
    call(&service, Command::Preferences(Some(preferences.clone()))).unwrap();
    drop(service);
    let service = Service::with_state(root.path(), Some(state.path())).unwrap();
    let Reply::Preferences(saved) = call(&service, Command::Preferences(None)).unwrap() else {
        panic!("preferences")
    };
    assert!(saved.dark);
    assert_eq!(saved.shelf, ["/small.txt"]);
    let Reply::Listing(listing) = call(
        &service,
        Command::Browse {
            path: "/".into(),
            query: String::new(),
            options: saved.view,
        },
    )
    .unwrap() else {
        panic!("listing")
    };
    assert_eq!(
        listing
            .entries
            .iter()
            .map(|e| e.name.as_ref())
            .collect::<Vec<_>>(),
        ["large.txt", "small.txt"]
    );
    assert!(
        call(
            &service,
            Command::Stat {
                path: "/workspace.json".into()
            }
        )
        .is_err()
    );
    let Reply::Properties(properties) = call(
        &service,
        Command::Checksum {
            path: "/large.txt".into(),
        },
    )
    .unwrap() else {
        panic!("checksum")
    };
    assert_eq!(
        properties.fields[0].1,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn dimensions_and_folder_sizes_use_the_original_metadata_engines() {
    let root = tempfile::tempdir().unwrap();
    image::RgbImage::new(4, 4)
        .save(root.path().join("a.png"))
        .unwrap();
    image::RgbImage::new(2, 2)
        .save(root.path().join("z.png"))
        .unwrap();
    let service = Service::new(root.path()).unwrap();
    let browse = |sort| {
        let Reply::Listing(listing) = call(
            &service,
            Command::Browse {
                path: "/".into(),
                query: String::new(),
                options: arke_protocol::ViewOptions {
                    sort,
                    ..Default::default()
                },
            },
        )
        .unwrap() else {
            panic!("listing")
        };
        listing
            .entries
            .into_iter()
            .map(|e| e.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(browse(SortColumn::Dimensions), ["z.png", "a.png"]);
    for (name, bytes) in [("big", "12345678"), ("small", "1")] {
        std::fs::create_dir(root.path().join(name)).unwrap();
        std::fs::write(root.path().join(name).join("file"), bytes).unwrap();
    }
    let sorted = browse(SortColumn::Size);
    assert_eq!(&sorted[..2], ["small", "big"]);
}

#[test]
fn native_index_and_recursive_watch_reflect_external_changes() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("nested")).unwrap();
    std::fs::write(root.path().join("nested/original.txt"), "a").unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::Watches(watches) = call(
        &service,
        Command::Watch {
            path: "/nested".into(),
        },
    )
    .unwrap() else {
        panic!("watch")
    };
    let watch = watches[0].id;
    wait(
        || matches!(call(&service,Command::IndexStatus).unwrap(),Reply::IndexStatus(status) if status.count.is_some()&&!status.building),
    );
    std::fs::write(root.path().join("nested/created.txt"), "new").unwrap();
    wait(
        || matches!(call(&service,Command::WatchStatus{watches:vec![watch]}).unwrap(),Reply::Watches(values) if values[0].version>0),
    );
    wait(
        || matches!(call(&service,Command::IndexedSearch{query:"created.txt".into(),hidden:false}).unwrap(),Reply::Listing(listing) if listing.entries.iter().any(|e|e.path=="/nested/created.txt")),
    );
    call(&service, Command::Unwatch { watch }).unwrap();
    assert!(
        matches!(call(&service,Command::WatchStatus{watches:vec![watch]}).unwrap(),Reply::Watches(values) if values.is_empty())
    );
}

#[test]
fn native_archive_jobs_preview_extract_verify_and_redo() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("note.txt"), "archive contents").unwrap();
    let service = Service::new(root.path()).unwrap();
    let archive = done(
        &service,
        Operation::Compress {
            paths: vec!["/note.txt".into()],
            destination: "/bundle.zip".into(),
        },
    );
    assert!(archive.can_undo);
    let Reply::Archive(listing) = call(
        &service,
        Command::Preview {
            path: "/bundle.zip".into(),
        },
    )
    .unwrap() else {
        panic!("archive")
    };
    assert_eq!(listing.items[0].path, "note.txt");
    done(
        &service,
        Operation::Extract {
            path: "/bundle.zip".into(),
            destination: "/unpacked".into(),
            password: None,
        },
    );
    done(
        &service,
        Operation::Verify {
            source: "/note.txt".into(),
            copy: "/unpacked/note.txt".into(),
        },
    );
    done(&service, Operation::Undo { job: archive.id });
    assert!(!root.path().join("bundle.zip").exists());
    done(&service, Operation::Redo { job: archive.id });
    assert!(root.path().join("bundle.zip").exists());
    std::fs::write(root.path().join("unpacked/note.txt"), "changed").unwrap();
    assert_eq!(
        finish(
            &service,
            Operation::Verify {
                source: "/note.txt".into(),
                copy: "/unpacked/note.txt".into()
            }
        )
        .state,
        JobState::Failed
    );
}

#[test]
fn pause_new_file_batch_rename_and_undo_use_native_operations() {
    let root = tempfile::tempdir().unwrap();
    let service = Service::new(root.path()).unwrap();
    call(&service, Command::PauseQueue { paused: true }).unwrap();
    let Reply::JobStarted(id) = call(
        &service,
        Command::Operate(Operation::NewFile {
            path: "/queued.txt".into(),
        }),
    )
    .unwrap() else {
        panic!("job")
    };
    std::thread::sleep(Duration::from_millis(100));
    assert!(!root.path().join("queued.txt").exists());
    call(&service, Command::PauseQueue { paused: false }).unwrap();
    wait(
        || matches!(call(&service,Command::Jobs).unwrap(),Reply::Jobs(jobs) if jobs.iter().any(|j|j.id==id&&j.state==JobState::Done)),
    );
    done(
        &service,
        Operation::NewFile {
            path: "/another.txt".into(),
        },
    );
    let renamed = done(
        &service,
        Operation::RenameMany {
            items: vec![
                ("/queued.txt".into(), "Group (1).txt".into()),
                ("/another.txt".into(), "Group (2).txt".into()),
            ],
        },
    );
    assert!(root.path().join("Group (2).txt").exists());
    done(&service, Operation::Undo { job: renamed.id });
    assert!(root.path().join("another.txt").exists());
}

#[test]
fn markdown_and_source_previews_keep_native_structure_and_syntax() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("readme.md"),
        "# Heading\n\n**bold** [link](https://example.com)\n\n- [x] done\n",
    )
    .unwrap();
    std::fs::write(
        root.path().join("main.rs"),
        "fn main() { let number = 42; }\n",
    )
    .unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::Markdown(doc) = call(
        &service,
        Command::Preview {
            path: "/readme.md".into(),
        },
    )
    .unwrap() else {
        panic!("markdown")
    };
    assert!(matches!(
        &doc.blocks[0],
        arke_types::markdown::Block::Heading { level: 1, .. }
    ));
    let Reply::Preview(source) = call(
        &service,
        Command::Preview {
            path: "/main.rs".into(),
        },
    )
    .unwrap() else {
        panic!("source")
    };
    assert!(
        source
            .marks
            .iter()
            .any(|(range, token)| &source.text[range.clone()] == "fn"
                && *token == arke_types::HighlightToken::Keyword)
    );
}

#[tokio::test]
async fn browser_media_uses_range_responses_and_rejects_html() {
    use axum::{body::Body, http::Request as HttpRequest};
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("clip.wav"), b"RIFF0123456789").unwrap();
    std::fs::write(root.path().join("page.html"), "<script>alert(1)</script>").unwrap();
    let router = arke_server::router(
        std::sync::Arc::new(Service::new(root.path()).unwrap()),
        root.path(),
    );
    let response = router
        .clone()
        .oneshot(
            HttpRequest::get("/api/media?path=/clip.wav")
                .header("range", "bytes=4-7")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert_eq!(response.headers()["content-type"], "audio/wav");
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        b"0123"
    );
    let response = router
        .oneshot(
            HttpRequest::get("/api/media?path=/page.html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 415);
}

fn apply(
    service: &Service,
    paths: Vec<String>,
    destination: &str,
    choices: Vec<arke_protocol::ConflictChoice>,
) -> arke_protocol::Job {
    let reply = call(
        service,
        Command::PlanCopy {
            paths,
            destination: destination.into(),
            moving: false,
        },
    )
    .unwrap();
    let reply = match reply {
        Reply::CopyPlan(plan) => call(
            service,
            Command::ApplyCopy {
                plan: plan.id,
                choices,
            },
        )
        .unwrap(),
        reply => reply,
    };
    let Reply::JobStarted(id) = reply else {
        panic!("expected job: {reply:?}")
    };
    wait_job(service, id)
}
#[test]
fn native_conflict_choices_merge_keep_both_and_refuse_changed_replacements() {
    use arke_protocol::ConflictChoice;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("dest")).unwrap();
    std::fs::write(root.path().join("note.txt"), "incoming").unwrap();
    std::fs::write(root.path().join("dest/note.txt"), "old").unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::CopyPlan(plan) = call(
        &service,
        Command::PlanCopy {
            paths: vec!["/note.txt".into()],
            destination: "/dest".into(),
            moving: false,
        },
    )
    .unwrap() else {
        panic!("plan")
    };
    assert!(plan.conflicts[0].replaceable);
    std::fs::write(root.path().join("dest/note.txt"), "changed after scan").unwrap();
    let Reply::JobStarted(id) = call(
        &service,
        Command::ApplyCopy {
            plan: plan.id,
            choices: vec![ConflictChoice::Replace],
        },
    )
    .unwrap() else {
        panic!("job")
    };
    assert_eq!(wait_job(&service, id).state, JobState::Failed);
    assert_eq!(
        std::fs::read_to_string(root.path().join("dest/note.txt")).unwrap(),
        "changed after scan"
    );
    let copied = apply(
        &service,
        vec!["/note.txt".into()],
        "/dest",
        vec![ConflictChoice::KeepBoth],
    );
    assert_eq!(copied.state, JobState::Done, "{:?}", copied.error);
    assert_eq!(
        std::fs::read_to_string(root.path().join("dest/note (2).txt")).unwrap(),
        "incoming"
    );
    let duplicate = apply(&service, vec!["/note.txt".into()], "/", vec![]);
    assert_eq!(duplicate.state, JobState::Done, "{:?}", duplicate.error);
    // Windows names an own-folder duplicate through the shell (localized "- Copy");
    // Linux uses its native unique-name rule. Both must record and undo the actual output.
    let outputs = || {
        std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file() && p.file_name().unwrap() != "note.txt")
            .collect::<Vec<_>>()
    };
    let created = outputs();
    assert_eq!(created.len(), 1);
    assert_eq!(std::fs::read_to_string(&created[0]).unwrap(), "incoming");
    done(&service, Operation::Undo { job: duplicate.id });
    assert!(outputs().is_empty());
    done(&service, Operation::Redo { job: duplicate.id });
    assert_eq!(outputs().len(), 1);
    std::fs::create_dir(root.path().join("Tree")).unwrap();
    std::fs::write(root.path().join("Tree/new.txt"), "merged").unwrap();
    std::fs::create_dir(root.path().join("dest/Tree")).unwrap();
    let merged = apply(&service, vec!["/Tree".into()], "/dest", vec![]);
    assert_eq!(merged.state, JobState::Done, "{:?}", merged.error);
    assert!(root.path().join("dest/Tree/new.txt").is_file());
}

fn pdf_fixture() -> Vec<u8> {
    let first = "BT /F1 24 Tf 10 100 Td (Page one) Tj ET";
    let second = "BT /F1 24 Tf 10 100 Td (Page two) Tj ET";
    let objects=["<< /Type /Catalog /Pages 2 0 R >>".into(),"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".into(),"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 7 0 R >> >> /Contents 4 0 R >>".into(),format!("<< /Length {} >>\nstream\n{first}\nendstream",first.len()),"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into(),format!("<< /Length {} >>\nstream\n{second}\nendstream",second.len()),"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into()];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        write!(pdf, "{} 0 obj\n{object}\nendobj\n", index + 1).unwrap();
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 8\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    write!(
        pdf,
        "trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    )
    .unwrap();
    pdf.into_bytes()
}
#[test]
fn pdf_page_navigation_renders_pages() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("pages.pdf"), pdf_fixture()).unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::Pdf(first) = call(
        &service,
        Command::Preview {
            path: "/pages.pdf".into(),
        },
    )
    .unwrap() else {
        panic!("pdf")
    };
    let Reply::Pdf(second) = call(
        &service,
        Command::PreviewPage {
            path: "/pages.pdf".into(),
            page: 1,
        },
    )
    .unwrap() else {
        panic!("pdf page")
    };
    assert_eq!(first.pages, 2);
    assert_eq!(second.page, 1);
    assert_ne!(first.image.png, second.image.png);
    assert!(first.image.width > 0 && first.image.height > 0);
}

#[test]
fn operation_history_can_be_reviewed_and_cleared_without_removing_files() {
    let root = tempfile::tempdir().unwrap();
    let service = Service::new(root.path()).unwrap();
    call(&service, Command::PauseQueue { paused: true }).unwrap();
    let Reply::JobStarted(id) = call(
        &service,
        Command::Operate(Operation::NewFile {
            path: "/history.txt".into(),
        }),
    )
    .unwrap() else {
        panic!("job")
    };
    assert!(call(&service, Command::ClearJobs).is_err());
    call(&service, Command::PauseQueue { paused: false }).unwrap();
    let job = wait_job(&service, id);
    assert_eq!(job.state, JobState::Done);
    assert_eq!(job.label, "New file /history.txt");
    assert!(job.can_undo);
    call(&service, Command::ClearJobs).unwrap();
    assert!(matches!(call(&service, Command::Jobs).unwrap(), Reply::Jobs(jobs) if jobs.is_empty()));
    assert!(root.path().join("history.txt").is_file());
}

#[test]
fn native_history_ranking_persists_can_be_disabled_and_can_be_forgotten() {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    for folder in ["a", "b"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
        std::fs::write(root.path().join(folder).join("report.txt"), "report").unwrap();
    }
    let service = Service::with_state(root.path(), Some(state.path())).unwrap();
    wait(
        || matches!(call(&service, Command::IndexStatus).unwrap(), Reply::IndexStatus(s) if s.count.is_some() && !s.building),
    );
    let results = |service: &Service| {
        let Reply::Listing(listing) = call(
            service,
            Command::IndexedSearch {
                query: "report.txt".into(),
                hidden: false,
            },
        )
        .unwrap() else {
            panic!("search")
        };
        listing
            .entries
            .into_iter()
            .map(|e| e.path)
            .collect::<Vec<_>>()
    };
    let original = results(&service);
    assert_eq!(original.len(), 2);
    let chosen = original[1].clone();
    call(
        &service,
        Command::Visit {
            path: chosen.clone(),
        },
    )
    .unwrap();
    assert_eq!(results(&service)[0], chosen);
    assert!(
        call(
            &service,
            Command::Visit {
                path: "../outside".into()
            }
        )
        .is_err()
    );
    drop(service);
    let service = Service::with_state(root.path(), Some(state.path())).unwrap();
    wait(
        || matches!(call(&service, Command::IndexStatus).unwrap(), Reply::IndexStatus(s) if s.count.is_some() && !s.building),
    );
    assert_eq!(results(&service)[0], chosen);
    std::fs::create_dir(root.path().join("c")).unwrap();
    call(&service, Command::Visit { path: "/c".into() }).unwrap();
    let recent = |service: &Service| {
        let Reply::Visits(visits) = call(service, Command::RecentVisits { limit: 10 }).unwrap()
        else {
            panic!("visits")
        };
        visits
            .into_iter()
            .map(|v| (v.path, v.is_dir))
            .collect::<Vec<_>>()
    };
    let visits = recent(&service);
    assert!(visits.contains(&("/c".to_owned(), true)));
    assert!(visits.contains(&(chosen.clone(), false)));
    std::fs::remove_dir(root.path().join("c")).unwrap();
    assert!(!recent(&service).iter().any(|(p, _)| p == "/c"));
    let Reply::Preferences(mut preferences) = call(&service, Command::Preferences(None)).unwrap()
    else {
        panic!("preferences")
    };
    preferences.visit_history = arke_protocol::HistoryMode::Disabled;
    call(&service, Command::Preferences(Some(preferences.clone()))).unwrap();
    assert_eq!(results(&service), original);
    call(
        &service,
        Command::Visit {
            path: original[0].clone(),
        },
    )
    .unwrap();
    preferences.visit_history = arke_protocol::HistoryMode::Remember;
    call(&service, Command::Preferences(Some(preferences))).unwrap();
    assert_eq!(results(&service)[0], chosen);
    call(&service, Command::ForgetVisits).unwrap();
    assert_eq!(results(&service), original);
    assert_eq!(
        std::fs::read_to_string(state.path().join("visits.json")).unwrap(),
        "[]"
    );
}
