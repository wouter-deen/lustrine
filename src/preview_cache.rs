//! Persistent cache of native preview pages. Reopening an unchanged project
//! re-decodes its last converged display lists immediately while the live
//! session recompiles, so the preview is the real native rendering — not a
//! rasterized PDF.
//!
//! Entries are content-addressed: the key hashes the exact generated source,
//! the LaTeX bundle digest, and the app/engine versions, so an entry is only
//! ever served for the byte-identical document that produced it. Each entry
//! stores the per-page display-list JSON with every referenced font and image
//! path rewritten into a shared content-addressed asset store, because rtex
//! reports absolute paths and bundled assets live in the session's temporary
//! project directory, which is deleted when the session ends. The cache is
//! best-effort — every failure degrades to the normal live compile.

use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EXPECTED_VERSION;

/// Bump when the entry format or key inputs change.
const FORMAT_VERSION: u32 = 2;
const MAX_ENTRIES: usize = 16;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_PAGES: usize = 512;
const MAX_EDGE: f32 = 4096.0;
/// Matches the renderer's per-asset limit in `render::assets`.
const MAX_ASSET_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct Cache {
    dir: PathBuf,
}

#[derive(Debug)]
pub(crate) struct CachedPage {
    pub(crate) size: (f32, f32),
    pub(crate) dl: Arc<[u8]>,
}

#[derive(Debug)]
pub(crate) struct CachedPreview {
    pub(crate) pages: Vec<CachedPage>,
}

/// Session memo of copied assets, keyed by their original absolute path and
/// validated against file metadata, so repeated stores never re-read a font.
#[derive(Default)]
pub(crate) struct AssetMemo {
    map: HashMap<PathBuf, (u64, u128, String)>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    pages: Vec<PageEntry>,
    assets: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct PageEntry {
    w: f32,
    h: f32,
    len: usize,
}

impl Cache {
    pub(crate) fn new(dir: PathBuf) -> Self {
        // The renderer requires absolute asset paths; make rewritten paths
        // absolute even when the data directory was configured relatively.
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        Self { dir }
    }

    fn assets(&self) -> PathBuf {
        self.dir.join("assets")
    }

    /// Content key for one compilable snapshot. The TeX installation itself is
    /// not hashed; a changed distribution simply yields a stale-while-revalidate
    /// preview that the live session replaces.
    pub(crate) fn key(source: &str, bundle_digest: u64) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        FORMAT_VERSION.hash(&mut hasher);
        env!("CARGO_PKG_VERSION").hash(&mut hasher);
        EXPECTED_VERSION.hash(&mut hasher);
        bundle_digest.hash(&mut hasher);
        source.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        // Keys are self-generated lowercase hex; refuse anything else so a
        // corrupted key can never escape the cache directory.
        (key.len() == 16
            && key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        .then(|| self.dir.join(key))
    }

    fn valid_sizes(page_sizes: &[(f32, f32)]) -> bool {
        !page_sizes.is_empty()
            && page_sizes.len() <= MAX_PAGES
            && page_sizes.iter().all(|&(width, height)| {
                width.is_finite()
                    && height.is_finite()
                    && width > 0.0
                    && height > 0.0
                    && width <= MAX_EDGE
                    && height <= MAX_EDGE
            })
    }

