//! End-to-end tests use disposable exports, not the user's files or recycle bin.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test fixtures fail immediately"
)]
use arke_protocol::{Command, JobState, Operation, Reply, Request, VERSION};
use arke_server::Service;
use http_body_util::BodyExt as _;
use std::path::Path;
use std::sync::Arc;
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

fn service(path: &Path) -> Service {
    Service::new(path).unwrap()
}

fn finish(service: &Service, operation: Operation) -> arke_protocol::Job {
    let Reply::JobStarted(id) = call(service, Command::Operate(operation)).unwrap() else {
        panic!("expected job")
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let Reply::Jobs(jobs) = call(service, Command::Jobs).unwrap() else {
            panic!("expected jobs")
        };
        let job = jobs.into_iter().find(|job| job.id == id).unwrap();
        if !matches!(job.state, JobState::Queued | JobState::Running) {
            return job;
        }
        assert!(Instant::now() < deadline, "job timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn native_filter_and_text_decoder_are_used() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("報告10.txt"),
        [0xff, 0xfe, b'H', 0, b'i', 0],
    )
    .unwrap();
    std::fs::write(temp.path().join("report2.rs"), "fn main() {}\n").unwrap();
    let service = service(temp.path());
    let Reply::Listing(listing) = call(
        &service,
        Command::List {
            path: "/".into(),
            query: "ext:txt".into(),
            hidden: false,
        },
    )
    .unwrap() else {
        panic!("expected listing")
    };
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, "/報告10.txt");
    let Reply::Preview(preview) = call(
        &service,
        Command::Preview {
            path: "/報告10.txt".into(),
        },
    )
    .unwrap() else {
        panic!("expected text")
    };
    assert_eq!(preview.text, "Hi");
}

#[test]
fn version_and_export_boundary_are_enforced() {
    let temp = tempfile::tempdir().unwrap();
    assert!(Service::with_state(temp.path(), Some(&temp.path().join("private-state"))).is_err());
    let service = service(temp.path());
    assert!(
        service
            .dispatch(Request {
                version: VERSION + 1,
                id: 12,
                command: Command::Capabilities
            })
            .result
            .is_err()
    );
    for path in [
        "/../escape",
        "C:\\Windows",
        "/folder/../../escape",
        "/C:stream",
    ] {
        assert!(
            call(&service, Command::Stat { path: path.into() }).is_err(),
            "accepted {path}"
        );
    }
    let job = finish(
        &service,
        Operation::Recycle {
            paths: vec!["/".into()],
        },
    );
    assert_eq!(job.state, JobState::Failed);
}

/// Linux names may hold `:` and `\\`, which only Windows reserves.
#[cfg(target_os = "linux")]
#[test]
fn linux_names_may_hold_colons_and_backslashes() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("plain.txt"), "x").unwrap();
    std::fs::create_dir(temp.path().join("a:b")).unwrap();
    let service = service(temp.path());
    let rename = finish(
        &service,
        Operation::Rename {
            path: "/plain.txt".into(),
            name: r"12:30 \ notes.txt".into(),
        },
    );
    assert_eq!(rename.state, JobState::Done, "{:?}", rename.error);
    let copy = finish(
        &service,
        Operation::Copy {
            paths: vec![r"/12:30 \ notes.txt".into()],
            destination: "/a:b".into(),
        },
    );
    assert_eq!(copy.state, JobState::Done, "{:?}", copy.error);
    assert!(temp.path().join(r"a:b/12:30 \ notes.txt").is_file());
    let Reply::Listing(listing) = call(
        &service,
        Command::Browse {
            path: "/a:b".into(),
            query: String::new(),
            options: arke_protocol::ViewOptions::default(),
        },
    )
    .unwrap() else {
        panic!("listing")
    };
    assert_eq!(listing.entries[0].path, r"/a:b/12:30 \ notes.txt");
    assert!(
        call(
            &service,
            Command::Stat {
                path: "/a\0b".into()
            }
        )
        .is_err()
    );
}

/// An extraction that needs the archive's password says so, and leaves no folder behind, so
/// it can be repeated with the password into the same folder.
#[test]
fn extraction_asks_for_a_password() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("a.txt"), "hello").unwrap();
    let service = service(temp.path());
    let zip = finish(
        &service,
        Operation::Compress {
            paths: vec!["/a.txt".into()],
            destination: "/secret.zip".into(),
        },
    );
    assert_eq!(zip.state, JobState::Done, "{:?}", zip.error);
    // Mark the entry encrypted, as an encrypting zip tool does.
    let path = temp.path().join("secret.zip");
    let mut bytes = std::fs::read(&path).unwrap();
    for (signature, flags_at) in [(0x0403_4b50_u32, 6), (0x0201_4b50, 8)] {
        let at = bytes
            .windows(4)
            .position(|w| w == signature.to_le_bytes())
            .unwrap();
        bytes[at + flags_at] |= 1;
    }
    std::fs::write(&path, bytes).unwrap();
    let extract = finish(
        &service,
        Operation::Extract {
            path: "/secret.zip".into(),
            destination: "/out".into(),
            password: None,
        },
    );
    assert_eq!(extract.state, JobState::Failed);
    assert!(extract.needs_password);
    assert!(!temp.path().join("out").exists());
    assert!(!zip.needs_password);
}

