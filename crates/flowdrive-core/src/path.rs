//! Drive-relative paths are always normalized: leading `/`, no trailing `/`
//! (except root), no `.`/`..`, no empty segments.

pub fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

pub fn join(base: &str, name: &str) -> String {
    normalize(&format!("{}/{}", base, name))
}

pub fn parent(p: &str) -> String {
    let p = normalize(p);
    match p.rfind('/') {
        Some(0) | None => "/".into(),
        Some(i) => p[..i].to_string(),
    }
}

pub fn file_name(p: &str) -> String {
    let p = normalize(p);
    p.rsplit('/').next().unwrap_or("").to_string()
}

/// Map a drive path onto the server, below `remote_root`.
pub fn under_root(root: &str, p: &str) -> String {
    normalize(&format!("{}/{}", root, p))
}

/// macOS Finder metadata that must never reach the server.
pub fn is_local_only(p: &str) -> bool {
    let n = file_name(p);
    n.starts_with("._") || n == ".DS_Store" || n == ".localized" || n == ".Spotlight-V100"
        || n == ".Trashes" || n == ".fseventsd" || n == ".metadata_never_index"
        || n == ".hidden" || n == "Thumbs.db" || n == "desktop.ini"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn norm() {
        assert_eq!(normalize(""), "/");
        assert_eq!(normalize("a//b/./c/"), "/a/b/c");
        assert_eq!(normalize("/a/../../b"), "/b");
        assert_eq!(parent("/a/b"), "/a");
        assert_eq!(parent("/a"), "/");
        assert_eq!(file_name("/a/한글.txt"), "한글.txt");
        assert_eq!(under_root("/home/me", "/x"), "/home/me/x");
        assert_eq!(under_root("", "/"), "/");
        assert!(is_local_only("/x/._foo"));
        assert!(is_local_only("/.DS_Store"));
        assert!(!is_local_only("/x/foo"));
    }
}
