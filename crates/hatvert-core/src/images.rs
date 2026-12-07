//! Downloading and caching installer images.
//!
//! Mirrors drop long downloads, so a transfer is resumable: the partial file
//! (`<name>.part`) is kept and continued with `Range` requests, and only a
//! complete file whose SHA-256 matches the published checksum is renamed into
//! place.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::catalog::{ImageSource, parse_checksum};
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Downloading,
    Verifying,
}

/// How hard to try before giving up on a flaky transfer.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// Consecutive attempts that make no progress before failing.
    pub max_attempts: u32,
    /// Wait after a failed attempt; grows with each consecutive failure.
    pub backoff: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { max_attempts: 10, backoff: Duration::from_secs(2) }
    }
}

/// A connection that delivers nothing for this long counts as dropped.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// Where downloaded installer images are kept.
pub fn cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Caches/hatvert/images")
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"))
            .join("hatvert/images")
    }
}

/// Make sure `src` is in `dir`, downloading and verifying it if needed, and
/// return its path. `progress(phase, done_bytes, total_bytes)` is called as it
/// goes. Calls for the same file are serialized, so concurrent callers download
/// it once.
pub async fn ensure_cached(
    src: &ImageSource,
    dir: &Path,
    progress: impl Fn(Phase, u64, u64) + Send + Sync,
) -> Result<PathBuf> {
    ensure_cached_with(src, dir, progress, &free_space, Tuning::default()).await
}

/// [`ensure_cached`] with the free-space probe and retry policy injectable.
pub async fn ensure_cached_with(
    src: &ImageSource,
    dir: &Path,
    progress: impl Fn(Phase, u64, u64) + Send + Sync,
    free: &(dyn Fn(&Path) -> u64 + Sync),
    tuning: Tuning,
) -> Result<PathBuf> {
    tokio::fs::create_dir_all(dir).await?;
    let final_path = dir.join(&src.filename);
    let part_path = dir.join(format!("{}.part", src.filename));

    let lock = {
        static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> =
            OnceLock::new();
        let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap();
        locks.entry(final_path.clone()).or_default().clone()
    };
    let _guard = lock.lock().await;

    let client = reqwest::Client::builder()
        .read_timeout(READ_TIMEOUT)
        .build()
        .map_err(|e| Error::Download(describe(&e)))?;
    let sidecar = dir.join(format!("{}.sha256", src.filename));
    let expected = match fetch_text(&client, &src.checksum_url).await {
        Ok(text) => parse_checksum(&text, &src.filename).ok_or_else(|| {
            Error::Download(format!("no SHA256 for {} in {}", src.filename, src.checksum_url))
        })?,
        Err(e) => {
            // Offline: a cached image can still be checked against the digest
            // recorded when it was first verified.
            let recorded = match tokio::fs::read_to_string(&sidecar).await {
                Ok(d) if final_path.exists() => d.trim().to_owned(),
                _ => return Err(e),
            };
            progress(Phase::Verifying, 0, tokio::fs::metadata(&final_path).await?.len());
            if hash_file(&final_path).await?.0 == recorded {
                return Ok(final_path);
            }
            return Err(e);
        }
    };

    if final_path.exists() {
        let size = tokio::fs::metadata(&final_path).await?.len();
        progress(Phase::Verifying, 0, size);
        if hash_file(&final_path).await?.0 == expected {
            let _ = tokio::fs::write(&sidecar, &expected).await;
            return Ok(final_path);
        }
        tokio::fs::remove_file(&final_path).await?;
    }

    // Read the header itself: for a HEAD response `content_length()` reports
    // the (empty) body, not the advertised size.
    let head = client
        .head(&src.iso_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(describe(&e)))?;
    let total = head
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| Error::Download("server did not report the image size".to_owned()))?;

    // Only the bytes still missing need room.
    let have = tokio::fs::metadata(&part_path).await.map_or(0, |m| m.len());
    let needed = total.saturating_sub(have);
    let available = free(dir);
    if available < needed {
        return Err(Error::InsufficientSpace { needed, available });
    }

    match download(&client, src, &part_path, total, &progress, tuning).await {
        Ok(actual) if actual == expected => {
            tokio::fs::rename(&part_path, &final_path).await?;
            let _ = tokio::fs::write(&sidecar, &expected).await;
            Ok(final_path)
        }
        Ok(_) => {
            // The bytes are wrong, including any prefix we resumed from.
            let _ = tokio::fs::remove_file(&part_path).await;
            Err(Error::ChecksumMismatch { file: src.filename.clone() })
        }
        Err(e) => {
            // Keep a non-empty partial so the next call resumes it.
            if tokio::fs::metadata(&part_path).await.map_or(true, |m| m.len() == 0) {
                let _ = tokio::fs::remove_file(&part_path).await;
            }
            Err(e)
        }
    }
}

