//! Real loopback SSH and WebDAV connections, using only disposable files and credentials.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use arke_protocol::{Command, Connect, Connection, RemoteCommand, Reply, Request, VERSION};
use arke_remote::testing::{PASSWORD, USER};
use arke_server::Service;
use http_body_util::BodyExt as _;
use std::sync::Arc;

fn call(service: &Service, command: Command) -> Result<Reply, arke_protocol::Failure> {
    service
        .dispatch(Request {
            version: VERSION,
            id: 1,
            command,
        })
        .result
}
fn remote(service: &Service, command: RemoteCommand) -> Result<Reply, arke_protocol::Failure> {
    call(service, Command::Remote(command))
}
fn form(url: String) -> Connect {
    Connect {
        label: "Test location".into(),
        url,
        username: Some(USER.into()),
        password: Some(PASSWORD.into()),
        remember: false,
        allow_http: false,
        key: None,
    }
}
fn connected(reply: Reply) -> Connection {
    let Reply::Connected(connection) = reply else {
        panic!("expected connection: {reply:?}")
    };
    connection
}
fn listing(service: &Service, path: &str) -> arke_protocol::Listing {
    let Reply::Listing(listing) = call(
        service,
        Command::List {
            path: path.into(),
            query: String::new(),
            hidden: true,
        },
    )
    .unwrap() else {
        panic!("listing")
    };
    listing
}

#[test]
fn sftp_requires_observed_key_trust_and_reconnects_without_exposing_passwords() {
    let local = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("remote.txt"), "needle from SFTP").unwrap();
    let port = arke_remote::testing::serve_sftp(files.path().into(), 71);
    let service = Service::with_state(local.path(), Some(state.path())).unwrap();
    let form = form(format!("sftp://127.0.0.1:{port}/"));
    assert!(!format!("{form:?}").contains(PASSWORD));
    let Reply::HostKey(key) = remote(&service, RemoteCommand::Connect(form.clone())).unwrap()
    else {
        panic!("untrusted key")
    };
    assert!(!key.changed);
    assert!(key.fingerprint.starts_with("SHA256:"));
    assert!(listing(&service, "/").entries.is_empty());
    remote(
        &service,
        RemoteCommand::ConfirmKey {
            challenge: key.id,
            accept: true,
        },
    )
    .unwrap();
    assert!(
        remote(
            &service,
            RemoteCommand::ConfirmKey {
                challenge: key.id,
                accept: true
            }
        )
        .is_err()
    );
    let connection = connected(remote(&service, RemoteCommand::Connect(form.clone())).unwrap());
    assert_eq!(
        listing(&service, &connection.path).entries[0].name.as_ref(),
        "remote.txt"
    );
    let path = format!("{}remote.txt", connection.path);
    let Reply::Preview(text) = call(&service, Command::Preview { path }).unwrap() else {
        panic!("remote text")
    };
    assert!(text.text.contains("SFTP"));
    for suffix in [
        "../secret",
        "./secret",
        "folder/../../secret",
        "folder\\secret",
    ] {
        assert!(
            call(
                &service,
                Command::Stat {
                    path: format!("{}{suffix}", connection.path)
                }
            )
            .is_err()
        );
    }
    let saved = std::fs::read_to_string(state.path().join("connections.json")).unwrap();
    assert!(!saved.contains(PASSWORD));
    assert!(!saved.contains("password"));
    remote(&service, RemoteCommand::Disconnect { id: connection.id }).unwrap();
    assert!(
        call(
            &service,
            Command::Stat {
                path: connection.path
            }
        )
        .is_err()
    );
    let mut bad = form.clone();
    bad.password = Some("wrong".into());
    assert!(remote(&service, RemoteCommand::Connect(bad)).is_err());
    connected(remote(&service, RemoteCommand::Connect(form)).unwrap());
    drop(service);
    let service = Service::with_state(local.path(), Some(state.path())).unwrap();
    let Reply::Connections(saved) = remote(&service, RemoteCommand::List).unwrap() else {
        panic!("saved")
    };
    assert_eq!(saved.len(), 1);
    assert!(!saved[0].connected);
    remote(&service, RemoteCommand::Remove { id: saved[0].id }).unwrap();
    let Reply::Connections(saved) = remote(&service, RemoteCommand::List).unwrap() else {
        panic!("saved")
    };
    assert!(saved.is_empty());
}

