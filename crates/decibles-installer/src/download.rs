//! Install-source fetching: local paths, `file://` URLs and `https://`.
//!
//! Downloads stream to disk (never buffered whole in memory), report
//! progress, and abort cooperatively through the [`CancelFlag`] — a
//! cancelled download deliberately leaves the partial file in place so the
//! next attempt can resume it. HTTP fetches retry transient failures
//! (`FetchOptions::retries`, exponential backoff) and resume a partial
//! destination with a `Range` request; servers that ignore `Range` are
//! handled by restarting from scratch. Final integrity is always the
//! caller's SHA-256 check, so a stale partial file can never pass.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use decibles_archive::CancelFlag;

use crate::{InstallError, InstallEvent};

/// Fetch with the default policy: 3 retries, no resume.
pub fn fetch(
    source: &str,
    dest: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: &CancelFlag,
) -> Result<u64, InstallError> {
    fetch_with(source, dest, progress, cancel, &FetchOptions::default())
}

/// Tunables for [`fetch_with`].
#[derive(Debug, Clone)]
pub struct FetchOptions {
    /// Extra attempts after the first one (default 3, i.e. up to 4 tries).
    pub retries: u32,
    /// When `dest` already exists, continue it with a `Range` request
    /// instead of downloading from scratch (HTTP only).
    pub resume: bool,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            retries: 3,
            resume: false,
        }
    }
}

/// Fetch `source` into `dest`, forwarding [`InstallEvent::Downloading`]
/// progress. Returns the number of bytes written. Local paths and
/// `file://` URLs are copied; `http(s)://` URLs are streamed with `ureq`.
pub fn fetch_with(
    source: &str,
    dest: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: &CancelFlag,
    options: &FetchOptions,
) -> Result<u64, InstallError> {
    if cancel.is_cancelled() {
        return Err(InstallError::Cancelled);
    }

    if let Some(local) = source.strip_prefix("file://") {
        return copy_with_progress(Path::new(local), dest, progress, cancel);
    }
    let as_path = PathBuf::from(source);
    if as_path.is_file() {
        return copy_with_progress(&as_path, dest, progress, cancel);
    }
    if source.starts_with("http://") || source.starts_with("https://") {
        return http_get(source, dest, progress, cancel, options);
    }
    Err(InstallError::Download(format!(
        "unsupported install source `{source}` (use a local path, file:// or https:// URL)"
    )))
}

fn copy_with_progress(
    from: &Path,
    dest: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: &CancelFlag,
) -> Result<u64, InstallError> {
    let total = std::fs::metadata(from)?.len();
    let mut reader = File::open(from)?;
    let mut writer = File::create(dest)?;
    let mut copied = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        let read = reader.read(&mut buf)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buf[..read])?;
        copied += read as u64;
        if let Some(tx) = progress {
            let _ = tx.send(InstallEvent::Downloading {
                downloaded: copied,
                total: Some(total),
            });
        }
    }
    Ok(copied)
}

/// Parse the "total" out of a `Content-Range: bytes 5-99/200` header.
fn content_range_total(header: &str) -> Option<u64> {
    header.rsplit('/').next()?.trim().parse().ok()
}

fn backoff_delay(attempt: u32) -> Duration {
    // 250 ms, 500 ms, 1 s, 2 s … capped at 2 s.
    Duration::from_millis(250u64.saturating_mul(1 << attempt.min(3)))
}

/// How a failed HTTP attempt should be treated by the retry loop.
enum AttemptError {
    /// Worth trying again (server error, transport hiccup, stream cut).
    Transient(InstallError),
    /// Retrying cannot help (client error like 404, destination IO).
    Fatal(InstallError),
}