/// Fetch the image into `part_path` (resuming what is already there), and
/// return the SHA-256 (lowercase hex) of the complete file.
async fn download(
    client: &reqwest::Client,
    src: &ImageSource,
    part_path: &Path,
    total: u64,
    progress: &(impl Fn(Phase, u64, u64) + Send + Sync),
    tuning: Tuning,
) -> Result<String> {
    let (mut done, mut hasher) = match hash_file(part_path).await {
        Ok((_, len, hasher)) if len <= total => (len, hasher),
        _ => {
            let _ = tokio::fs::remove_file(part_path).await;
            (0, Sha256::new())
        }
    };
    progress(Phase::Downloading, done, total);

    let mut failures = 0u32;
    while done < total {
        let before = done;
        let outcome = attempt(client, src, part_path, total, &mut done, &mut hasher, progress).await;
        if done > before {
            failures = 0;
        }
        if let Err(e) = outcome {
            failures += 1;
            if failures >= tuning.max_attempts {
                return Err(e);
            }
            tokio::time::sleep(tuning.backoff * failures).await;
        } else if done == before {
            failures += 1;
            if failures >= tuning.max_attempts {
                return Err(Error::Download("the server stopped sending data".to_owned()));
            }
        }
    }
    if done > total {
        return Err(Error::Download(format!("got {done} bytes, expected {total}")));
    }
    Ok(to_hex(&hasher.finalize()))
}

/// One request: continue from `*done`, appending to the partial file.
async fn attempt(
    client: &reqwest::Client,
    src: &ImageSource,
    part_path: &Path,
    total: u64,
    done: &mut u64,
    hasher: &mut Sha256,
    progress: &(impl Fn(Phase, u64, u64) + Send + Sync),
) -> Result<()> {
    let mut request = client.get(&src.iso_url);
    if *done > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={}-", *done));
    }
    let response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(describe(&e)))?;

    let mut file = match (*done > 0, response.status()) {
        (true, reqwest::StatusCode::PARTIAL_CONTENT) => {
            let starts_here = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {}-", *done)));
            if !starts_here {
                return Err(Error::Download("server resumed at the wrong offset".to_owned()));
            }
            tokio::fs::OpenOptions::new().append(true).open(part_path).await?
        }
        (true, _) => {
            // The server ignored the Range header and is sending everything.
            *done = 0;
            *hasher = Sha256::new();
            tokio::fs::File::create(part_path).await?
        }
        (false, _) => tokio::fs::File::create(part_path).await?,
    };

    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(e) => {
                let _ = file.flush().await;
                return Err(Error::Download(describe(&e)));
            }
        };
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        *done += chunk.len() as u64;
        progress(Phase::Downloading, *done, total);
    }
    file.flush().await?;
    Ok(())
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String> {
    client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(describe(&e)))?
        .text()
        .await
        .map_err(|e| Error::Download(describe(&e)))
}

/// SHA-256 (hex) of a file, its length, and the hasher state so a resumed
/// download can keep feeding it.
async fn hash_file(path: &Path) -> Result<(String, u64, Sha256)> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut len = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        len += n as u64;
    }
    Ok((to_hex(&hasher.clone().finalize()), len, hasher))
}