#[test]
fn native_copy_move_rename_and_undo_do_not_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("source.txt"), "original").unwrap();
    std::fs::create_dir(temp.path().join("dest")).unwrap();
    let service = service(temp.path());
    let first_copy = finish(
        &service,
        Operation::Copy {
            paths: vec!["/source.txt".into()],
            destination: "/dest".into(),
        },
    );
    assert_eq!(first_copy.state, JobState::Done, "{:?}", first_copy.error);
    assert_eq!(
        finish(
            &service,
            Operation::Copy {
                paths: vec!["/source.txt".into()],
                destination: "/dest".into()
            }
        )
        .state,
        JobState::Failed
    );
    let rename = finish(
        &service,
        Operation::Rename {
            path: "/dest/source.txt".into(),
            name: "renamed.txt".into(),
        },
    );
    assert_eq!(rename.state, JobState::Done);
    assert!(rename.can_undo);
    assert_eq!(
        finish(&service, Operation::Undo { job: rename.id }).state,
        JobState::Done
    );
    assert!(temp.path().join("dest/source.txt").is_file());
    assert_eq!(
        finish(
            &service,
            Operation::Rename {
                path: "/source.txt".into(),
                name: "move.txt".into()
            }
        )
        .state,
        JobState::Done
    );
    assert_eq!(
        finish(
            &service,
            Operation::Move {
                paths: vec!["/move.txt".into()],
                destination: "/dest".into()
            }
        )
        .state,
        JobState::Done
    );
    assert!(!temp.path().join("move.txt").exists());
    assert_eq!(
        std::fs::read_to_string(temp.path().join("dest/move.txt")).unwrap(),
        "original"
    );
}

#[test]
fn native_search_includes_content_search() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(temp.path().join("nested")).unwrap();
    std::fs::write(
        temp.path().join("nested/report.txt"),
        "a unique needle in this file",
    )
    .unwrap();
    std::fs::write(temp.path().join("other.txt"), "unrelated").unwrap();
    let service = service(temp.path());
    let Reply::SearchStarted(id) = call(
        &service,
        Command::Search {
            path: "/".into(),
            query: "content:needle".into(),
            hidden: true,
        },
    )
    .unwrap() else {
        panic!("expected search")
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let Reply::Search(snapshot) = call(&service, Command::SearchStatus { search: id }).unwrap()
        else {
            panic!("expected snapshot")
        };
        if !snapshot.searching {
            assert_eq!(snapshot.entries.len(), 1);
            assert_eq!(snapshot.entries[0].path, "/nested/report.txt");
            break;
        }
        assert!(Instant::now() < deadline, "search timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    call(&service, Command::CancelSearch { search: id }).unwrap();
}

#[cfg(unix)]
#[test]
fn export_does_not_follow_links() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "outside").unwrap();
    std::os::unix::fs::symlink(outside.path(), temp.path().join("link")).unwrap();
    let service = service(temp.path());
    assert!(
        call(
            &service,
            Command::Preview {
                path: "/link/secret".into()
            }
        )
        .is_err()
    );
    let Reply::Listing(listing) = call(
        &service,
        Command::List {
            path: "/".into(),
            query: String::new(),
            hidden: true,
        },
    )
    .unwrap() else {
        panic!("expected listing")
    };
    assert!(listing.entries.is_empty());
}

#[tokio::test]
async fn http_requires_custom_header_and_checks_version() {
    use axum::{body::Body, http::Request as HttpRequest};
    use tower::ServiceExt as _;
    let temp = tempfile::tempdir().unwrap();
    let router = arke_server::router(Arc::new(service(temp.path())), temp.path());
    let body = serde_json::to_vec(&Request {
        version: VERSION,
        id: 99,
        command: Command::Capabilities,
    })
    .unwrap();
    let response = router
        .clone()
        .oneshot(
            HttpRequest::post("/api/rpc")
                .header("content-type", "application/json")
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    let response = router
        .oneshot(
            HttpRequest::post("/api/rpc")
                .header("content-type", "application/json")
                .header("x-arke-request", "1")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let response: arke_protocol::Response =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(response.id, 99);
    assert!(matches!(response.result, Ok(Reply::Capabilities(_))));
}

#[tokio::test]
async fn transfers_stream_and_never_replace_existing_files() {
    use axum::{body::Body, http::Request as HttpRequest};
    use tower::ServiceExt as _;
    let temp = tempfile::tempdir().unwrap();
    let router = arke_server::router(Arc::new(service(temp.path())), temp.path());
    let upload = || {
        HttpRequest::post("/api/upload?path=/upload.txt")
            .header("x-arke-request", "1")
            .body(Body::from("abcdef"))
            .unwrap()
    };
    assert_eq!(
        router.clone().oneshot(upload()).await.unwrap().status(),
        201
    );
    assert_eq!(
        router.clone().oneshot(upload()).await.unwrap().status(),
        409
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("upload.txt")).unwrap(),
        "abcdef"
    );
    let response = router
        .clone()
        .oneshot(
            HttpRequest::get("/api/file?path=/upload.txt")
                .header("range", "bytes=1-3")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 206);
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        b"bcd"
    );
    let response = router
        .clone()
        .oneshot(
            HttpRequest::post("/api/upload?path=/../outside")
                .header("x-arke-request", "1")
                .body(Body::from("outside"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    let response = router
        .oneshot(
            HttpRequest::post("/api/upload?path=/blocked.txt")
                .body(Body::from("outside"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
}
