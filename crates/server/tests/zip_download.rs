//! Folders and several items download as one zip.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use arke_protocol::{Command, Connect, RemoteCommand, Reply, Request, VERSION};
use arke_server::Service;
use axum::{Router, body::Body, http::Request as HttpRequest};
use http_body_util::BodyExt as _;
use std::io::Read as _;
use std::sync::Arc;
use tower::ServiceExt as _;

async fn get(router: &Router, uri: &str) -> (u16, Vec<u8>, String) {
    let response = router
        .clone()
        .oneshot(HttpRequest::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let disposition = response
        .headers()
        .get("content-disposition")
        .map_or_else(String::new, |value| value.to_str().unwrap().to_owned());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, body.to_vec(), disposition)
}

/// Each file in the zip with its contents; folders end in `/` and have none.
fn contents(bytes: Vec<u8>) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|index| {
            let mut file = zip.by_index(index).unwrap();
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            (file.name().unwrap().into_owned(), text)
        })
        .collect()
}

#[tokio::test]
async fn folders_and_selections_download_as_one_zip() {
    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("album/inner")).unwrap();
    std::fs::create_dir(temp.path().join("album/empty")).unwrap();
    std::fs::write(temp.path().join("album/a.txt"), "first").unwrap();
    std::fs::write(temp.path().join("album/inner/b.jpg"), "second").unwrap();
    std::fs::write(temp.path().join("top.txt"), "top").unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), temp.path().join("album/link")).unwrap();
    let router = arke_server::router(Arc::new(Service::new(temp.path()).unwrap()), temp.path());

    let (status, bytes, disposition) = get(&router, "/api/zip?folder=/&name=album").await;
    assert_eq!(status, 200);
    assert!(disposition.ends_with("album.zip"), "{disposition}");
    assert_eq!(
        contents(bytes),
        [
            ("album/".into(), String::new()),
            ("album/a.txt".into(), "first".into()),
            ("album/empty/".into(), String::new()),
            ("album/inner/".into(), String::new()),
            ("album/inner/b.jpg".into(), "second".into()),
        ]
    );
    let (status, bytes, disposition) =
        get(&router, "/api/zip?folder=/&name=top.txt&name=album").await;
    assert_eq!(status, 200);
    assert!(disposition.ends_with("Files.zip"), "{disposition}");
    let names: Vec<_> = contents(bytes).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names[0], "top.txt");
    assert!(names.contains(&"album/inner/b.jpg".to_owned()));

    for uri in [
        "/api/zip?folder=/&name=missing",
        "/api/zip?folder=/album&name=link",
    ] {
        assert_eq!(get(&router, uri).await.0, 404, "{uri}");
    }
    for uri in [
        "/api/zip?folder=/&name=..",
        "/api/zip?folder=/&name=album%2Finner",
        "/api/zip?folder=/",
    ] {
        assert_eq!(get(&router, uri).await.0, 400, "{uri}");
    }
}

#[tokio::test]
async fn remote_folders_download_as_one_zip() {
    let local = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    std::fs::create_dir(files.path().join("docs")).unwrap();
    std::fs::write(files.path().join("docs/note.txt"), "remote note").unwrap();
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
    let (status, bytes, _) = get(
        &router,
        &format!("/api/zip?folder={}&name=docs", path.trim_end_matches('/')),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        contents(bytes),
        [
            ("docs/".into(), String::new()),
            ("docs/note.txt".into(), "remote note".into()),
        ]
    );
}