fn http_get(
    url: &str,
    dest: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: &CancelFlag,
    options: &FetchOptions,
) -> Result<u64, InstallError> {
    let attempts = options.retries.saturating_add(1);
    let mut last_error: Option<InstallError> = None;

    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(backoff_delay(attempt - 1));
        }
        if cancel.is_cancelled() {
            return Err(InstallError::Cancelled);
        }

        match http_get_once(url, dest, progress, cancel, options.resume) {
            Ok(bytes) => return Ok(bytes),
            // Cancelled is final: the caller controls the lifecycle.
            Err(AttemptError::Fatal(err @ InstallError::Cancelled)) => return Err(err),
            Err(AttemptError::Fatal(err)) => return Err(err),
            Err(AttemptError::Transient(err)) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        InstallError::Download(format!("{url}: download failed after {attempts} attempts"))
    }))
}

/// One HTTP attempt. On success the file is complete; on a transient
/// failure the partial file is left on disk so the next attempt (or the
/// next process) can resume it.
fn http_get_once(
    url: &str,
    dest: &Path,
    progress: Option<&Sender<InstallEvent>>,
    cancel: &CancelFlag,
    resume: bool,
) -> Result<u64, AttemptError> {
    let existing_len = if resume {
        dest.metadata().map(|m| m.len()).unwrap_or(0)
    } else {
        0
    };

    let request = ureq::get(url);
    let response = if existing_len > 0 {
        request
            .set("Range", &format!("bytes={existing_len}-"))
            .call()
    } else {
        request.call()
    };

    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(code, _)) => {
            if code == 416 {
                // Range past the end: the partial file is stale or already
                // longer than the source; restart cleanly on the next
                // attempt instead of failing the install.
                let _ = File::create(dest);
                return Err(AttemptError::Transient(InstallError::Download(format!(
                    "{url}: range request rejected (416); partial file reset"
                ))));
            }
            let err = InstallError::Download(format!("{url}: HTTP {code}"));
            if code == 429 || code >= 500 {
                // Server errors will often heal between tries.
                return Err(AttemptError::Transient(err));
            }
            // Client errors (404, 403, …) will not.
            return Err(AttemptError::Fatal(err));
        }
        Err(err) => {
            // Transport-level failures (DNS, connection reset, TLS) may
            // succeed on a later attempt.
            return Err(AttemptError::Transient(InstallError::Download(format!(
                "{url}: {err}"
            ))));
        }
    };

    let status = response.status();
    let mut downloaded = existing_len;
    let writer = if status == 206 {
        // 206 Partial Content: the server honoured the range.
        let total = response
            .header("content-range")
            .and_then(content_range_total)
            .or_else(|| {
                response
                    .header("content-length")
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(|len| existing_len + len)
            });
        if let (Some(tx), Some(total)) = (progress, total) {
            let _ = tx.send(InstallEvent::Downloading {
                downloaded,
                total: Some(total),
            });
        }
        // Append after the bytes we already have.
        std::fs::OpenOptions::new()
            .append(true)
            .open(dest)
            .map_err(|e| AttemptError::Fatal(InstallError::Io(e)))?
    } else {
        // The server ignored the Range header (or we sent none): restart.
        downloaded = 0;
        let total = response
            .header("content-length")
            .and_then(|value| value.parse().ok());
        if let (Some(tx), Some(total)) = (progress, total) {
            let _ = tx.send(InstallEvent::Downloading {
                downloaded: 0,
                total: Some(total),
            });
        }
        File::create(dest).map_err(|e| AttemptError::Fatal(InstallError::Io(e)))?
    };
    let mut writer = writer;

    let mut reader = response.into_reader();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(AttemptError::Fatal(InstallError::Cancelled));
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                writer
                    .write_all(&buf[..n])
                    .map_err(|e| AttemptError::Fatal(InstallError::Io(e)))?;
                downloaded += n as u64;
                if let Some(tx) = progress {
                    let _ = tx.send(InstallEvent::Downloading {
                        downloaded,
                        total: None,
                    });
                }
            }
            Err(err) => {
                // A mid-stream cut is transient: the bytes already on disk
                // stay there and the next attempt resumes from them.
                return Err(AttemptError::Transient(InstallError::Download(format!(
                    "{url}: read failed after {downloaded} bytes: {err}"
                ))));
            }
        }
    }
    Ok(downloaded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// A scripted test server: answers each connection with the next status
    /// from `statuses` (200 when exhausted). With `range_support`, a request
    /// carrying `Range: bytes=N-` gets `206 Partial Content` with the tail
    /// of `payload` and a correct `Content-Range`. Dropping the server
    /// wakes and joins its thread.
    struct TestServer {
        url: String,
        addr: std::net::SocketAddr,
        handle: Option<std::thread::JoinHandle<()>>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        requests: Arc<AtomicUsize>,
        range_hits: Arc<AtomicUsize>,
    }

    impl TestServer {
        fn spawn(payload: Vec<u8>, statuses: Vec<u16>, range_support: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind local port");
            let addr = listener.local_addr().unwrap();
            let requests = Arc::new(AtomicUsize::new(0));
            let range_hits = Arc::new(AtomicUsize::new(0));
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let statuses = Arc::new(Mutex::new(statuses));
            let payload = Arc::new(payload);
            let req_counter = requests.clone();
            let range_counter = range_hits.clone();
            let stop_flag = stop.clone();

            let handle = std::thread::spawn(move || {
                while !stop_flag.load(Ordering::SeqCst) {
                    let Ok(mut stream) = listener.accept().map(|(s, _)| s) else {
                        continue;
                    };
                    if stop_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    req_counter.fetch_add(1, Ordering::SeqCst);
                    // Read the request head (headers end at \r\n\r\n).
                    let mut buf = [0u8; 8192];
                    let mut head = Vec::new();
                    loop {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                head.extend_from_slice(&buf[..n]);
                                if head.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let head_text = String::from_utf8_lossy(&head);
                    let range_start = head_text
                        .to_ascii_lowercase()
                        .lines()
                        .find_map(|line| line.strip_prefix("range: bytes="))
                        .and_then(|value| value.trim_end_matches('-').trim().parse::<usize>().ok());

                    let status = {
                        let mut queue = statuses.lock().unwrap();
                        if queue.is_empty() {
                            200
                        } else {
                            queue.remove(0)
                        }
                    };

                    let honours_range = range_support && status == 200 && range_start.is_some();
                    if honours_range {
                        range_counter.fetch_add(1, Ordering::SeqCst);
                        let start = range_start.unwrap();
                        let slice = &payload[start.min(payload.len())..];
                        let response = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload.len().saturating_sub(1),
                            payload.len(),
                            slice.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.write_all(slice);
                    } else if status == 200 {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: {}\r\nConnection: close\r\n\r\n",
                            payload.len(),
                            if range_support { "bytes" } else { "none" }
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.write_all(&payload);
                    } else {
                        let response = format!(
                            "HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            });

            Self {
                url: format!("http://{addr}/payload.bin"),
                addr,
                handle: Some(handle),
                stop,
                requests,
                range_hits,
            }
        }

        fn request_count(&self) -> usize {
            self.requests.load(Ordering::SeqCst)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                // Wake the blocked accept() with one throwaway connection,
                // then join the thread (it re-checks the stop flag).
                self.stop.store(true, Ordering::SeqCst);
                if let Ok(stream) = std::net::TcpStream::connect(self.addr) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn local_file_copy_reports_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.bin");
        std::fs::write(&source, b"0123456789").unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let dest = tmp.path().join("out.bin");
        let copied = fetch(
            source.to_str().unwrap(),
            &dest,
            Some(&tx),
            &CancelFlag::new(),
        )
        .unwrap();
        assert_eq!(copied, 10);
        assert_eq!(std::fs::read(&dest).unwrap(), b"0123456789");
        drop(tx); // release the sender so the iterator below terminates
        let events: Vec<InstallEvent> = rx.iter().collect();
        assert!(matches!(
            events.last(),
            Some(InstallEvent::Downloading {
                downloaded: 10,
                total: Some(10)
            })
        ));
    }

    #[test]
    fn file_url_copy_works() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("src.txt");
        std::fs::write(&source, b"hello file").unwrap();
        let dest = tmp.path().join("out.txt");
        let url = format!("file://{}", source.display());
        let copied = fetch(&url, &dest, None, &CancelFlag::new()).unwrap();
        assert_eq!(copied, 10);
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello file");
    }

    #[test]
    fn http_download_streams_and_reports() {
        let payload = vec![0xABu8; 200_000];
        let server = TestServer::spawn(payload.clone(), vec![], false);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("downloaded.bin");

        let (tx, rx) = std::sync::mpsc::channel();
        let copied = fetch(&server.url, &dest, Some(&tx), &CancelFlag::new()).unwrap();
        assert_eq!(copied, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        drop(tx); // release the sender so the iterator below terminates
        let events: Vec<InstallEvent> = rx.iter().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            InstallEvent::Downloading { downloaded, .. } if *downloaded > 0
        )));
    }

    #[test]
    fn server_errors_are_retried_then_succeed() {
        let payload = vec![0x5Au8; 50_000];
        // First two connections answer 503, the third serves the payload.
        let server = TestServer::spawn(payload.clone(), vec![503, 503], false);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("retried.bin");

        let copied = fetch(&server.url, &dest, None, &CancelFlag::new()).unwrap();
        assert_eq!(copied, payload.len() as u64);
        assert_eq!(server.request_count(), 3, "two retries after two 503s");
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
    }

    #[test]
    fn retries_are_exhausted_with_a_clear_error() {
        let server = TestServer::spawn(vec![0u8; 10], vec![500, 500, 500, 500, 500], false);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("never.bin");
        let result = fetch(&server.url, &dest, None, &CancelFlag::new());
        assert!(matches!(result, Err(InstallError::Download(msg)) if msg.contains("HTTP 500")));
        assert_eq!(server.request_count(), 4, "1 try + 3 retries");
    }

    #[test]
    fn client_errors_fail_fast_without_retrying() {
        let server = TestServer::spawn(vec![0u8; 10], vec![404], false);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("missing.bin");
        let result = fetch(&server.url, &dest, None, &CancelFlag::new());
        assert!(matches!(result, Err(InstallError::Download(msg)) if msg.contains("HTTP 404")));
        assert_eq!(server.request_count(), 1, "404 must not be retried");
    }

    #[test]
    fn partial_file_resumes_with_range_request() {
        let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let server = TestServer::spawn(payload.clone(), vec![], true);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("resumed.bin");

        // Simulate an interrupted download: half the payload is on disk.
        let split = payload.len() / 2;
        std::fs::write(&dest, &payload[..split]).unwrap();

        let options = FetchOptions {
            retries: 1,
            resume: true,
        };
        let copied = fetch_with(&server.url, &dest, None, &CancelFlag::new(), &options).unwrap();
        assert_eq!(copied, payload.len() as u64, "resumed download is complete");
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert_eq!(server.request_count(), 1);
        assert_eq!(
            server.range_hits.load(Ordering::SeqCst),
            1,
            "Range was sent"
        );
    }

    #[test]
    fn server_ignoring_range_causes_clean_restart() {
        let payload = vec![0x11u8; 40_000];
        // `range_support = false` makes the server answer 200 to everything.
        let server = TestServer::spawn(payload.clone(), vec![], false);
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("restart.bin");
        std::fs::write(&dest, b"stale partial data").unwrap();

        let options = FetchOptions {
            retries: 0,
            resume: true,
        };
        let copied = fetch_with(&server.url, &dest, None, &CancelFlag::new(), &options).unwrap();
        assert_eq!(copied, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload, "clean restart");
    }

    #[test]
    fn cancelled_fetch_errors_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let cancel = CancelFlag::new();
        cancel.cancel();
        let dest = tmp.path().join("never.bin");
        assert!(matches!(
            fetch("https://example.invalid/x.tar.zst", &dest, None, &cancel),
            Err(InstallError::Cancelled)
        ));
    }

    #[test]
    fn unsupported_source_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        assert!(matches!(
            fetch("ftp://example.invalid/x", &dest, None, &CancelFlag::new()),
            Err(InstallError::Download(_))
        ));
    }
}
