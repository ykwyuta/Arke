//! The embedded terminal, end to end: a real shell in a pseudo-terminal, driven through the RPC
//! and the WebSocket as the browser drives them: `sh` in a PTY on Unix, PowerShell in ConPTY on
//! Windows.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use std::sync::Arc;
use std::time::Duration;

use arke_protocol::{Command, Reply, Request, TerminalEvent, TerminalInfo, TerminalInput, VERSION};
use arke_server::Service;
use futures_util::{SinkExt as _, StreamExt as _};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest as _};

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn call(service: &Service, command: Command) -> Result<Reply, arke_protocol::Failure> {
    service
        .dispatch(Request {
            version: VERSION,
            id: 1,
            command,
        })
        .result
}

fn open(service: &Service, path: &str) -> TerminalInfo {
    match call(
        service,
        Command::TerminalOpen {
            path: path.into(),
            cols: 80,
            rows: 24,
        },
    ) {
        Ok(Reply::Terminal(info)) => info,
        other => panic!("{other:?}"),
    }
}

/// Serves the service on a free local port; its address.
async fn serve(service: Arc<Service>) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let assets = tempfile::tempdir().unwrap().keep();
    tokio::spawn(async move {
        axum::serve(listener, arke_server::router(service, &assets))
            .await
            .unwrap();
    });
    address
}

async fn connect(
    address: std::net::SocketAddr,
    id: u64,
    since: u64,
    origin: &str,
) -> Result<Socket, tungstenite::Error> {
    let mut request = format!("ws://{address}/api/terminal/{id}?since={since}")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", origin.parse().unwrap());
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
}

/// What the terminal shows until `want` appears (or the time runs out): output bytes, events.
async fn read_until(
    socket: &mut Socket,
    output: &mut Vec<u8>,
    events: &mut Vec<TerminalEvent>,
    want: impl Fn(&[u8], &[TerminalEvent]) -> bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !want(output, events) {
        let message = tokio::time::timeout_at(deadline, socket.next())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "timed out; output so far: {:?}",
                    String::from_utf8_lossy(output)
                )
            });
        match message {
            Some(Ok(Message::Binary(bytes))) => output.extend_from_slice(&bytes),
            Some(Ok(Message::Text(text))) => events.push(serde_json::from_str(&text).unwrap()),
            Some(Ok(_)) => {}
            other => panic!("socket ended: {other:?}"),
        }
    }
}