#[tokio::test]
async fn webdav_connection_and_http_transfers_use_native_transport_without_clobbering() {
    use axum::{body::Body, http::Request as HttpRequest};
    use tower::ServiceExt as _;
    let local = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("remote.txt"), "remote contents").unwrap();
    let port = arke_remote::testing_dav::serve_dav(files.path().into());
    let local_path = local.path().to_owned();
    let service = tokio::task::spawn_blocking(move || {
        let service = Arc::new(Service::new(&local_path).unwrap());
        let mut form = form(format!("http://127.0.0.1:{port}/"));
        let mut insecure = form.clone();
        insecure.url = "http://example.invalid/".into();
        assert!(remote(&service, RemoteCommand::Connect(insecure)).is_err());
        form.allow_http = true;
        let connection = connected(remote(&service, RemoteCommand::Connect(form)).unwrap());
        assert_eq!(listing(&service, &connection.path).entries.len(), 1);
        (service, connection)
    })
    .await
    .unwrap();
    let (service, connection) = service;
    let router = arke_server::router(service, local.path());
    let path = format!("{}upload.txt", connection.path);
    let upload = || {
        HttpRequest::post(format!("/api/upload?path={path}"))
            .header("x-arke-request", "1")
            .body(Body::from("new remote bytes"))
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
        std::fs::read_to_string(files.path().join("upload.txt")).unwrap(),
        "new remote bytes"
    );
    let response = router
        .oneshot(
            HttpRequest::get(format!("/api/file?path={path}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        b"new remote bytes"
    );
}

fn finish(service: &Service, operation: arke_protocol::Operation) -> arke_protocol::Job {
    use arke_protocol::JobState;
    let Reply::JobStarted(id) = call(service, Command::Operate(operation)).unwrap() else {
        panic!("job")
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Reply::Jobs(jobs) = call(service, Command::Jobs).unwrap() else {
            panic!("jobs")
        };
        let job = jobs.into_iter().find(|job| job.id == id).unwrap();
        if !matches!(job.state, JobState::Queued | JobState::Running) {
            return job;
        }
        assert!(std::time::Instant::now() < deadline, "job timed out");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
fn done(service: &Service, operation: arke_protocol::Operation) {
    let job = finish(service, operation);
    assert_eq!(job.state, arke_protocol::JobState::Done, "{:?}", job.error);
    assert!(!job.can_undo, "remote jobs must not advertise local undo");
}

fn exercise_files(
    service: &Service,
    connection: &Connection,
    local: &std::path::Path,
    files: &std::path::Path,
) {
    use arke_protocol::{JobState, Operation};
    let root = &connection.path;
    std::fs::create_dir(local.join("out")).unwrap();
    std::fs::create_dir_all(local.join("source/nested")).unwrap();
    std::fs::write(local.join("source/nested/note.txt"), "remote search needle").unwrap();
    done(
        service,
        Operation::Mkdir {
            path: format!("{root}new-folder"),
        },
    );
    done(
        service,
        Operation::Copy {
            paths: vec!["/source".into()],
            destination: root.clone(),
        },
    );
    assert_eq!(
        std::fs::read_to_string(files.join("source/nested/note.txt")).unwrap(),
        "remote search needle"
    );
    assert_eq!(
        finish(
            service,
            Operation::Copy {
                paths: vec!["/source".into()],
                destination: root.clone()
            }
        )
        .state,
        JobState::Failed
    );
    done(
        service,
        Operation::Rename {
            path: format!("{root}source"),
            name: "renamed".into(),
        },
    );
    done(
        service,
        Operation::Copy {
            paths: vec![format!("{root}renamed")],
            destination: "/out".into(),
        },
    );
    assert!(local.join("out/renamed/nested/note.txt").is_file());
    done(
        service,
        Operation::Move {
            paths: vec![format!("{root}renamed")],
            destination: format!("{root}new-folder"),
        },
    );
    assert!(!files.join("renamed").exists());
    done(
        service,
        Operation::Move {
            paths: vec![format!("{root}new-folder/renamed/nested/note.txt")],
            destination: "/".into(),
        },
    );
    assert_eq!(
        std::fs::read_to_string(local.join("note.txt")).unwrap(),
        "remote search needle"
    );
    assert!(!files.join("new-folder/renamed/nested/note.txt").exists());
    assert_eq!(
        finish(
            service,
            Operation::Recycle {
                paths: vec![root.clone()]
            }
        )
        .state,
        JobState::Failed
    );
    done(
        service,
        Operation::Recycle {
            paths: vec![format!("{root}new-folder")],
        },
    );
    assert!(!files.join("new-folder").exists());
    exercise_preview_search(service, root, files);
}

fn exercise_preview_search(service: &Service, root: &String, files: &std::path::Path) {
    use arke_protocol::OfficePreview;
    std::fs::write(
        files.join("remote.docx"),
        arke_formats::office::fixtures::docx(
            "<w:p><w:r><w:t>Remote Office preview</w:t></w:r></w:p>",
        ),
    )
    .unwrap();
    assert!(matches!(
        call(
            service,
            Command::Preview {
                path: format!("{root}remote.docx")
            }
        )
        .unwrap(),
        Reply::Office(OfficePreview::Document(_))
    ));
    // The original RoutingFs feeds native recursive name search.
    assert!(
        call(
            service,
            Command::Search {
                path: root.clone(),
                query: "content:SFTP".into(),
                hidden: true
            }
        )
        .is_err()
    );
    let Reply::SearchStarted(id) = call(
        service,
        Command::Search {
            path: root.clone(),
            query: "remote.txt".into(),
            hidden: true,
        },
    )
    .unwrap() else {
        panic!("search")
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let Reply::Search(search) = call(service, Command::SearchStatus { search: id }).unwrap()
        else {
            panic!("search")
        };
        if !search.searching {
            assert_eq!(search.entries.len(), 1);
            assert!(search.entries[0].path.starts_with(root));
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    call(service, Command::CancelSearch { search: id }).unwrap();
}

#[test]
fn both_protocols_support_preview_search_and_cross_boundary_file_jobs() {
    for ssh in [false, true] {
        let local = tempfile::tempdir().unwrap();
        let files = tempfile::tempdir().unwrap();
        std::fs::write(files.path().join("remote.txt"), "SFTP needle").unwrap();
        let (scheme, port) = if ssh {
            (
                "sftp",
                arke_remote::testing::serve_sftp(files.path().into(), 83),
            )
        } else {
            (
                "http",
                arke_remote::testing_dav::serve_dav(files.path().into()),
            )
        };
        let service = Service::new(local.path()).unwrap();
        let mut form = form(format!("{scheme}://127.0.0.1:{port}/"));
        form.allow_http = true;
        let reply = remote(&service, RemoteCommand::Connect(form.clone())).unwrap();
        let connection = if let Reply::HostKey(key) = reply {
            remote(
                &service,
                RemoteCommand::ConfirmKey {
                    challenge: key.id,
                    accept: true,
                },
            )
            .unwrap();
            connected(remote(&service, RemoteCommand::Connect(form)).unwrap())
        } else {
            connected(reply)
        };
        exercise_files(&service, &connection, local.path(), files.path());
    }
}

#[tokio::test]
async fn both_remote_media_transports_seek_and_validate_http_ranges() {
    use axum::{body::Body, http::Request as HttpRequest};
    use tower::ServiceExt as _;
    for ssh in [false, true] {
        let local = tempfile::tempdir().unwrap();
        let files = tempfile::tempdir().unwrap();
        std::fs::write(files.path().join("audio.wav"), b"0123456789abcdef").unwrap();
        let port = if ssh {
            arke_remote::testing::serve_sftp(files.path().into(), 93)
        } else {
            arke_remote::testing_dav::serve_dav(files.path().into())
        };
        let local_path = local.path().to_owned();
        let (service, connection) = tokio::task::spawn_blocking(move || {
            let service = Arc::new(Service::new(&local_path).unwrap());
            let mut form = form(format!(
                "{}://127.0.0.1:{port}/",
                if ssh { "sftp" } else { "http" }
            ));
            form.allow_http = true;
            let reply = remote(&service, RemoteCommand::Connect(form.clone())).unwrap();
            let connection = if let Reply::HostKey(key) = reply {
                remote(
                    &service,
                    RemoteCommand::ConfirmKey {
                        challenge: key.id,
                        accept: true,
                    },
                )
                .unwrap();
                connected(remote(&service, RemoteCommand::Connect(form)).unwrap())
            } else {
                connected(reply)
            };
            (service, connection)
        })
        .await
        .unwrap();
        let router = arke_server::router(service, local.path());
        let path = format!("{}audio.wav", connection.path);
        for endpoint in ["file", "media"] {
            for (range, expected, content_range) in [
                ("bytes=5-8", &b"5678"[..], "bytes 5-8/16"),
                ("bytes=-3", &b"def"[..], "bytes 13-15/16"),
                ("bytes=12-", &b"cdef"[..], "bytes 12-15/16"),
                ("bytes=14-999", &b"ef"[..], "bytes 14-15/16"),
            ] {
                let response = router
                    .clone()
                    .oneshot(
                        HttpRequest::get(format!("/api/{endpoint}?path={path}"))
                            .header("Range", range)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), 206, "{ssh} {endpoint} {range}");
                assert_eq!(response.headers()["content-range"], content_range);
                assert_eq!(
                    response.headers()["content-length"],
                    expected.len().to_string()
                );
                assert_eq!(
                    response
                        .into_body()
                        .collect()
                        .await
                        .unwrap()
                        .to_bytes()
                        .as_ref(),
                    expected
                );
            }
            for range in [
                "bytes=16-",
                "bytes=-0",
                "bytes=8-2",
                "bytes=0-2,8-9",
                "items=0-1",
            ] {
                let response = router
                    .clone()
                    .oneshot(
                        HttpRequest::get(format!("/api/{endpoint}?path={path}"))
                            .header("Range", range)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), 416);
                assert_eq!(response.headers()["content-range"], "bytes */16");
            }
        }
    }
}

#[test]
fn webdav_partial_transport_rejects_ignored_range_before_forwarding_body() {
    use arke_remote::dav::{Body, Request, Transport as _};
    use std::io::{BufRead as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/ignored", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\noriginal")
            .unwrap();
    });
    #[cfg(target_os = "linux")]
    let transport = arke_platform::linux::dav::UreqTransport::new().unwrap();
    #[cfg(windows)]
    let transport = arke_remote::http::WinHttp::new().unwrap();
    let mut bytes = Vec::new();
    let status = transport
        .send_partial(
            Request {
                method: "GET",
                url,
                headers: vec![("Range", "bytes=4-7".into())],
                body: Body::Empty,
            },
            &mut bytes,
            &mut |_| true,
        )
        .unwrap();
    assert_eq!(status, 200);
    assert!(
        bytes.is_empty(),
        "unconfirmed partial bytes must never be forwarded"
    );
    server.join().unwrap();
}

#[test]
fn forgotten_host_keys_are_asked_for_again() {
    let local = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let port = arke_remote::testing::serve_sftp(files.path().into(), 72);
    let service = Service::with_state(local.path(), Some(state.path())).unwrap();
    let form = form(format!("sftp://127.0.0.1:{port}/"));
    let Reply::HostKey(key) = remote(&service, RemoteCommand::Connect(form.clone())).unwrap()
    else {
        panic!("untrusted key")
    };
    let Reply::KnownHosts(hosts) = remote(&service, RemoteCommand::KnownHosts).unwrap() else {
        panic!("known hosts")
    };
    assert!(hosts.is_empty());
    remote(
        &service,
        RemoteCommand::ConfirmKey {
            challenge: key.id,
            accept: true,
        },
    )
    .unwrap();
    let Reply::KnownHosts(hosts) = remote(&service, RemoteCommand::KnownHosts).unwrap() else {
        panic!("known hosts")
    };
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].fingerprint, key.fingerprint);
    assert!(hosts[0].host.contains(&port.to_string()));
    let connection = connected(remote(&service, RemoteCommand::Connect(form.clone())).unwrap());
    remote(&service, RemoteCommand::Disconnect { id: connection.id }).unwrap();
    remote(
        &service,
        RemoteCommand::ForgetHost {
            host: hosts[0].host.clone(),
            algorithm: hosts[0].algorithm.clone(),
        },
    )
    .unwrap();
    let Reply::KnownHosts(hosts) = remote(&service, RemoteCommand::KnownHosts).unwrap() else {
        panic!("known hosts")
    };
    assert!(hosts.is_empty());
    assert!(matches!(
        remote(&service, RemoteCommand::Connect(form)).unwrap(),
        Reply::HostKey(_)
    ));
}