/// An error and its causes, joined: reqwest's own message is often just
/// "error decoding response body" with the real reason one level down.
fn describe(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

fn free_space(dir: &Path) -> u64 {
    fs4::available_space(dir).unwrap_or(u64::MAX)
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ImageSource;
    use crate::error::Error;
    use crate::testserver::{Route, TestServer};
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;

    const NAME: &str = "test.iso";

    fn body() -> Vec<u8> {
        (0..300_000u32).map(|i| (i % 251) as u8).collect()
    }

    fn checksum_for(data: &[u8]) -> Vec<u8> {
        format!("SHA256 ({NAME}) = {}\n", to_hex(&Sha256::digest(data))).into_bytes()
    }

    fn src(server: &TestServer) -> ImageSource {
        ImageSource {
            iso_url: server.url("/test.iso"),
            checksum_url: server.url("/CHECKSUM"),
            filename: NAME.to_owned(),
        }
    }

    async fn healthy() -> TestServer {
        let data = body();
        TestServer::start(vec![
            ("/test.iso", Route::Body(data.clone())),
            ("/CHECKSUM", Route::Body(checksum_for(&data))),
        ])
        .await
    }

    fn no_progress(_: Phase, _: u64, _: u64) {}

    #[tokio::test]
    async fn downloads_verifies_and_caches() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        let seen = Mutex::new(Vec::new());
        let path = ensure_cached(&src(&server), dir.path(), |phase, done, total| {
            seen.lock().unwrap().push((phase, done, total));
        })
        .await
        .unwrap();
        assert_eq!(path, dir.path().join(NAME));
        assert_eq!(std::fs::read(&path).unwrap(), body());
        let seen = seen.into_inner().unwrap();
        assert!(seen.contains(&(Phase::Downloading, 300_000, 300_000)));
        assert!(!dir.path().join("test.iso.part").exists());
    }

    #[tokio::test]
    async fn second_call_is_cache_hit_without_downloading() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
        ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
        assert_eq!(server.hits("GET", "/test.iso"), 1);
    }

    #[tokio::test]
    async fn cached_image_is_usable_without_network() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
        let mut offline = src(&server);
        offline.checksum_url = "http://127.0.0.1:1/CHECKSUM".to_owned();
        offline.iso_url = "http://127.0.0.1:1/test.iso".to_owned();
        let path = ensure_cached(&offline, dir.path(), no_progress).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
    }

    #[tokio::test]
    async fn offline_cache_hit_still_rejects_a_corrupt_file() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
        std::fs::write(dir.path().join(NAME), b"tampered").unwrap();
        let mut offline = src(&server);
        offline.checksum_url = "http://127.0.0.1:1/CHECKSUM".to_owned();
        offline.iso_url = "http://127.0.0.1:1/test.iso".to_owned();
        assert!(ensure_cached(&offline, dir.path(), no_progress).await.is_err());
    }

    #[tokio::test]
    async fn corrupt_download_is_rejected_and_removed() {
        let server = healthy().await;
        server.set_route("/CHECKSUM", Route::Body(checksum_for(b"something else")));
        let dir = tempfile::tempdir().unwrap();
        let err = ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap_err();
        assert!(matches!(err, Error::ChecksumMismatch { .. }), "{err:?}");
        assert!(!dir.path().join(NAME).exists());
        assert!(!dir.path().join("test.iso.part").exists());
    }

    fn tuning(max_attempts: u32) -> Tuning {
        Tuning { max_attempts, backoff: std::time::Duration::from_millis(1) }
    }

    async fn run(server: &TestServer, dir: &Path, t: Tuning) -> Result<PathBuf> {
        ensure_cached_with(&src(server), dir, no_progress, &|_| u64::MAX, t).await
    }

    #[tokio::test]
    async fn interrupted_download_keeps_the_partial_but_never_a_final_file() {
        let server = healthy().await;
        server.set_route("/test.iso", Route::TruncateFirst { body: body(), send: 100_000 });
        let dir = tempfile::tempdir().unwrap();
        let err = run(&server, dir.path(), tuning(1)).await.unwrap_err();
        let Error::Download(message) = &err else { panic!("{err:?}") };
        // The message must carry the underlying cause, not just reqwest's wrapper.
        assert!(message.contains("end of file before message length reached"), "{message}");
        assert!(!dir.path().join(NAME).exists());
        assert_eq!(std::fs::metadata(dir.path().join("test.iso.part")).unwrap().len(), 100_000);

        // The next call picks up where the last one stopped.
        let path = run(&server, dir.path(), tuning(1)).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
        assert_eq!(server.bytes_sent("/test.iso"), 300_000, "only the missing bytes are fetched");
        assert!(!dir.path().join("test.iso.part").exists());
    }

    #[tokio::test]
    async fn retries_and_resumes_within_a_single_call() {
        let server = healthy().await;
        server.set_route("/test.iso", Route::TruncateFirst { body: body(), send: 100_000 });
        let dir = tempfile::tempdir().unwrap();
        let path = run(&server, dir.path(), tuning(3)).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
        assert_eq!(server.hits("GET", "/test.iso"), 2);
        assert_eq!(server.bytes_sent("/test.iso"), 300_000);
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts_without_progress() {
        let server = healthy().await;
        server.set_route("/test.iso", Route::Truncated { body: body(), send: 0 });
        let dir = tempfile::tempdir().unwrap();
        let err = run(&server, dir.path(), tuning(3)).await.unwrap_err();
        assert!(matches!(err, Error::Download(_)), "{err:?}");
        assert_eq!(server.hits("GET", "/test.iso"), 3);
        assert!(!dir.path().join(NAME).exists());
        assert!(!dir.path().join("test.iso.part").exists(), "an empty partial is not worth keeping");
    }

    #[tokio::test]
    async fn server_ignoring_range_restarts_from_scratch() {
        let server = healthy().await;
        server.set_route("/test.iso", Route::TruncateFirst { body: body(), send: 100_000 });
        server.ignore_ranges();
        let dir = tempfile::tempdir().unwrap();
        let path = run(&server, dir.path(), tuning(3)).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
        assert_eq!(server.bytes_sent("/test.iso"), 100_000 + 300_000);
    }

    #[tokio::test]
    async fn corrupt_partial_is_detected_and_removed() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("test.iso.part"), vec![9u8; 1000]).unwrap();
        let err = run(&server, dir.path(), tuning(1)).await.unwrap_err();
        assert!(matches!(err, Error::ChecksumMismatch { .. }), "{err:?}");
        assert!(!dir.path().join("test.iso.part").exists());
        assert!(!dir.path().join(NAME).exists());
        // And the next attempt starts clean and succeeds.
        let path = run(&server, dir.path(), tuning(1)).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
    }

    #[tokio::test]
    async fn corrupt_cached_file_is_redownloaded() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(NAME), b"garbage").unwrap();
        let path = ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), body());
        assert_eq!(server.hits("GET", "/test.iso"), 1);
    }

    #[tokio::test]
    async fn concurrent_calls_download_once() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        let s = src(&server);
        let (a, b) = tokio::join!(
            ensure_cached(&s, dir.path(), no_progress),
            ensure_cached(&s, dir.path(), no_progress)
        );
        assert_eq!(a.unwrap(), b.unwrap());
        assert_eq!(server.hits("GET", "/test.iso"), 1);
    }

    #[tokio::test]
    async fn insufficient_space_fails_before_downloading() {
        let server = healthy().await;
        let dir = tempfile::tempdir().unwrap();
        let err = ensure_cached_with(&src(&server), dir.path(), no_progress, &|_| 1_000, tuning(1))
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::InsufficientSpace { needed: 300_000, available: 1_000 }),
            "{err:?}"
        );
        assert_eq!(server.hits("GET", "/test.iso"), 0);
        assert!(!dir.path().join("test.iso.part").exists());
    }
}