    pub(crate) fn load(&self, key: &str) -> Option<CachedPreview> {
        let path = self.path(key)?;
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take((MAX_MANIFEST_BYTES + MAX_ENTRY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        let newline = bytes.iter().position(|&byte| byte == b'\n')?;
        if newline > MAX_MANIFEST_BYTES {
            return None;
        }
        let manifest: Manifest = serde_json::from_slice(&bytes[..newline]).ok()?;
        let total = manifest
            .pages
            .iter()
            .try_fold(0usize, |sum, page| sum.checked_add(page.len))?;
        if manifest.version != FORMAT_VERSION
            || manifest.pages.is_empty()
            || manifest.pages.len() > MAX_PAGES
            || manifest
                .pages
                .iter()
                .any(|page| !Self::valid_sizes(&[(page.w, page.h)]))
            || total > MAX_ENTRY_BYTES
        {
            return None;
        }
        let mut rest = &bytes[newline + 1..];
        let mut pages = Vec::with_capacity(manifest.pages.len());
        for entry in &manifest.pages {
            if rest.len() < entry.len {
                return None;
            }
            let (dl, remainder) = rest.split_at(entry.len);
            rest = remainder;
            pages.push(CachedPage {
                size: (entry.w, entry.h),
                dl: dl.into(),
            });
        }
        Some(CachedPreview { pages })
    }

    /// Persists one fully native converged layout. Display-list asset paths are
    /// rewritten into the shared asset store; any failure skips the store.
    pub(crate) fn store_native(&self, key: &str, pages: &[CachedPage], memo: &mut AssetMemo) {
        if let Err(error) = self.try_store_native(key, pages, memo) {
            eprintln!("Lustrine could not cache the preview: {error}");
        }
    }

    fn try_store_native(
        &self,
        key: &str,
        pages: &[CachedPage],
        memo: &mut AssetMemo,
    ) -> io::Result<()> {
        let Some(path) = self.path(key) else {
            return Ok(());
        };
        let sizes: Vec<(f32, f32)> = pages.iter().map(|page| page.size).collect();
        if !Self::valid_sizes(&sizes) {
            return Ok(());
        }
        crate::engine::secure_cache_dir(&self.dir)?;
        crate::engine::secure_cache_dir(&self.assets())?;
        let mut used = BTreeSet::new();
        let mut encoded: Vec<Vec<u8>> = Vec::with_capacity(pages.len());
        let mut total = 0usize;
        for page in pages {
            let mut dl: Value = match serde_json::from_slice(&page.dl) {
                Ok(dl) => dl,
                Err(error) => {
                    eprintln!("Lustrine could not cache the preview: {error}");
                    return Ok(());
                }
            };
            if let Err(error) = self.rewrite_assets(&mut dl, memo, &mut used) {
                eprintln!("Lustrine could not cache the preview: {error}");
                return Ok(());
            }
            let bytes = serde_json::to_vec(&dl)?;
            total += bytes.len();
            if total > MAX_ENTRY_BYTES {
                return Ok(());
            }
            encoded.push(bytes);
        }
        let manifest = serde_json::to_vec(&Manifest {
            version: FORMAT_VERSION,
            pages: pages
                .iter()
                .zip(&encoded)
                .map(|(page, bytes)| PageEntry {
                    w: page.size.0,
                    h: page.size.1,
                    len: bytes.len(),
                })
                .collect(),
            assets: used.into_iter().collect(),
        })?;
        if manifest.len() > MAX_MANIFEST_BYTES {
            return Ok(());
        }
        // Same-directory rename keeps the write atomic for concurrent readers.
        let temporary = self.dir.join(format!("{key}.{}.tmp", std::process::id()));
        let written = (|| -> io::Result<()> {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(&manifest)?;
            file.write_all(b"\n")?;
            for bytes in &encoded {
                file.write_all(bytes)?;
            }
            fs::rename(&temporary, &path)?;
            Ok(())
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written?;
        self.evict();
        Ok(())
    }

    /// Rewrites every font and image path in one display list to its copy in
    /// the asset store, copying the bytes there first.
    fn rewrite_assets(
        &self,
        dl: &mut Value,
        memo: &mut AssetMemo,
        used: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        for (collection, field) in [("fonts", "filename"), ("images_info", "file")] {
            let Some(entries) = dl.get_mut(collection).and_then(Value::as_object_mut) else {
                continue;
            };
            for entry in entries.values_mut() {
                let Some(source) = entry.get(field).and_then(Value::as_str).map(str::to_owned)
                else {
                    continue;
                };
                let key = self.copy_asset(Path::new(&source), memo)?;
                used.insert(key.clone());
                let rewritten = self
                    .assets()
                    .join(&key)
                    .to_str()
                    .ok_or("The cache directory is not UTF-8")?
                    .to_owned();
                entry[field] = Value::String(rewritten);
            }
        }
        Ok(())
    }

    /// Copies one referenced asset into the content-addressed store and returns
    /// its store file name. The source paths come from a trusted compile, exactly
    /// like the paths the renderer reads at decode time.
    fn copy_asset(&self, source: &Path, memo: &mut AssetMemo) -> Result<String, String> {
        let error = |e: io::Error| format!("Could not read the asset {}: {e}", source.display());
        if !source.is_absolute() {
            return Err(format!(
                "rtex did not report an absolute asset path: {}",
                source.display()
            ));
        }
        let metadata = fs::metadata(source).map_err(error)?;
        if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
            return Err(format!(
                "Not a regular asset file of at most {MAX_ASSET_BYTES} bytes: {}",
                source.display()
            ));
        }
        let len = metadata.len();
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        if let Some((memo_len, memo_mtime, key)) = memo.map.get(source)
            && *memo_len == len
            && *memo_mtime == mtime
        {
            return Ok(key.clone());
        }
        let mut bytes = Vec::new();
        fs::File::open(source)
            .map_err(error)?
            .take(MAX_ASSET_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() as u64 > MAX_ASSET_BYTES {
            return Err(format!(
                "Asset file over {MAX_ASSET_BYTES} bytes: {}",
                source.display()
            ));
        }
        let key = asset_key(&bytes);
        // Keep the source extension: the renderer validates font paths by
        // extension (.otf/.ttf/.pfb), and images are sniffed from their bytes.
        let filename = match source.extension().and_then(|ext| ext.to_str()) {
            Some(ext) if !ext.is_empty() => format!("{key}.{ext}"),
            _ => key,
        };
        let destination = self.assets().join(&filename);
        let current = fs::metadata(&destination).ok().map(|meta| meta.len());
        if current != Some(bytes.len() as u64) {
            let temporary = self
                .assets()
                .join(format!("{filename}.{}.tmp", std::process::id()));
            fs::write(&temporary, &bytes).map_err(error)?;
            if fs::rename(&temporary, &destination).is_err() {
                let _ = fs::remove_file(&temporary);
            }
        }
        memo.map
            .insert(source.to_owned(), (len, mtime, filename.clone()));
        Ok(filename)
    }

    /// Keeps the newest entries and sweeps assets no surviving entry references.
    fn evict(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, SystemTime)> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let path = entry.path();
                if !path.is_file() || path.extension().is_some_and(|ext| ext == "tmp") {
                    return None;
                }
                Some((path, entry.metadata().ok()?.modified().ok()?))
            })
            .collect();
        if files.len() > MAX_ENTRIES {
            files.sort_by(|(path_a, time_a), (path_b, time_b)| {
                time_a.cmp(time_b).then_with(|| path_a.cmp(path_b))
            });
            let excess = files.len() - MAX_ENTRIES;
            for (path, _) in files.drain(..excess) {
                let _ = fs::remove_file(path);
            }
        }
        let mut referenced = BTreeSet::new();
        for (path, _) in &files {
            let Ok(mut file) = fs::File::open(path) else {
                continue;
            };
            let mut line = Vec::new();
            if (&mut file)
                .take((MAX_MANIFEST_BYTES + 1) as u64)
                .read_to_end(&mut line)
                .is_err()
            {
                continue;
            }
            let Some(newline) = line.iter().position(|&byte| byte == b'\n') else {
                continue;
            };
            let Ok(manifest) = serde_json::from_slice::<Manifest>(&line[..newline]) else {
                continue;
            };
            referenced.extend(manifest.assets);
        }
        let Ok(assets) = fs::read_dir(self.assets()) else {
            return;
        };
        for entry in assets.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            let keep = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| referenced.contains(name));
            if path.is_file() && !keep && !path.extension().is_some_and(|ext| ext == "tmp") {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Content key for one asset: two independently salted hashes plus the length.
fn asset_key(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut first = std::collections::hash_map::DefaultHasher::new();
    b"lustrine-preview-asset-a".hash(&mut first);
    bytes.hash(&mut first);
    let mut second = std::collections::hash_map::DefaultHasher::new();
    b"lustrine-preview-asset-b".hash(&mut second);
    bytes.hash(&mut second);
    format!(
        "{:016x}{:016x}-{}",
        first.finish(),
        second.finish(),
        bytes.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(root: &Path) -> Cache {
        Cache::new(root.join("preview-cache"))
    }

    fn write_asset(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn page_dl(font: &Path, image: Option<&Path>) -> Vec<u8> {
        let image = image.map_or_else(String::new, |path| {
            format!(
                r#","images_info":{{"1":{{"file":{:?},"page":1,"pages":1}}}}"#,
                path.to_str().unwrap()
            )
        });
        format!(
            r#"{{"kind":"page","unit":"sp","page":1,"page_width":21313290,"page_height":23681433,"fonts":{{"0":{{"filename":{:?},"format":"opentype","size":10.0,"subfont":0,"slant":0.0,"extend":1000.0,"squeeze":1000.0}}}}{image},"flags":{{}},"other":[],"lines":[]}}"#,
            font.to_str().unwrap()
        )
        .into_bytes()
    }

    fn pages(dl: Vec<u8>) -> Vec<CachedPage> {
        vec![CachedPage {
            size: (432., 480.),
            dl: dl.into(),
        }]
    }

    #[test]
    fn stores_and_loads_native_pages_with_rewritten_assets() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        let font = write_asset(temp.path(), "font.otf", b"font-bytes");
        let image = write_asset(temp.path(), "image.png", b"image-bytes");
        let key = Cache::key("\\documentclass{article}", 7);
        let mut memo = AssetMemo::default();
        cache.store_native(&key, &pages(page_dl(&font, Some(&image))), &mut memo);
        let loaded = cache.load(&key).expect("stored preview loads");
        assert_eq!(loaded.pages.len(), 1);
        assert_eq!(loaded.pages[0].size, (432., 480.));
        let dl: Value = serde_json::from_slice(&loaded.pages[0].dl).unwrap();
        let rewritten_font = dl["fonts"]["0"]["filename"].as_str().unwrap();
        let rewritten_image = dl["images_info"]["1"]["file"].as_str().unwrap();
        assert!(rewritten_font.contains("assets/"), "{rewritten_font}");
        assert!(rewritten_image.contains("assets/"), "{rewritten_image}");
        assert!(
            rewritten_font.ends_with(".otf"),
            "font paths must keep their extension for the renderer: {rewritten_font}"
        );
        assert_eq!(
            fs::read(rewritten_font).unwrap(),
            b"font-bytes",
            "the store holds the exact font bytes"
        );
        assert_eq!(fs::read(rewritten_image).unwrap(), b"image-bytes");
        assert!(Path::new(rewritten_font).is_absolute());
    }

    #[test]
    fn key_changes_with_source_bundle_and_version() {
        assert_eq!(Cache::key("a", 0), Cache::key("a", 0));
        assert_ne!(Cache::key("a", 0), Cache::key("b", 0));
        assert_ne!(Cache::key("a", 0), Cache::key("a", 1));
    }

    #[test]
    fn misses_and_corrupt_entries_load_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        let key = Cache::key("source", 0);
        assert!(cache.load(&key).is_none(), "missing entry must miss");

        crate::engine::secure_cache_dir(&cache.dir).unwrap();
        let path = cache.path(&key).unwrap();
        fs::write(&path, b"not a cache entry\n").unwrap();
        assert!(cache.load(&key).is_none(), "garbage must miss");

        let mut future = serde_json::to_vec(&Manifest {
            version: FORMAT_VERSION + 1,
            pages: vec![PageEntry {
                w: 432.,
                h: 480.,
                len: 2,
            }],
            assets: vec![],
        })
        .unwrap();
        future.push(b'\n');
        future.extend_from_slice(b"{}");
        fs::write(&path, &future).unwrap();
        assert!(cache.load(&key).is_none(), "future format must miss");

        let mut truncated = serde_json::to_vec(&Manifest {
            version: FORMAT_VERSION,
            pages: vec![PageEntry {
                w: 432.,
                h: 480.,
                len: 100,
            }],
            assets: vec![],
        })
        .unwrap();
        truncated.push(b'\n');
        truncated.extend_from_slice(b"{}");
        fs::write(&path, &truncated).unwrap();
        assert!(cache.load(&key).is_none(), "truncated pages must miss");
    }

    #[test]
    fn refuses_keys_that_could_escape_the_directory() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        for key in [
            "../secret",
            "ABC0123456789012",
            "short",
            "xxxxxxxxxxxxxxxxx",
        ] {
            assert!(cache.load(key).is_none(), "key {key:?} must be refused");
            cache.store_native(key, &pages(b"{}".to_vec()), &mut AssetMemo::default());
        }
        assert!(!cache.dir.exists(), "refused keys must not create files");
    }

    #[test]
    fn store_skips_invalid_payloads_and_missing_assets() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        let key = Cache::key("source", 0);
        let mut memo = AssetMemo::default();
        cache.store_native(&key, &[], &mut memo);
        cache.store_native(
            &key,
            &[CachedPage {
                size: (f32::NAN, 480.),
                dl: b"{}".to_vec().into(),
            }],
            &mut memo,
        );
        cache.store_native(&key, &pages(b"not json".to_vec()), &mut memo);
        // A display list referencing a missing asset must not be cached.
        let missing = temp.path().join("missing.otf");
        cache.store_native(&key, &pages(page_dl(&missing, None)), &mut memo);
        assert!(cache.load(&key).is_none());
        assert!(
            cache.path(&key).is_some_and(|path| !path.exists()),
            "no entry file was written"
        );
    }

    #[test]
    fn repeated_stores_reuse_the_asset_memo() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        let font = write_asset(temp.path(), "font.otf", b"font-bytes");
        let mut memo = AssetMemo::default();
        for index in 0..3 {
            let key = Cache::key(&format!("source {index}"), 0);
            cache.store_native(&key, &pages(page_dl(&font, None)), &mut memo);
        }
        assert_eq!(memo.map.len(), 1, "one memoized source path");
        let assets: Vec<_> = fs::read_dir(cache.assets())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert_eq!(assets.len(), 1, "identical bytes share one stored asset");
    }

