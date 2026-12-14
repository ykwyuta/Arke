//! The recycle bin seen through the export: listing, restoring and deleting for good. Linux
//! only, with a disposable trash: the test points `XDG_DATA_HOME` at a temporary folder, so it is
//! the only test of this binary.
#![cfg(target_os = "linux")]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable integration fixtures"
)]
use arke_protocol::{Command, JobState, Operation, Reply, Request, VERSION};
use arke_server::Service;
use std::time::{Duration, Instant};

fn call(service: &Service, command: Command) -> Reply {
    service
        .dispatch(Request {
            version: VERSION,
            id: 1,
            command,
        })
        .result
        .unwrap()
}

fn finish(service: &Service, operation: Operation) -> arke_protocol::Job {
    let Reply::JobStarted(id) = call(service, Command::Operate(operation)) else {
        panic!("expected job")
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let Reply::Jobs(jobs) = call(service, Command::Jobs) else {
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

fn bin(service: &Service) -> Vec<arke_protocol::RecycledEntry> {
    let Reply::Recycled(items) = call(service, Command::RecycleBin) else {
        panic!("expected the recycle bin")
    };
    items
}

#[test]
fn recycled_items_list_restore_and_purge() {
    // One temporary folder holds the export and the trash, so both are on one file system.
    let temp = tempfile::tempdir().unwrap();
    let export = temp.path().join("export");
    let data = temp.path().join("data");
    std::fs::create_dir_all(export.join("docs")).unwrap();
    std::fs::create_dir_all(data.join("Trash")).unwrap();
    std::fs::write(export.join("docs/report.txt"), "report").unwrap();
    std::fs::write(export.join("notes.md"), "notes").unwrap();
    // SAFETY: the only test of this binary sets it before any thread of its own reads it.
    unsafe { std::env::set_var("XDG_DATA_HOME", &data) };
    let service = Service::new(&export).unwrap();
    for path in ["/docs/report.txt", "/notes.md"] {
        let job = finish(
            &service,
            Operation::Recycle {
                paths: vec![path.into()],
            },
        );
        assert_eq!(job.state, JobState::Done, "{:?}", job.error);
    }
    // Something deleted from outside the export is not the browser's to see.
    std::fs::write(temp.path().join("private.txt"), "private").unwrap();
    arke_platform::linux::trash::trash(&temp.path().join("private.txt")).unwrap();
    let items = bin(&service);
    let mut originals: Vec<_> = items.iter().map(|item| item.original.as_str()).collect();
    originals.sort_unstable();
    assert_eq!(originals, ["/docs/report.txt", "/notes.md"]);
    let report = items.iter().find(|i| i.name == "report.txt").unwrap();
    assert_eq!(report.size, 6);
    assert!(!report.directory);

    let restore = finish(
        &service,
        Operation::Restore {
            items: vec![report.id.clone()],
        },
    );
    assert_eq!(restore.state, JobState::Done, "{:?}", restore.error);
    assert_eq!(
        std::fs::read_to_string(export.join("docs/report.txt")).unwrap(),
        "report"
    );
    let items = bin(&service);
    assert_eq!(items.len(), 1);

    // A stale handle (the item left the bin) is refused, and nothing is deleted.
    let stale = finish(
        &service,
        Operation::Purge {
            items: vec![report.id.clone(), items[0].id.clone()],
        },
    );
    assert_eq!(stale.state, JobState::Failed);
    assert_eq!(bin(&service).len(), 1);

    let purge = finish(
        &service,
        Operation::Purge {
            items: vec![items[0].id.clone()],
        },
    );
    assert_eq!(purge.state, JobState::Done, "{:?}", purge.error);
    assert!(bin(&service).is_empty());
    assert!(!export.join("notes.md").exists());
    // Only the private file is left in the trash.
    assert_eq!(
        std::fs::read_dir(data.join("Trash/files")).unwrap().count(),
        1
    );
}