/// Types `text` into the terminal, as the browser sends a keystroke or a paste.
async fn type_text(socket: &mut Socket, text: &[u8]) {
    socket
        .send(Message::Binary(text.to_vec().into()))
        .await
        .unwrap();
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_shell_runs_in_the_folder_and_survives_a_reconnect() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("work")).unwrap();
    // A predictable shell whatever the machine's own is.
    // SAFETY: set before any thread of this test reads the environment.
    unsafe { std::env::set_var("SHELL", "/bin/sh") };
    let service = Arc::new(Service::new(root.path()).unwrap());
    let Ok(Reply::Capabilities(capabilities)) = call(&service, Command::Capabilities) else {
        panic!("capabilities")
    };
    assert!(capabilities.features.iter().any(|f| f == "terminal"));
    let address = serve(Arc::clone(&service)).await;
    let origin = format!("http://{address}");
    let info = open(&service, "/work");
    assert_eq!(info.path, "/work");
    assert!(!info.exited);

    // Another site's page can't attach, nor can anyone to a session that doesn't exist.
    assert!(
        connect(address, info.id, 0, "https://evil.example")
            .await
            .is_err()
    );
    assert!(connect(address, 999, 0, &origin).await.is_err());

    let mut socket = connect(address, info.id, 0, &origin).await.unwrap();
    let (mut output, mut events) = (Vec::new(), Vec::new());
    read_until(&mut socket, &mut output, &mut events, |_, e| !e.is_empty()).await;
    assert!(matches!(
        events[0],
        TerminalEvent::Attached { start: 0, .. }
    ));

    // It started in the folder asked for, and takes typed input.
    socket
        .send(Message::Binary(
            b"pwd; echo marker-$((6*7))\n".to_vec().into(),
        ))
        .await
        .unwrap();
    read_until(&mut socket, &mut output, &mut events, |o, _| {
        contains(o, "marker-42")
    })
    .await;
    let shown = String::from_utf8_lossy(&output).into_owned();
    assert!(shown.contains("/work"), "{shown}");

    // Resizing reaches the terminal's size.
    let resize = serde_json::to_string(&TerminalInput::Resize {
        cols: 100,
        rows: 30,
    })
    .unwrap();
    socket.send(Message::Text(resize.into())).await.unwrap();
    type_text(&mut socket, b"stty size\n").await;
    read_until(&mut socket, &mut output, &mut events, |o, _| {
        contains(o, "30 100")
    })
    .await;

    // The shell has a UTF-8 locale, so line editing takes Japanese as text.
    type_text(
        &mut socket,
        b"case \"${LC_ALL:-${LC_CTYPE:-$LANG}}\" in *[Uu][Tt][Ff]*8*) echo utf-$((4*2));; esac\n",
    )
    .await;
    read_until(&mut socket, &mut output, &mut events, |o, _| {
        contains(o, "utf-8")
    })
    .await;

    // Ctrl+C stops what runs in the foreground, and the shell carries on.
    type_text(&mut socket, b"sleep 30; echo slept\n").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    type_text(&mut socket, &[0x03]).await;
    type_text(&mut socket, b"echo after-$((1+1))\n").await;
    read_until(&mut socket, &mut output, &mut events, |o, _| {
        contains(o, "after-2")
    })
    .await;
    // The typed line is echoed; the command's own output would start a line.
    assert!(!contains(&output, "\nslept"));

    // The browser goes away; the shell doesn't. Reattached, it replays from where it was asked.
    let seen = output.len() as u64;
    drop(socket);
    let mut socket = connect(address, info.id, 0, &origin).await.unwrap();
    let (mut replay, mut events) = (Vec::new(), Vec::new());
    read_until(&mut socket, &mut replay, &mut events, |o, _| {
        contains(o, "after-2")
    })
    .await;
    assert!(matches!(events[0], TerminalEvent::Attached { start: 0, end } if end >= seen));
    assert_eq!(&replay[..output.len()], &output[..]);
    drop(socket);
    let mut socket = connect(address, info.id, seen, &origin).await.unwrap();
    let (mut rest, mut events) = (Vec::new(), Vec::new());
    read_until(&mut socket, &mut rest, &mut events, |_, e| !e.is_empty()).await;
    assert!(matches!(events[0], TerminalEvent::Attached { start, .. } if start == seen));

    // The shell's exit is told, with its code, and the session stays listed until closed.
    type_text(&mut socket, b"exit 3\n").await;
    read_until(&mut socket, &mut rest, &mut events, |_, e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Exited { .. }))
    })
    .await;
    assert!(events.contains(&TerminalEvent::Exited { code: Some(3) }));
    let Ok(Reply::Terminals(list)) = call(&service, Command::TerminalList) else {
        panic!("list")
    };
    assert_eq!(list.len(), 1);
    assert!(list[0].exited);
    assert_eq!(list[0].exit_code, Some(3));
    call(&service, Command::TerminalClose { terminal: info.id }).unwrap();
    let Ok(Reply::Terminals(list)) = call(&service, Command::TerminalList) else {
        panic!("list")
    };
    assert!(list.is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn closing_a_terminal_ends_its_shell_and_what_it_started() {
    let root = tempfile::tempdir().unwrap();
    let service = Arc::new(Service::new(root.path()).unwrap());
    let address = serve(Arc::clone(&service)).await;
    let info = open(&service, "/");
    let mut socket = connect(address, info.id, 0, &format!("http://{address}"))
        .await
        .unwrap();
    let pid_file = root.path().join("pid");
    socket
        .send(Message::Binary(
            format!("sleep 300 & echo $! > '{}'\n", pid_file.display())
                .into_bytes()
                .into(),
        ))
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(&pid_file).map_or(true, |p| p.trim().is_empty()) {
        assert!(std::time::Instant::now() < deadline, "no background job");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let alive = || std::path::Path::new(&format!("/proc/{pid}")).exists();
    assert!(alive());
    call(&service, Command::TerminalClose { terminal: info.id }).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    // Gone, or a zombie nobody waits for (in a container without an init that reaps).
    while alive()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| stat.split(' ').nth(2) == Some("Z"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the job outlived its terminal"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// ConPTY: the shell starts without a browser answering its opening question, takes input, is
/// resized, and reports its exit code.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_shell_runs_in_conpty() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("work")).unwrap();
    let service = Arc::new(Service::new(root.path()).unwrap());
    let address = serve(Arc::clone(&service)).await;
    let info = open(&service, "/work");
    let powershell = info.shell.to_ascii_lowercase().contains("powershell")
        || info.shell.to_ascii_lowercase().contains("pwsh");
    // The shell gets going before anyone attaches.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut socket = connect(address, info.id, 0, &format!("http://{address}"))
        .await
        .unwrap();
    let (mut output, mut events) = (Vec::new(), Vec::new());
    read_until(&mut socket, &mut output, &mut events, |_, e| !e.is_empty()).await;
    // The server answered ConPTY's question itself; the browser never sees it.
    assert!(!contains(&output, "\x1b[6n"));
    let resize = serde_json::to_string(&TerminalInput::Resize {
        cols: 100,
        rows: 30,
    })
    .unwrap();
    socket.send(Message::Text(resize.into())).await.unwrap();
    if powershell {
        type_text(
            &mut socket,
            b"Write-Output (\"marker-\" + (6*7)); Write-Output (\"cols-\" + [Console]::WindowWidth)\r",
        )
        .await;
        read_until(&mut socket, &mut output, &mut events, |o, _| {
            contains(o, "marker-42") && contains(o, "cols-100")
        })
        .await;
    } else {
        type_text(&mut socket, b"echo m^arker-42\r").await;
        read_until(&mut socket, &mut output, &mut events, |o, _| {
            contains(o, "marker-42")
        })
        .await;
    }
    assert!(
        contains(&output, "\\work"),
        "{}",
        String::from_utf8_lossy(&output)
    );
    type_text(&mut socket, b"exit 3\r").await;
    read_until(&mut socket, &mut output, &mut events, |_, e| {
        e.iter().any(|e| matches!(e, TerminalEvent::Exited { .. }))
    })
    .await;
    assert!(
        events.contains(&TerminalEvent::Exited { code: Some(3) }),
        "{events:?}"
    );
    call(&service, Command::TerminalClose { terminal: info.id }).unwrap();
}

#[test]
fn terminals_open_only_in_folders_of_the_export_and_can_be_turned_off() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("file.txt"), "x").unwrap();
    let service = Service::new(root.path()).unwrap();
    for path in ["/../", "/file.txt", "/missing", "remote://1/"] {
        assert!(
            call(
                &service,
                Command::TerminalOpen {
                    path: path.into(),
                    cols: 80,
                    rows: 24,
                },
            )
            .is_err(),
            "{path}"
        );
    }
    let off = Service::new(root.path()).unwrap().without_terminals();
    let Ok(Reply::Capabilities(capabilities)) = call(&off, Command::Capabilities) else {
        panic!("capabilities")
    };
    assert!(!capabilities.features.iter().any(|f| f == "terminal"));
    assert!(
        call(
            &off,
            Command::TerminalOpen {
                path: "/".into(),
                cols: 80,
                rows: 24,
            },
        )
        .is_err()
    );
}