    #[test]
    fn evicts_oldest_entries_and_sweeps_unreferenced_assets() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        let shared = write_asset(temp.path(), "shared.otf", b"shared");
        let mut memo = AssetMemo::default();
        let mut keys = Vec::new();
        for index in 0..MAX_ENTRIES + 2 {
            let key = Cache::key(&format!("source {index}"), 0);
            // Distinct mtimes keep the eviction order deterministic.
            std::thread::sleep(std::time::Duration::from_millis(5));
            let unique = write_asset(
                temp.path(),
                &format!("unique{index}.otf"),
                format!("u{index}").as_bytes(),
            );
            let dl = page_dl(&unique, None);
            // Every entry also references the shared font via a second page.
            let mut both = pages(dl);
            both.push(CachedPage {
                size: (432., 480.),
                dl: page_dl(&shared, None).into(),
            });
            cache.store_native(&key, &both, &mut memo);
            keys.push(key);
        }
        let remaining = fs::read_dir(&cache.dir)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                (path.is_file() && path.extension().is_none()).then_some(path)
            })
            .count();
        assert_eq!(remaining, MAX_ENTRIES);
        assert!(cache.load(&keys[0]).is_none(), "oldest entry was evicted");
        assert!(
            cache.load(keys.last().unwrap()).is_some(),
            "newest entry survives"
        );
        let assets: Vec<String> = fs::read_dir(cache.assets())
            .unwrap()
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().to_str()?.to_owned();
                (!name.ends_with(".tmp")).then_some(name)
            })
            .collect();
        assert!(
            assets
                .iter()
                .any(|name| fs::read(cache.assets().join(name)).unwrap() == b"shared"),
            "the shared asset survives"
        );
        assert!(
            assets
                .iter()
                .all(|name| fs::read(cache.assets().join(name)).unwrap() != b"u0"),
            "the evicted entry's unique asset was swept"
        );
    }
}
