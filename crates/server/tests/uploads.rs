//! Uploads in pieces, into the export and onto a remote location.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use arke_protocol::{Command, Connect, RemoteCommand, Reply, Request, VERSION};
use arke_server::Service;
use axum::{Router, body::Body, http::Request as HttpRequest};
use http_body_util::BodyExt as _;
use std::sync::Arc;
use tower::ServiceExt as _;

async fn send(router: &Router, method: &str, uri: &str, body: impl Into<Body>) -> (u16, String) {
    let response = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method(method)
                .uri(uri)
                .header("x-arke-request", "1")
                .body(body.into())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// Opens an upload and answers its id.
async fn open(router: &Router, folder: &str, name: &str, size: usize) -> String {
    let (status, body) = send(
        router,
        "POST",
        &format!("/api/uploads?folder={folder}&name={name}&size={size}"),
        Body::empty(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    value["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn pieces_build_files_and_folders_in_the_export() {
    let temp = tempfile::tempdir().unwrap();
    let router = arke_server::router(Arc::new(Service::new(temp.path()).unwrap()), temp.path());
    let id = open(&router, "/", "album/2024/a.txt", 6).await;
    assert!(temp.path().join("album/2024").is_dir());
    let piece = |offset: u64| format!("/api/uploads/{id}?offset={offset}");
    // Pieces come in order; one that would pass the end is refused and can be sent again.
    assert_eq!(send(&router, "PUT", &piece(3), "def").await.0, 409);
    assert_eq!(send(&router, "PUT", &piece(0), "abcdefgh").await.0, 413);
    assert_eq!(send(&router, "PUT", &piece(0), "abc").await.0, 204);
    let (_, status) = send(&router, "GET", &format!("/api/uploads/{id}"), Body::empty()).await;
    assert!(status.contains(r#""done":3"#), "{status}");
    // Not all of it yet.
    let finish = format!("/api/uploads/{id}");
    assert_eq!(send(&router, "POST", &finish, Body::empty()).await.0, 409);
    assert!(!temp.path().join("album/2024/a.txt").exists());
    assert_eq!(send(&router, "PUT", &piece(3), "def").await.0, 204);
    assert_eq!(send(&router, "POST", &finish, Body::empty()).await.0, 201);
    assert_eq!(
        std::fs::read_to_string(temp.path().join("album/2024/a.txt")).unwrap(),
        "abcdef"
    );
    assert_eq!(send(&router, "PUT", &piece(6), "x").await.0, 404);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(temp.path().join("album/2024/a.txt"))
            .unwrap()
            .permissions()
            .mode();
        // Readable by others under the usual umask, like any new file; not a temporary file's 0600.
        assert_ne!(mode & 0o777, 0o600, "{mode:o}");
    }

    // Existing files are never replaced, and nothing leaves the export.
    for name in [
        "album/2024/a.txt",
        "../outside.txt",
        "album//b.txt",
        "album/./b.txt",
    ] {
        let (status, _) = send(
            &router,
            "POST",
            &format!("/api/uploads?folder=/&name={name}&size=1"),
            Body::empty(),
        )
        .await;
        assert!(status == 409 || status == 400, "{name}: {status}");
    }
    // A cancelled upload leaves nothing behind.
    let id = open(&router, "/album", "c.txt", 4).await;
    assert_eq!(
        send(&router, "PUT", &format!("/api/uploads/{id}?offset=0"), "ab")
            .await
            .0,
        204
    );
    assert_eq!(
        send(
            &router,
            "DELETE",
            &format!("/api/uploads/{id}"),
            Body::empty()
        )
        .await
        .0,
        204
    );
    let names: Vec<_> = std::fs::read_dir(temp.path().join("album"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["2024"]);
    // Empty folders of an uploaded folder.
    assert_eq!(
        send(
            &router,
            "POST",
            "/api/uploads/folder?folder=/album&name=empty/inner",
            Body::empty()
        )
        .await
        .0,
        201
    );
    assert!(temp.path().join("album/empty/inner").is_dir());
    // Writes need the custom header.
    let response = router
        .clone()
        .oneshot(
            HttpRequest::post("/api/uploads?folder=/&name=x.txt&size=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn finished_pieces_are_sent_on_to_a_remote_location() {
    let local = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let port = arke_remote::testing_dav::serve_dav(files.path().into());
    let local_path = local.path().to_owned();
    let (service, path) = tokio::task::spawn_blocking(move || {
        let service = Arc::new(Service::new(&local_path).unwrap());
        let reply = service
            .dispatch(Request {
                version: VERSION,
                id: 1,
                command: Command::Remote(RemoteCommand::Connect(Connect {
                    label: "Test".into(),
                    url: format!("http://127.0.0.1:{port}/"),
                    username: Some(arke_remote::testing::USER.into()),
                    password: Some(arke_remote::testing::PASSWORD.into()),
                    remember: false,
                    allow_http: true,
                    key: None,
                })),
            })
            .result
            .unwrap();
        let Reply::Connected(connection) = reply else {
            panic!("connected: {reply:?}")
        };
        (service, connection.path)
    })
    .await
    .unwrap();
    let router = arke_server::router(service, local.path());
    let folder = path.trim_end_matches('/');
    let id = open(&router, folder, "docs/note.txt", 5).await;
    assert!(files.path().join("docs").is_dir());
    assert_eq!(
        send(
            &router,
            "PUT",
            &format!("/api/uploads/{id}?offset=0"),
            "hello"
        )
        .await
        .0,
        204
    );
    let status = format!("/api/uploads/{id}");
    assert_eq!(send(&router, "POST", &status, Body::empty()).await.0, 202);
    let mut state = String::new();
    for _ in 0..100 {
        state = send(&router, "GET", &status, Body::empty()).await.1;
        if !state.contains("sending") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(state.contains(r#""state":"done""#), "{state}");
    assert_eq!(
        std::fs::read_to_string(files.path().join("docs/note.txt")).unwrap(),
        "hello"
    );
    // The same name again is refused before any bytes are sent.
    let (code, _) = send(
        &router,
        "POST",
        &format!("/api/uploads?folder={folder}&name=docs/note.txt&size=5"),
        Body::empty(),
    )
    .await;
    assert_eq!(code, 409);
}
