//! Downloading and caching installer images.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::catalog::{ImageSource, parse_checksum};
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Downloading,
    Verifying,
}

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
    ensure_cached_with(src, dir, progress, &free_space).await
}

/// [`ensure_cached`] with the free-space probe injectable for tests.
pub async fn ensure_cached_with(
    src: &ImageSource,
    dir: &Path,
    progress: impl Fn(Phase, u64, u64) + Send + Sync,
    free: &(dyn Fn(&Path) -> u64 + Sync),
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

    let client = reqwest::Client::new();
    let checksum_text = fetch_text(&client, &src.checksum_url).await?;
    let expected = parse_checksum(&checksum_text, &src.filename).ok_or_else(|| {
        Error::Download(format!("no SHA256 for {} in {}", src.filename, src.checksum_url))
    })?;

    if final_path.exists() {
        let size = tokio::fs::metadata(&final_path).await?.len();
        progress(Phase::Verifying, 0, size);
        if hash_file(&final_path).await? == expected {
            return Ok(final_path);
        }
        tokio::fs::remove_file(&final_path).await?;
    }
    let _ = tokio::fs::remove_file(&part_path).await;

    // Read the header itself: for a HEAD response `content_length()` reports
    // the (empty) body, not the advertised size.
    let head = client
        .head(&src.iso_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(e.to_string()))?;
    let total = head
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| Error::Download("server did not report the image size".to_owned()))?;
    let available = free(dir);
    if available < total {
        return Err(Error::InsufficientSpace { needed: total, available });
    }

    match download(&client, src, &part_path, total, &progress).await {
        Ok(actual) if actual == expected => {
            tokio::fs::rename(&part_path, &final_path).await?;
            Ok(final_path)
        }
        Ok(_) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            Err(Error::ChecksumMismatch { file: src.filename.clone() })
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            Err(e)
        }
    }
}

/// Stream the image to `part_path`, returning its SHA-256 (lowercase hex).
async fn download(
    client: &reqwest::Client,
    src: &ImageSource,
    part_path: &Path,
    total: u64,
    progress: &(impl Fn(Phase, u64, u64) + Send + Sync),
) -> Result<String> {
    let response = client
        .get(&src.iso_url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(e.to_string()))?;
    let mut file = tokio::fs::File::create(part_path).await?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| Error::Download(e.to_string()))?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        progress(Phase::Downloading, done, total);
    }
    file.flush().await?;
    if done != total {
        return Err(Error::Download(format!("got {done} of {total} bytes")));
    }
    Ok(to_hex(&hasher.finalize()))
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String> {
    client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| Error::Download(e.to_string()))?
        .text()
        .await
        .map_err(|e| Error::Download(e.to_string()))
}

async fn hash_file(path: &Path) -> Result<String> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex(&hasher.finalize()))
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
    async fn corrupt_download_is_rejected_and_removed() {
        let server = healthy().await;
        server.set_route("/CHECKSUM", Route::Body(checksum_for(b"something else")));
        let dir = tempfile::tempdir().unwrap();
        let err = ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap_err();
        assert!(matches!(err, Error::ChecksumMismatch { .. }), "{err:?}");
        assert!(!dir.path().join(NAME).exists());
        assert!(!dir.path().join("test.iso.part").exists());
    }

    #[tokio::test]
    async fn interrupted_download_leaves_no_valid_file_and_retry_works() {
        let server = healthy().await;
        server.set_route("/test.iso", Route::Truncated { body: body(), send: 100_000 });
        let dir = tempfile::tempdir().unwrap();
        let err = ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap_err();
        assert!(matches!(err, Error::Download(_)), "{err:?}");
        assert!(!dir.path().join(NAME).exists());
        assert!(!dir.path().join("test.iso.part").exists());

        server.set_route("/test.iso", Route::Body(body()));
        let path = ensure_cached(&src(&server), dir.path(), no_progress).await.unwrap();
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
        let err = ensure_cached_with(&src(&server), dir.path(), no_progress, &|_| 1_000)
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
