use std::path::{Path, PathBuf};

pub fn validate_frontend_directory(manifest_dir: &Path, value: &str) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if value.trim().is_empty()
        || value.contains(':')
        || value.starts_with('/')
        || value.starts_with('\\')
        || path.is_absolute()
    {
        return Err(
            "frontendDist must be a non-empty relative directory. Windows drive paths can be parsed as URLs, which prevents embedding the frontend."
                .into(),
        );
    }
    let directory = manifest_dir.join(path);
    if !directory.join("index.html").is_file() {
        return Err(format!(
            "frontendDist must contain index.html: {}",
            directory.display()
        ));
    }
    directory.canonicalize().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(with_index: bool) -> Self {
            let root = std::env::temp_dir().join(format!(
                "grc-frontend-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            fs::create_dir(root.join("frontend")).unwrap();
            if with_index {
                fs::write(root.join("frontend/index.html"), "<div id=\"root\"></div>").unwrap();
            }
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("frontend/index.html"));
            let _ = fs::remove_dir(self.0.join("frontend"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn accepts_a_relative_directory_with_the_app_entry() {
        let fixture = Fixture::new(true);
        assert_eq!(
            validate_frontend_directory(&fixture.0, "./frontend").unwrap(),
            fixture.0.join("frontend").canonicalize().unwrap()
        );
    }

    #[test]
    fn rejects_windows_drives_urls_and_rooted_paths_before_embedding() {
        let fixture = Fixture::new(true);
        for value in [
            "D:\\Research-Cockpit\\frontend",
            "D:/Research-Cockpit/frontend",
            "D:frontend",
            "file:///D:/Research-Cockpit/frontend",
            "https://example.invalid/frontend",
            "http://localhost:1420",
            "\\\\server\\frontend",
            "\\frontend",
            "/frontend",
            "",
        ] {
            assert!(
                validate_frontend_directory(&fixture.0, value)
                    .unwrap_err()
                    .contains("relative directory"),
                "unexpectedly accepted {value:?}"
            );
        }
    }

    #[test]
    fn rejects_a_directory_without_index_html() {
        let fixture = Fixture::new(false);
        assert!(validate_frontend_directory(&fixture.0, "frontend")
            .unwrap_err()
            .contains("index.html"));
    }

    #[test]
    fn rejects_a_missing_frontend_directory() {
        let fixture = Fixture::new(true);
        assert!(validate_frontend_directory(&fixture.0, "missing")
            .unwrap_err()
            .contains("index.html"));
    }
}
