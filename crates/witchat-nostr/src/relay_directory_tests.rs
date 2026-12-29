//! Exact limits of the relay directory: size and row caps, coordinates,
//! host names, the refresh schedule, and the cache on disk.

use super::*;
use tokio::net::TcpListener;

fn csv(rows: &[&str]) -> String {
    std::iter::once("Relay URL,Latitude,Longitude").chain(rows.iter().copied()).collect::<Vec<_>>().join("\n")
}

/// An empty scratch folder per call (a run killed mid-test may leave one
/// behind under a reused process id); the caller removes it.
fn scratch(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("witchat-relay-dir-{name}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn the_schedule_matches_ios() {
    assert_eq!(FETCH_INTERVAL, Duration::from_secs(86_400));
    assert_eq!(CHECK_INTERVAL, Duration::from_secs(3_600));
    assert_eq!(RETRY_INITIAL, Duration::from_secs(60));
    assert_eq!(RETRY_MAX, Duration::from_secs(3_600));
}

#[test]
fn a_list_may_be_exactly_the_byte_limit() {
    let sized = |len: usize| {
        let mut text = csv(&["a.io,1,2"]);
        text.extend(std::iter::repeat_n(' ', len - text.len()));
        text
    };
    assert!(validated_entries(&sized(MAX_BYTES), 1, None).is_some());
    assert!(validated_entries(&sized(MAX_BYTES + 1), 1, None).is_none());
    assert!(validated_entries("", 0, None).is_none());
}

#[test]
fn a_list_may_have_exactly_the_row_limit() {
    let rows = |n: usize| csv(&vec!["a.io,1,2"; n]);
    assert_eq!(validated_entries(&rows(MAX_ROWS), 1, None).unwrap().len(), 1);
    assert!(validated_entries(&rows(MAX_ROWS + 1), 1, None).is_none());
}

#[test]
fn longitudes_must_be_finite_and_on_the_globe() {
    assert!(validated_entries(&csv(&["a.io,1,180", "b.io,1,-180"]), 1, None).is_some());
    for lon in ["181", "-180.5", "inf", "NaN"] {
        assert!(validated_entries(&csv(&[&format!("a.io,1,{lon}")]), 1, None).is_none(), "{lon}");
    }
}

#[test]
fn hosts_must_be_ascii_before_lowercasing() {
    // KELVIN SIGN lowercases to an ASCII `k`.
    assert_eq!(directory_host("\u{212A}.io"), None);
    assert_eq!(directory_host("k\u{7}.io"), None);
}

#[test]
fn a_host_may_be_exactly_253_characters() {
    let label = "a".repeat(63);
    let host = |last: usize| format!("{label}.{label}.{label}.{}", "b".repeat(last));
    assert_eq!(host(61).len(), 253);
    assert_eq!(directory_host(&host(61)), Some(host(61)));
    assert_eq!(directory_host(&host(62)), None);
}

#[test]
fn a_cache_that_validates_replaces_the_directory_in_use() {
    let dir = scratch("cache");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("relays.csv");
    assert!(!load_cache(&path), "no cache yet");
    std::fs::write(&path, "not,a,directory").unwrap();
    assert!(!load_cache(&path));
    std::fs::write(&path, BUNDLED).unwrap();
    let before = entries();
    assert!(load_cache(&path));
    let after = entries();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!Arc::ptr_eq(&before, &after), "installed anew");
    assert_eq!(*before, *after, "the same list, so other tests see no change");
}

#[test]
fn the_cache_is_written_whole_with_its_folders() {
    let dir = scratch("write");
    let path = dir.join("nested").join("relays.csv");
    write_atomic(&path, "Relay URL,lat,lon\n").unwrap();
    let written = std::fs::read_to_string(&path).unwrap();
    let leftover = path.with_extension("csv.tmp").exists();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(written, "Relay URL,lat,lon\n");
    assert!(!leftover);
}

#[tokio::test]
async fn a_refresh_through_a_proxy_that_hangs_up_fails() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    tokio::spawn(async move { while listener.accept().await.is_ok() {} });
    let err = refresh(Transport::Tor(proxy), None).await.unwrap_err();
    assert!(err.contains("via tor"), "{err}");
}
