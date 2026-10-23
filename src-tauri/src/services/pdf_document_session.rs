use lopdf::Document;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

const MAX_OPEN_DOCUMENTS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileSignature {
    length: u64,
    modified_ns: u128,
}

struct CachedDocument {
    signature: FileSignature,
    document: Arc<Document>,
    last_used: u64,
}

#[derive(Default)]
struct CacheInner {
    clock: u64,
    documents: HashMap<PathBuf, CachedDocument>,
}

#[derive(Default)]
pub struct PdfDocumentSessionCache {
    inner: Mutex<CacheInner>,
}

impl PdfDocumentSessionCache {
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn open(&self, path: &Path) -> Result<(Arc<Document>, bool), String> {
        let signature = file_signature(path)?;
        {
            let mut inner = self.inner.lock();
            inner.clock = inner.clock.saturating_add(1);
            let now = inner.clock;
            if let Some(entry) = inner.documents.get_mut(path) {
                if entry.signature == signature {
                    entry.last_used = now;
                    return Ok((entry.document.clone(), true));
                }
                inner.documents.remove(path);
            }
        }

        let loaded =
            Arc::new(Document::load(path).map_err(|error| format!("读取 PDF 失败：{error}"))?);

        let mut inner = self.inner.lock();
        inner.clock = inner.clock.saturating_add(1);
        let now = inner.clock;
        if let Some(entry) = inner.documents.get_mut(path) {
            if entry.signature == signature {
                entry.last_used = now;
                return Ok((entry.document.clone(), true));
            }
        }
        inner.documents.insert(
            path.to_path_buf(),
            CachedDocument {
                signature,
                document: loaded.clone(),
                last_used: now,
            },
        );
        while inner.documents.len() > MAX_OPEN_DOCUMENTS {
            let oldest = inner
                .documents
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(cached_path, _)| cached_path.clone());
            if let Some(oldest) = oldest {
                inner.documents.remove(&oldest);
            } else {
                break;
            }
        }
        Ok((loaded, false))
    }

    pub fn release(&self, path: &Path) -> bool {
        self.inner.lock().documents.remove(path).is_some()
    }

    pub fn clear(&self) {
        self.inner.lock().documents.clear();
    }
}

fn file_signature(path: &Path) -> Result<FileSignature, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("读取 PDF 文件属性失败：{error}"))?;
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    Ok(FileSignature {
        length: metadata.len(),
        modified_ns,
    })
}

#[cfg(test)]
mod tests {
    use super::file_signature;
    use std::{fs, thread, time::Duration};
    use tempfile::tempdir;

    #[test]
    fn file_signature_changes_when_pdf_file_changes() {
        let directory = tempdir().expect("tempdir");
        let path = directory.path().join("sample.pdf");
        fs::write(&path, b"first").expect("write first");
        let first = file_signature(&path).expect("first signature");
        thread::sleep(Duration::from_millis(2));
        fs::write(&path, b"second-version").expect("write second");
        let second = file_signature(&path).expect("second signature");
        assert_ne!(first, second);
    }
}
